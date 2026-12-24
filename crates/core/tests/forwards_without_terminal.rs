//! Port forwards without a terminal (#126): the forwards a terminal session
//! of a host would open, on a connection of their own that asks the device
//! for no shell (`ForwardConnections`, what the Forwards tab opens). They
//! ask what a session asks, close with the connection, and a lost one says
//! why.
//!
//! The device is the in-process test server, which carries `direct-tcpip`
//! channels and grants `tcpip-forward` requests; the forwards reach TCP
//! echo services on the loopback address.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    ForwardConnectionEvent, ForwardConnectionId, ForwardConnections, ForwardQuestionKind,
    ForwardState, ForwardStatus, HostKeyDecision, HostSession, HostWay, OpenForwardsError,
    OwnForwards, QuestionId, ReconnectRefused, RemoteForwardApprovals, RemoteForwardDecision,
    RemoteForwardQuestion, SessionManager, TypedLogin, REMOTE_CONNECTIONS_MAX,
};
use enodix_core::workspace::{ForwardSetting, HostId};
use support::forwards::{banner, is_waiting};
use support::jobs::{host, host_at, Lab};
use support::proxy::LinkProxy;
use support::tcp::TcpService;
use support::{
    Misbehaviour, Stage, TestSshServer, ASKED_USERNAME, CODE_QUESTION, EXPIRED_USERNAME,
    NEW_PASSWORD, NEW_PASSWORD_QUESTION, ONE_TIME_CODE, OTP_USERNAME, PASSWORD, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;

type Events = UnboundedReceiver<ForwardConnectionEvent>;

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

/// A workspace whose host `r1.yaml` (on `server`) has the forwards
/// `forwards` (YAML mapping lines, indented).
fn lab_with(server: &TestSshServer, forwards: &str) -> Lab {
    let forwards = if forwards.is_empty() {
        String::new()
    } else {
        format!("forwards:\n{forwards}")
    };
    Lab::new(&[("r1.yaml", host(server, "frr", &forwards))])
}

/// A manager keeping its approvals and the user's own forwards in the data
/// folder `data`, as the app's.
fn manager_in(data: &Path) -> SessionManager {
    support::manager()
        .with_remote_forward_approvals(RemoteForwardApprovals::in_data_folder(data))
        .with_own_forwards(OwnForwards::in_data_folder(data))
}

/// The tab's side of a connection: what the shell gives the core.
struct Tab<'a> {
    tabs: ForwardConnections,
    lab: &'a Lab,
}

impl<'a> Tab<'a> {
    fn new(manager: &SessionManager, lab: &'a Lab) -> Self {
        Self {
            tabs: ForwardConnections::new(manager),
            lab,
        }
    }

    fn profiles(&self) -> Profiles<'a> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
    }

    fn session(&self, typed: Option<TypedLogin>) -> HostSession {
        self.profiles()
            .host_session(&r1(), HostWay::Ssh { typed })
            .unwrap()
    }

    /// Opens the forwards of `r1.yaml` with `session`, in place of
    /// `before`.
    fn open_with(
        &self,
        session: HostSession,
        before: Option<ForwardConnectionId>,
    ) -> (ForwardConnectionId, Events) {
        let host = self.lab.workspace.resolve_host(&r1()).unwrap();
        self.tabs
            .open(session, host.port_forwards(), self.tabs.locks(), before)
            .unwrap()
    }

    /// What connecting again as `id` does, with the login typed for it:
    /// `None` when that is not kept.
    fn again(&self, id: ForwardConnectionId) -> Option<Result<HostSession, ReconnectRefused>> {
        self.tabs.again(id, &self.profiles(), &[])
    }

    /// Opens the forwards of `r1.yaml` as the app does, in place of
    /// `before`.
    fn open_after(&self, before: Option<ForwardConnectionId>) -> (ForwardConnectionId, Events) {
        self.try_open(before).unwrap()
    }

    fn try_open(
        &self,
        before: Option<ForwardConnectionId>,
    ) -> Result<(ForwardConnectionId, Events), OpenForwardsError> {
        let as_of = self.tabs.locks();
        let session = self.session(None);
        let forwards = self
            .lab
            .workspace
            .resolve_host(&r1())
            .unwrap()
            .port_forwards();
        self.tabs.open(session, forwards, as_of, before)
    }

    fn open(&self) -> (ForwardConnectionId, Events) {
        self.open_after(None)
    }

    fn decide(
        &self,
        id: ForwardConnectionId,
        question: &RemoteForwardQuestion,
        decision: RemoteForwardDecision,
    ) {
        self.tabs
            .decide_forward(id, question.id, &question.spec, decision);
    }

    /// Opens them all for this tab, answering `count` questions, and waits
    /// until the device has answered for the remote ones.
    async fn approved(&self, count: usize) -> (ForwardConnectionId, Events, Vec<ForwardStatus>) {
        let (id, mut events) = self.open();
        for _ in 0..count {
            let question = question(&mut events).await;
            self.decide(id, &question, RemoteForwardDecision::OpenThisSession);
        }
        let mut forwards = connected(&mut events).await;
        if forwards.iter().any(is_waiting) {
            forwards = until(&mut events, |now| !now.iter().any(is_waiting)).await;
        }
        (id, events, forwards)
    }
}

async fn next(events: &mut Events) -> ForwardConnectionEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("timed out waiting for the connection")
        .expect("the connection reports nothing more")
}

async fn question(events: &mut Events) -> RemoteForwardQuestion {
    match next(events).await {
        ForwardConnectionEvent::Forward { question } => question,
        other => panic!("expected a forward question, got {other:?}"),
    }
}

/// Waits until it is connected, with no question on the way: the forwards,
/// as last reported while each was opened.
async fn connected(events: &mut Events) -> Vec<ForwardStatus> {
    let mut last = None;
    loop {
        match next(events).await {
            ForwardConnectionEvent::Forwards { forwards } => last = Some(forwards),
            ForwardConnectionEvent::Connected { .. } => {
                return last.expect("the forwards are listed before it is connected")
            }
            other => panic!("expected it to connect, got {other:?}"),
        }
    }
}

/// Waits for forwards that are as `wanted` says.
async fn until(
    events: &mut Events,
    wanted: impl Fn(&[ForwardStatus]) -> bool,
) -> Vec<ForwardStatus> {
    loop {
        match next(events).await {
            ForwardConnectionEvent::Forwards { forwards } if wanted(&forwards) => return forwards,
            ForwardConnectionEvent::Forwards { .. } => {}
            other => panic!("expected the forwards to change, got {other:?}"),
        }
    }
}

/// Why it was lost, and its forwards then, passing over what they did.
async fn lost(events: &mut Events) -> (String, Vec<ForwardStatus>) {
    let (reason, forwards, _) = lost_keeping(events).await;
    (reason, forwards)
}

/// [`lost`], and whether a typed login is kept.
async fn lost_keeping(events: &mut Events) -> (String, Vec<ForwardStatus>, bool) {
    loop {
        match next(events).await {
            ForwardConnectionEvent::Lost {
                reason,
                forwards,
                kept,
            } => return (reason, forwards, kept),
            ForwardConnectionEvent::Forwards { .. } => {}
            other => panic!("expected the connection to be lost, got {other:?}"),
        }
    }
}

async fn failed(events: &mut Events) -> String {
    failed_keeping(events).await.0
}

/// Why it failed, and whether a typed login is kept.
async fn failed_keeping(events: &mut Events) -> (String, bool) {
    match next(events).await {
        ForwardConnectionEvent::Failed { reason, kept } => (reason, kept),
        other => panic!("expected it to fail, got {other:?}"),
    }
}

fn typed(password: &str) -> Option<TypedLogin> {
    typed_as(USERNAME, password)
}

fn typed_as(username: &str, password: &str) -> Option<TypedLogin> {
    Some(TypedLogin {
        username: username.into(),
        password: password.into(),
    })
}

/// Nothing is said for a moment, and nothing reached the device.
async fn still_asking(server: &TestSshServer, events: &mut Events) {
    if let Ok(event) = tokio::time::timeout(Duration::from_millis(300), events.recv()).await {
        panic!("expected the question to stay asked, got {event:?}");
    }
    assert_eq!(server.connections(), 0, "nothing may reach the device yet");
}

/// The port the forward `name` listens on.
fn port_of(forwards: &[ForwardStatus], name: &str) -> u16 {
    match forwards.iter().find(|f| f.name == name).map(|f| &f.state) {
        Some(ForwardState::Listening { port, .. }) => *port,
        other => panic!("{name} does not listen: {other:?}"),
    }
}

fn state_of<'a>(forwards: &'a [ForwardStatus], name: &str) -> &'a ForwardState {
    &forwards.iter().find(|f| f.name == name).unwrap().state
}

/// Whether nothing listens on the port: another listener can take it.
async fn is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).await.is_ok()
}

/// A free port to give a forward, for a test that must know it before the
/// forward listens, or needs the same one twice. Below every system's
/// ephemeral range, so that nothing that asks for any free port, in this
/// test or another running beside it, is given it meanwhile.
async fn free_port() -> u16 {
    loop {
        let port = 20_000 + (rand::random::<u16>() % 10_000);
        if is_free(port).await {
            return port;
        }
    }
}

/// The reply to a SOCKS5 request for `port` of 127.0.0.1, and the first
/// line it carries then.
async fn through_socks(proxy: u16, port: u16) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
    socket.write_all(&[5, 1, 0]).await.unwrap();
    let mut chosen = [0u8; 2];
    socket.read_exact(&mut chosen).await.unwrap();
    let mut request = vec![5, 1, 0, 1, 127, 0, 0, 1];
    request.extend_from_slice(&port.to_be_bytes());
    socket.write_all(&request).await.unwrap();
    let mut reply = [0u8; 10];
    socket.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0, "the proxy refused");
    line(&mut socket).await
}

async fn line(stream: &mut (impl AsyncReadExt + Unpin)) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(WAIT, async {
        while stream.read(&mut byte).await.unwrap() == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
        }
    })
    .await
    .expect("timed out reading a line");
    String::from_utf8(line).unwrap()
}

#[tokio::test]
async fn every_kind_of_forward_carries_data_and_no_shell_is_opened() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the forward").await;
    let to = service.port();
    let lab = lab_with(
        &server,
        &format!("  gui: L 0:127.0.0.1:{to}\n  proxy: D 0\n  web: R 8080:{to}\n"),
    );
    let data = TempDir::new().unwrap();
    let tab = Tab::new(&manager_in(data.path()), &lab);

    let (id, _events, forwards) = tab.approved(3).await;
    let names: Vec<&str> = forwards.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["gui", "proxy", "web"]);
    assert!(forwards.iter().all(|f| f.connections == Some(0) && !f.own));

    assert_eq!(
        banner(port_of(&forwards, "gui")).await,
        "behind the forward"
    );
    assert_eq!(
        through_socks(port_of(&forwards, "proxy"), to).await,
        "behind the forward"
    );
    assert_eq!(server.remote_forwards(), vec![("localhost".into(), 8080)]);
    let mut stream = server
        .open_forwarded("localhost", 8080)
        .await
        .unwrap()
        .into_stream();
    assert_eq!(line(&mut stream).await, "behind the forward");
    stream.write_all(b"from the device\n").await.unwrap();
    assert_eq!(line(&mut stream).await, "from the device");

    // One login, no shell, and nothing the terminal list would show.
    assert_eq!(server.logins(), 1);
    assert_eq!(server.shell_requests(), 0);
    tab.tabs.close(id).await;
    assert_eq!(server.shell_requests(), 0);
}

#[tokio::test]
async fn nothing_listens_and_nothing_connects_until_each_question_is_answered() {
    let server = TestSshServer::start().await;
    let (one, two) = (free_port().await, free_port().await);
    let lab = lab_with(
        &server,
        &format!("  a: L {one}:192.0.2.1:80\n  b: D {two}\n"),
    );
    let data = TempDir::new().unwrap();
    let tab = Tab::new(&manager_in(data.path()), &lab);
    let (id, mut events) = tab.open();

    let first = question(&mut events).await;
    assert_eq!(first.kind, ForwardQuestionKind::Local);
    assert_eq!(first.name, "r1");
    assert_eq!(first.spec, format!("L {one}:192.0.2.1:80"));
    assert_eq!(first.port, server.port());
    still_asking(&server, &mut events).await;
    assert!(is_free(one).await && is_free(two).await);

    // Another question's answer, or one that showed another forward, is
    // no answer.
    let open = RemoteForwardDecision::OpenThisSession;
    tab.tabs
        .decide_forward(id, QuestionId::default(), &first.spec, open);
    tab.tabs.decide_forward(id, first.id, "D 1080", open);
    still_asking(&server, &mut events).await;

    tab.decide(id, &first, open);
    let second = question(&mut events).await;
    assert_eq!(second.kind, ForwardQuestionKind::Dynamic);
    // The first one's answer again (a double-click) is not the second's.
    tab.decide(id, &first, open);
    still_asking(&server, &mut events).await;
    assert!(is_free(one).await && is_free(two).await);

    tab.decide(id, &second, open);
    let forwards = connected(&mut events).await;
    assert_eq!(port_of(&forwards, "a"), one);
    assert_eq!(port_of(&forwards, "b"), two);
    // Nothing was remembered: another tab asks again.
    let (_, mut others) = tab.open();
    assert_eq!(question(&mut others).await.spec, first.spec);
}

#[tokio::test]
async fn an_approval_is_the_terminals_and_a_changed_forward_asks_again() {
    let server = TestSshServer::start().await;
    let mut lab = lab_with(&server, "  proxy: D 0\n");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    {
        let tab = Tab::new(&manager, &lab);
        let (id, mut events) = tab.open();
        let asked = question(&mut events).await;
        tab.decide(id, &asked, RemoteForwardDecision::AlwaysOpen);
        connected(&mut events).await;
        assert!(data.path().join("remote_forwards.json").exists());
        // Another tab, and another start of the app: not asked again.
        let (_, _, forwards) = tab.approved(0).await;
        port_of(&forwards, "proxy");
    }
    {
        let tab = Tab::new(&manager_in(data.path()), &lab);
        tab.approved(0).await;
    }
    std::fs::write(
        lab.workspace.root().join("r1.yaml"),
        host(&server, "frr", "forwards:\n  proxy: L 0:192.0.2.1:22\n"),
    )
    .unwrap();
    lab.reload();
    let tab = Tab::new(&manager, &lab);
    let (_, mut events) = tab.open();
    assert_eq!(question(&mut events).await.spec, "L 0:192.0.2.1:22");
}

#[tokio::test]
async fn your_own_forwards_open_too_and_replace_the_workspaces_of_that_name() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("mine").await;
    let lab = lab_with(&server, "  gui: L 0:192.0.2.1:80\n  proxy: D 0\n");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let own = manager.own_forwards();
    let now = own.of_host(&lab.workspace, &r1()).unwrap().now;
    let mine = format!("L 0:127.0.0.1:{}", service.port());
    own.add(
        &lab.workspace,
        &r1(),
        &ForwardSetting::new("gui", &mine),
        &now,
    )
    .unwrap();
    let tab = Tab::new(&manager, &lab);

    let planned = tab.tabs.planned(&lab.workspace, &r1()).unwrap();
    let shown: Vec<_> = planned
        .iter()
        .map(|f| (f.name.as_str(), f.spec.as_str(), f.own, f.is_listening()))
        .collect();
    assert_eq!(
        shown,
        [
            ("proxy", "D 0", false, false),
            ("gui", mine.as_str(), true, false)
        ]
    );

    // Only the workspace's asks.
    let (_, _events, forwards) = tab.approved(1).await;
    assert_eq!(banner(port_of(&forwards, "gui")).await, "mine");
    assert!(forwards.iter().any(|f| f.name == "gui" && f.own));
}

#[tokio::test]
async fn a_host_with_no_forwards_says_so_without_connecting() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "");
    let tab = Tab::new(&support::manager(), &lab);
    assert!(tab.tabs.planned(&lab.workspace, &r1()).unwrap().is_empty());
    assert_eq!(
        tab.try_open(None).err(),
        Some(OpenForwardsError::NoForwards)
    );
    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn one_not_opened_is_listed_as_stopped_and_opens_once_asked_again() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web").await;
    let lab = lab_with(
        &server,
        &format!("  gui: L 0:127.0.0.1:{}\n  proxy: D 0\n", service.port()),
    );
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open();
    let gui = question(&mut events).await;
    tab.decide(id, &gui, RemoteForwardDecision::DoNotOpen);
    let proxy = question(&mut events).await;
    tab.decide(id, &proxy, RemoteForwardDecision::OpenThisSession);
    let forwards = connected(&mut events).await;
    assert_eq!(state_of(&forwards, "gui"), &ForwardState::Stopped);
    port_of(&forwards, "proxy");

    // Starting it asks, and "do not open" leaves it as it is.
    tab.tabs.start_forward(id, "gui");
    let again = question(&mut events).await;
    assert_eq!(again.spec, gui.spec);
    assert_ne!(again.id, gui.id);
    tab.decide(id, &again, RemoteForwardDecision::DoNotOpen);
    tab.tabs.start_forward(id, "gui");
    let again = question(&mut events).await;
    tab.decide(id, &again, RemoteForwardDecision::OpenThisSession);
    let forwards = until(&mut events, |now| now[0].is_listening()).await;
    assert_eq!(banner(port_of(&forwards, "gui")).await, "web");
    assert_eq!(server.logins(), 1);
}

#[tokio::test]
async fn opening_none_of_them_connects_to_nothing_and_trying_again_asks_again() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  proxy: D 0\n");
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open();
    let asked = question(&mut events).await;
    tab.decide(id, &asked, RemoteForwardDecision::DoNotOpen);
    let reason = failed(&mut events).await;
    assert!(reason.contains("none of its forwards"), "{reason}");
    assert_eq!(server.connections(), 0);

    let (_, mut events) = tab.open_after(Some(id));
    question(&mut events).await;
}

#[tokio::test]
async fn a_forward_stops_and_starts_again_while_the_connection_stays() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web").await;
    let (here, to) = (free_port().await, service.port());
    let lab = lab_with(
        &server,
        &format!("  gui: L {here}:127.0.0.1:{to}\n  web: R 8080:{to}\n"),
    );
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events, _) = tab.approved(2).await;

    for name in ["gui", "web"] {
        assert!(tab.tabs.stop_forward(id, name).await);
        assert!(!tab.tabs.stop_forward(id, name).await, "stopped already");
    }
    assert!(is_free(here).await);
    assert!(server.remote_forwards().is_empty());
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
    until(&mut events, |now| now.iter().all(|f| !f.is_listening())).await;

    // Approved for this tab: not asked again.
    tab.tabs.start_forward(id, "gui");
    tab.tabs.start_forward(id, "web");
    let forwards = until(&mut events, |now| now.iter().all(|f| f.is_listening())).await;
    assert_eq!(port_of(&forwards, "gui"), here);
    assert_eq!(banner(here).await, "web");
    let mut stream = server
        .open_forwarded("localhost", 8080)
        .await
        .unwrap()
        .into_stream();
    assert_eq!(line(&mut stream).await, "web");
    assert_eq!(server.logins(), 1);
}

#[tokio::test]
async fn a_port_in_use_fails_that_forward_alone_and_starts_once_it_is_free() {
    let server = TestSshServer::start().await;
    let taken = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let lab = lab_with(&server, &format!("  busy: D {port}\n  proxy: D 0\n"));
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events, forwards) = tab.approved(2).await;
    match state_of(&forwards, "busy") {
        ForwardState::Failed { reason } => {
            assert!(reason.contains("already in use"), "{reason}");
        }
        other => panic!("expected it to fail, got {other:?}"),
    }
    port_of(&forwards, "proxy");

    drop(taken);
    tab.tabs.start_forward(id, "busy");
    let forwards = until(&mut events, |now| now[0].is_listening()).await;
    assert_eq!(port_of(&forwards, "busy"), port);
}

#[tokio::test]
async fn closing_frees_the_ports_at_once_and_ends_what_they_carried() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web").await;
    let port = free_port().await;
    let lab = lab_with(
        &server,
        &format!("  gui: L {port}:127.0.0.1:{}\n", service.port()),
    );
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events, _) = tab.approved(1).await;
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(line(&mut socket).await, "web");
    // The tab says how many it carries.
    until(&mut events, |now| now[0].connections == Some(1)).await;

    tab.tabs.close(id).await;
    assert!(is_free(port).await);
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(WAIT, socket.read_to_end(&mut rest))
        .await
        .expect("the connection it carried stayed open");
    support::jobs::closes(&server, WAIT).await;
    tokio::time::timeout(WAIT, async {
        while server.connections_alive() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the device's connection stayed open");
    assert!(events.recv().await.is_none(), "closing reports nothing");
    // A closed one takes no more commands.
    assert!(!tab.tabs.stop_forward(id, "gui").await);
}

#[tokio::test]
async fn closing_while_it_asks_or_dropping_them_all_ends_it() {
    let server = TestSshServer::start().await;
    let port = free_port().await;
    let lab = lab_with(&server, &format!("  proxy: D {port}\n"));
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open();
    question(&mut events).await;
    tab.tabs.close(id).await;
    assert!(events.recv().await.is_none());
    assert_eq!(server.connections(), 0);

    // The window that showed it is gone.
    let (_, mut events, _) = tab.approved(1).await;
    tab.tabs.close_all();
    assert!(tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("it ends")
        .is_none());
    assert!(is_free(port).await);

    // So is whoever follows it.
    let (_, events, _) = tab.approved(1).await;
    drop(events);
    tokio::time::timeout(WAIT, async {
        while !is_free(port).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a port nobody follows is closed");
}

#[tokio::test]
async fn a_lost_connection_ends_the_listeners_says_why_and_only_you_connect_again() {
    let server = TestSshServer::start().await;
    let port = free_port().await;
    let lab = lab_with(&server, &format!("  proxy: D {port}\n"));
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events, _) = tab.approved(1).await;

    server.cut_connections().await;
    let (reason, forwards) = lost(&mut events).await;
    assert!(
        reason.starts_with("the device closed the connection"),
        "{reason}"
    );
    assert_eq!(state_of(&forwards, "proxy"), &ForwardState::Stopped);
    // By the time it says so, nothing listens.
    assert!(is_free(port).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.connections(), 1, "it connects again by itself");
    assert!(is_free(port).await);

    // Connecting again: the answer held for the tab, on the same port.
    let (_, mut events) = tab.open_after(Some(id));
    let forwards = connected(&mut events).await;
    assert_eq!(port_of(&forwards, "proxy"), port);
    assert_eq!(server.logins(), 2);
}

#[tokio::test]
async fn each_forward_is_listed_as_it_opens_and_kept_when_the_link_drops_meanwhile() {
    let server = TestSshServer::start().await;
    server.never_answer_remote_forwards();
    let port = free_port().await;
    let lab = lab_with(&server, &format!("  proxy: D {port}\n  web: R 8080:80\n"));
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open_with(tab.session(typed(PASSWORD)), None);
    for _ in 0..2 {
        let asked = question(&mut events).await;
        tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    }

    // Connected, and the proxy listens, while the device says nothing about
    // the other one (#528).
    let forwards = until(&mut events, |now| now.iter().any(|f| f.is_listening())).await;
    assert_eq!(port_of(&forwards, "proxy"), port);
    let forwards = until(&mut events, |now| now.iter().any(is_waiting)).await;
    assert_eq!(state_of(&forwards, "web"), &ForwardState::Waiting);
    assert_eq!(port_of(&forwards, "proxy"), port);
    match next(&mut events).await {
        ForwardConnectionEvent::Connected { kept } => assert!(kept),
        other => panic!("expected it to connect, got {other:?}"),
    }
    tokio::time::timeout(WAIT, async {
        while server.remote_forward_requests() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the device was asked for the remote forward");

    // Meanwhile the others stop and start; the one that waits is not asked
    // for twice.
    tab.tabs.start_forward(id, "web");
    assert!(tab.tabs.stop_forward(id, "proxy").await);
    assert!(is_free(port).await);
    tab.tabs.start_forward(id, "proxy");
    until(&mut events, |now| now[0].is_listening()).await;
    assert_eq!(server.remote_forward_requests(), 1);

    server.sever_connections();
    let (_, forwards, kept) = lost_keeping(&mut events).await;
    assert!(kept && tab.again(id).is_some());
    let names: Vec<&str> = forwards.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["proxy", "web"], "every forward is still listed");
    assert!(forwards.iter().all(|f| f.state == ForwardState::Stopped));
    assert!(is_free(port).await);
}

#[tokio::test]
async fn a_device_that_goes_silent_is_noticed_even_with_keepalives_off() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let port = free_port().await;
    let lab = Lab::new(&[(
        "r1.yaml",
        host_at(
            link.port(),
            "frr",
            &format!("connect_timeout: 1\nkeepalive: off\nforwards:\n  proxy: D {port}\n"),
        ),
    )]);
    let tab = Tab::new(&support::manager(), &lab);
    let (_, mut events, _) = tab.approved(1).await;

    link.stall();
    let (reason, _) = lost(&mut events).await;
    assert_eq!(reason, "the device stopped answering");
    assert!(is_free(port).await);
}

#[tokio::test]
async fn the_logins_questions_are_asked_and_giving_up_opens_nothing() {
    let server = TestSshServer::start().await;
    let port = free_port().await;
    let lab = lab_with(
        &server,
        &format!("  proxy: D {port}\ncredential_profile: otp\n"),
    );
    lab.put(support::jobs::profile("otp", OTP_USERNAME));
    // No host key is trusted yet.
    let manager = SessionManager::new(KnownHosts::in_memory());
    let tab = Tab::new(&manager, &lab);
    let host_key = |event| match event {
        ForwardConnectionEvent::HostKey { question } => question,
        other => panic!("expected the host-key question, got {other:?}"),
    };
    let prompt = |event| match event {
        ForwardConnectionEvent::Prompt { prompt } => prompt,
        other => panic!("expected a login question, got {other:?}"),
    };

    // Not trusted.
    let (id, mut events) = tab.open();
    let asked = question(&mut events).await;
    tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    let key = host_key(next(&mut events).await);
    tab.tabs
        .decide_host_key(id, key.id, HostKeyDecision::Cancel);
    failed(&mut events).await;

    // Trusted, and given up at the one-time code.
    let (id, mut events) = tab.open_after(Some(id));
    let key = host_key(next(&mut events).await);
    tab.tabs
        .decide_host_key(id, key.id, HostKeyDecision::TrustOnce);
    prompt(next(&mut events).await);
    assert!(is_free(port).await);
    tab.tabs.cancel(id);
    assert_eq!(failed(&mut events).await, "the login was cancelled");
    assert_eq!(server.logins(), 0);

    // The code given: in. It listens only then.
    let (id, mut events) = tab.open_after(Some(id));
    let key = host_key(next(&mut events).await);
    tab.tabs
        .decide_host_key(id, key.id, HostKeyDecision::TrustOnce);
    let asked = prompt(next(&mut events).await);
    assert_eq!(asked.questions[0].text, CODE_QUESTION);
    assert!(is_free(port).await);
    tab.tabs
        .answer_prompt(id, asked.id, vec![ONE_TIME_CODE.into()]);
    assert_eq!(port_of(&connected(&mut events).await, "proxy"), port);
}

#[tokio::test]
async fn locking_the_vault_ends_a_waiting_one_and_leaves_an_open_one() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web").await;
    let port = free_port().await;
    let lab = lab_with(
        &server,
        &format!("  gui: L {port}:127.0.0.1:{}\n", service.port()),
    );
    let manager = support::manager();
    let tab = Tab::new(&manager, &lab);

    // A stored login waits behind the question.
    let (id, mut events) = tab.open();
    let asked = question(&mut events).await;
    manager.forget_logins();
    let reason = failed(&mut events).await;
    assert!(reason.contains("vault"), "{reason}");
    tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    assert_eq!(server.connections(), 0);

    // The lock came between reading the login and opening.
    let as_of = tab.tabs.locks();
    let session = tab.session(None);
    manager.forget_logins();
    let forwards = lab.workspace.resolve_host(&r1()).unwrap().port_forwards();
    let (_, mut events) = tab.tabs.open(session, forwards, as_of, None).unwrap();
    // The question may be asked first: it is not waited for.
    let reason = loop {
        match next(&mut events).await {
            ForwardConnectionEvent::Failed { reason, .. } => break reason,
            ForwardConnectionEvent::Forward { .. } => {}
            other => panic!("expected it to fail, got {other:?}"),
        }
    };
    assert!(reason.contains("vault"), "{reason}");
    assert_eq!(server.connections(), 0);

    // One that is open stays open, its stopped forward opens again.
    let (id, mut events, _) = tab.approved(1).await;
    manager.forget_logins();
    assert_eq!(banner(port).await, "web");
    assert!(tab.tabs.stop_forward(id, "gui").await);
    tab.tabs.start_forward(id, "gui");
    until(&mut events, |now| !now[0].is_listening()).await;
    until(&mut events, |now| now[0].is_listening()).await;
    assert_eq!(banner(port).await, "web");
}

#[tokio::test]
async fn a_typed_login_opens_them_and_connects_again_until_it_is_refused() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  proxy: D 0\n");
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open_with(tab.session(typed(PASSWORD)), None);
    let asked = question(&mut events).await;
    tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    port_of(&connected(&mut events).await, "proxy");

    // Lost: the login connects again without being typed again.
    server.cut_connections().await;
    lost(&mut events).await;
    let session = tab.again(id).expect("the login is kept").unwrap();
    let (id, mut events) = tab.open_with(session, Some(id));
    connected(&mut events).await;
    assert_eq!(server.logins(), 2);

    // The next login breaks off once it has begun: the device may have
    // counted it against the account, so it is not sent again unasked.
    server.cut_connections().await;
    lost(&mut events).await;
    server
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let session = tab.again(id).expect("the login is kept").unwrap();
    let (id, mut events) = tab.open_with(session, Some(id));
    let (reason, kept) = failed_keeping(&mut events).await;
    assert!(!kept, "{reason}");
    assert!(tab.again(id).is_none());
}

#[tokio::test]
async fn a_typed_login_is_kept_only_while_no_device_refused_it() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  proxy: D 0\n");
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open_with(tab.session(typed("wrong")), None);
    let asked = question(&mut events).await;
    tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    assert_eq!(
        failed_keeping(&mut events).await,
        ("authentication failed".into(), false)
    );
    assert!(tab.again(id).is_none());

    // A device not reached was sent nothing.
    let lab = Lab::new(&[(
        "r1.yaml",
        host_at(
            support::closed_port().await,
            "frr",
            "forwards:\n  proxy: D 0\n",
        ),
    )]);
    let manager = support::manager();
    let tab = Tab::new(&manager, &lab);
    let (id, mut events) = tab.open_with(tab.session(typed(PASSWORD)), None);
    let asked = question(&mut events).await;
    tab.decide(id, &asked, RemoteForwardDecision::OpenThisSession);
    let (reason, kept) = failed_keeping(&mut events).await;
    assert!(kept, "{reason}");
    assert!(tab.again(id).unwrap().is_ok());

    // A lock of the vault lets go of it.
    manager.forget_logins();
    tokio::time::timeout(WAIT, async {
        while tab.again(id).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the typed login outlived the lock");
}

/// Logs in to `server` with the typed `password` as `username`, answering
/// the device's question `asked` with `answer`: whether the login is kept.
async fn kept_after(
    server: &TestSshServer,
    (username, password): (&str, &str),
    (asked, answer): (&str, &str),
) -> bool {
    let lab = lab_with(server, "  proxy: D 0\n");
    let tab = Tab::new(&support::manager(), &lab);
    let (id, mut events) = tab.open_with(tab.session(typed_as(username, password)), None);
    let question = question(&mut events).await;
    tab.decide(id, &question, RemoteForwardDecision::OpenThisSession);
    let kept = loop {
        match next(&mut events).await {
            ForwardConnectionEvent::Prompt { prompt } => {
                assert_eq!(prompt.questions[0].text, asked);
                tab.tabs.answer_prompt(id, prompt.id, vec![answer.into()]);
            }
            ForwardConnectionEvent::Connected { kept } => break kept,
            ForwardConnectionEvent::Forwards { .. } => {}
            other => panic!("expected it to connect, got {other:?}"),
        }
    };
    assert_eq!(tab.again(id).is_some(), kept);
    kept
}

#[tokio::test]
async fn a_typed_password_the_device_refused_is_let_go_though_another_answer_got_in() {
    let server = TestSshServer::start().await;
    // Refused, then a passcode of the device's own.
    server.quirks().ask_first("Passcode: ", false);
    let asked = (ASKED_USERNAME, "refused");
    assert!(!kept_after(&server, asked, ("Passcode: ", PASSWORD)).await);
    // Expired: the new one is the password now.
    let expired = (EXPIRED_USERNAME, PASSWORD);
    assert!(!kept_after(&server, expired, (NEW_PASSWORD_QUESTION, NEW_PASSWORD)).await);
    // Accepted, then a code: it is good for the next login.
    let accepted = (OTP_USERNAME, PASSWORD);
    assert!(kept_after(&server, accepted, (CODE_QUESTION, ONE_TIME_CODE)).await);
}

#[tokio::test]
async fn a_new_password_set_after_the_typed_one_was_accepted_lets_it_go_too() {
    // The password method accepts the expired one as a first step, and
    // keyboard-interactive asks for the new one.
    let server = TestSshServer::start().await;
    server.quirks().ask_code_as(NEW_PASSWORD_QUESTION);
    let expired = (OTP_USERNAME, PASSWORD);
    assert!(!kept_after(&server, expired, (NEW_PASSWORD_QUESTION, ONE_TIME_CODE)).await);
    // A one-time password is a code, by another name.
    server.quirks().ask_code_as("One-time password: ");
    let accepted = (OTP_USERNAME, PASSWORD);
    assert!(kept_after(&server, accepted, ("One-time password: ", ONE_TIME_CODE)).await);
}

#[tokio::test]
async fn a_device_opens_no_more_than_the_limit_and_nothing_nobody_asked_for() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let tab = Tab::new(&support::manager(), &lab);
    let (_, mut events, _) = tab.approved(1).await;

    assert!(server.open_forwarded("localhost", 9090).await.is_err());
    let mut open = Vec::new();
    for _ in 0..REMOTE_CONNECTIONS_MAX + 4 {
        if let Ok(channel) = server.open_forwarded("localhost", 8080).await {
            open.push(channel);
        }
    }
    assert_eq!(open.len(), REMOTE_CONNECTIONS_MAX);
    let now = until(&mut events, |now| {
        now[0].connections == Some(REMOTE_CONNECTIONS_MAX)
    })
    .await;
    let failure = now[0].last_failure.clone().unwrap();
    assert!(failure.contains("connections at once"), "{failure}");
}

#[tokio::test]
async fn it_goes_through_the_hosts_jump_host_and_never_forwards_the_agent() {
    let server = TestSshServer::start().await;
    let bastion = TestSshServer::start().await;
    let service = TcpService::echo("behind both").await;
    let lab = Lab::new(&[
        ("bastion.yaml", host(&bastion, "frr", "")),
        (
            "r1.yaml",
            host(
                &server,
                "frr",
                &format!(
                    "jump_host: bastion.yaml\nagent_forwarding: true\nforwards:\n  gui: L 0:127.0.0.1:{}\n",
                    service.port()
                ),
            ),
        ),
    ]);
    let tab = Tab::new(&support::manager(), &lab);
    // One question, the forward's: the agent is not asked about, and the
    // device cannot reach it over the connection by itself either.
    let (_, mut events, forwards) = tab.approved(1).await;
    assert_eq!(banner(port_of(&forwards, "gui")).await, "behind both");
    assert_eq!(server.agent_requests(), 0);
    for device in [&server, &bastion] {
        match device.open_agent().await {
            Err(russh::Error::ChannelOpenFailure(why)) => {
                assert_eq!(why, russh::ChannelOpenFailure::AdministrativelyProhibited);
            }
            Err(other) => panic!("expected the agent channel to be refused, got {other}"),
            Ok(_) => panic!("the device reached the agent"),
        }
    }
    assert_eq!((bastion.logins(), server.logins()), (1, 1));

    bastion.cut_connections().await;
    let (reason, _) = lost(&mut events).await;
    assert!(!reason.is_empty());
}
