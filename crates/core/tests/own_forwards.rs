//! The user's own port forwards (#126): kept for a host on this computer,
//! in the data folder, never in the workspace. A terminal session opens
//! them without asking, while the workspace's forwards still ask (#98,
//! #126), and nothing a workspace's files say can make a forward count as
//! the user's own: not its name, not another copy of the files with the
//! same ids, not a host moved to another address.
//!
//! The device is the in-process test server, which carries `direct-tcpip`
//! channels; the forwards reach TCP echo services on the loopback address.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::session::{
    ForwardQuestionKind, HostSession, HostWay, OpenOptions, OwnForwardError, OwnForwards,
    RemoteForwardDecision, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    TerminalSize, OWN_FORWARDS_FILE,
};
use enodix_core::workspace::{ForwardSetting, HostId};
use support::forwards::{banner, first_question, listening_port, logged_in};
use support::jobs::{host, Lab};
use support::tcp::TcpService;
use support::{next_state, TestSshServer};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

/// A workspace whose host `r1.yaml` (on `server`) has `extra` in its file.
fn lab_with(server: &TestSshServer, extra: &str) -> Lab {
    Lab::new(&[("r1.yaml", host(server, "frr", extra))])
}

/// A manager keeping its approvals and the user's own forwards in the data
/// folder `data`, as the app's.
fn manager_in(data: &Path) -> SessionManager {
    support::manager()
        .with_remote_forward_approvals(
            enodix_core::session::RemoteForwardApprovals::in_data_folder(data),
        )
        .with_own_forwards(OwnForwards::in_data_folder(data))
}

/// Opens the terminal session to `r1.yaml` as the app does: by the host,
/// with the workspace's forwards as the shell gives them, and the user's
/// own when `own` (a terminal; a job or a duplicate does not).
fn open_host(manager: &SessionManager, lab: &Lab, own: bool) -> (SessionId, SessionEvents) {
    let session: HostSession = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&r1(), HostWay::Ssh { typed: None })
        .unwrap();
    let forwards = lab.workspace.resolve_host(&r1()).unwrap().port_forwards();
    let options = OpenOptions {
        forwards,
        own_forwards: own,
        ..OpenOptions::default()
    };
    manager.open_host(session, SIZE, options)
}

/// Saves `forwards` as the user's own forwards of `r1.yaml`.
fn keep(manager: &SessionManager, lab: &Lab, forwards: &[(&str, String)]) {
    let forwards: Vec<ForwardSetting> = forwards
        .iter()
        .map(|(name, forward)| ForwardSetting::new(*name, forward.as_str()))
        .collect();
    manager
        .own_forwards()
        .save(&lab.workspace, &r1(), &forwards)
        .unwrap();
}

/// Connects without any question, the forwards' names it reported.
async fn connected_unasked(events: &mut SessionEvents) -> Vec<(String, bool)> {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    logged_in(events)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|status| (status.name, status.own))
        .collect()
}

#[tokio::test]
async fn your_own_forward_opens_without_asking_while_the_workspace_one_still_asks() {
    let server = TestSshServer::start().await;
    let workspace_service = TcpService::echo("the workspace's").await;
    let own_service = TcpService::echo("yours").await;
    let lab = lab_with(
        &server,
        &format!(
            "forwards:\n  web: L 0:127.0.0.1:{}\n",
            workspace_service.port()
        ),
    );
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    keep(
        &manager,
        &lab,
        &[("mine", format!("L 0:127.0.0.1:{}", own_service.port()))],
    );

    let (id, mut events) = open_host(&manager, &lab, true);
    // Only the workspace's forward is asked about.
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "web");
    assert_eq!(question.kind, ForwardQuestionKind::Local);
    manager
        .decide_remote_forward_question(
            id,
            question.id,
            &question.spec,
            RemoteForwardDecision::OpenThisSession,
        )
        .unwrap();
    let reported = logged_in(&mut events).await.unwrap();
    let mut said: Vec<(String, bool)> = reported
        .into_iter()
        .map(|status| (status.name, status.own))
        .collect();
    said.sort();
    assert_eq!(said, [("mine".into(), true), ("web".into(), false)]);
    assert_eq!(
        banner(listening_port(&manager, id, "mine").await).await,
        "yours"
    );
    assert_eq!(
        banner(listening_port(&manager, id, "web").await).await,
        "the workspace's"
    );
}

#[tokio::test]
async fn your_own_remote_forward_is_requested_unasked_and_reaches_your_service() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("your service").await;
    let lab = lab_with(&server, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(
        &manager,
        &lab,
        &[("back", format!("R 8080:{}", service.port()))],
    );

    let (_id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(
        connected_unasked(&mut events).await,
        [("back".into(), true)]
    );
    assert_eq!(server.remote_forwards(), vec![("localhost".into(), 8080)]);
    let channel = server.open_forwarded("localhost", 8080).await.unwrap();
    let mut stream = channel.into_stream();
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while tokio::io::AsyncReadExt::read(&mut stream, &mut byte)
        .await
        .unwrap()
        == 1
        && byte[0] != b'\n'
    {
        line.push(byte[0]);
    }
    assert_eq!(line, b"your service");
}

#[tokio::test]
async fn a_workspace_forward_written_as_yours_still_asks() {
    // The workspace writes, under another name, exactly the forward the
    // user keeps: it is still the workspace's, and asks.
    let server = TestSshServer::start().await;
    let service = TcpService::echo("behind the device").await;
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let lab = lab_with(&server, &format!("forwards:\n  copied: {spec}\n"));
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(&manager, &lab, &[("mine", spec.clone())]);

    let (_id, mut events) = open_host(&manager, &lab, true);
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "copied");
    assert_eq!(question.spec, spec);
}

#[tokio::test]
async fn a_workspace_forward_of_the_same_name_is_replaced_by_yours() {
    let server = TestSshServer::start().await;
    let workspace_service = TcpService::echo("the workspace's").await;
    let own_service = TcpService::echo("yours").await;
    let lab = lab_with(
        &server,
        &format!(
            "forwards:\n  gui: L 0:127.0.0.1:{}\n",
            workspace_service.port()
        ),
    );
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(
        &manager,
        &lab,
        &[("gui", format!("L 0:127.0.0.1:{}", own_service.port()))],
    );

    let (id, mut events) = open_host(&manager, &lab, true);
    // Nothing asks: the workspace's `gui` is not opened at all.
    assert_eq!(connected_unasked(&mut events).await, [("gui".into(), true)]);
    assert_eq!(
        banner(listening_port(&manager, id, "gui").await).await,
        "yours"
    );
}

#[tokio::test]
async fn another_copy_of_the_workspace_opens_none_of_them() {
    // The same files (the same workspace id, the same host ids and
    // address) opened from another folder: a copy a colleague handed over,
    // say. Your forwards belong to the folder you kept them in.
    let server = TestSshServer::start().await;
    let service = TcpService::echo("yours").await;
    let lab = lab_with(&server, "");
    let identity = std::fs::read_to_string(lab.workspace.root().join("_workspace.yaml")).unwrap();
    let copy = Lab::new(&[
        ("_workspace.yaml", identity),
        ("r1.yaml", host(&server, "frr", "")),
    ]);
    assert_eq!(copy.workspace.id(), lab.workspace.id());
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(
        &manager,
        &lab,
        &[("mine", format!("L 0:127.0.0.1:{}", service.port()))],
    );

    assert!(manager
        .own_forwards()
        .of_host(&copy.workspace, &r1())
        .unwrap()
        .is_empty());
    let (id, mut events) = open_host(&manager, &copy, true);
    assert!(connected_unasked(&mut events).await.is_empty());
    assert!(manager.forwards(id).unwrap().is_empty());

    // In its own folder it opens.
    let (id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(
        connected_unasked(&mut events).await,
        [("mine".into(), true)]
    );
    listening_port(&manager, id, "mine").await;
}

#[tokio::test]
async fn a_host_moved_to_another_address_asks_until_they_are_saved_again() {
    let first = TestSshServer::start().await;
    let second = TestSshServer::start().await;
    let service = TcpService::echo("yours").await;
    let mut lab = lab_with(&first, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    keep(&manager, &lab, &[("mine", spec.clone())]);

    // The host's file now points elsewhere (a pull, say).
    std::fs::write(
        lab.workspace.root().join("r1.yaml"),
        host(&second, "frr", ""),
    )
    .unwrap();
    lab.reload();
    let shown = manager
        .own_forwards()
        .of_host(&lab.workspace, &r1())
        .unwrap();
    assert_eq!(shown.len(), 1);
    assert!(!shown[0].here);
    assert_eq!(shown[0].port, first.port());

    let (id, mut events) = open_host(&manager, &lab, true);
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "mine");
    assert_eq!(question.spec, spec);
    assert_eq!(question.port, second.port());
    manager
        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen)
        .unwrap();
    logged_in(&mut events).await;
    assert!(manager.forwards(id).unwrap().is_empty());

    // Saved again, for where the host is now: unasked.
    keep(&manager, &lab, &[("mine", spec)]);
    assert!(
        manager
            .own_forwards()
            .of_host(&lab.workspace, &r1())
            .unwrap()[0]
            .here
    );
    let (_id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(
        connected_unasked(&mut events).await,
        [("mine".into(), true)]
    );
}

#[tokio::test]
async fn a_session_that_is_not_a_terminal_opens_none_of_them() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("yours").await;
    let lab = lab_with(&server, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(
        &manager,
        &lab,
        &[("mine", format!("L 0:127.0.0.1:{}", service.port()))],
    );

    let (id, mut events) = open_host(&manager, &lab, false);
    assert!(connected_unasked(&mut events).await.is_empty());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(manager.forwards(id).unwrap().is_empty());

    // Nor does a duplicate of a terminal: the terminal has them.
    let (terminal, mut events) = open_host(&manager, &lab, true);
    connected_unasked(&mut events).await;
    listening_port(&manager, terminal, "mine").await;
    let (copy, mut events) = manager.duplicate(terminal, SIZE).unwrap();
    loop {
        match tokio::time::timeout(support::WAIT, events.next()).await {
            Ok(Some(SessionEvent::State(SessionState::Connected))) => break,
            Ok(Some(SessionEvent::Output(bytes))) => events.acknowledge(bytes.len()),
            Ok(Some(SessionEvent::RemoteForward(question))) => {
                panic!("a duplicate asked about {question:?}")
            }
            Ok(Some(_)) => {}
            other => panic!("expected the duplicate to connect, got {other:?}"),
        }
    }
    assert!(manager.forwards(copy).unwrap().is_empty());
}

#[tokio::test]
async fn they_are_kept_in_the_data_folder_and_never_in_the_workspace() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    keep(
        &manager,
        &lab,
        &[
            ("mine-proxy", "D 1080".into()),
            ("mine-back", "R 2222:127.0.0.1:22".into()),
        ],
    );

    let kept = std::fs::read_to_string(data.path().join(OWN_FORWARDS_FILE)).unwrap();
    assert!(
        kept.contains("mine-proxy") && kept.contains("D 1080"),
        "{kept}"
    );
    for entry in walk(lab.workspace.root()) {
        let text = std::fs::read_to_string(&entry).unwrap_or_default();
        assert!(
            !text.contains("mine-proxy") && !text.contains("D 1080"),
            "{} holds the user's own forward: {text}",
            entry.display()
        );
    }

    // The app started again lists them, in order, for where the host is.
    let again = OwnForwards::in_data_folder(data.path());
    let shown = again.of_host(&lab.workspace, &r1()).unwrap();
    let names: Vec<&str> = shown.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["mine-proxy", "mine-back"]);
    assert_eq!(shown[1].forward, "R 2222:127.0.0.1:22");
    assert!(shown.iter().all(|f| f.here && f.port == server.port()));
    assert!(lab
        .workspace
        .resolve_host(&r1())
        .unwrap()
        .port_forwards()
        .is_empty());

    // Removing the last one removes the host's entry.
    again.save(&lab.workspace, &r1(), &[]).unwrap();
    assert!(again.of_host(&lab.workspace, &r1()).unwrap().is_empty());
    let kept = std::fs::read_to_string(data.path().join(OWN_FORWARDS_FILE)).unwrap();
    assert!(!kept.contains("r1.yaml"), "{kept}");
}

#[test]
fn they_are_checked_as_the_workspace_files_are() {
    let lab = Lab::new(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let own = OwnForwards::in_memory();
    own.save(
        &lab.workspace,
        &r1(),
        &[ForwardSetting::new(" gui ", " L 8443:10.0.0.1:443 ")],
    )
    .unwrap();
    for (forward, says) in [
        (ForwardSetting::new("gui", "L 1"), "forward `gui`"),
        (
            ForwardSetting::new("gui", "L 8443:10.0.0.1:0"),
            "1 to 65535",
        ),
        (
            ForwardSetting::new("gui", "L 8443:10.0.0.1:65536"),
            "1 to 65535",
        ),
        (
            ForwardSetting::new("gui", "L 70000:10.0.0.1:443"),
            "0 to 65535",
        ),
        (ForwardSetting::new("gui", "L 8443::443"), "needs the host"),
        (
            ForwardSetting::new("gui", "L 8443:ex$ample:443"),
            "not a host name",
        ),
        (
            ForwardSetting::new("gui", "L 10.9.9.9:8443:10.0.0.1:443"),
            "would listen on 10.9.9.9",
        ),
        (ForwardSetting::new("proxy", "D *:1080"), "every address"),
        (
            ForwardSetting::new("proxy", "D 0.0.0.0:1080"),
            "every address",
        ),
        (ForwardSetting::new("gui", "off"), "`off`"),
        (ForwardSetting::new("", "D 1080"), "has no name"),
        (ForwardSetting::new("a\nb", "D 1080"), "line break"),
        (ForwardSetting::new("gui", "X 1"), "is not a forward"),
    ] {
        let error = own
            .save(&lab.workspace, &r1(), std::slice::from_ref(&forward))
            .unwrap_err();
        assert!(
            matches!(error, OwnForwardError::Invalid(_)),
            "{forward:?}: {error:?}"
        );
        let error = error.to_string();
        assert!(error.contains(says), "{forward:?}: {error}");
    }
    let error = own
        .save(
            &lab.workspace,
            &r1(),
            &[
                ForwardSetting::new("a", "D 1080"),
                ForwardSetting::new("a", "D 1081"),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("appears twice"), "{error}");
    assert!(matches!(
        own.save(&lab.workspace, &HostId::new("gone.yaml"), &[]),
        Err(OwnForwardError::NoHost(_))
    ));
    // A refused save keeps what was kept.
    let shown = own.of_host(&lab.workspace, &r1()).unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(
        (shown[0].name.as_str(), shown[0].forward.as_str()),
        ("gui", "L 8443:10.0.0.1:443")
    );
}

#[test]
fn a_file_that_cannot_be_read_is_never_overwritten() {
    let lab = Lab::new(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let data = TempDir::new().unwrap();
    let file = data.path().join(OWN_FORWARDS_FILE);
    std::fs::write(&file, "{ not json").unwrap();
    let own = OwnForwards::in_data_folder(data.path());
    assert!(own.of_host(&lab.workspace, &r1()).is_err());
    let error = own
        .save(&lab.workspace, &r1(), &[ForwardSetting::new("p", "D 1080")])
        .unwrap_err();
    assert!(matches!(error, OwnForwardError::Io(_)), "{error:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
}

/// Every file below `root`.
fn walk(root: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}
