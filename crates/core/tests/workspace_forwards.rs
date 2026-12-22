//! A workspace's local and dynamic port forwards (`L`, `D`) ask before they
//! open (#98), as its remote ones do (#126): a local forward opens a port on
//! this computer that any program here can use to reach what the device
//! reaches, and a dynamic one is a SOCKS proxy with no login. A workspace is
//! shared, so a forward written in it listens only once the user approves it
//! on this computer: for the tab, or always (kept in the data folder, for
//! that forward exactly as written, of that host of that workspace).
//!
//! The device is the in-process test server, which carries `direct-tcpip`
//! channels; the forward's target is a TCP echo service on the loopback
//! address.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::approvals::KeptApprovals;
use enodix_core::credentials::Profiles;
use enodix_core::session::{
    ForwardQuestionKind, ForwardStatus, HostSession, HostWay, OpenOptions, PortForward,
    RemoteForwardApprovals, RemoteForwardDecision, RemoteForwardQuestion, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use support::jobs::{host, Lab};
use support::tcp::TcpService;
use support::{next_state, output_ending_with, TestSshServer, PROMPT, WAIT};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A workspace whose host `r1.yaml` (on `server`) has the forwards
/// `forwards` (YAML mapping lines, indented).
fn lab_with(server: &TestSshServer, forwards: &str) -> Lab {
    Lab::new(&[(
        "r1.yaml",
        host(server, "frr", &format!("forwards:\n{forwards}")),
    )])
}

/// Changes the forwards of `r1.yaml` in `lab`'s workspace, as an edit of
/// its file would: the same workspace, the same host.
fn change_forwards(lab: &mut Lab, server: &TestSshServer, forwards: &str) {
    std::fs::write(
        lab.workspace.root().join("r1.yaml"),
        host(server, "frr", &format!("forwards:\n{forwards}")),
    )
    .unwrap();
    lab.reload();
}

/// A manager keeping its approvals in the data folder `data`, as the app's.
fn manager_in(data: &Path) -> SessionManager {
    support::manager().with_remote_forward_approvals(RemoteForwardApprovals::in_data_folder(data))
}

/// Opens the terminal session to `r1.yaml` as the app does: by the host,
/// with its forwards as the shell gives them.
fn open_host(manager: &SessionManager, lab: &Lab) -> (SessionId, SessionEvents) {
    let id = HostId::new("r1.yaml");
    let session: HostSession = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&id, HostWay::Ssh { typed: None })
        .unwrap();
    let forwards = lab.workspace.resolve_host(&id).unwrap().port_forwards();
    let options = OpenOptions {
        forwards,
        ..OpenOptions::default()
    };
    manager.open_host(session, SIZE, options)
}

/// Waits for the first question, asked once the session starts connecting.
async fn first_question(events: &mut SessionEvents) -> RemoteForwardQuestion {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    next_question(events).await
}

async fn next_question(events: &mut SessionEvents) -> RemoteForwardQuestion {
    match tokio::time::timeout(WAIT, events.next()).await {
        Ok(Some(SessionEvent::RemoteForward(question))) => question,
        other => panic!("expected a forward question, got {other:?}"),
    }
}

/// Waits until the session shows its prompt; the forwards it reported on
/// the way, if any.
async fn logged_in(events: &mut SessionEvents) -> Option<Vec<ForwardStatus>> {
    let forwards = tokio::time::timeout(WAIT, async {
        let mut forwards = None;
        loop {
            match events.next().await {
                Some(SessionEvent::Forwards(now)) => forwards = Some(now),
                Some(SessionEvent::State(SessionState::Connected)) => return forwards,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(SessionEvent::Algorithms(_)) => {}
                other => panic!("expected the session to connect, got {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for the session to connect");
    output_ending_with(events, PROMPT).await;
    forwards
}

/// The port the forward `name` of session `id` listens on, waiting for it.
async fn listening_port(manager: &SessionManager, id: SessionId, name: &str) -> u16 {
    tokio::time::timeout(WAIT, async {
        loop {
            let found = manager
                .forwards(id)
                .unwrap()
                .into_iter()
                .find(|status| status.name == name);
            if let Some(ForwardStatus {
                state: enodix_core::session::ForwardState::Listening { port, .. },
                ..
            }) = found
            {
                return port;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{name} never listened: {:?}", manager.forwards(id)))
}

/// The first line a connection to `port` of the loopback address reads.
async fn banner(port: u16) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(WAIT, async {
        while socket.read(&mut byte).await.unwrap() == 1 {
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
    })
    .await
    .expect("timed out reading the banner");
    String::from_utf8(line).unwrap()
}

/// Asserts that nothing more happens for a moment: the session still waits
/// for the answer, nothing listens and nothing reached the device (it still
/// has the `connections` it had before the session opened).
async fn still_asking(
    manager: &SessionManager,
    id: SessionId,
    (server, connections): (&TestSshServer, usize),
    events: &mut SessionEvents,
) {
    if let Ok(event) = tokio::time::timeout(Duration::from_millis(300), events.next()).await {
        panic!("expected the question to stay asked, got {event:?}");
    }
    assert!(
        manager
            .forwards(id)
            .unwrap()
            .iter()
            .all(|status| !status.is_listening()),
        "{:?}",
        manager.forwards(id)
    );
    assert_eq!(
        server.connections(),
        connections,
        "nothing may reach the device yet"
    );
}

#[tokio::test]
async fn a_workspace_local_forward_does_not_listen_until_approved() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let lab = lab_with(
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n", service.port()),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let before = server.connections();
    let (id, mut events) = open_host(&manager, &lab);

    let question = first_question(&mut events).await;
    assert_eq!(question.kind, ForwardQuestionKind::Local);
    assert_eq!(question.name, "r1");
    assert_eq!(question.forward, "web");
    assert_eq!(question.spec, format!("L 0:127.0.0.1:{}", service.port()));
    assert_eq!(question.listen_address, "127.0.0.1");
    assert_eq!(question.listen_port, 0);
    assert!(question.listen_loopback);
    assert_eq!(question.to_host, "127.0.0.1");
    assert_eq!(question.to_port, service.port());
    // The device looks the target up: nothing is resolved here.
    assert!(question.to_addresses.is_empty());
    assert!(!question.to_loopback);
    still_asking(&manager, id, (&server, before), &mut events).await;

    manager
        .decide_remote_forward_question(
            id,
            question.id,
            &question.spec,
            RemoteForwardDecision::OpenThisSession,
        )
        .unwrap();
    logged_in(&mut events).await;
    let port = listening_port(&manager, id, "web").await;
    assert_eq!(banner(port).await, "behind the device");
    assert_eq!(server.forwarded(), 1);
}

#[tokio::test]
async fn a_workspace_socks_proxy_is_asked_about_as_one() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  proxy: D 0\n");
    let manager = manager_in(TempDir::new().unwrap().path());
    let before = server.connections();
    let (id, mut events) = open_host(&manager, &lab);

    let question = first_question(&mut events).await;
    assert_eq!(question.kind, ForwardQuestionKind::Dynamic);
    assert_eq!(question.spec, "D 0");
    assert_eq!(question.listen_address, "127.0.0.1");
    assert!(question.listen_loopback);
    assert_eq!(question.to_host, "");
    assert_eq!(question.to_port, 0);
    still_asking(&manager, id, (&server, before), &mut events).await;

    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    logged_in(&mut events).await;
    listening_port(&manager, id, "proxy").await;
}

#[tokio::test]
async fn a_refused_forward_leaves_no_listener() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let lab = lab_with(
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n  proxy: D 0\n", service.port()),
    );
    let manager = manager_in(TempDir::new().unwrap().path());
    let (id, mut events) = open_host(&manager, &lab);

    // Each forward is asked about in turn.
    let web = first_question(&mut events).await;
    assert_eq!(web.forward, "web");
    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();
    let proxy = next_question(&mut events).await;
    assert_eq!(proxy.forward, "proxy");
    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();

    let reported = logged_in(&mut events).await;
    assert!(
        reported.unwrap_or_default().is_empty(),
        "a refused forward is not listed"
    );
    assert!(manager.forwards(id).unwrap().is_empty());
    assert_eq!(server.forwarded(), 0);

    // The tab's answer holds for its reconnects: no question, no listener.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    assert!(manager.forwards(id).unwrap().is_empty());
    assert_eq!(server.forwarded(), 0);

    // Another tab asks again.
    let (_other, mut other) = open_host(&manager, &lab);
    assert_eq!(first_question(&mut other).await.forward, "web");
}

async fn closed(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.close(id).unwrap();
    loop {
        if let SessionState::Closed(_) = next_state(events).await {
            return;
        }
    }
}

#[tokio::test]
async fn always_open_is_remembered_for_that_forward_of_that_host() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let lab = lab_with(
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n", service.port()),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;
    listening_port(&manager, id, "web").await;

    let kept = std::fs::read_to_string(data.path().join("remote_forwards.json")).unwrap();
    assert!(
        kept.contains(&format!("L 0:127.0.0.1:{}", service.port())),
        "{kept}"
    );
    // Never in the workspace.
    let in_workspace = std::fs::read_to_string(lab.workspace.root().join("r1.yaml")).unwrap();
    assert!(!in_workspace.contains("always"));

    // The app started again opens it without asking.
    let again = manager_in(data.path());
    let (id, mut events) = open_host(&again, &lab);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    let port = listening_port(&again, id, "web").await;
    assert_eq!(banner(port).await, "behind the device");
}

#[tokio::test]
async fn a_changed_forward_set_asks_again() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let other = TcpService::echo("another service").await;
    let mut lab = lab_with(
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n", service.port()),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;

    // The same forward now reaches another service: asked again.
    change_forwards(
        &mut lab,
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n", other.port()),
    );
    let before = server.connections();
    let (id, mut events) = open_host(&manager, &lab);
    let question = first_question(&mut events).await;
    assert_eq!(question.to_port, other.port());
    still_asking(&manager, id, (&server, before), &mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;

    // A forward added to the set is asked about; the approved one is not.
    change_forwards(
        &mut lab,
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n  proxy: D 0\n", other.port()),
    );
    let (id, mut events) = open_host(&manager, &lab);
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "proxy");
    assert_eq!(question.kind, ForwardQuestionKind::Dynamic);
    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();
    logged_in(&mut events).await;
    let port = listening_port(&manager, id, "web").await;
    assert_eq!(banner(port).await, "another service");
    assert!(manager
        .forwards(id)
        .unwrap()
        .iter()
        .all(|status| status.name != "proxy"));

    // Where it listens counts too: the same target on another port asks.
    change_forwards(
        &mut lab,
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n  proxy: D 1080\n", other.port()),
    );
    let (_id, mut events) = open_host(&manager, &lab);
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "proxy");
    assert_eq!(question.spec, "D 1080");
}

#[tokio::test]
async fn a_forward_given_without_a_workspace_host_opens_without_asking() {
    // A session opened by its target alone: the forwards are its caller's,
    // as the user gave them, so nothing asks (a remote one never opens
    // there, `remote_forwards.rs`).
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let manager = support::manager();
    let options = OpenOptions {
        forwards: vec![
            PortForward::parse("web", &format!("L 0:127.0.0.1:{}", service.port())).unwrap(),
        ],
        ..OpenOptions::default()
    };
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(server.target()), SIZE, options);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    let port = listening_port(&manager, id, "web").await;
    assert_eq!(banner(port).await, "behind the device");
}

/// Taken back (#211): the open forward goes on until its session ends, and
/// the tab it was said "always" in asks at its next connection.
#[tokio::test]
async fn an_always_taken_back_ends_with_the_session_and_the_tab_asks_again() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let lab = lab_with(
        &server,
        &format!("  web: L 0:127.0.0.1:{}\n", service.port()),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;
    let port = listening_port(&manager, id, "web").await;

    let taken = KeptApprovals::in_data_folder(data.path()).take_back_all();
    assert_eq!(taken.taken, 1);
    assert_eq!(banner(port).await, "behind the device");

    closed(&manager, id, &mut events).await;
    let before = server.connections();
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "web");
    still_asking(&manager, id, (&server, before), &mut events).await;
}
