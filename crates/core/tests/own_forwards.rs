//! The user's own port forwards (#126): kept for a host on this computer,
//! in the data folder, never in the workspace. A terminal session opens
//! them without asking, while the workspace's forwards still ask (#98,
//! #126), and nothing a workspace's files say can make a forward count as
//! the user's own: not its name, not another copy of the files with the
//! same ids, not a host moved to another address or port or reached
//! another way, not an edit of another forward made after such a move.
//!
//! The device is the in-process test server, which carries `direct-tcpip`
//! channels; the forwards reach TCP echo services on the loopback address.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::session::{
    ForwardQuestionKind, HostOwnForwards, HostSession, HostWay, OpenOptions, OwnForwardError,
    OwnForwards, Reconnection, RemoteForwardDecision, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, TerminalSize, OWN_FORWARDS_FILE,
};
use enodix_core::workspace::{ForwardSetting, HostId};
use support::forwards::{banner, first_question, listening_port, logged_in, next_question};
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

/// Adds `forwards` to the user's own forwards of `r1.yaml`, as the editor
/// does: each for the host as it is shown now.
fn keep(manager: &SessionManager, lab: &Lab, forwards: &[(&str, String)]) {
    add(&manager.own_forwards(), lab, forwards);
}

fn add(own: &OwnForwards, lab: &Lab, forwards: &[(&str, String)]) {
    for (name, forward) in forwards {
        let now = shown(own, lab).now;
        own.add(
            &lab.workspace,
            &r1(),
            &ForwardSetting::new(*name, forward.as_str()),
            &now,
        )
        .unwrap();
    }
}

/// The user's own forwards of `r1.yaml` as the editor shows them now.
fn shown(own: &OwnForwards, lab: &Lab) -> HostOwnForwards {
    own.of_host(&lab.workspace, &r1()).unwrap()
}

/// Whether each of the user's own forwards of `r1.yaml` opens unasked now,
/// by name.
fn here(own: &OwnForwards, lab: &Lab) -> Vec<(String, bool)> {
    shown(own, lab)
        .forwards
        .into_iter()
        .map(|forward| (forward.name, forward.here))
        .collect()
}

/// Rewrites `r1.yaml` outside the app (a pull, say) and reloads.
fn pull(lab: &mut Lab, text: String) {
    std::fs::write(lab.workspace.root().join("r1.yaml"), text).unwrap();
    lab.reload();
}

/// The names of the forwards asked about on connecting, in order, each
/// answered "do not open"; `count` of them.
async fn asked(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    count: usize,
) -> Vec<String> {
    let mut names = Vec::new();
    for n in 0..count {
        let question = if n == 0 {
            first_question(events).await
        } else {
            next_question(events).await
        };
        names.push(question.forward.clone());
        manager
            .decide_remote_forward_question(
                id,
                question.id,
                &question.spec,
                RemoteForwardDecision::DoNotOpen,
            )
            .unwrap();
    }
    names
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
        .forwards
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
async fn a_host_moved_to_another_port_asks_until_kept_for_it() {
    // Both servers are on the loopback address: only the port changes.
    let first = TestSshServer::start().await;
    let second = TestSshServer::start().await;
    let service = TcpService::echo("yours").await;
    let mut lab = lab_with(&first, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    keep(&manager, &lab, &[("mine", spec.clone())]);

    pull(&mut lab, host(&second, "frr", ""));
    let now = shown(&manager.own_forwards(), &lab);
    assert_eq!(now.now.port, second.port());
    assert_eq!(now.forwards.len(), 1);
    assert!(!now.forwards[0].here);
    assert_eq!(now.forwards[0].target.port, first.port());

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

    // Kept for where the host is now, as shown: unasked.
    manager
        .own_forwards()
        .keep_here(&lab.workspace, &r1(), "mine", &now.now)
        .unwrap();
    assert_eq!(here(&manager.own_forwards(), &lab), [("mine".into(), true)]);
    let (_id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(
        connected_unasked(&mut events).await,
        [("mine".into(), true)]
    );
}

#[tokio::test]
async fn a_host_moved_to_another_address_asks() {
    let server = TestSshServer::start().await;
    let mut lab = lab_with(&server, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(&manager, &lab, &[("mine", "D 0".into())]);

    // The same port at another address.
    pull(
        &mut lab,
        host(&server, "frr", "").replace("127.0.0.1", "127.0.0.2"),
    );
    assert_eq!(
        here(&manager.own_forwards(), &lab),
        [("mine".into(), false)]
    );
    let (_id, mut events) = open_host(&manager, &lab, true);
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "mine");
    assert_eq!(question.host, "127.0.0.2");
}

#[tokio::test]
async fn an_edit_after_a_move_never_moves_the_other_forwards_with_it() {
    // A pull moves the host to an address of someone else's choosing; the
    // user then adds, changes and removes forwards. Those kept before still
    // ask there: only the forward added is kept for the new address, and
    // only "keep" moves one.
    let first = TestSshServer::start().await;
    let second = TestSshServer::start().await;
    let mut lab = lab_with(&first, "");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let own = manager.own_forwards();
    keep(
        &manager,
        &lab,
        &[
            ("back", "R 8080:127.0.0.1:80".into()),
            ("mine", "D 0".into()),
            ("gone", "D 0".into()),
        ],
    );

    pull(&mut lab, host(&second, "frr", ""));
    let before = shown(&own, &lab);
    let at_first = before.forwards[0].target.clone();
    add(&own, &lab, &[("new", "D 0".into())]);
    own.change(&lab.workspace, &r1(), "mine", "D 1", &at_first)
        .unwrap();
    own.remove(&lab.workspace, &r1(), "gone").unwrap();
    let after = shown(&own, &lab);
    let kept: Vec<(&str, &str, u16, bool)> = after
        .forwards
        .iter()
        .map(|f| (f.name.as_str(), f.forward.as_str(), f.target.port, f.here))
        .collect();
    assert_eq!(
        kept,
        [
            ("back", "R 8080:127.0.0.1:80", first.port(), false),
            ("mine", "D 1", first.port(), false),
            ("new", "D 0", second.port(), true),
        ]
    );

    // On connecting, the two kept before ask; the new one does not.
    let (id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(asked(&manager, id, &mut events, 2).await, ["back", "mine"]);
    let reported = logged_in(&mut events).await.unwrap();
    let opened: Vec<(String, bool)> = reported.into_iter().map(|s| (s.name, s.own)).collect();
    assert_eq!(opened, [("new".into(), true)]);
    assert!(second.remote_forwards().is_empty());

    // The app started again reads the same.
    let again = OwnForwards::in_data_folder(data.path());
    assert_eq!(
        here(&again, &lab),
        [
            ("back".into(), false),
            ("mine".into(), false),
            ("new".into(), true)
        ]
    );
}

#[test]
fn a_change_made_on_what_is_no_longer_so_is_refused() {
    // The editor showed the host at one address; the workspace reloaded
    // (a pull) before the user's click landed.
    let mut lab = Lab::new(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let own = OwnForwards::in_memory();
    add(&own, &lab, &[("mine", "D 1080".into())]);
    let seen = shown(&own, &lab);

    pull(&mut lab, "address: 10.6.6.6\n".into());
    for refused in [
        own.add(
            &lab.workspace,
            &r1(),
            &ForwardSetting::new("other", "D 1081"),
            &seen.now,
        ),
        own.keep_here(&lab.workspace, &r1(), "mine", &seen.now),
    ] {
        let error = refused.unwrap_err();
        assert!(matches!(error, OwnForwardError::Changed(_)), "{error:?}");
        assert!(error.to_string().contains("10.6.6.6"), "{error}");
    }
    // Nothing changed.
    let now = shown(&own, &lab);
    assert_eq!(now.forwards.len(), 1);
    assert_eq!(now.forwards[0].target, seen.now);
    assert!(!now.forwards[0].here);

    // A forward changed elsewhere since it was shown (kept again for the
    // new address in another window): a change made on the old is refused.
    own.keep_here(&lab.workspace, &r1(), "mine", &now.now)
        .unwrap();
    let error = own
        .change(&lab.workspace, &r1(), "mine", "D 1090", &seen.now)
        .unwrap_err();
    assert!(matches!(error, OwnForwardError::Changed(_)), "{error:?}");
    assert_eq!(shown(&own, &lab).forwards[0].forward, "D 1080");
}

#[tokio::test]
async fn a_host_reached_another_way_asks_until_kept_again() {
    // The address and port stay; how the session gets there changes.
    let server = TestSshServer::start().await;
    let mut lab = Lab::new(&[
        ("r1.yaml", host(&server, "frr", "")),
        ("jump.yaml", host(&server, "frr", "")),
    ]);
    lab.put(support::jobs::profile("other", support::USERNAME));
    let manager = manager_in(TempDir::new().unwrap().path());
    let own = manager.own_forwards();
    keep(&manager, &lab, &[("mine", "D 0".into())]);
    assert_eq!(here(&own, &lab), [("mine".into(), true)]);

    for (change, extra) in [
        ("a jump host", "jump_host: jump.yaml\n"),
        ("a proxy", "proxy: socks5://127.0.0.1:1080\n"),
        ("a proxy command", "proxy_command: ssh -W %h:%p bastion\n"),
        ("legacy crypto", "legacy_crypto: true\n"),
        ("another profile", "credential_profile: other\n"),
    ] {
        pull(&mut lab, host(&server, "frr", extra));
        let now = shown(&own, &lab);
        assert_eq!(
            (now.now.address.as_str(), now.now.port),
            ("127.0.0.1", server.port()),
            "{change}"
        );
        assert!(!now.forwards[0].here, "{change}: still unasked");
    }

    // A jump host's own address counts too.
    pull(&mut lab, host(&server, "frr", "jump_host: jump.yaml\n"));
    let via_jump = shown(&own, &lab).now;
    own.keep_here(&lab.workspace, &r1(), "mine", &via_jump)
        .unwrap();
    assert_eq!(here(&own, &lab), [("mine".into(), true)]);
    std::fs::write(
        lab.workspace.root().join("jump.yaml"),
        host(&server, "frr", "").replace("127.0.0.1", "127.0.0.3"),
    )
    .unwrap();
    lab.reload();
    assert_eq!(here(&own, &lab), [("mine".into(), false)]);

    // On connecting with legacy crypto now: asked.
    pull(&mut lab, host(&server, "frr", "legacy_crypto: true\n"));
    let (_id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(first_question(&mut events).await.forward, "mine");
}

#[tokio::test]
async fn a_reconnect_after_a_move_asks() {
    let first = TestSshServer::start().await;
    let second = TestSshServer::start().await;
    let mut lab = lab_with(&first, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(&manager, &lab, &[("mine", "D 0".into())]);
    let (id, mut events) = open_host(&manager, &lab, true);
    assert_eq!(
        connected_unasked(&mut events).await,
        [("mine".into(), true)]
    );
    manager.close(id).unwrap();
    loop {
        match tokio::time::timeout(support::WAIT, events.next()).await {
            Ok(Some(SessionEvent::State(SessionState::Closed(_)))) => break,
            Ok(Some(SessionEvent::Output(bytes))) => events.acknowledge(bytes.len()),
            Ok(Some(_)) => {}
            other => panic!("expected the session to close, got {other:?}"),
        }
    }

    pull(&mut lab, host(&second, "frr", ""));
    let origin = manager.origin(id).unwrap().unwrap();
    let Reconnection::Again(session) =
        Reconnection::work_out(&origin, Some(&Profiles::new(&lab.store, &lab.workspace))).unwrap()
    else {
        panic!("the host is in the open workspace");
    };
    let options = OpenOptions {
        own_forwards: true,
        ..OpenOptions::default()
    };
    let mut events = manager.reconnect_host(id, session, SIZE, options).unwrap();
    let question = first_question(&mut events).await;
    assert_eq!(question.forward, "mine");
    assert_eq!(question.port, second.port());
}

#[tokio::test]
async fn a_workspace_whose_id_a_pull_changed_opens_none_of_them() {
    // The same folder, the same host, but `_workspace.yaml` now names
    // another workspace: none of the forwards kept for the old one opens,
    // asked or not.
    let server = TestSshServer::start().await;
    let mut lab = lab_with(&server, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(&manager, &lab, &[("mine", "D 0".into())]);
    let identity = lab.workspace.root().join("_workspace.yaml");
    let text = std::fs::read_to_string(&identity).unwrap();
    let old = lab.workspace.id().unwrap().to_owned();
    std::fs::write(&identity, text.replace(&old, "another-workspace")).unwrap();
    lab.reload();
    assert_eq!(lab.workspace.id(), Some("another-workspace"));
    // Its logins are kept under its id too: set up again.
    lab.put(support::jobs::profile("lab", support::USERNAME));

    assert!(shown(&manager.own_forwards(), &lab).forwards.is_empty());
    let (id, mut events) = open_host(&manager, &lab, true);
    assert!(connected_unasked(&mut events).await.is_empty());
    assert!(manager.forwards(id).unwrap().is_empty());
}

#[tokio::test]
async fn a_second_channel_opens_none_of_them() {
    let server = TestSshServer::start().await;
    let lab = lab_with(&server, "");
    let manager = manager_in(TempDir::new().unwrap().path());
    keep(&manager, &lab, &[("mine", "D 0".into())]);
    let (terminal, mut events) = open_host(&manager, &lab, true);
    connected_unasked(&mut events).await;
    listening_port(&manager, terminal, "mine").await;

    let (channel, mut events) = manager.open_channel(terminal, SIZE).unwrap();
    loop {
        match tokio::time::timeout(support::WAIT, events.next()).await {
            Ok(Some(SessionEvent::State(SessionState::Connected))) => break,
            Ok(Some(SessionEvent::Output(bytes))) => events.acknowledge(bytes.len()),
            Ok(Some(SessionEvent::RemoteForward(question))) => {
                panic!("a second channel asked about {question:?}")
            }
            Ok(Some(_)) => {}
            other => panic!("expected the channel to connect, got {other:?}"),
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(manager.forwards(channel).unwrap().is_empty());
    // The terminal's still listens, once.
    assert_eq!(manager.forwards(terminal).unwrap().len(), 1);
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
    let listed = shown(&again, &lab).forwards;
    let names: Vec<&str> = listed.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["mine-proxy", "mine-back"]);
    assert_eq!(listed[1].forward, "R 2222:127.0.0.1:22");
    assert!(listed
        .iter()
        .all(|f| f.here && f.target.port == server.port()));
    assert!(lab
        .workspace
        .resolve_host(&r1())
        .unwrap()
        .port_forwards()
        .is_empty());

    // Removing the last one removes the host's entry.
    again.remove(&lab.workspace, &r1(), "mine-proxy").unwrap();
    assert_eq!(here(&again, &lab), [("mine-back".into(), true)]);
    again.remove(&lab.workspace, &r1(), "mine-back").unwrap();
    assert!(shown(&again, &lab).forwards.is_empty());
    let kept = std::fs::read_to_string(data.path().join(OWN_FORWARDS_FILE)).unwrap();
    assert!(!kept.contains("r1.yaml"), "{kept}");
}

#[test]
fn they_are_checked_as_the_workspace_files_are() {
    let lab = Lab::new(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let own = OwnForwards::in_memory();
    add(&own, &lab, &[(" gui ", " L 8443:10.0.0.1:443 ".into())]);
    let now = shown(&own, &lab).now;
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
        let mut errors = vec![own.add(&lab.workspace, &r1(), &forward, &now).unwrap_err()];
        // Changing `gui` to it is refused as well (its name is kept).
        if !forward.name.is_empty() && !forward.name.contains('\n') {
            errors.push(
                own.change(&lab.workspace, &r1(), "gui", &forward.forward, &now)
                    .unwrap_err(),
            );
        }
        for error in errors {
            assert!(
                matches!(error, OwnForwardError::Invalid(_)),
                "{forward:?}: {error:?}"
            );
            let error = error.to_string();
            assert!(error.contains(says), "{forward:?}: {error}");
        }
    }
    let error = own
        .add(
            &lab.workspace,
            &r1(),
            &ForwardSetting::new("gui", "D 1081"),
            &now,
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("already keep"), "{error}");
    assert!(matches!(
        own.of_host(&lab.workspace, &HostId::new("gone.yaml")),
        Err(OwnForwardError::NoHost(_))
    ));
    assert!(matches!(
        own.remove(&lab.workspace, &HostId::new("gone.yaml"), "gui"),
        Err(OwnForwardError::NoHost(_))
    ));
    // A refused change keeps what was kept.
    let listed = shown(&own, &lab).forwards;
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].name.as_str(), listed[0].forward.as_str()),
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
    let now = shown(&OwnForwards::in_memory(), &lab).now;
    let error = own
        .add(
            &lab.workspace,
            &r1(),
            &ForwardSetting::new("p", "D 1080"),
            &now,
        )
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
