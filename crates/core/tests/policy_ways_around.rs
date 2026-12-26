//! What a policy (#176) does about the ways around a network's own rules:
//! the forwarded agent, port forwards, tunnels for scripts, the temporary
//! servers and shared logins to jump hosts. Judged by what the servers saw,
//! what a program on this computer gets, and what the user reads.
//!
//! The policy is replaced for the whole process, so the tests take turns.

#[path = "support/policy.rs"]
mod policy_here;
mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::known_hosts::KnownHosts;
use enodix_core::serve::ftp::{FtpOptions, FtpServer};
use enodix_core::serve::sftp::{SftpOptions, SftpServer};
use enodix_core::serve::tftp::{TftpOptions, TftpServer};
use enodix_core::serve::{Peers, ServerEnd};
use enodix_core::session::{
    AgentForwardingDecision, ForwardConnectionEvent, ForwardConnections, ForwardState,
    ForwardStatus, HostKeyDecision, HostSession, HostWay, JumpSharing, OpenOptions, PortForward,
    RemoteForwardDecision, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, SshAgent, SshAuth, SshTarget, TerminalSize, X11Kind,
};
use enodix_core::tunnel::{self, Planned, TunnelOptions, TunnelPlan, TunnelState, Tunnels};
use enodix_core::workspace::HostId;
use policy_here::policy;
use support::agent::TestAgent;
use support::forwards::{banner, first_question, listening_port, logged_in, next_question};
use support::jobs::{host, Lab};
use support::tcp::TcpService;
use support::x_server::XServer;
use support::{known_hosts, manager, next_state, TestSshServer, AGENT_KEYS, PROMPT, WAIT};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

const NO_AGENT: &str = "agent_forwarding: forbidden\n";
const NO_X11: &str = "x11_forwarding: forbidden\n";
const NO_FULL_X11: &str = "full_x11_forwarding: forbidden\n";
const NO_FORWARDS: &str = "port_forwards: forbidden\n";
const NO_TUNNELS: &str = "script_tunnels: forbidden\n";
const NO_SERVERS: &str = "temporary_servers: forbidden\n";
const NO_SHARING: &str = "shared_jump_logins: forbidden\n";

const FORWARDS_NOT_ALLOWED: &str = "your organisation does not allow port forwards";
const TUNNELS_NOT_ALLOWED: &str = "your organisation does not allow tunnels for scripts, so \
                                   scripts reach no device behind a jump host or a proxy";
const SERVERS_NOT_ALLOWED: &str = "Your organisation does not allow the temporary servers.";

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

/// The terminal session to `r1.yaml` as the app works it out, with its
/// forwards.
fn session_to_r1(lab: &Lab) -> (HostSession, OpenOptions) {
    let session = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&r1(), HostWay::Ssh { typed: None })
        .unwrap();
    let options = OpenOptions {
        forwards: forwards_of_r1(lab),
        ..OpenOptions::default()
    };
    (session, options)
}

fn forwards_of_r1(lab: &Lab) -> Vec<PortForward> {
    lab.workspace.resolve_host(&r1()).unwrap().port_forwards()
}

// --- The forwarded agent ---

/// The session's output up to its prompt, once it is connected; a question
/// on the way fails the test.
async fn connected(events: &mut SessionEvents) -> String {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    let mut output = Vec::new();
    let reading = async {
        while !output.ends_with(PROMPT) {
            match events.next().await.expect("it goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    output.extend_from_slice(&bytes);
                }
                SessionEvent::State(SessionState::Connected) => {}
                SessionEvent::State(state) => panic!("{state:?}"),
                SessionEvent::AgentForwarding(_) | SessionEvent::X11Forwarding(_) => {
                    panic!("the user is asked")
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, reading).await.expect("in time");
    String::from_utf8_lossy(&output).into_owned()
}

/// What the device gets when it wants the agent. Its shell may say so after
/// the next prompt.
async fn asked_for_the_agent(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) -> String {
    manager.write(id, b"agent\r".to_vec()).unwrap();
    let mut output = String::new();
    let answer = async {
        loop {
            let said = output.split_inclusive("\r\n").find_map(|line| {
                let answer = line.trim_start_matches("test-ssh$ ").strip_suffix("\r\n")?;
                (answer.starts_with("agent: ") || answer.starts_with(AGENT_KEYS))
                    .then(|| answer.to_owned())
            });
            if let Some(said) = said {
                return said;
            }
            match events.next().await.expect("it goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    output.push_str(&String::from_utf8_lossy(&bytes));
                }
                SessionEvent::State(state) => panic!("{state:?}"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, answer).await.expect("in time")
}

#[tokio::test]
async fn agent_forwarding_forbidden_asks_nobody_and_says_so() {
    let in_force = policy(NO_AGENT);
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let lab = Lab::new(&[("r1.yaml", host(&server, "frr", "agent_forwarding: true\n"))]);
    let session = || {
        let mut session = session_to_r1(&lab).0;
        let SessionTarget::Ssh(target) = &mut session.target else {
            panic!("an SSH session");
        };
        target.auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));
        session
    };
    let unasked = OpenOptions {
        forward_agent_without_asking: true,
        ..OpenOptions::default()
    };
    let manager = manager();

    let (id, mut events) = manager.open_host(session(), SIZE, OpenOptions::default());
    let output = connected(&mut events).await;
    assert!(
        output.contains(
            "--- The agent is not forwarded: your organisation does not allow agent forwarding ---"
        ),
        "{output:?}"
    );
    assert!(!manager.agent_forwarded(id).unwrap());
    let answer = asked_for_the_agent(&manager, id, &mut events).await;
    assert_eq!(answer, "agent: not forwarded");

    // Nor for a caller that need not ask the user, or a copy of a session.
    let (id, mut events) = manager.open_with(session().target, SIZE, unasked);
    connected(&mut events).await;
    let (_copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    connected(&mut copied).await;
    assert_eq!(server.agent_requests(), 0);

    // Allowed again, the user is asked as before.
    in_force.becomes("");
    let (id, mut events) = manager.open_host(session(), SIZE, OpenOptions::default());
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = tokio::time::timeout(WAIT, events.next()).await.unwrap();
    assert!(matches!(question, Some(SessionEvent::AgentForwarding(_))));
    manager
        .decide_agent_forwarding(id, AgentForwardingDecision::WithoutForwarding)
        .unwrap();
}

#[tokio::test]
async fn agent_forwarding_forbidden_takes_it_from_an_open_session() {
    let in_force = policy("");
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let mut target = server.target();
    target.auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));
    target.agent_forwarding = true;
    let options = OpenOptions {
        forward_agent_without_asking: true,
        ..OpenOptions::default()
    };
    let manager = manager();
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    connected(&mut events).await;
    let one_key = format!("{AGENT_KEYS}1");
    let answer = asked_for_the_agent(&manager, id, &mut events).await;
    assert_eq!(answer, one_key);

    in_force.becomes(NO_AGENT);
    let answer = asked_for_the_agent(&manager, id, &mut events).await;
    assert_eq!(answer, "agent: refused");

    // The session itself goes on, and has it again once it is allowed.
    in_force.becomes("");
    let answer = asked_for_the_agent(&manager, id, &mut events).await;
    assert_eq!(answer, one_key);
}

// --- X11 ---

/// Forwards X11 to `display` without asking, where no host's setting asks.
fn x11_to(display: &XServer) -> OpenOptions {
    OpenOptions {
        forward_x11_without_asking: true,
        x11_display: display.display(),
        ..OpenOptions::default()
    }
}

/// A session to a host whose `x11_forwarding` is `kind`.
fn session_with_x11(server: &TestSshServer, kind: &str) -> (HostSession, Lab) {
    let lab = Lab::new(&[(
        "r1.yaml",
        host(server, "frr", &format!("x11_forwarding: {kind}\n")),
    )]);
    (session_to_r1(&lab).0, lab)
}

#[tokio::test]
async fn x11_forwarding_forbidden_asks_nobody_and_says_so() {
    let _in_force = policy(NO_X11);
    let server = TestSshServer::start().await;
    let display = XServer::start().await;
    let manager = manager();

    let (session, _lab) = session_with_x11(&server, "limited");
    let (id, mut events) = manager.open_host(session, SIZE, x11_to(&display));
    let output = connected(&mut events).await;
    assert!(
        output.contains(
            "--- X11 is not forwarded: your organisation does not allow X11 forwarding ---"
        ),
        "{output:?}"
    );
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert_eq!(server.quirks().x11_asked(), []);
}

#[tokio::test]
async fn full_x11_forwarding_forbidden_is_not_made_limited() {
    let _in_force = policy(NO_FULL_X11);
    let server = TestSshServer::start().await;
    let display = XServer::start().await;
    let manager = manager();

    let (session, _lab) = session_with_x11(&server, "full");
    let (_id, mut events) = manager.open_host(session, SIZE, x11_to(&display));
    let output = connected(&mut events).await;
    assert!(
        output.contains("allows limited X11 forwarding only"),
        "{output:?}"
    );
    assert_eq!(server.quirks().x11_asked(), []);

    // Limited is still asked about.
    let (session, _lab) = session_with_x11(&server, "limited");
    let (_id, mut events) = manager.open_host(session, SIZE, x11_to(&display));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = tokio::time::timeout(WAIT, events.next()).await.unwrap();
    assert!(matches!(question, Some(SessionEvent::X11Forwarding(_))));
}

#[tokio::test]
async fn x11_forwarding_forbidden_takes_it_from_an_open_session() {
    let in_force = policy("");
    let server = TestSshServer::start().await;
    let display = XServer::start().await;
    let target = SshTarget {
        x11_forwarding: Some(X11Kind::Full),
        ..server.target()
    };
    let options = OpenOptions {
        forward_x11_without_asking: true,
        x11_display: display.display(),
        ..OpenOptions::default()
    };
    let manager = manager();
    let (_id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    connected(&mut events).await;
    let client = server.client();
    assert!(client.channel_open_x11("127.0.0.1", 1).await.is_ok());

    for forbidden in [NO_X11, NO_FULL_X11] {
        in_force.becomes(forbidden);
        assert!(client.channel_open_x11("127.0.0.1", 1).await.is_err());
    }

    in_force.becomes("");
    assert!(client.channel_open_x11("127.0.0.1", 1).await.is_ok());
}

// --- Port forwards ---

fn failed(name: &str, forwards: &[ForwardStatus]) -> String {
    let status = forwards.iter().find(|status| status.name == name).unwrap();
    match &status.state {
        ForwardState::Failed { reason } => reason.clone(),
        other => panic!("{name} is {other:?}"),
    }
}

/// `r1.yaml` with a forward of each kind to `service`.
fn lab_with_forwards(server: &TestSshServer, service: &TcpService) -> Lab {
    let port = service.port();
    let forwards = format!(
        "forwards:\n  web: L 0:127.0.0.1:{port}\n  proxy: D 0\n  back: R 8080:127.0.0.1:{port}\n"
    );
    Lab::new(&[("r1.yaml", host(server, "frr", &forwards))])
}

#[tokio::test]
async fn port_forwards_forbidden_opens_none_and_asks_nobody() {
    let _in_force = policy(NO_FORWARDS);
    let server = TestSshServer::start().await;
    let service = TcpService::echo("service").await;
    let lab = lab_with_forwards(&server, &service);
    let manager = manager();
    let (session, options) = session_to_r1(&lab);

    let (_id, mut events) = manager.open_host(session, SIZE, options);

    // The session opens all the same.
    let forwards = logged_in(&mut events).await.expect("they are listed");
    assert_eq!(forwards.len(), 3);
    for name in ["web", "proxy", "back"] {
        assert_eq!(failed(name, &forwards), FORWARDS_NOT_ALLOWED);
    }
    assert_eq!(server.remote_forward_requests(), 0);

    // Nor one that a caller gives without a host.
    let options = OpenOptions {
        forwards: forwards_of_r1(&lab),
        ..OpenOptions::default()
    };
    let (_id, mut events) = manager.open_with(SessionTarget::Ssh(server.target()), SIZE, options);
    let forwards = logged_in(&mut events).await.expect("they are listed");
    assert_eq!(failed("web", &forwards), FORWARDS_NOT_ALLOWED);
}

/// The rule goes away while a session still logs in. Nobody was asked about
/// its forwards, so none opens before the next login.
#[tokio::test]
async fn port_forwards_forbidden_opens_none_unasked_once_it_is_gone() {
    let in_force = policy(NO_FORWARDS);
    let server = TestSshServer::start().await;
    let service = TcpService::echo("service").await;
    let lab = lab_with_forwards(&server, &service);
    let manager = SessionManager::new(KnownHosts::in_memory());
    let (session, options) = session_to_r1(&lab);
    let (id, mut events) = manager.open_host(session, SIZE, options);
    let asked = async { while !matches!(events.next().await, Some(SessionEvent::HostKey(_))) {} };
    tokio::time::timeout(WAIT, asked).await.unwrap();

    in_force.becomes("");
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();
    logged_in(&mut events).await;

    let forwards = manager.forwards(id).unwrap();
    for name in ["web", "proxy", "back"] {
        assert_eq!(failed(name, &forwards), FORWARDS_NOT_ALLOWED, "{name}");
    }
    assert_eq!(server.remote_forward_requests(), 0);
}

/// The connections it carries go on, as sessions do.
#[tokio::test]
async fn port_forwards_forbidden_takes_no_more_connections_over_open_ones() {
    let in_force = policy("");
    let server = TestSshServer::start().await;
    let service = TcpService::echo("service").await;
    let lab = lab_with_forwards(&server, &service);
    let manager = manager();
    let (session, options) = session_to_r1(&lab);
    let (id, mut events) = manager.open_host(session, SIZE, options);
    first_question(&mut events).await;
    for last in [false, false, true] {
        let open = RemoteForwardDecision::OpenThisSession;
        manager.decide_remote_forward(id, open).unwrap();
        if !last {
            next_question(&mut events).await;
        }
    }
    logged_in(&mut events).await;
    let web = listening_port(&manager, id, "web").await;
    let proxy = listening_port(&manager, id, "proxy").await;
    listening_port(&manager, id, "back").await;
    let mut before = TcpStream::connect(("127.0.0.1", web)).await.unwrap();
    assert_eq!(line(&mut before).await, "service");
    let channel = server.open_forwarded("localhost", 8080).await.unwrap();
    let mut from_the_device = channel.into_stream();
    assert_eq!(line(&mut from_the_device).await, "service");
    assert_eq!(service.accepted(), 2);

    in_force.becomes(NO_FORWARDS);
    assert_eq!(banner(web).await, "", "a local one");
    assert_eq!(banner(proxy).await, "", "a dynamic one");
    assert!(server.open_forwarded("localhost", 8080).await.is_err());
    assert_eq!(service.accepted(), 2);
    let why = |name: &str| {
        let forwards = manager.forwards(id).unwrap();
        let status = forwards.iter().find(|status| status.name == name);
        status.unwrap().last_failure.clone()
    };
    for name in ["web", "proxy", "back"] {
        assert_eq!(why(name).as_deref(), Some(FORWARDS_NOT_ALLOWED), "{name}");
    }
    before.write_all(b"still\n").await.unwrap();
    assert_eq!(line(&mut before).await, "still");
    from_the_device.write_all(b"there\n").await.unwrap();
    assert_eq!(line(&mut from_the_device).await, "there");

    // Allowed again, they carry again.
    in_force.becomes("");
    assert_eq!(banner(web).await, "service");
}

#[tokio::test]
async fn port_forwards_forbidden_logs_in_to_no_device_for_them() {
    let in_force = policy(NO_FORWARDS);
    let server = TestSshServer::start().await;
    let service = TcpService::echo("service").await;
    let lab = lab_with_forwards(&server, &service);
    let tabs = ForwardConnections::new(&manager());
    let forwards = || forwards_of_r1(&lab);
    let open = || {
        let (session, _) = session_to_r1(&lab);
        tabs.open(session, forwards(), tabs.locks(), None).unwrap()
    };

    let (_id, mut events) = open();
    let event = tokio::time::timeout(WAIT, events.recv()).await.unwrap();
    let Some(ForwardConnectionEvent::Failed { reason, .. }) = event else {
        panic!("{event:?}");
    };
    assert_eq!(reason, FORWARDS_NOT_ALLOWED);
    assert_eq!(server.connections(), 0);

    in_force.becomes("");
    let (_id, mut events) = open();
    let event = tokio::time::timeout(WAIT, events.recv()).await.unwrap();
    assert!(
        matches!(event, Some(ForwardConnectionEvent::Forward { .. })),
        "{event:?}"
    );
}

/// Reads one line (without its newline) from `stream`.
async fn line(stream: &mut (impl AsyncReadExt + Unpin)) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    let reading = async {
        while stream.read(&mut byte).await.unwrap() == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
        }
    };
    tokio::time::timeout(WAIT, reading).await.expect("in time");
    String::from_utf8(line).unwrap()
}

// --- Tunnels for scripts ---

async fn tunnels(plan: TunnelPlan) -> Tunnels {
    Tunnels::open(plan, known_hosts(), TunnelOptions::default(), |_| {})
        .await
        .unwrap()
}

fn refusal(state: &TunnelState) -> &str {
    match state {
        TunnelState::Refused { reason } => reason,
        other => panic!("{other:?}"),
    }
}

/// What a program on this computer gets from `port`, up to the SSH version.
async fn greeting(port: u16) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut greeting = Vec::new();
    let reading = async {
        let mut some = [0u8; 8];
        if let Ok(count) = socket.read(&mut some).await {
            greeting.extend_from_slice(&some[..count]);
        }
    };
    tokio::time::timeout(WAIT, reading).await.expect("in time");
    String::from_utf8_lossy(&greeting).into_owned()
}

#[tokio::test]
async fn script_tunnels_forbidden_opens_none_and_carries_no_more() {
    let in_force = policy("");
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("bastion.yaml", host(&bastion, "frr", "")),
        ("r1.yaml", host(&device, "frr", "jump_host: bastion.yaml\n")),
    ]);
    let plan = || {
        let profiles = Profiles::new(&lab.store, &lab.workspace);
        tunnel::plan(&lab.workspace, &profiles, &known_hosts(), &[r1()], &[])
    };
    let planned = plan();
    let open = tunnels(planned.clone()).await;
    let TunnelState::Listening { port, .. } = open.status()[0].state else {
        panic!("{:?}", open.status());
    };
    assert_eq!(greeting(port).await, "SSH-2.0-");
    let logins = bastion.logins();

    in_force.becomes(NO_TUNNELS);
    assert_eq!(greeting(port).await, "", "over one that is open");
    let [Planned::Refused { reason, .. }] = &plan().hosts[..] else {
        panic!("{:?}", plan());
    };
    assert_eq!(reason, TUNNELS_NOT_ALLOWED);
    let refused = tunnels(plan()).await;
    assert_eq!(refusal(&refused.status()[0].state), TUNNELS_NOT_ALLOWED);
    // One planned before is not opened either, nor is its jump host asked.
    let refused = tunnels(planned).await;
    assert_eq!(refusal(&refused.status()[0].state), TUNNELS_NOT_ALLOWED);
    assert_eq!(bastion.logins(), logins);

    // They are no port forwards: those have a setting of their own.
    in_force.becomes(NO_FORWARDS);
    assert_eq!(greeting(port).await, "SSH-2.0-");
}

// --- The temporary servers ---

fn loopback() -> std::net::SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn tftp(folder: &Path) -> TftpOptions {
    TftpOptions::new(folder, loopback(), Peers::Any)
}

fn sftp(folder: &Path) -> SftpOptions {
    SftpOptions::new(folder, loopback(), Peers::Any)
}

fn ftp(folder: &Path) -> FtpOptions {
    FtpOptions::new(folder, loopback(), Peers::Any)
}

#[tokio::test]
async fn temporary_servers_forbidden_starts_none() {
    let _in_force = policy(NO_SERVERS);
    let folder = TempDir::new().unwrap();
    let refusals = [
        TftpServer::start(tftp(folder.path()))
            .await
            .err()
            .unwrap()
            .to_string(),
        SftpServer::start(sftp(folder.path()))
            .await
            .err()
            .unwrap()
            .to_string(),
        FtpServer::start(ftp(folder.path()))
            .await
            .err()
            .unwrap()
            .to_string(),
    ];
    for refusal in refusals {
        assert_eq!(refusal, SERVERS_NOT_ALLOWED);
    }
}

#[tokio::test]
async fn temporary_servers_forbidden_stops_those_that_run() {
    let in_force = policy("");
    let folder = TempDir::new().unwrap();
    let tftp = TftpServer::start(tftp(folder.path())).await.unwrap();
    let sftp = SftpServer::start(sftp(folder.path())).await.unwrap();
    let ftp = FtpServer::start(ftp(folder.path())).await.unwrap();
    let (sftp_port, ftp_port) = (sftp.address().port(), ftp.address().port());
    assert_eq!(greeting(sftp_port).await, "SSH-2.0-");

    in_force.becomes(NO_SERVERS);
    let ends = || [tftp.status().ended, sftp.status().ended, ftp.status().ended];
    let stopping = async {
        while ends().contains(&None) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, stopping).await.expect("in time");
    assert_eq!(ends(), [Some(ServerEnd::NotAllowed); 3]);
    for port in [sftp_port, ftp_port] {
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }
}

// --- Shared logins to jump hosts ---

#[tokio::test]
async fn shared_jump_logins_forbidden_logs_in_each_time() {
    let in_force = policy("");
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("bastion.yaml", host(&bastion, "frr", "")),
        ("r1.yaml", host(&device, "frr", "jump_host: bastion.yaml\n")),
    ]);
    let manager = manager();
    let jumps = manager.shared_jumps();
    let open = || {
        let profiles = Profiles::new(&lab.store, &lab.workspace).with_shared_jumps(&jumps);
        let target = SessionTarget::Ssh(profiles.profile_target(&r1()).unwrap());
        let (_id, events) = manager.open_with(target, SIZE, OpenOptions::default());
        events
    };
    let mut first = open();
    opened(&mut first).await;
    let mut second = open();
    opened(&mut second).await;
    assert_eq!(bastion.logins(), 1, "one login for both");
    assert_eq!(jumps.list().len(), 1);

    // What uses a shared connection goes on over it; nothing new does.
    in_force.becomes(NO_SHARING);
    jumps.follow_policy();
    let mut third = open();
    opened(&mut third).await;
    let mut fourth = open();
    opened(&mut fourth).await;
    assert_eq!(bastion.logins(), 3);
    assert!(!jumps.sharing().enabled);
    let listed = jumps.list();
    assert!(listed.iter().all(|jump| jump.closing), "{listed:?}");

    in_force.becomes("");
    jumps.follow_policy();
    assert!(jumps.sharing().enabled, "as the user chose");
}

/// Waits until it is connected, taking its output.
async fn opened(events: &mut SessionEvents) {
    let waiting = async {
        loop {
            match events.next().await.expect("it goes on") {
                SessionEvent::State(SessionState::Connected) => return,
                SessionEvent::State(SessionState::Closed(why)) => panic!("{why}"),
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, waiting).await.expect("in time");
}

#[tokio::test]
async fn shared_jump_login_minutes_set_are_the_most_a_login_lasts() {
    let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
    let in_force = policy("shared_jump_login_minutes: 60\n");
    let jumps = manager().shared_jumps();
    let chosen = |longest| JumpSharing {
        longest,
        ..JumpSharing::for_minutes(10)
    };
    jumps.set_sharing(chosen(minutes(12 * 60)));
    assert_eq!(jumps.sharing().longest, minutes(60));
    jumps.set_sharing(chosen(minutes(30)));
    assert_eq!(jumps.sharing().longest, minutes(30), "less is their choice");

    jumps.set_sharing(chosen(minutes(12 * 60)));
    in_force.becomes("");
    assert_eq!(jumps.sharing().longest, minutes(12 * 60));
}
