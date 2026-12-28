//! Agent forwarding: a session that forwards the SSH agent lets the device
//! reach it, and one that does not, does not. The agent is the in-process
//! test agent (see `support/agent.rs`); the user's own is never touched.
//! The scripted shell's `agent` command asks the forwarded agent for its
//! keys and prints how many it holds.
//!
//! A workspace's `agent_forwarding` setting only asks: a terminal session
//! to such a host forwards the agent once the user approves it on this
//! computer, for the tab or always for that host (kept in the data folder,
//! keyed by the workspace, the folder it is open from, the host and its
//! address and port).

mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::KeptApprovals;
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::Profiles;
use enodix_core::job::{
    HostState, JobOptions, LoginBackup, LoginBackupGate, LoginBackupOutcome, SessionLogin,
};
use enodix_core::session::{
    AgentApprovals, AgentForwardingDecision, AgentForwardingQuestion, HostSession, HostWay,
    JumpHost, OpenOptions, QuestionId, SessionEvent, SessionEvents, SessionId, SessionManager,
    SessionState, SessionTarget, SshAgent, SshAuth, SshTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use russh::keys::{Algorithm, PrivateKey};
use support::agent::TestAgent;
use support::jobs::{folder, host, profile, run, snippet, Lab};
use support::{next_state, output_ending_with, TestSshServer, AGENT_KEYS, PROMPT, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

async fn connected(
    manager: &SessionManager,
    server: &TestSshServer,
    agent: &TestAgent,
    agent_forwarding: bool,
) -> (SessionId, SessionEvents) {
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::Agent(SshAgent::At(agent.path().to_path_buf())),
        agent_forwarding,
        ..server.target()
    };
    connected_to(manager, target).await
}

/// Opens by the target alone, saying in so many words that the session may
/// forward the agent without asking: these tests exercise the mechanics.
fn unasked() -> OpenOptions {
    OpenOptions {
        forward_agent_without_asking: true,
        ..OpenOptions::default()
    }
}

async fn connected_to(manager: &SessionManager, target: SshTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, unasked());
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    (id, events)
}

fn random_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

#[tokio::test]
async fn a_forwarded_agent_answers_the_device_with_its_keys() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone(), random_key()]).await;
    let manager = support::manager();
    let (id, mut events) = connected(&manager, &server, &agent, true).await;
    assert!(manager.agent_forwarded(id).unwrap());

    manager.write(id, b"agent\r".to_vec()).unwrap();

    output_ending_with(&mut events, format!("{AGENT_KEYS}2\r\n").as_bytes()).await;
}

/// The first message each connection to an agent brings, by connection: a
/// socket in front of `agent` that hands everything on.
#[cfg(unix)]
fn in_front_of(agent: &TestAgent, folder: &TempDir) -> (std::path::PathBuf, FirstMessages) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let path = folder.path().join("front.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let agent = agent.path().to_path_buf();
    let first = FirstMessages::default();
    let kept = first.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut agent = tokio::net::UnixStream::connect(&agent).await.unwrap();
            let kept = kept.clone();
            tokio::spawn(async move {
                let length = client.read_u32().await.unwrap();
                let mut message = vec![0; length as usize];
                client.read_exact(&mut message).await.unwrap();
                kept.lock().unwrap().push(message.clone());
                agent.write_u32(length).await.unwrap();
                agent.write_all(&message).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut agent).await;
            });
        }
    });
    (path, first)
}

#[cfg(unix)]
type FirstMessages = Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

/// The agent is told which server a forwarded connection comes from, so
/// that it can hold a key to the hosts the key was added for.
#[cfg(unix)]
#[tokio::test]
async fn a_forwarded_connection_is_bound_to_its_server_first() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let folder = TempDir::new().unwrap();
    let (path, first) = in_front_of(&agent, &folder);
    let manager = support::manager();
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::Agent(SshAgent::At(path)),
        agent_forwarding: true,
        ..server.target()
    };
    let (id, mut events) = connected_to(&manager, target).await;
    let before = first.lock().unwrap().len();

    manager.write(id, b"agent\r".to_vec()).unwrap();
    output_ending_with(&mut events, format!("{AGENT_KEYS}1\r\n").as_bytes()).await;

    let first = first.lock().unwrap();
    assert_eq!(first.len(), before + 1);
    let mut bind = vec![27, 0, 0, 0, 24];
    bind.extend_from_slice(b"session-bind@openssh.com");
    assert_eq!(first[before][..bind.len()], bind);
    assert_eq!(first[before].last(), Some(&1), "it is a forwarded one");
}

/// An agent that hangs up when told of the server, as one that does not know
/// the request may, is still reached.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_hangs_up_on_being_told_the_server_is_forwarded() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("agent");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let behind = agent.path().to_path_buf();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut client, _)) = listener.accept().await {
            let mut agent = tokio::net::UnixStream::connect(&behind).await.unwrap();
            tokio::spawn(async move {
                let mut start = [0; 5];
                client.read_exact(&mut start).await.unwrap();
                if start[4] == 27 {
                    return;
                }
                agent.write_all(&start).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut agent).await;
            });
        }
    });
    let manager = support::manager();
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::Agent(SshAgent::At(path)),
        agent_forwarding: true,
        ..server.target()
    };
    let (id, mut events) = connected_to(&manager, target).await;
    manager.write(id, b"agent\r".to_vec()).unwrap();
    output_ending_with(&mut events, format!("{AGENT_KEYS}1\r\n").as_bytes()).await;
}

/// A device gets so many connections to the agent at once; when one ends,
/// there is room again.
#[tokio::test]
async fn a_device_gets_only_so_many_connections_to_the_agent() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (_id, _events) = connected(&manager, &server, &agent, true).await;

    let mut open = Vec::new();
    for _ in 0..32 {
        open.push(server.open_agent().await.unwrap());
    }
    assert!(server.open_agent().await.is_err());

    open.pop().unwrap().close().await.unwrap();
    let until = std::time::Instant::now() + WAIT;
    while server.open_agent().await.is_err() {
        assert!(std::time::Instant::now() < until, "there is never room");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_agent_is_not_forwarded_unless_asked() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = connected(&manager, &server, &agent, false).await;
    assert!(!manager.agent_forwarded(id).unwrap());

    manager.write(id, b"agent\r".to_vec()).unwrap();

    let output = output_ending_with(&mut events, PROMPT).await;
    assert!(String::from_utf8_lossy(&output).contains("agent: not forwarded\r\n"));
}

#[tokio::test]
async fn a_second_ask_for_the_agent_is_answered_too() {
    // Each time the device reaches the agent it opens a channel of its own.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = connected(&manager, &server, &agent, true).await;

    for _ in 0..2 {
        manager.write(id, b"agent\r".to_vec()).unwrap();
        output_ending_with(&mut events, format!("{AGENT_KEYS}1\r\n").as_bytes()).await;
    }
}

#[tokio::test]
async fn a_server_reaching_for_an_agent_it_was_not_given_is_refused() {
    // `agent unasked` opens an agent channel although the client asked for
    // no forward, as a hostile server would.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = connected(&manager, &server, &agent, false).await;

    manager.write(id, b"agent unasked\r".to_vec()).unwrap();

    output_ending_with(&mut events, b"agent: refused\r\n").await;
    assert_eq!(server.agent_requests(), 0);
}

#[tokio::test]
async fn the_agent_is_forwarded_to_the_device_and_never_to_its_jump_host() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let agent = TestAgent::start(&[device.client_key().clone()]).await;
    let bastion_target = bastion.target();
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::Agent(SshAgent::At(agent.path().to_path_buf())),
        agent_forwarding: true,
        jump_hosts: vec![JumpHost {
            name: "bastion".into(),
            host: bastion_target.host,
            port: bastion_target.port,
            username: bastion_target.username,
            auth: bastion_target.auth,
            legacy_crypto: false,
            connect_timeout: bastion_target.connect_timeout,
            owner: None,
        }],
        ..device.target()
    };
    let manager = support::manager();
    let (id, mut events) = connected_to(&manager, target).await;

    manager.write(id, b"agent\r".to_vec()).unwrap();

    output_ending_with(&mut events, format!("{AGENT_KEYS}1\r\n").as_bytes()).await;
    assert_eq!(device.agent_requests(), 1);
    assert_eq!(bastion.agent_requests(), 0);
}

#[tokio::test]
async fn a_job_on_a_host_that_forwards_the_agent_does_not_forward_it() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&device, "frr", "agent_forwarding: true\n")),
    ]);
    lab.put(profile("lab", USERNAME));
    let plan = lab.plan(&folder(""), &snippet("Show"));

    let ran = run(
        &support::manager(),
        plan,
        JobOptions::default(),
        Duration::from_secs(30),
    )
    .await;

    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(device.agent_requests(), 0);
}

// --- A target alone never forwards unless the caller says so ---

fn asking_target(server: &TestSshServer, agent: &TestAgent) -> SshTarget {
    SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::Agent(SshAgent::At(agent.path().to_path_buf())),
        agent_forwarding: true,
        ..server.target()
    }
}

#[tokio::test]
async fn a_target_asking_for_the_agent_does_not_forward_it_by_default() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = manager.open_with(
        SessionTarget::Ssh(asking_target(&server, &agent)),
        SIZE,
        OpenOptions::default(),
    );

    logged_in_after_connecting(&mut events).await;

    assert!(!manager.agent_forwarded(id).unwrap());
    device_reaches(&manager, id, &mut events, None).await;
    assert_eq!(server.agent_requests(), 0);

    // Neither a reconnect nor a duplicate forwards it.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    logged_in_after_connecting(&mut events).await;
    assert!(!manager.agent_forwarded(id).unwrap());
    let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    logged_in_after_connecting(&mut copied).await;
    assert!(!manager.agent_forwarded(copy).unwrap());
    assert_eq!(server.agent_requests(), 0);
}

#[tokio::test]
async fn a_target_asking_for_the_agent_forwards_it_when_the_options_allow_it() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = manager.open_with(
        SessionTarget::Ssh(asking_target(&server, &agent)),
        SIZE,
        unasked(),
    );

    logged_in_after_connecting(&mut events).await;

    assert!(manager.agent_forwarded(id).unwrap());
    device_reaches(&manager, id, &mut events, Some(1)).await;
    assert_eq!(server.agent_requests(), 1);

    // A reconnect and a duplicate keep it; a second channel follows.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    logged_in_after_connecting(&mut events).await;
    assert_eq!(server.agent_requests(), 2);
    let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    logged_in_after_connecting(&mut copied).await;
    assert!(manager.agent_forwarded(copy).unwrap());
    assert_eq!(server.agent_requests(), 3);
}

#[tokio::test]
async fn a_workspace_host_asks_even_when_the_options_allow_forwarding() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    let (_id, mut events) = manager.open_host(session_to(&lab, "r1.yaml", &agent), SIZE, unasked());

    agent_question(&mut events).await;
    assert_eq!(server.connections(), 0);
}

async fn logged_in_after_connecting(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

// --- The user approves forwarding to a workspace host ---

/// A workspace whose host `r1.yaml` (on `server`) asks to forward the agent.
fn asking_lab(server: &TestSshServer) -> Lab {
    Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(server, "frr", "agent_forwarding: true\n")),
    ])
}

/// A manager keeping its approvals in the data folder `data`, as the app's.
fn manager_in(data: &Path) -> SessionManager {
    support::manager().with_agent_approvals(AgentApprovals::in_data_folder(data))
}

/// The terminal session to the host `id` as the app works it out, logging
/// in with the test agent (so that it is the agent forwarded, never the
/// user's).
fn session_to(lab: &Lab, id: &str, agent: &TestAgent) -> HostSession {
    let mut session = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&HostId::new(id), HostWay::Ssh { typed: None })
        .unwrap();
    let SessionTarget::Ssh(target) = &mut session.target else {
        panic!("an SSH session");
    };
    target.auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));
    session
}

fn open_host(
    manager: &SessionManager,
    lab: &Lab,
    id: &str,
    agent: &TestAgent,
) -> (SessionId, SessionEvents) {
    manager.open_host(session_to(lab, id, agent), SIZE, OpenOptions::default())
}

/// Waits for the question whether to forward the agent, asked once the
/// session starts connecting.
async fn agent_question(events: &mut SessionEvents) -> AgentForwardingQuestion {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    match tokio::time::timeout(WAIT, events.next()).await {
        Ok(Some(SessionEvent::AgentForwarding(question))) => question,
        other => panic!("expected the agent forwarding question, got {other:?}"),
    }
}

/// Waits until the session (answered, or asking nothing) shows its prompt.
async fn logged_in(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

/// Checks what the device reaches through the forwarded agent, as the
/// scripted shell's `agent` command prints it: `keys` keys, or (`None`)
/// no agent at all.
async fn device_reaches(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    keys: Option<usize>,
) {
    manager.write(id, b"agent\r".to_vec()).unwrap();
    match keys {
        Some(keys) => {
            output_ending_with(events, format!("{AGENT_KEYS}{keys}\r\n").as_bytes()).await;
        }
        None => {
            let output = output_ending_with(events, PROMPT).await;
            let output = String::from_utf8_lossy(&output);
            assert!(output.contains("agent: not forwarded\r\n"), "{output:?}");
        }
    }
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
async fn a_host_asking_for_forwarding_asks_before_anything_reaches_the_device() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);

    let question = agent_question(&mut events).await;
    assert_eq!(
        question,
        AgentForwardingQuestion {
            id: question.id,
            name: "r1".into(),
            host: "127.0.0.1".into(),
            port: server.port(),
            through: Vec::new(),
        }
    );
    // Unanswered, nothing goes on: no connection, no agent request.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.connections(), 0);
    assert_eq!(server.agent_requests(), 0);
    assert!(!manager.agent_forwarded(id).unwrap());
}

#[tokio::test]
async fn declining_connects_without_forwarding_the_agent() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;

    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::WithoutForwarding)
        .unwrap();

    logged_in(&mut events).await;
    device_reaches(&manager, id, &mut events, None).await;
    assert_eq!(server.agent_requests(), 0);
    assert!(!manager.agent_forwarded(id).unwrap());
    // Nothing was remembered in the data folder.
    assert!(!data.path().join("agent_forwarding.json").exists());
}

#[tokio::test]
async fn an_answer_counts_only_for_the_question_it_names() {
    // #350: a late click on the card from before a reconnect, or one
    // naming an id never given, forwards nothing.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    let before = agent_question(&mut events).await;
    assert_ne!(before.id, QuestionId::default(), "the question has an id");
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let now = agent_question(&mut events).await;
    assert_ne!(now.id, before.id);

    for stale in [before.id, QuestionId(u64::MAX)] {
        manager
            .decide_agent_forwarding_question(id, stale, AgentForwardingDecision::AlwaysForward)
            .unwrap();
    }
    if let Ok(event) = tokio::time::timeout(Duration::from_millis(300), events.next()).await {
        panic!("expected the question to stay asked, got {event:?}");
    }
    assert_eq!(server.connections(), 0);

    manager
        .decide_agent_forwarding_question(id, now.id, AgentForwardingDecision::WithoutForwarding)
        .unwrap();
    logged_in(&mut events).await;
    assert_eq!(server.agent_requests(), 0);
    assert!(!manager.agent_forwarded(id).unwrap());
    assert!(!data.path().join("agent_forwarding.json").exists());
}

#[tokio::test]
async fn closing_the_question_closes_the_session_without_forwarding() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;

    manager.close(id).unwrap();

    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(_)
    ));
    assert_eq!(server.connections(), 0);
    assert_eq!(server.agent_requests(), 0);
}

#[tokio::test]
async fn forwarding_for_this_session_lasts_for_the_tab_and_is_not_remembered() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;

    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::ForwardThisSession)
        .unwrap();

    logged_in(&mut events).await;
    assert!(manager.agent_forwarded(id).unwrap());
    device_reaches(&manager, id, &mut events, Some(1)).await;
    assert_eq!(server.agent_requests(), 1);

    // A reconnect of the same tab keeps the answer: no question.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    assert_eq!(server.agent_requests(), 2);

    // A duplicated tab follows the tab it copies.
    let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    assert_eq!(next_state(&mut copied).await, SessionState::Connecting);
    logged_in(&mut copied).await;
    assert!(manager.agent_forwarded(copy).unwrap());
    assert_eq!(server.agent_requests(), 3);

    // Another tab, and the app started again, ask again.
    let (_other, mut other) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut other).await;
    let again = manager_in(data.path());
    let (_id, mut events) = open_host(&again, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
}

#[tokio::test]
async fn always_forwarding_is_remembered_for_that_host_at_that_address() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let mut lab = Lab::new(&[
        ("r1.yaml", host(&server, "frr", "agent_forwarding: true\n")),
        ("r2.yaml", host(&server, "frr", "agent_forwarding: true\n")),
    ]);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;

    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();

    logged_in(&mut events).await;
    device_reaches(&manager, id, &mut events, Some(1)).await;

    // The app started again: no question, the agent is forwarded.
    let again = manager_in(data.path());
    let (id, mut events) = open_host(&again, &lab, "r1.yaml", &agent);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
    assert!(again.agent_forwarded(id).unwrap());
    device_reaches(&again, id, &mut events, Some(1)).await;

    // Another host at the same address asks.
    let (_r2, mut r2) = open_host(&again, &lab, "r2.yaml", &agent);
    agent_question(&mut r2).await;

    // So does r1 once its address (here its port) changes.
    let moved = TestSshServer::start().await;
    fs::write(
        lab.root().join("r1.yaml"),
        host(&moved, "frr", "agent_forwarding: true\n"),
    )
    .unwrap();
    assert!(lab.workspace.refresh().unwrap());
    let (_r1, mut r1) = open_host(&again, &lab, "r1.yaml", &agent);
    let question = agent_question(&mut r1).await;
    assert_eq!(question.port, moved.port());
}

/// The same address behind a jump host can be another machine.
#[tokio::test]
async fn always_forwarding_covers_the_way_to_the_host() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let mut lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    logged_in(&mut events).await;

    for (file, text) in [
        ("bastion.yaml", host(&server, "frr", "")),
        (
            "r1.yaml",
            host(
                &server,
                "frr",
                "agent_forwarding: true\njump_host: bastion.yaml\n",
            ),
        ),
    ] {
        fs::write(lab.root().join(file), text).unwrap();
    }
    assert!(lab.workspace.refresh().unwrap());
    let (_id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    let question = agent_question(&mut events).await;
    assert_eq!(question.through, [format!("127.0.0.1:{}", server.port())]);
}

#[tokio::test]
async fn always_forwarding_covers_the_folder_it_was_said_in_not_a_copy_of_the_workspace() {
    // A copy of the files (the same `_workspace.yaml` id, the same host id
    // and address) in another folder, a colleague's handed over, say: the
    // agent forwarded "always" in the first asks again there (#126).
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let identity = fs::read_to_string(lab.root().join("_workspace.yaml")).unwrap();
    let copy = Lab::new(&[
        ("_workspace.yaml", identity),
        ("r1.yaml", host(&server, "frr", "agent_forwarding: true\n")),
    ]);
    assert_eq!(copy.workspace.id(), lab.workspace.id());
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    logged_in(&mut events).await;

    // There again: no question.
    let (_id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;

    // The copy asks, and nothing reaches its device until it is answered.
    let before = server.agent_requests();
    let (id, mut events) = open_host(&manager, &copy, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::WithoutForwarding)
        .unwrap();
    logged_in(&mut events).await;
    assert!(!manager.agent_forwarded(id).unwrap());
    assert_eq!(server.agent_requests(), before);
}

#[tokio::test]
async fn an_approval_kept_before_folders_asks_once_again_and_stays_in_the_file() {
    // The file as an earlier version wrote it: the key had no folder.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    logged_in(&mut events).await;
    let file = data.path().join("agent_forwarding.json");
    let kept = fs::read_to_string(&file).unwrap();
    assert!(kept.contains("\"folder\""), "{kept}");
    let old: String = kept
        .lines()
        .filter(|line| !line.contains("\"folder\""))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(&file, &old).unwrap();
    let old: serde_json::Value = serde_json::from_str(&old).unwrap();
    let old_key = old["always"][0].clone();
    assert!(old_key.get("folder").is_none(), "{old_key}");

    // It still reads, and covers no folder: the host asks once again.
    let again = manager_in(data.path());
    let (id, mut events) = open_host(&again, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    again
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    logged_in(&mut events).await;
    assert!(again.agent_forwarded(id).unwrap());

    // The old approval is kept beside the new one, as it was.
    let kept: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let always = kept["always"].as_array().unwrap();
    assert_eq!(always.len(), 2, "{kept}");
    assert_eq!(always[0], old_key, "{kept}");
    assert_ne!(always[1]["folder"], "", "{kept}");

    // And from now on it does not ask.
    let (_id, mut events) = open_host(&again, &lab, "r1.yaml", &agent);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;
}

#[tokio::test]
async fn a_job_on_a_host_always_forwarded_to_does_not_forward_the_agent() {
    let device = TestSshServer::start_device("r1").await;
    let agent = TestAgent::start(&[device.client_key().clone()]).await;
    let lab = asking_lab(&device);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &device.prompt()).await;
    assert_eq!(device.agent_requests(), 1);

    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(
        &manager,
        plan,
        JobOptions::default(),
        Duration::from_secs(30),
    )
    .await;

    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(device.agent_requests(), 1);
}

#[tokio::test]
async fn the_backup_on_login_channel_does_not_ask_for_the_agent() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[(
        "r1.yaml",
        host(
            &device,
            "eos",
            "agent_forwarding: true\nbackup_on_login: true\n",
        ),
    )]);
    let profiles = Profiles::new(&lab.store, &lab.workspace);
    let r1 = HostId::new("r1.yaml");
    let configs = ConfigStore::new(lab.temp.path().join("data").join("configs"));
    // Approved on this computer, so that it runs without asking (#89).
    let gate = LoginBackupGate::default();
    let backup = LoginBackup::plan(
        &lab.workspace,
        &profiles,
        &r1,
        SessionLogin::Profile,
        configs,
        &gate,
    )
    .expect("the backup applies");
    gate.approvals()
        .approve_login_backup(backup.key().clone())
        .unwrap();
    // Opened by its target, which forwards the agent (allowed explicitly).
    let target = profiles.profile_target(&r1).unwrap();
    assert!(target.agent_forwarding);
    let manager = support::manager();
    let (_id, mut events) = manager.open_with(
        SessionTarget::Ssh(target),
        SIZE,
        OpenOptions {
            when_connected: Some(Arc::new(backup)),
            ..unasked()
        },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    let outcome = tokio::time::timeout(WAIT * 3, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(SessionEvent::Backup(LoginBackupOutcome::Started)) => {}
                Some(SessionEvent::Backup(outcome)) => return outcome,
                other => panic!("expected the backup outcome, got {other:?}"),
            }
        }
    })
    .await
    .expect("no backup outcome arrived");

    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    // One login, two channels: only the terminal's shell asked.
    assert_eq!(device.logins(), 1);
    assert_eq!(device.agent_requests(), 1);
}

/// Taken back (#211): the session that forwards the agent keeps it until
/// it ends, and the tab it was said "always" in asks at its next
/// connection, as any other does.
#[tokio::test]
async fn an_always_taken_back_ends_with_the_session_and_the_tab_asks_again() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = asking_lab(&server);
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open_host(&manager, &lab, "r1.yaml", &agent);
    agent_question(&mut events).await;
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::AlwaysForward)
        .unwrap();
    logged_in(&mut events).await;

    // Kept: the tab's next connection does not ask.
    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    logged_in(&mut events).await;

    let taken = KeptApprovals::in_data_folder(data.path()).take_back_all();
    assert_eq!(taken.taken, 1);
    assert!(manager.agent_forwarded(id).unwrap());
    device_reaches(&manager, id, &mut events, Some(1)).await;

    closed(&manager, id, &mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    agent_question(&mut events).await;
}
