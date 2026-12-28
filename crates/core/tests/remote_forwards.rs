//! Remote port forwards (`R`, like `ssh -R`, #126): the device listens on
//! its side and each connection it takes comes back as a `forwarded-tcpip`
//! channel, carried to a service this computer reaches. The in-process test
//! server grants `tcpip-forward` requests and opens such channels when told
//! to (`TestSshServer::open_forwarded`, or the scripted shell's `remote`
//! command); the service is a TCP echo service on the loopback address.
//!
//! A workspace is shared, so an `R` forward in it is requested only once the
//! user approves it on this computer, as agent forwarding is: for the tab,
//! or always (kept in the data folder, never in the workspace).

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::session::{
    ForwardQuestionKind, ForwardState, ForwardStatus, HostSession, HostWay, OpenOptions,
    PortForward, QuestionId, RemoteForwardApprovals, RemoteForwardDecision, RemoteForwardQuestion,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize, REMOTE_CONNECTIONS_MAX,
};
use enodix_core::workspace::HostId;
use support::forwards::{first_question, is_waiting, listening_port, logged_in, next_question};
use support::jobs::{host, Lab};
use support::tcp::TcpService;
use support::{next_state, output_ending_with, TestSshServer, PROMPT, WAIT};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A workspace whose host `r1.yaml` (on `server`) has the forwards
/// `forwards` (YAML mapping lines, indented).
fn lab_with(server: &TestSshServer, forwards: &str) -> Lab {
    Lab::new(&[(
        "r1.yaml",
        host(server, "frr", &format!("forwards:\n{forwards}")),
    )])
}

/// A manager keeping its approvals in the data folder `data`, as the app's.
fn manager_in(data: &Path) -> SessionManager {
    support::manager().with_remote_forward_approvals(RemoteForwardApprovals::in_data_folder(data))
}

/// The terminal session to `id` as the app works it out, with its
/// forwards as the shell gives them.
fn session_to(lab: &Lab, id: &str) -> (HostSession, OpenOptions) {
    let session = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&HostId::new(id), HostWay::Ssh { typed: None })
        .unwrap();
    let forwards = lab
        .workspace
        .resolve_host(&HostId::new(id))
        .unwrap()
        .port_forwards();
    let options = OpenOptions {
        forwards,
        ..OpenOptions::default()
    };
    (session, options)
}

fn open_host(manager: &SessionManager, lab: &Lab) -> (SessionId, SessionEvents) {
    let (session, options) = session_to(lab, "r1.yaml");
    manager.open_host(session, SIZE, options)
}

async fn closed(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.close(id).unwrap();
    loop {
        if let SessionState::Closed(_) = next_state(events).await {
            return;
        }
    }
}

/// Reads one line (without its newline) from `stream`.
async fn line(stream: &mut (impl AsyncReadExt + Unpin)) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(WAIT, async {
        while stream.read(&mut byte).await.unwrap() == 1 {
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
    })
    .await
    .expect("timed out reading a line");
    String::from_utf8(line).unwrap()
}

#[tokio::test]
async fn the_question_shows_exactly_where_the_device_listens_and_what_it_reaches() {
    let server = TestSshServer::start().await;
    let lab = lab_with(
        &server,
        "  web: R 8080:3000\n  share: R *:9445:192.0.2.10:445\n",
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    let (id, mut events) = open_host(&manager, &lab);

    let first = first_question(&mut events).await;
    assert_eq!(
        first,
        RemoteForwardQuestion {
            id: first.id,
            name: "r1".into(),
            host: "127.0.0.1".into(),
            port: server.port(),
            through: Vec::new(),
            forward: "web".into(),
            spec: "R 8080:127.0.0.1:3000".into(),
            kind: ForwardQuestionKind::Remote,
            listen_address: "127.0.0.1".into(),
            listen_port: 8080,
            listen_loopback: true,
            to_host: "127.0.0.1".into(),
            to_addresses: vec!["127.0.0.1".into()],
            to_port: 3000,
            to_loopback: true,
        }
    );
    assert_ne!(first.id, QuestionId::default(), "the question has an id");
    // Unanswered, nothing reaches the device.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.connections(), 0);

    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();
    let second = next_question(&mut events).await;
    assert_ne!(second.id, first.id, "each question has its own id");
    assert_eq!(second.forward, "share");
    assert_eq!(second.listen_address, "*");
    assert!(!second.listen_loopback, "every address of the device");
    assert_eq!(
        (second.to_host.as_str(), second.to_port),
        ("192.0.2.10", 445)
    );
    assert!(!second.to_loopback, "another machine than this computer");
}

#[tokio::test]
async fn an_approved_remote_forward_carries_bytes_both_ways() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;

    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();

    let forwards = logged_in(&mut events).await.expect("the forwards reported");
    assert_eq!(forwards.len(), 1);
    assert_eq!(
        forwards[0].spec,
        format!("R 8080:127.0.0.1:{}", service.port())
    );
    assert_eq!(
        forwards[0].state,
        ForwardState::Listening {
            address: "127.0.0.1".into(),
            port: 8080
        }
    );
    assert_eq!(manager.forwards(id).unwrap(), forwards);
    // Asked for as OpenSSH asks: the loopback address by name.
    assert_eq!(server.remote_forwards(), vec![("localhost".into(), 8080)]);

    // A connection the device took: the service answers through it, and
    // what the device sends reaches the service.
    let channel = server.open_forwarded("localhost", 8080).await.unwrap();
    let mut stream = channel.into_stream();
    assert_eq!(line(&mut stream).await, "local service");
    stream.write_all(b"from the device\n").await.unwrap();
    assert_eq!(line(&mut stream).await, "from the device");
    assert_eq!(service.accepted(), 1);

    // The same, as the device's shell sees it.
    manager.write(id, b"remote 8080 hello\r".to_vec()).unwrap();
    output_ending_with(&mut events, b"remote: local service hello\r\n").await;
    assert_eq!(service.accepted(), 2);
    // Nothing was remembered in the data folder.
    assert!(!data.path().join("remote_forwards.json").exists());
}

/// Stopping a remote forward ends the connections the device took for it,
/// on the device too, though the session goes on (#626).
#[tokio::test]
async fn a_stopped_remote_forward_ends_its_connections_on_the_device() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    logged_in(&mut events).await.expect("the forwards reported");
    let channel = server.open_forwarded("localhost", 8080).await.unwrap();
    let mut stream = channel.into_stream();
    assert_eq!(line(&mut stream).await, "local service");

    assert_eq!(manager.stop_forward(id, "web").await, Ok(true));

    let mut rest = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut rest))
        .await
        .expect("the device still has the connection open")
        .unwrap();
    manager.write(id, b"show clock\r".to_vec()).unwrap();
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn an_unapproved_remote_forward_is_never_requested() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;

    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();

    assert_eq!(logged_in(&mut events).await, None, "no forwards at all");
    assert_eq!(server.remote_forward_requests(), 0);
    assert!(manager.forwards(id).unwrap().is_empty());
    // A device that sends a connection anyway is refused.
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
    assert_eq!(service.accepted(), 0);

    // The tab keeps its answer: a reconnect neither asks nor requests it.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    assert_eq!(server.remote_forward_requests(), 0);
    assert!(!data.path().join("remote_forwards.json").exists());

    // Another tab asks again.
    let (_other, mut other) = open_host(&manager, &lab);
    first_question(&mut other).await;
}

#[tokio::test]
async fn a_session_without_a_workspace_host_never_requests_one() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let options = OpenOptions {
        forwards: vec![PortForward::parse("web", "R 8080:3000").unwrap()],
        ..OpenOptions::default()
    };

    let (_id, mut events) = manager.open_with(SessionTarget::Ssh(server.target()), SIZE, options);

    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(logged_in(&mut events).await, None);
    assert_eq!(server.remote_forward_requests(), 0);
}

#[tokio::test]
async fn an_unexpected_forwarded_channel_is_refused() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    logged_in(&mut events).await;

    // Another port, or another address of the device, than requested.
    assert!(server.open_forwarded("localhost", 8081).await.is_err());
    assert!(server.open_forwarded("192.0.2.1", 8080).await.is_err());
    manager
        .write(id, b"remote unasked 2222 x\r".to_vec())
        .unwrap();
    output_ending_with(&mut events, b"remote: refused\r\n").await;
    assert_eq!(service.accepted(), 0);
    // The one requested still works.
    assert!(server.open_forwarded("127.0.0.1", 8080).await.is_ok());

    // Stopped, it is cancelled on the device and refused from then on.
    assert!(manager.stop_forward(id, "web").await.unwrap());
    assert!(server.remote_forwards().is_empty());
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
}

#[tokio::test]
async fn remote_forwards_close_with_the_session() {
    let server = TestSshServer::start().await;
    // A service of the test's own, to see its connection end.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let local = listener.local_addr().unwrap().port();
    // Port 0: the device picks one.
    let lab = lab_with(&server, &format!("  any: R 0:{local}\n"));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    let forwards = logged_in(&mut events).await.unwrap();
    let ForwardState::Listening { port, .. } = forwards[0].state else {
        panic!("not listening: {forwards:?}");
    };
    let (address, given) = server.remote_forwards()[0].clone();
    assert_eq!(u32::from(port), given);
    assert_ne!(port, 0);

    let channel = server.open_forwarded(&address, given).await.unwrap();
    let (mut accepted, _) = tokio::time::timeout(WAIT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = channel.into_stream();
    stream.write_all(b"ping").await.unwrap();
    let mut ping = [0u8; 4];
    accepted.read_exact(&mut ping).await.unwrap();
    assert_eq!(&ping, b"ping");

    closed(&manager, id, &mut events).await;

    // The connection it carried is reset on this computer's side: the
    // service must not take what it got for all there was (#592).
    let mut rest = Vec::new();
    let end = tokio::time::timeout(WAIT, accepted.read_to_end(&mut rest))
        .await
        .expect("the carried connection stayed open");
    assert_eq!(
        end.expect_err("an ordinary end").kind(),
        std::io::ErrorKind::ConnectionReset
    );
    assert!(rest.is_empty());
    assert!(manager.forwards(id).unwrap_or_default().is_empty());
}

#[tokio::test]
async fn a_name_is_looked_up_once_and_one_that_is_this_computer_says_so() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(
        &server,
        &format!("  web: R 8080:localhost:{}\n", service.port()),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);

    let question = first_question(&mut events).await;
    assert_eq!(question.to_host, "localhost");
    // What the name resolved to is shown, and it is this computer.
    assert!(!question.to_addresses.is_empty());
    for address in &question.to_addresses {
        let ip: std::net::IpAddr = address.parse().unwrap();
        assert!(ip.is_loopback(), "{address}");
    }
    assert!(question.to_loopback);

    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;
    // The approval covers the addresses shown.
    let kept = std::fs::read_to_string(data.path().join("remote_forwards.json")).unwrap();
    assert!(kept.contains("to_addresses"), "{kept}");
    assert!(
        question
            .to_addresses
            .iter()
            .all(|a| kept.contains(a.as_str())),
        "{kept}"
    );
    // Connections go to those addresses.
    let channel = server.open_forwarded("localhost", 8080).await.unwrap();
    let mut stream = channel.into_stream();
    assert_eq!(line(&mut stream).await, "local service");
}

#[tokio::test]
async fn a_service_that_cannot_be_looked_up_is_neither_asked_about_nor_requested() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  web: R 8080:nowhere.invalid:80\n");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    let (id, mut events) = open_host(&manager, &lab);

    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let forwards = logged_in(&mut events).await.expect("the forwards reported");
    match &forwards[0].state {
        ForwardState::Failed { reason } => {
            assert!(
                reason.contains("cannot look up nowhere.invalid"),
                "{reason}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(server.remote_forward_requests(), 0);
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
    let _ = id;
}

#[tokio::test]
async fn always_open_is_remembered_for_that_forward_of_that_host() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let mut lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;

    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();

    logged_in(&mut events).await;
    assert_eq!(server.remote_forward_requests(), 1);
    let kept = std::fs::read_to_string(data.path().join("remote_forwards.json")).unwrap();
    assert!(kept.contains("R 8080:127.0.0.1:"), "{kept}");
    // Never in the workspace.
    let in_workspace = std::fs::read_to_string(lab.workspace.root().join("r1.yaml")).unwrap();
    assert!(!in_workspace.contains("always"));

    // The app started again opens it without asking.
    let again = manager_in(data.path());
    let (_id, mut events) = open_host(&again, &lab);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    assert_eq!(server.remote_forward_requests(), 2);

    // A forward that reaches another service asks again.
    std::fs::write(
        lab.workspace.root().join("r1.yaml"),
        host(&server, "frr", "forwards:\n  web: R 8080:9999\n"),
    )
    .unwrap();
    lab.reload();
    let (_id, mut events) = open_host(&again, &lab);
    let question = first_question(&mut events).await;
    assert_eq!(question.to_port, 9999);

    // So does the same one on another way to the host.
    for (file, text) in [
        ("bastion.yaml", host(&server, "frr", "")),
        (
            "r1.yaml",
            host(
                &server,
                "frr",
                &format!(
                    "jump_host: bastion.yaml\nforwards:\n  web: R 8080:{}\n",
                    service.port()
                ),
            ),
        ),
    ] {
        std::fs::write(lab.workspace.root().join(file), text).unwrap();
    }
    lab.reload();
    let (_id, mut events) = open_host(&again, &lab);
    let question = first_question(&mut events).await;
    assert_eq!(question.through, [format!("127.0.0.1:{}", server.port())]);
}

#[tokio::test]
async fn always_open_covers_the_folder_it_was_said_in_not_a_copy_of_the_workspace() {
    // A copy of the files (the same `_workspace.yaml` id, the same host ids
    // and address) in another folder, a colleague's handed over, say: the
    // forwards approved "always" in the first ask again there, of each
    // kind (#126 remote, #98 local and dynamic).
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let forwards = format!(
        "  back: R 8080:{}\n  gui: L 0:127.0.0.1:{}\n  proxy: D 0\n",
        service.port(),
        service.port()
    );
    let lab = lab_with(&server, &forwards);
    let identity = std::fs::read_to_string(lab.workspace.root().join("_workspace.yaml")).unwrap();
    let copy = Lab::new(&[
        ("_workspace.yaml", identity),
        (
            "r1.yaml",
            host(&server, "frr", &format!("forwards:\n{forwards}")),
        ),
    ]);
    assert_eq!(copy.workspace.id(), lab.workspace.id());
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    // Approved always, each in turn, in the first folder.
    let (id, mut events) = open_host(&manager, &lab);
    let mut asked = vec![first_question(&mut events).await];
    for _ in 1..3 {
        manager
            .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
            .unwrap();
        asked.push(next_question(&mut events).await);
    }
    manager
        .decide_remote_forward(id, RemoteForwardDecision::AlwaysOpen)
        .unwrap();
    logged_in(&mut events).await;
    let mut names: Vec<String> = asked.iter().map(|q| q.forward.clone()).collect();
    names.sort();
    assert_eq!(names, ["back", "gui", "proxy"]);

    // There again: none asks.
    let (_id, mut events) = open_host(&manager, &lab);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;

    // The copy asks about each again.
    let (id, mut events) = open_host(&manager, &copy);
    let mut asked = vec![first_question(&mut events).await.forward];
    for _ in 1..3 {
        manager
            .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
            .unwrap();
        asked.push(next_question(&mut events).await.forward);
    }
    asked.sort();
    assert_eq!(asked, ["back", "gui", "proxy"]);

    // An approval kept before the folder was part of it (no folder) covers
    // no folder: the first asks once again too.
    let file = data.path().join("remote_forwards.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(kept.contains("\"folder\""), "{kept}");
    let old: String = kept
        .lines()
        .filter(|line| !line.contains("\"folder\""))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&file, old).unwrap();
    let again = manager_in(data.path());
    let (_id, mut events) = open_host(&again, &lab);
    first_question(&mut events).await;
}

/// Asserts that nothing more happens for a moment: the session still
/// waits for an answer, and nothing reached the device.
async fn still_asking(server: &TestSshServer, events: &mut SessionEvents) {
    if let Ok(event) = tokio::time::timeout(Duration::from_millis(300), events.next()).await {
        panic!("expected the question to stay asked, got {event:?}");
    }
    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn an_answer_counts_only_for_the_question_it_names_and_the_forward_it_showed() {
    // #350: the second click of a double-click on the first question's
    // "always" lands on the second question; it names the first, so the
    // second forward (a file server on this side, open to the device's
    // network) is neither kept nor requested.
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(
        &server,
        &format!(
            "  web: R 8080:{}\n  share: R *:9445:192.0.2.10:445\n",
            service.port()
        ),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);

    let first = first_question(&mut events).await;
    manager
        .decide_remote_forward_question(
            id,
            first.id,
            &first.spec,
            RemoteForwardDecision::AlwaysOpen,
        )
        .unwrap();
    let second = next_question(&mut events).await;
    assert_eq!(second.forward, "share");
    assert_ne!(second.id, first.id);

    // The same answer again: it names the first question, answered.
    manager
        .decide_remote_forward_question(
            id,
            first.id,
            &first.spec,
            RemoteForwardDecision::AlwaysOpen,
        )
        .unwrap();
    still_asking(&server, &mut events).await;
    // The second question's id with what the first one showed.
    manager
        .decide_remote_forward_question(
            id,
            second.id,
            &first.spec,
            RemoteForwardDecision::AlwaysOpen,
        )
        .unwrap();
    still_asking(&server, &mut events).await;
    // An id never given.
    manager
        .decide_remote_forward_question(
            id,
            QuestionId(u64::MAX),
            &second.spec,
            RemoteForwardDecision::AlwaysOpen,
        )
        .unwrap();
    still_asking(&server, &mut events).await;

    manager
        .decide_remote_forward_question(
            id,
            second.id,
            &second.spec,
            RemoteForwardDecision::DoNotOpen,
        )
        .unwrap();
    let forwards = logged_in(&mut events).await.expect("the forwards reported");
    assert_eq!(
        forwards.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["web"]
    );
    assert_eq!(server.remote_forward_requests(), 1, "web only");
    let kept = std::fs::read_to_string(data.path().join("remote_forwards.json")).unwrap();
    assert!(kept.contains("R 8080:127.0.0.1:"), "{kept}");
    assert!(
        !kept.contains("9445"),
        "the share was never approved: {kept}"
    );
}

#[tokio::test]
async fn an_answer_to_a_question_from_before_a_reconnect_approves_nothing() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    let before = first_question(&mut events).await;
    closed(&manager, id, &mut events).await;

    // Not answered, so asked again, as another question.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let now = first_question(&mut events).await;
    assert_eq!(now.spec, before.spec);
    assert_ne!(now.id, before.id);

    // A late click on the card from before the reconnect.
    manager
        .decide_remote_forward_question(
            id,
            before.id,
            &before.spec,
            RemoteForwardDecision::AlwaysOpen,
        )
        .unwrap();
    still_asking(&server, &mut events).await;

    manager
        .decide_remote_forward_question(id, now.id, &now.spec, RemoteForwardDecision::DoNotOpen)
        .unwrap();
    assert_eq!(logged_in(&mut events).await, None, "no forwards at all");
    assert_eq!(server.remote_forward_requests(), 0);
    assert!(!data.path().join("remote_forwards.json").exists());
}

#[tokio::test]
async fn closing_the_question_closes_the_session_without_connecting() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "  web: R 8080:3000\n");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;

    manager.close(id).unwrap();

    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(_)
    ));
    assert_eq!(server.connections(), 0);
}

#[test]
fn a_remote_forward_in_the_workspace_may_listen_on_any_address_of_the_device() {
    let lab = Lab::new(&[(
        "r1.yaml",
        "address: 192.0.2.1\nforwards:\n  share: R *:9445:3000\n  web: R 8080:80\n".into(),
    )]);
    let forwards = lab
        .workspace
        .resolve_host(&HostId::new("r1.yaml"))
        .unwrap()
        .port_forwards();
    let specs: Vec<String> = forwards.iter().map(PortForward::spec).collect();
    assert_eq!(specs, ["R *:9445:127.0.0.1:3000", "R 8080:127.0.0.1:80"]);
}

#[test]
fn a_remote_forward_that_cannot_be_read_is_a_problem_of_its_file() {
    let temp = TempDir::new().unwrap();
    std::fs::write(
        temp.path().join("r1.yaml"),
        "address: 192.0.2.1\nforwards:\n  web: R 8080:host:0\n",
    )
    .unwrap();
    let workspace = enodix_core::workspace::Workspace::open(temp.path()).unwrap();
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        problems.iter().any(|p| p.contains("not a port to reach")),
        "{problems:?}"
    );
}

#[tokio::test]
async fn a_remote_forward_carries_at_most_its_limit_of_connections_at_once() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    let forwards = logged_in(&mut events).await.expect("the forwards reported");
    assert_eq!(forwards[0].connections, Some(0));

    // The device opens a thousand channels on the forward and keeps them.
    let mut open = Vec::new();
    let mut refused = 0;
    for _ in 0..1000 {
        match server.open_forwarded("localhost", 8080).await {
            Ok(channel) => open.push(channel),
            Err(_) => refused += 1,
        }
    }
    assert_eq!(open.len(), REMOTE_CONNECTIONS_MAX);
    assert_eq!(refused, 1000 - REMOTE_CONNECTIONS_MAX);
    assert_eq!(service.accepted(), REMOTE_CONNECTIONS_MAX);

    // The session's status says how many it carries, and why others failed.
    let status = tokio::time::timeout(WAIT, async {
        loop {
            let now = manager.forwards(id).unwrap().remove(0);
            if now.connections == Some(REMOTE_CONNECTIONS_MAX) {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the count reported");
    let failure = status.last_failure.unwrap();
    assert!(
        failure.contains(&format!("more than {REMOTE_CONNECTIONS_MAX} connections")),
        "{failure}"
    );

    // One ends: its place is free for the next.
    let ended = open.pop().unwrap();
    ended.close().await.unwrap();
    drop(ended);
    tokio::time::timeout(WAIT, async {
        loop {
            if let Ok(channel) = server.open_forwarded("localhost", 8080).await {
                open.push(channel);
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a place freed when a connection ended");
    // The ones carried still work.
    let mut stream = open.remove(0).into_stream();
    assert_eq!(line(&mut stream).await, "local service");
    stream.write_all(b"still here\n").await.unwrap();
    assert_eq!(line(&mut stream).await, "still here");
    closed(&manager, id, &mut events).await;
}

#[tokio::test]
async fn connections_opened_and_ended_fast_are_reported_a_few_times_not_each() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("local service").await;
    let lab = lab_with(&server, &format!("  web: R 8080:{}\n", service.port()));
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab);
    first_question(&mut events).await;
    manager
        .decide_remote_forward(id, RemoteForwardDecision::OpenThisSession)
        .unwrap();
    logged_in(&mut events).await.expect("the forwards reported");

    // Sixty connections, each opened and ended at once, below the limit.
    for _ in 0..60 {
        let channel = server.open_forwarded("localhost", 8080).await.unwrap();
        channel.close().await.unwrap();
    }
    // Then what was reported meanwhile, over a second.
    let mut reports = 0;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Forwards(_)) => reports += 1,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await;
    // Without coalescing this is two a connection (120).
    assert!(reports <= 20, "{reports} reports");
    assert_eq!(service.accepted(), 60);
    // The count settles back to none.
    tokio::time::timeout(WAIT, async {
        while manager.forwards(id).unwrap()[0].connections != Some(0) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("no connection left");
    closed(&manager, id, &mut events).await;
}

/// Opens `r1.yaml` and says yes to its `count` forwards.
async fn open_approved(
    manager: &SessionManager,
    lab: &Lab,
    count: usize,
) -> (SessionId, SessionEvents) {
    let (id, mut events) = open_host(manager, lab);
    for n in 0..count {
        let asked = if n == 0 {
            first_question(&mut events).await
        } else {
            next_question(&mut events).await
        };
        manager
            .decide_remote_forward_question(
                id,
                asked.id,
                &asked.spec,
                RemoteForwardDecision::OpenThisSession,
            )
            .unwrap();
    }
    (id, events)
}

/// Waits until the session shows its prompt; the forwards it reported by
/// then, which may wait for the device.
async fn at_the_prompt(events: &mut SessionEvents) -> Vec<ForwardStatus> {
    let mut forwards = None;
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Forwards(now)) => forwards = Some(now),
                Some(SessionEvent::State(SessionState::Connected)) => return,
                Some(SessionEvent::Algorithms(_)) => {}
                other => panic!("expected the session to connect, got {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for the session to connect");
    output_ending_with(events, PROMPT).await;
    forwards.expect("the forwards reported before it connects")
}

/// Waits for forwards that are as `wanted` says.
async fn until(
    manager: &SessionManager,
    id: SessionId,
    wanted: impl Fn(&[ForwardStatus]) -> bool,
) -> Vec<ForwardStatus> {
    tokio::time::timeout(WAIT, async {
        loop {
            let now = manager.forwards(id).unwrap();
            if wanted(&now) {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the forwards stayed {:?}", manager.forwards(id)))
}

/// Greets the SOCKS5 proxy on `port` and asks for `to` on the loopback
/// address: the connection, its answer not read yet.
async fn socks_asked(port: u16, to: u16) -> TcpStream {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(&[5, 1, 0]).await.unwrap();
    let mut chosen = [0u8; 2];
    tokio::time::timeout(WAIT, socket.read_exact(&mut chosen))
        .await
        .expect("the proxy answers")
        .unwrap();
    assert_eq!(chosen, [5, 0]);
    let mut request = vec![5, 1, 0, 1, 127, 0, 0, 1];
    request.extend_from_slice(&to.to_be_bytes());
    socket.write_all(&request).await.unwrap();
    socket
}

#[tokio::test]
async fn a_device_that_does_not_answer_holds_up_neither_the_prompt_nor_the_others() {
    let server = TestSshServer::start().await;
    server.never_answer_remote_forwards();
    let service = TcpService::echo("local service").await;
    let to = service.port();
    // The remote ones first: those after them open all the same.
    let lab = lab_with(
        &server,
        &format!("  back: R 8080:{to}\n  more: R 8081:{to}\n  proxy: D 0\n"),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_approved(&manager, &lab, 3).await;

    // The prompt, while the device says nothing about either.
    let forwards = at_the_prompt(&mut events).await;
    let names: Vec<&str> = forwards.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["back", "more", "proxy"], "in the order written");
    assert!(
        is_waiting(&forwards[0]) && is_waiting(&forwards[1]),
        "{forwards:?}"
    );
    assert!(forwards[2].is_listening(), "{forwards:?}");
    let proxy = listening_port(&manager, id, "proxy").await;
    let mut through = socks_asked(proxy, to).await;
    // One that waits is not stopped: it is over by itself soon.
    assert!(!manager.stop_forward(id, "back").await.unwrap());
    assert!(is_waiting(&manager.forwards(id).unwrap()[0]));

    // Once the device answers, both listen. (The test server handles
    // nothing on a connection while it holds an answer back, so what the
    // proxy asked for comes only now.)
    server.answer_remote_forwards();
    let forwards = until(&manager, id, |now| !now.iter().any(is_waiting)).await;
    assert!(forwards.iter().all(|f| f.is_listening()), "{forwards:?}");
    assert_eq!(forwards[0].connections, Some(0));
    let mut stream = server
        .open_forwarded("localhost", 8081)
        .await
        .unwrap()
        .into_stream();
    assert_eq!(line(&mut stream).await, "local service");
    let mut reply = [0u8; 10];
    through.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[..2], [5, 0]);
    assert_eq!(line(&mut through).await, "local service");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_remote_forwards_for_one_port_the_first_listed_is_asked_for_first() {
    // So that it gets the port, on every connection.
    let server = TestSshServer::start().await;
    let ports = 8101..8105;
    // The address tells the two apart: the loopback one by name, then all.
    let forwards: String = ports
        .clone()
        .map(|port| format!("  a{port}: R {port}:80\n  b{port}: R *:{port}:81\n"))
        .collect();
    let lab = lab_with(&server, &forwards);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_approved(&manager, &lab, 2 * ports.len()).await;
    for _ in 0..5 {
        let opened = logged_in(&mut events).await.expect("the forwards reported");
        assert!(opened.iter().all(|f| f.is_listening()), "{opened:?}");
        let asked = server.remote_forwards();
        let asked = &asked[asked.len() - 2 * ports.len()..];
        for wanted in ports.clone() {
            let addresses: Vec<&str> = asked
                .iter()
                .filter(|(_, port)| *port == wanted)
                .map(|(address, _)| address.as_str())
                .collect();
            assert_eq!(addresses, ["localhost", ""], "{asked:?}");
        }
        closed(&manager, id, &mut events).await;
        events = manager.reconnect(id, SIZE).unwrap();
    }
}

#[tokio::test]
async fn a_remote_forward_answered_too_late_is_not_open_on_either_side() {
    let server = TestSshServer::start().await;
    server.never_answer_remote_forwards();
    let service = TcpService::echo("local service").await;
    let lab = Lab::new(&[(
        "r1.yaml",
        host(
            &server,
            "frr",
            &format!(
                "connect_timeout: 3\nforwards:\n  back: R 8080:{}\n",
                service.port()
            ),
        ),
    )]);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_approved(&manager, &lab, 1).await;
    at_the_prompt(&mut events).await;

    let forwards = until(&manager, id, |now| !is_waiting(&now[0])).await;
    assert_eq!(
        forwards[0].state,
        ForwardState::Failed {
            reason: "the device would not listen on 127.0.0.1 port 8080: no answer within 3 s"
                .into()
        }
    );

    // Its answer comes after all: it is told to listen no more.
    assert_eq!(server.remote_forward_cancels(), 0);
    server.answer_remote_forwards();
    tokio::time::timeout(WAIT, async {
        while server.remote_forward_cancels() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the device was told to listen no more");
    assert!(server.remote_forwards().is_empty());
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
    assert_eq!(service.accepted(), 0);
    assert!(!manager.forwards(id).unwrap()[0].is_listening());
}

#[tokio::test]
async fn a_session_closes_and_reconnects_while_a_remote_forward_waits() {
    let server = TestSshServer::start().await;
    server.never_answer_remote_forwards();
    // A connect timeout longer than the test waits for anything.
    let lab = Lab::new(&[(
        "r1.yaml",
        host(
            &server,
            "frr",
            "connect_timeout: 60\nforwards:\n  back: R 8080:80\n",
        ),
    )]);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_approved(&manager, &lab, 1).await;
    assert!(is_waiting(&at_the_prompt(&mut events).await[0]));

    tokio::time::timeout(WAIT, closed(&manager, id, &mut events))
        .await
        .expect("it closes without the device's answer");

    server.answer_remote_forwards();
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let forwards = logged_in(&mut events).await.expect("the forwards reported");
    assert!(forwards[0].is_listening(), "{forwards:?}");
}
