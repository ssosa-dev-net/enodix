//! "Only this key" in the system ssh tab (#262): a host whose credential
//! profile names an agent key gets the key's public half in the session's
//! private folder, given with `-i` (and `IdentitiesOnly=yes` for "only this
//! key"), so that OpenSSH asks the agent for that key alone, or first.
//!
//! The arguments are read here on every platform. Where an `ssh` is
//! installed, the real client logs in to an in-process test server through
//! an in-process test agent (never the user's: the client's
//! `SSH_AUTH_SOCK` names the test agent) that holds a decoy key and the
//! accepted one (listed in no fixed order), and the server tells which keys
//! it was offered.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    system_ssh_target, AgentError, AgentKeyChoice, ClientAlgorithms, CloseReason, OpenError,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    SystemSshHost, SystemSshTarget, TerminalSize, AGENT_KEY_FILE, SYSTEM_SSH_PROGRAM,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use support::agent::TestAgent;
use support::{next_state, TestSshServer, PROMPT, USERNAME};

const SIZE: TerminalSize = TerminalSize {
    cols: 400,
    rows: 50,
};

fn host_naming(key: &str, only: bool) -> SystemSshHost {
    SystemSshHost {
        host: "10.0.0.7".into(),
        port: 2222,
        username: Some("admin".into()),
        identity_file: None,
        agent_key: Some(AgentKeyChoice {
            key: key.into(),
            only,
        }),
        jumps: None,
    }
}

fn args_for(host: &SystemSshHost) -> Vec<String> {
    system_ssh_target(None, host, Vec::new(), &ClientAlgorithms::default())
        .command(Path::new("/private folder"))
        .args
}

/// The value after `-i`, if any.
fn identity(args: &[String]) -> Option<&str> {
    let at = args.iter().position(|arg| arg == "-i")?;
    args.get(at + 1).map(String::as_str)
}

#[test]
fn only_this_key_gives_its_public_half_and_identities_only() {
    let args = args_for(&host_naming("SHA256:abc", true));
    assert_eq!(identity(&args), Some(AGENT_KEY_FILE));
    assert!(
        args.iter().any(|arg| arg == "IdentitiesOnly=yes"),
        "{args:?}"
    );
    // Before the host, which comes last.
    let i = args.iter().position(|arg| arg == "-i").unwrap();
    let dashes = args.iter().position(|arg| arg == "--").unwrap();
    assert!(i < dashes, "{args:?}");
}

#[test]
fn a_key_named_without_only_is_given_first_and_the_others_follow() {
    let args = args_for(&host_naming("laptop", false));
    assert_eq!(identity(&args), Some(AGENT_KEY_FILE));
    assert!(
        !args.iter().any(|arg| arg.starts_with("IdentitiesOnly")),
        "{args:?}"
    );
}

#[test]
fn a_profile_that_names_no_agent_key_gives_no_identity() {
    let host = SystemSshHost {
        agent_key: None,
        ..host_naming("unused", true)
    };
    let args = args_for(&host);
    assert_eq!(identity(&args), None);
    assert!(
        !args.iter().any(|arg| arg.starts_with("IdentitiesOnly")),
        "{args:?}"
    );
}

/// An installed client that can reach the test agent, or `None` (the test
/// then says it is skipped). On Windows only the Windows OpenSSH client:
/// another on the `PATH` (Git's) cannot open the agent's named pipe. On
/// Linux CI (`CI` set), where OpenSSH is installed, a missing client fails
/// the test rather than skipping it unseen.
fn installed_client() -> Option<String> {
    let found = find_client();
    if found.is_none() && cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
        panic!(
            "no ssh client on the PATH of a Linux CI runner: the real client test must run there"
        );
    }
    found
}

fn find_client() -> Option<String> {
    if cfg!(windows) {
        let windows = std::path::Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
        return windows
            .is_file()
            .then(|| windows.to_string_lossy().into_owned());
    }
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join("ssh").is_file())
    });
    on_path.then(|| SYSTEM_SSH_PROGRAM.into())
}

/// Whether `program` is the Windows on ARM64 build of OpenSSH for Windows
/// 9.5, which can stall on entering raw mode until something is typed: its
/// `ConEnterRawMode` peeks one console input record without checking that
/// one was read, and when the uninitialised record says
/// `WINDOW_BUFFER_SIZE_EVENT` it calls `ReadConsoleInputW` on an empty
/// buffer, which waits for input. The channel open it has queued is not
/// sent meanwhile, so no shell starts. Seen on GitHub's windows-11-arm
/// runner (System32 `OpenSSH_for_Windows_9.5p2`, ARM64 build) in about one
/// run in thirteen, stack `ssh!enter_raw_mode` -> `ReadConsoleInputW`; never
/// on the x64 build. Upstream removed that code (PowerShell/openssh-portable
/// #806). Any other client, or a later version there, runs the test.
fn stalls_entering_raw_mode(program: &str) -> bool {
    if !cfg!(all(windows, target_arch = "aarch64")) {
        return false;
    }
    std::process::Command::new(program)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| {
            String::from_utf8_lossy(&output.stderr).starts_with("OpenSSH_for_Windows_9.5")
        })
}

fn decoy() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

fn fingerprint(key: &PrivateKey) -> String {
    key.public_key().fingerprint(HashAlg::Sha256).to_string()
}

/// The real client for `server`, its agent the test agent, its host key
/// trusted, naming `key` as the profile does.
fn real_target(
    program: &str,
    server: &TestSshServer,
    agent: &TestAgent,
    key: &str,
    only: bool,
) -> SystemSshTarget {
    system_ssh_target(
        Some(program),
        &SystemSshHost {
            host: "127.0.0.1".into(),
            port: server.port(),
            username: Some(USERNAME.into()),
            identity_file: None,
            agent_key: Some(AgentKeyChoice {
                key: key.into(),
                only,
            }),
            jumps: None,
        },
        vec![(
            "SSH_AUTH_SOCK".into(),
            agent.path().to_string_lossy().into_owned(),
        )],
        &ClientAlgorithms::default(),
    )
}

fn trusting(server: &TestSshServer) -> KnownHosts {
    let known_hosts = KnownHosts::in_memory();
    known_hosts
        .remember("127.0.0.1", server.port(), server.host_key())
        .unwrap();
    known_hosts
}

/// The session's output until it holds `wanted` (answering the cursor
/// queries a Windows console sends); fails if it closes first.
async fn output_until(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    wanted: &[u8],
) -> Vec<u8> {
    const QUERY: &[u8] = b"\x1b[6n";
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    for _ in bytes.windows(QUERY.len()).filter(|part| *part == QUERY) {
                        manager.write(id, b"\x1b[1;1R".to_vec()).unwrap();
                    }
                    received.extend_from_slice(&bytes);
                    if received.windows(wanted.len()).any(|part| part == wanted) {
                        return;
                    }
                }
                Some(SessionEvent::State(SessionState::Closed(reason))) => panic!(
                    "closed ({reason:?}) first: {:?}",
                    String::from_utf8_lossy(&received)
                ),
                Some(_) => {}
                None => panic!("the session's events ended"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("still waiting: {:?}", String::from_utf8_lossy(&received)));
    received
}

#[tokio::test]
async fn the_installed_client_offers_only_the_named_agent_key() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    if stalls_entering_raw_mode(&program) {
        eprintln!("skipped: this client can stall entering raw mode (stalls_entering_raw_mode)");
        return;
    }
    let server = TestSshServer::start().await;
    let decoy = decoy();
    let agent = TestAgent::start(&[decoy.clone(), server.client_key().clone()]).await;
    let accepted = fingerprint(server.client_key());
    let target = real_target(&program, &server, &agent, &accepted, true);

    let manager = SessionManager::new(trusting(&server));
    let (id, mut events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_until(&manager, id, &mut events, PROMPT).await;
    assert_eq!(server.quirks().keys_tried(), vec![accepted]);
    manager.close(id).unwrap();
}

/// The lockout case: the named key is refused, and the accepted key the
/// agent also holds is never offered (whatever order the agent lists them
/// in); the client goes on to ask for the password instead.
#[tokio::test]
async fn the_installed_client_never_offers_another_agent_key_when_the_named_one_is_refused() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let server = TestSshServer::start().await;
    let decoy = decoy();
    let agent = TestAgent::start(&[decoy.clone(), server.client_key().clone()]).await;
    let target = real_target(&program, &server, &agent, &fingerprint(&decoy), true);

    let manager = SessionManager::new(trusting(&server));
    let (id, mut events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_until(&manager, id, &mut events, b"assword:").await;
    assert_eq!(server.quirks().keys_tried(), vec![fingerprint(&decoy)]);
    manager.close(id).unwrap();
}

#[tokio::test]
async fn only_a_key_the_agent_does_not_hold_ends_the_tab_before_the_client_starts() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[decoy(), server.client_key().clone()]).await;
    let target = real_target(&program, &server, &agent, "SHA256:not-in-the-agent", true);

    let manager = SessionManager::new(trusting(&server));
    let (_id, mut events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::Agent(AgentError::KeyNotFound {
            key,
            tried: 0,
        }))) => assert_eq!(key, "SHA256:not-in-the-agent"),
        other => panic!("{other:?}"),
    }
    assert!(server.quirks().keys_tried().is_empty());
}
