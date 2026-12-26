//! Reaching a host through a proxy command (#127, part 2): the
//! `proxy_command` setting, its approval on this computer before anything
//! runs, its arguments (`%h`, `%p`, `%r`) never given to a shell, the
//! program's failure said with its standard error, and the program ended
//! with the session. The program is `enodix-test-relay`
//! (`tests/support/relay_command.rs`), which relays its standard input and
//! output to a TCP address. The device's name resolves nowhere: only the
//! relay, told `127.0.0.1`, reaches it.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals, ProxyCommandKey};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, LoginPlaces, MemoryStore, ProfileAuth, ProfileError,
    Profiles,
};
use enodix_core::files::{ConnectError, FileConnection};
use enodix_core::quick::{quick_ssh_target, QuickLogin, QuickSsh};
use enodix_core::session::{
    resolve_program, AgentApprovals, CloseReason, HostKeyDecision, OpenError, Proxy,
    ProxyCommandSpec, ProxyFailure, RemoteForwardApprovals, SessionEvents, SessionManager,
    SessionRecord, SessionState, SessionTarget, SshTarget, TerminalSize, Transport, X11Approvals,
    PROXY_COMMAND_ALGORITHM,
};
use enodix_core::tunnel::{self, TunnelEvent, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::{HostId, Workspace};
use support::processes::{running, wait_gone};
use support::tcp::TcpService;
use support::{
    known_hosts, next_host_key_question, next_state, output_ending_with, TestSshServer, PASSWORD,
    PROMPT, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A name nothing resolves: only the relay reaches the device.
const DEVICE: &str = "router.behind-the-command.test";

/// The relay, as built for these tests.
fn relay() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_enodix-test-relay"))
}

/// A `proxy_command` setting running the relay with `options`, to
/// `127.0.0.1` and the device's port (`%p`), noting `%h` in its arguments.
fn command(options: &str) -> String {
    format!("\"{}\" {options} --note %h 127.0.0.1 %p", relay().display())
}

/// The same as a YAML line (single quotes keep its backslashes).
fn setting(options: &str) -> String {
    format!("proxy_command: '{}'\n", command(options))
}

fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("commands");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

/// A store with the profile `lab`, the test servers' login.
fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

fn device_host(server: &TestSshServer, extra: &str) -> String {
    format!(
        "address: {DEVICE}\nport: {}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

/// The device's key, trusted at its name.
fn trust(server: &TestSshServer) {
    known_hosts()
        .remember(DEVICE, server.port(), server.host_key())
        .unwrap();
}

/// The approval of `text` (a `proxy_command` setting) as the core keys it,
/// for a command whose arguments name no existing file (the pid and
/// arguments files are written by the relay, after the check).
fn key_of(text: &str) -> ProxyCommandKey {
    let spec = ProxyCommandSpec::parse(text).unwrap();
    let program = resolve_program(&spec.program).unwrap();
    ProxyCommandKey {
        program: program.display().to_string(),
        sha256: sha256_of(&program),
        args: spec.args,
        files: Vec::new(),
    }
}

/// `SHA256:` and the hash of the file at `path`, as approvals keep it.
fn sha256_of(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let hex: Vec<String> = Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!("SHA256:{}", hex.join(":"))
}

/// A copy of the relay at `path` (a program of its own, to swap).
fn relay_copy(path: &Path) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(relay(), path).unwrap();
    path.to_path_buf()
}

/// A manager whose approvals are `approvals`.
fn manager(approvals: &Approvals) -> SessionManager {
    support::manager().with_approvals(approvals.clone())
}

async fn open(
    manager: &SessionManager,
    target: SshTarget,
) -> (enodix_core::session::SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (id, events)
}

async fn failure(events: &mut SessionEvents) -> OpenError {
    match tokio::time::timeout(WAIT, next_state(events)).await {
        Ok(SessionState::Closed(CloseReason::Failed(error))) => error,
        Ok(other) => panic!("expected a failure, got {other:?}"),
        Err(_) => panic!("the session neither failed nor connected in time"),
    }
}

fn proxy_failure(error: &OpenError) -> ProxyFailure {
    match error {
        OpenError::Proxy { proxy, failure } => {
            assert!(proxy.starts_with("command "), "{proxy}");
            failure.clone()
        }
        other => panic!("expected the proxy command's failure, got {other:?}"),
    }
}

/// The relay's process id, once it wrote it to `file`.
fn pid_in(file: &Path) -> u32 {
    let until = std::time::Instant::now() + WAIT;
    loop {
        if let Some(pid) = fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        assert!(std::time::Instant::now() < until, "the relay never started");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A command the user has not approved asks before anything runs, showing
/// the program's full path and its arguments as written and as they would
/// run; "do not run" runs nothing, fails the session, and holds for the
/// tab's reconnects.
#[tokio::test]
async fn an_unapproved_command_asks_first_and_never_runs_when_refused() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let options = format!("--pid-file \"{}\"", pid_file.display());
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&options)))]);
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    assert!(matches!(target.proxy, Some(Proxy::Command(_))));
    let approvals = Approvals::in_memory();
    let manager = manager(&approvals);

    let (id, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key.algorithm, PROXY_COMMAND_ALGORITHM);
    assert_eq!(
        (question.host.as_str(), question.port),
        (DEVICE, server.port())
    );
    let asked = question.proxy_command.clone().expect("about the command");
    assert_eq!(asked.program, relay().display().to_string());
    assert_eq!(
        asked.args,
        [
            "--pid-file",
            &pid_file.display().to_string(),
            "--note",
            "%h",
            "127.0.0.1",
            "%p"
        ]
    );
    assert_eq!(
        asked.argv,
        [
            "--pid-file",
            &pid_file.display().to_string(),
            "--note",
            DEVICE,
            "127.0.0.1",
            &server.port().to_string()
        ]
    );
    // Nothing ran while asking.
    assert!(!pid_file.exists());

    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    let error = failure(&mut events).await;
    assert_eq!(proxy_failure(&error), ProxyFailure::CommandDenied);
    assert!(!error.allows_auto_reconnect());
    assert!(!pid_file.exists(), "the refused command ran");
    assert_eq!(server.logins(), 0);
    assert!(!approvals.proxy_command_approved(&key_of(&command(&options))));

    // The tab's reconnect keeps its answer: refused without asking.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let error = failure(&mut events).await;
    assert_eq!(proxy_failure(&error), ProxyFailure::CommandDenied);
    assert!(!pid_file.exists());
}

/// Nobody to ask (a file connection opened unattended, a script's tunnel)
/// runs only an approved command: an unapproved one never starts.
#[tokio::test]
async fn an_unapproved_command_never_runs_where_nobody_is_asked() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let options = format!("--pid-file \"{}\"", pid_file.display());
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&options)))]);
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();

    match FileConnection::open_unattended(target, known_hosts()).await {
        Err(ConnectError::HostKeyRefused(question)) => {
            assert!(question.proxy_command.is_some(), "{question:?}");
            let said = ConnectError::HostKeyRefused(question).to_string();
            assert!(said.contains("not approved on this computer"), "{said}");
        }
        Err(other) => panic!("expected the command refused, got {other}"),
        Ok(_) => panic!("the unapproved command was run"),
    }

    let plan = tunnel::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &known_hosts(),
        &[HostId::new("r1.yaml")],
        &[],
    );
    let tunnels = Tunnels::open(plan, known_hosts(), TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    let port = match &tunnels.status()[0].state {
        TunnelState::Listening { port, .. } => *port,
        TunnelState::Refused { reason } => panic!("refused: {reason}"),
    };
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(WAIT, socket.read_to_end(&mut rest))
        .await
        .expect("the tunnel closed the connection");
    assert!(read.is_ok_and(|read| read == 0), "{rest:?}");
    assert!(!pid_file.exists(), "the unapproved command ran");
    assert_eq!(server.logins(), 0);
}

/// An approved command (its program's full path and its arguments as
/// written) runs without asking and carries the SSH session; `%h` and `%p`
/// are the device's, each one argument. The record the header shows says
/// the command.
#[tokio::test]
async fn an_approved_command_carries_the_ssh_session() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let args_file = temp.path().join("relay.args");
    let options = format!("--args-file \"{}\"", args_file.display());
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&options)))]);
    let store = store(&workspace);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(&options)))
        .unwrap();
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    let manager = manager(&approvals);

    let (_id, mut events) = open(&manager, target).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    assert_eq!(server.logins(), 1);
    let ran: Vec<String> = fs::read_to_string(&args_file)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        ran,
        [
            "--args-file",
            &args_file.display().to_string(),
            "--note",
            DEVICE,
            "127.0.0.1",
            &server.port().to_string()
        ]
    );

    let record = SessionRecord::for_host(
        &workspace,
        &HostId::new("r1.yaml"),
        Transport::Ssh,
        "r1",
        "r1",
    )
    .unwrap();
    assert_eq!(
        record.proxy,
        Some(format!(
            "command {}",
            ProxyCommandSpec::parse(&command(&options)).unwrap()
        ))
    );
}

/// "Run once" runs it for the tab (its reconnects too) and keeps nothing;
/// "Always run" keeps it, and another tab then runs it without asking.
#[tokio::test]
async fn run_once_holds_for_the_tab_and_always_run_is_kept() {
    let server = TestSshServer::start().await;
    trust(&server);
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting("")))]);
    let store = store(&workspace);
    let id = HostId::new("r1.yaml");
    let approvals = Approvals::in_memory();
    let manager = manager(&approvals);

    let target = Profiles::new(&store, &workspace)
        .profile_target(&id)
        .unwrap();
    let (session, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(session, question.id, HostKeyDecision::TrustOnce)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    assert!(!approvals.proxy_command_approved(&key_of(&command(""))));
    manager.close(session).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    let mut events = manager.reconnect(session, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    let target = Profiles::new(&store, &workspace)
        .profile_target(&id)
        .unwrap();
    let (other, mut events) = open(&manager, target.clone()).await;
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(other, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    assert!(approvals.proxy_command_approved(&key_of(&command(""))));
    let (_third, mut third) = open(&manager, target).await;
    assert_eq!(next_state(&mut third).await, SessionState::Connected);

    // Taken back (#211): the tab it was said in asks at its next
    // connection.
    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept.take_back_all().taken, 1);
    manager.close(other).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    let mut events = manager.reconnect(other, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_host_key_question(&mut events).await;
}

/// Any change to an approved command (an argument, the program) asks
/// again.
#[tokio::test]
async fn a_changed_command_asks_again() {
    let server = TestSshServer::start().await;
    trust(&server);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command("")))
        .unwrap();
    let changed = "--note changed";
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(changed)))]);
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    let manager = manager(&approvals);
    let (id, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(
        question.proxy_command.as_ref().unwrap().args[..2],
        ["--note", "changed"]
    );
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    failure(&mut events).await;
    assert_eq!(server.logins(), 0);
}

/// One plain argument added anywhere to an approved command (as the smoke
/// test's `--again`) is another command: asked about, and never run on
/// Cancel.
#[tokio::test]
async fn one_added_argument_asks_again_and_never_runs_on_cancel() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let approved = format!("--pid-file \"{}\"", pid_file.display());
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(&approved)))
        .unwrap();
    let changed = format!("{approved} --linger");
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&changed)))]);
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    let manager = manager(&approvals);
    let (id, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    let asked = question.proxy_command.as_ref().unwrap();
    assert!(asked.args.iter().any(|arg| arg == "--linger"), "{asked:?}");
    assert!(
        !pid_file.exists(),
        "the changed command ran before the answer"
    );
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        proxy_failure(&failure(&mut events).await),
        ProxyFailure::CommandDenied
    );
    assert!(!pid_file.exists(), "the changed command ran on Cancel");
    assert_eq!(server.logins(), 0);
}

/// An approval covers the program's bytes, not only its path: a program
/// replaced at the same path after "Always run" asks again in a terminal,
/// and never runs where nobody is asked.
#[tokio::test]
async fn a_program_replaced_after_its_approval_asks_again_and_never_runs_unapproved() {
    let server = TestSshServer::start().await;
    trust(&server);
    let tools = TempDir::new().unwrap();
    let program = relay_copy(
        &tools
            .path()
            .join(format!("relay{}", std::env::consts::EXE_SUFFIX)),
    );
    let pid_file = tools.path().join("relay.pid");
    let text = format!(
        "\"{}\" --pid-file \"{}\" 127.0.0.1 %p",
        program.display(),
        pid_file.display()
    );
    let approvals = Approvals::in_memory();
    approvals.approve_proxy_command(key_of(&text)).unwrap();
    // Swapped: the same path, other bytes (still a program that runs).
    let mut bytes = fs::read(&program).unwrap();
    bytes.extend_from_slice(b"swapped");
    fs::write(&program, bytes).unwrap();
    assert!(!approvals.proxy_command_approved(&key_of(&text)));

    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        device_host(&server, &format!("proxy_command: '{text}'\n")),
    )]);
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();

    // Where nobody is asked: refused, nothing started.
    match FileConnection::open_unattended(target.clone(), known_hosts()).await {
        Err(ConnectError::HostKeyRefused(question)) => {
            let asked = question.proxy_command.expect("about the command");
            assert_eq!(asked.sha256, sha256_of(&program));
        }
        Err(other) => panic!("expected the command refused, got {other}"),
        Ok(_) => panic!("the replaced program was run"),
    }
    assert!(!pid_file.exists(), "the replaced program ran unattended");

    // In a terminal: asked again, with the new hash; Cancel runs nothing.
    let manager = manager(&approvals);
    let (id, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    let asked = question.proxy_command.clone().expect("about the command");
    assert_eq!(asked.program, program.display().to_string());
    assert_eq!(asked.sha256, sha256_of(&program));
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        proxy_failure(&failure(&mut events).await),
        ProxyFailure::CommandDenied
    );
    assert!(!pid_file.exists(), "the replaced program ran");
    assert_eq!(server.logins(), 0);
}

/// A program inside the workspace's folder (a shared repository, a share)
/// could be replaced by whoever writes the workspace: refused outright,
/// approved or not, before anything is asked or run.
#[tokio::test]
async fn a_program_inside_the_workspace_is_refused() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, ""))]);
    let program = relay_copy(
        &workspace
            .root()
            .join("tools")
            .join(format!("relay{}", std::env::consts::EXE_SUFFIX)),
    );
    let text = format!(
        "\"{}\" --pid-file \"{}\" 127.0.0.1 %p",
        program.display(),
        pid_file.display()
    );
    fs::write(
        workspace.root().join("r1.yaml"),
        device_host(&server, &format!("proxy_command: '{text}'\n")),
    )
    .unwrap();
    let workspace = Workspace::open(workspace.root()).unwrap();
    let approvals = Approvals::in_memory();
    approvals.approve_proxy_command(key_of(&text)).unwrap();
    let store = store(&workspace);
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();

    let manager = manager(&approvals);
    let (_id, mut events) = open(&manager, target).await;
    match proxy_failure(&failure(&mut events).await) {
        ProxyFailure::CommandRefused(reason) => {
            assert!(reason.contains("folder the workspace"), "{reason}")
        }
        other => panic!("expected the program refused, got {other:?}"),
    }
    assert!(!pid_file.exists(), "a program inside the workspace ran");
    assert_eq!(server.logins(), 0);
}

/// An argument naming a path inside the workspace (a script an approved
/// interpreter would run, which the workspace's writer could replace) is
/// refused, as such a program is, whether the file exists yet or not, and
/// also when named after a `=`.
#[tokio::test]
async fn a_workspace_file_named_in_an_argument_is_refused() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, ""))]);
    let script = workspace.root().join("scripts").join("relay.mjs");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "// relays\n").unwrap();
    let missing = workspace.root().join("later.mjs");
    for named in [
        format!("--note \"{}\"", script.display()),
        format!("\"--script={}\"", script.display()),
        format!("--note \"{}\"", missing.display()),
        // Glued to an option or a prefix.
        format!("\"-F{}\"", script.display()),
        format!("\"@{}\"", script.display()),
        format!("\"--config:{}\"", script.display()),
        format!("\"k=v,cfg={}\"", script.display()),
    ] {
        let options = format!("--pid-file \"{}\" {named}", pid_file.display());
        fs::write(
            workspace.root().join("r1.yaml"),
            device_host(&server, &setting(&options)),
        )
        .unwrap();
        let workspace = Workspace::open(workspace.root()).unwrap();
        let store = store(&workspace);
        let target = Profiles::new(&store, &workspace)
            .profile_target(&HostId::new("r1.yaml"))
            .unwrap();
        let manager = manager(&Approvals::in_memory());
        let (_id, mut events) = open(&manager, target).await;
        match proxy_failure(&failure(&mut events).await) {
            ProxyFailure::CommandRefused(reason) => {
                assert!(reason.contains("names a path inside"), "{named}: {reason}")
            }
            other => panic!("expected the argument refused, got {other:?}"),
        }
    }
    assert!(!pid_file.exists(), "a command naming a workspace file ran");
    assert_eq!(server.logins(), 0);
}

/// A program or an argument on a network share or a device path is
/// refused from the text alone, when the workspace is read: nothing asks
/// the server named (which would send it this user's Windows login), so
/// a host that does not exist costs no lookup. The host is not loaded,
/// so it never connects without its command either. A relative path is
/// refused the same way, asking for an absolute one; a URL is not a path.
#[test]
fn network_and_relative_paths_are_refused_from_the_text() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("paths");
    fs::create_dir_all(&root).unwrap();
    let share = "enodix-no-such-host.invalid";
    let refused = [
        (
            "program.yaml",
            format!(r"\\{share}\tools\relay.exe %h %p"),
            "never opened",
        ),
        (
            "slashes.yaml",
            format!("//{share}/tools/relay %h %p"),
            "never opened",
        ),
        (
            "argument.yaml",
            format!(r"ssh -F \\{share}\cfg\ssh_config -W %h:%p bastion"),
            "never opened",
        ),
        (
            "glued.yaml",
            format!(r"ssh -F\\?\UNC\{share}\cfg\x -W %h:%p bastion"),
            "never opened",
        ),
        (
            "relative.yaml",
            "ssh -FDocuments/ws/ssh_config -W %h:%p bastion".into(),
            "absolute path",
        ),
        (
            "home.yaml",
            "ssh -F~/Documents/ws/ssh_config -W %h:%p bastion".into(),
            "absolute path",
        ),
    ];
    for (file, command, _) in &refused {
        fs::write(
            root.join(file),
            format!("address: 10.0.0.1\nproxy_command: '{command}'\n"),
        )
        .unwrap();
    }
    fs::write(
        root.join("fine.yaml"),
        "address: 10.0.0.1\nproxy_command: 'relay https://proxy.example/x -W [%h]:%p -J a,b user@bastion proxy:1080 TCP:%h:%p portNumber=%p'\n",
    )
    .unwrap();

    let started = std::time::Instant::now();
    let workspace = Workspace::open(&root).unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(|problem| format!("{problem:?}"))
        .collect();
    assert_eq!(problems.len(), refused.len(), "{problems:?}");
    for (file, _, reason) in &refused {
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains(file) && problem.contains(reason)),
            "{file}: {problems:?}"
        );
        assert!(workspace.resolve_host(&HostId::new(*file)).is_none());
    }
    assert!(workspace
        .resolve_host(&HostId::new("fine.yaml"))
        .unwrap()
        .settings
        .proxy_command
        .is_some());
}

/// A proxy command is plain ASCII (#344), as a remote forward's host: an
/// invisible (U+200B), bidirectional (U+202E) or look-alike character in
/// the program or an argument is refused when the workspace is read, and
/// the refusal names it by its code point, never showing it as it is (a
/// U+202E would reorder the text around it). The host is not loaded, so
/// no approval card ever shows such a command.
#[test]
fn invisible_and_bidirectional_characters_in_a_proxy_command_are_refused() {
    let refused = [
        ("rlo.yaml", "ssh -W %h:%p bastion\u{202E}exe.lim", "U+202E"),
        ("zero-width.yaml", "ss\u{200B}h -W %h:%p bastion", "U+200B"),
        ("space.yaml", "ssh -W %h:%p\u{00A0}bastion", "U+00A0"),
        (
            "isolate.yaml",
            "ssh -W %h:%p \"\u{2066}bastion\u{2069}\"",
            "U+2066",
        ),
        ("look-alike.yaml", "ssh -W %h:%p b\u{0430}stion", "U+0430"),
    ];
    for (_, command, code) in &refused {
        let error = ProxyCommandSpec::parse(command).unwrap_err();
        assert!(error.contains(code), "{error}");
        assert!(error.contains("plain ASCII"), "{error}");
        let hidden = command.chars().find(|c| !c.is_ascii()).unwrap();
        if !hidden.is_alphanumeric() {
            assert!(!error.contains(hidden), "{error:?}");
        }
    }
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("unicode");
    fs::create_dir_all(&root).unwrap();
    for (file, command, _) in &refused {
        fs::write(
            root.join(file),
            format!("address: 10.0.0.1\nproxy_command: '{command}'\n"),
        )
        .unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(|problem| format!("{problem:?}"))
        .collect();
    assert_eq!(problems.len(), refused.len(), "{problems:?}");
    for (file, _, code) in &refused {
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains(file) && problem.contains(code)),
            "{file}: {problems:?}"
        );
        assert!(workspace.resolve_host(&HostId::new(*file)).is_none());
    }
}

/// A workspace whose `log_folder` is on a share (`\\server\share`) never
/// makes the app look at it while checking a command against the
/// workspace's folders: looking would send this user's Windows login to
/// the server the workspace's writer named. The share here does not
/// exist, so a look would take seconds; the host opens at once. A busy
/// machine can take a second too (#255), but not each time: then it is tried
/// with another share (Windows remembers for a while that one is not there).
#[tokio::test]
async fn a_log_folder_on_a_share_is_never_looked_at() {
    let mut took = Vec::new();
    for share in ["one", "two", "three", "four"] {
        took.push(opened_with_logs_on(&format!(r"\\{share}.example.invalid\s")).await);
        if took.last() < Some(&Duration::from_secs(1)) {
            return;
        }
    }
    panic!("took {took:?}");
}

/// How long a host with a proxy command takes to open in a workspace that
/// suggests to log to `share`.
async fn opened_with_logs_on(share: &str) -> Duration {
    let server = TestSshServer::start().await;
    trust(&server);
    let (_temp, workspace) = workspace(&[
        ("_workspace.yaml", format!("log_folder: '{share}'\n")),
        ("r1.yaml", device_host(&server, &setting(""))),
    ]);
    assert_eq!(workspace.suggested_log_folder().as_deref(), Some(share));
    let store = store(&workspace);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command("")))
        .unwrap();
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    let manager = manager(&approvals);

    let started = std::time::Instant::now();
    let (_id, mut events) = open(&manager, target).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let took = started.elapsed();
    assert_eq!(server.logins(), 1);
    took
}

/// The command starts in a folder of its own (the home folder; on Windows
/// the temporary one if home is in the workspace), never the app's current
/// folder, which may be the workspace: what it loads by a relative name is
/// never the workspace's.
#[tokio::test]
async fn the_command_starts_outside_the_apps_folder() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let cwd_file = temp.path().join("relay.cwd");
    let options = format!("--cwd-file \"{}\"", cwd_file.display());
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&options)))]);
    let store = store(&workspace);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(&options)))
        .unwrap();
    let target = Profiles::new(&store, &workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    let manager = manager(&approvals);
    let (_id, mut events) = open(&manager, target).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    let started_in = fs::canonicalize(fs::read_to_string(&cwd_file).unwrap().trim()).unwrap();
    assert_ne!(
        started_in,
        fs::canonicalize(std::env::current_dir().unwrap()).unwrap()
    );
    assert!(!started_in.starts_with(fs::canonicalize(workspace.root()).unwrap()));
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .and_then(|home| fs::canonicalize(home).ok());
    let temporary = fs::canonicalize(std::env::temp_dir()).ok();
    assert!(
        Some(&started_in) == home.as_ref() || Some(&started_in) == temporary.as_ref(),
        "started in {}",
        started_in.display()
    );
}

/// A file outside the workspace that an argument names (a script) is part
/// of the approval: changed after "Always run", the command asks again,
/// and runs nothing where nobody is asked.
#[tokio::test]
async fn a_changed_file_named_in_an_argument_asks_again() {
    let server = TestSshServer::start().await;
    trust(&server);
    let outside = TempDir::new().unwrap();
    let script = outside.path().join("relay.mjs");
    fs::write(&script, "// relays\n").unwrap();
    let options = format!("--note \"{}\"", script.display());
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting(&options)))]);
    let store = store(&workspace);
    let id = HostId::new("r1.yaml");
    let approvals = Approvals::in_memory();
    let manager = manager(&approvals);

    let target = Profiles::new(&store, &workspace)
        .profile_target(&id)
        .unwrap();
    let (session, mut events) = open(&manager, target.clone()).await;
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(session, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    // Approved: the next tab runs it without asking.
    let (_again, mut events) = open(&manager, target.clone()).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    fs::write(&script, "// relays, and something else\n").unwrap();
    match FileConnection::open_unattended(target.clone(), known_hosts()).await {
        Err(ConnectError::HostKeyRefused(question)) => {
            assert!(question.proxy_command.is_some(), "{question:?}")
        }
        Err(other) => panic!("expected the command refused, got {other}"),
        Ok(_) => panic!("the command ran with a changed script"),
    }
    let (other, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    assert!(question.proxy_command.is_some());
    manager
        .decide_host_key_question(other, question.id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        proxy_failure(&failure(&mut events).await),
        ProxyFailure::CommandDenied
    );
    assert_eq!(server.logins(), 2);
}

/// A command that fails says why: its exit and what it wrote to its
/// standard error, in the session's error.
#[tokio::test]
async fn a_failing_command_says_its_standard_error() {
    let server = TestSshServer::start().await;
    trust(&server);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command("--fail 7")))
        .unwrap();
    let mut target = support::target_at(DEVICE, server.port());
    target.proxy = Some(Proxy::command(
        ProxyCommandSpec::parse(&command("--fail 7")).unwrap(),
    ));
    let manager = manager(&approvals);
    let (_id, mut events) = open(&manager, target).await;
    let error = failure(&mut events).await;
    match proxy_failure(&error) {
        ProxyFailure::CommandFailed { status, stderr } => {
            assert_eq!(status, "exit code 7");
            assert!(
                stderr.contains(&format!(
                    "relay: cannot reach 127.0.0.1 port {}: told to fail",
                    server.port()
                )),
                "{stderr}"
            );
        }
        other => panic!("expected the command's failure, got {other:?}"),
    }
    assert!(error.to_string().contains("told to fail"), "{error}");
    assert_eq!(server.logins(), 0);

    // A program that is not there says so, and nothing runs.
    let missing = Approvals::in_memory();
    let mut target = support::target_at(DEVICE, server.port());
    target.proxy = Some(Proxy::command(
        ProxyCommandSpec::parse("enodix-no-such-program-here %h %p").unwrap(),
    ));
    let elsewhere = self::manager(&missing);
    let (_id, mut events) = open(&elsewhere, target).await;
    match proxy_failure(&failure(&mut events).await) {
        ProxyFailure::CommandNotStarted(reason) => {
            assert!(reason.contains("not found on the PATH"), "{reason}")
        }
        other => panic!("expected the program not found, got {other:?}"),
    }
}

/// Closing the session ends the command, even one that would stay: no
/// process is left behind.
#[tokio::test]
async fn the_command_ends_with_the_session() {
    let server = TestSshServer::start().await;
    trust(&server);
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let options = format!("--linger --pid-file \"{}\"", pid_file.display());
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(&options)))
        .unwrap();
    let mut target = support::target_at(DEVICE, server.port());
    target.proxy = Some(Proxy::command(
        ProxyCommandSpec::parse(&command(&options)).unwrap(),
    ));
    let manager = manager(&approvals);
    let (id, mut events) = open(&manager, target).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    let pid = pid_in(&pid_file);
    assert!(running(pid));

    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    assert_eq!(
        wait_gone(&[pid], WAIT),
        Vec::<u32>::new(),
        "the relay outlived its session"
    );
}

/// A device connected to again without the group exchange (#130): the
/// command that carried the first connection is ended, even one that would
/// stay, and running it once is asked about once.
#[tokio::test]
async fn connecting_again_for_a_small_group_ends_the_first_command_and_asks_once() {
    let server = TestSshServer::start_with_algorithms(russh::Preferred {
        kex: vec![russh::kex::DH_GEX_SHA256, russh::kex::DH_G14_SHA256].into(),
        ..russh::Preferred::default()
    })
    .await;
    server
        .quirks()
        .send_group(russh::kex::dh::groups::DH_GROUP1);
    trust(&server);
    let mut target = support::target_at(DEVICE, server.port());
    target.proxy = Some(Proxy::command(
        ProxyCommandSpec::parse(&command("--linger")).unwrap(),
    ));
    let manager = manager(&Approvals::in_memory());
    let (id, mut events) = open(&manager, target).await;
    let question = next_host_key_question(&mut events).await;
    assert!(question.proxy_command.is_some());
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();

    // Another question would end this.
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    assert_eq!(server.connections(), 2);
    let ended = tokio::time::timeout(WAIT, async {
        while server.connections_alive() != 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    assert!(ended.await.is_ok(), "{}", server.connections_alive());
}

/// A command whose device never answers is ended at the connect timeout.
#[tokio::test]
async fn the_command_ends_at_the_connect_timeout() {
    let silent = support::SilentServer::start().await;
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let options = format!("--pid-file \"{}\"", pid_file.display());
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(&options)))
        .unwrap();
    let mut target = support::target_at(DEVICE, silent.port());
    target.connect_timeout = Duration::from_secs(2);
    target.proxy = Some(Proxy::command(
        ProxyCommandSpec::parse(&command(&options)).unwrap(),
    ));
    let manager = manager(&approvals);
    let (_id, mut events) = open(&manager, target).await;
    let error = failure(&mut events).await;
    assert!(matches!(error, OpenError::TimedOut { .. }), "{error:?}");
    let pid = pid_in(&pid_file);
    assert_eq!(
        wait_gone(&[pid], WAIT),
        Vec::<u32>::new(),
        "the relay outlived the timeout"
    );
}

/// A script's tunnel to a host behind an approved command alone goes
/// through it; the export says the command, so the bridge never connects
/// directly.
#[tokio::test]
async fn a_tunnel_goes_through_an_approved_command() {
    let server = TestSshServer::start().await;
    trust(&server);
    let (_temp, workspace) = workspace(&[("r1.yaml", device_host(&server, &setting("")))]);
    let store = store(&workspace);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command("")))
        .unwrap();
    let plan = tunnel::plan(
        &workspace,
        &Profiles::new(&store, &workspace).with_approvals(approvals),
        &known_hosts(),
        &[HostId::new("r1.yaml")],
        &[],
    );
    let tunnels = Tunnels::open(plan, known_hosts(), TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    let port = match &tunnels.status()[0].state {
        TunnelState::Listening { port, .. } => *port,
        TunnelState::Refused { reason } => panic!("refused: {reason}"),
    };
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut banner = [0u8; 8];
    tokio::time::timeout(WAIT, socket.read_exact(&mut banner))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&banner, b"SSH-2.0-");

    let exported = enodix_core::inventory::export(
        &workspace,
        &enodix_core::inventory::Limit::Hosts(vec!["r1.yaml".into()]),
    )
    .unwrap();
    assert!(exported.hosts[0]
        .proxy
        .as_deref()
        .is_some_and(|proxy| proxy.starts_with("command ")));
}

/// A script's tunnel to `service`, through the relay run with `options`: a
/// connection to it, and what the tunnels say. The tunnels end when dropped.
async fn through_the_relay(
    service: &TcpService,
    options: &str,
    tunnel: TunnelOptions,
) -> (Tunnels, TcpStream, Arc<Mutex<Vec<TunnelEvent>>>) {
    // A host is only tunnelled to if its key is trusted: any will do, as
    // the service speaks no SSH.
    let key = TestSshServer::start().await;
    known_hosts()
        .remember(DEVICE, service.port(), key.host_key())
        .unwrap();
    let host = format!(
        "address: {DEVICE}\nport: {}\ncredential_profile: lab\n{}",
        service.port(),
        setting(options)
    );
    let (_temp, workspace) = workspace(&[("r1.yaml", host)]);
    let store = store(&workspace);
    let approvals = Approvals::in_memory();
    approvals
        .approve_proxy_command(key_of(&command(options)))
        .unwrap();
    let plan = tunnel::plan(
        &workspace,
        &Profiles::new(&store, &workspace).with_approvals(approvals),
        &known_hosts(),
        &[HostId::new("r1.yaml")],
        &[],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let said = events.clone();
    let tunnels = Tunnels::open(plan, known_hosts(), tunnel, move |event| {
        said.lock().unwrap().push(event)
    })
    .await
    .unwrap();
    let port = match &tunnels.status()[0].state {
        TunnelState::Listening { port, .. } => *port,
        TunnelState::Refused { reason } => panic!("refused: {reason}"),
    };
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    (tunnels, socket, events)
}

/// All that `socket` still gets, and how it ends.
async fn the_rest(socket: &mut TcpStream) -> (usize, std::io::Result<()>) {
    let mut rest = Vec::new();
    let end = tokio::time::timeout(WAIT, socket.read_to_end(&mut rest))
        .await
        .expect("the connection stayed open");
    (rest.len(), end.map(|_| ()))
}

/// A program that ends its sending half first gets the whole answer, and
/// an ordinary end after it (#613).
#[tokio::test]
async fn an_answer_through_a_command_is_whole_though_the_program_ended_its_half() {
    const SENT: usize = 300_000;
    let service = TcpService::answer(SENT).await;
    let (_tunnels, mut socket, events) =
        through_the_relay(&service, "", TunnelOptions::default()).await;
    socket.write_all(b"the request").await.unwrap();
    socket.shutdown().await.unwrap();
    let (got, end) = the_rest(&mut socket).await;
    assert_eq!(got, SENT);
    end.unwrap();
    assert_eq!(*events.lock().unwrap(), []);
}

/// A command that fails while it carries a connection cuts it off: the
/// program sees a reset, and the tunnel says how the command ended (#613).
#[tokio::test]
async fn a_command_that_fails_midway_does_not_look_like_the_end() {
    let service = TcpService::file(1000).await;
    let (_tunnels, mut socket, events) =
        through_the_relay(&service, "--end 255", TunnelOptions::default()).await;
    let (_, end) = the_rest(&mut socket).await;
    assert_eq!(
        end.expect_err("an ordinary end").kind(),
        std::io::ErrorKind::ConnectionReset
    );
    let until = std::time::Instant::now() + WAIT;
    while events.lock().unwrap().is_empty() && std::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let events = events.lock().unwrap();
    assert!(
        matches!(&events[..], [TunnelEvent::Failed { reason, .. }]
            if reason.contains("exit code 255: relay: connection closed by remote host")),
        "{events:?}"
    );
}

/// A command that goes on once the program and the device have ended is
/// ended all the same, a while later (#613).
#[tokio::test]
async fn a_command_that_ignores_the_end_of_its_input_is_not_left_behind() {
    let service = TcpService::echo("hello").await;
    let temp = TempDir::new().unwrap();
    let pid_file = temp.path().join("relay.pid");
    let options = format!("--linger --pid-file \"{}\"", pid_file.display());
    let tunnel = TunnelOptions {
        last_answer: Duration::from_secs(1),
        ..TunnelOptions::default()
    };
    let (_tunnels, mut socket, _events) = through_the_relay(&service, &options, tunnel).await;
    let mut hello = [0u8; 6];
    tokio::time::timeout(WAIT, socket.read_exact(&mut hello))
        .await
        .unwrap()
        .unwrap();
    let pid = pid_in(&pid_file);
    assert!(running(pid));
    drop(socket);
    // Not by a wait that holds up the runtime: the tunnel runs on it.
    let until = std::time::Instant::now() + WAIT;
    while running(pid) {
        assert!(
            std::time::Instant::now() < until,
            "the relay outlived its connection"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A proxy command added in front of a host whose stored password went
/// there directly, or changed, waits for the user's yes (#93) before
/// anything is sent or run.
#[test]
fn a_changed_command_before_a_saved_password_asks_first() {
    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        format!("address: {DEVICE}\ncredential_profile: lab\n"),
    )]);
    let store = store(&workspace);
    let places = LoginPlaces::in_memory();
    let id = HostId::new("r1.yaml");
    Profiles::new(&store, &workspace)
        .with_places(places.clone())
        .profile_target(&id)
        .unwrap();
    for options in ["", "--note other"] {
        fs::write(
            workspace.root().join("r1.yaml"),
            format!(
                "address: {DEVICE}\ncredential_profile: lab\n{}",
                setting(options)
            ),
        )
        .unwrap();
        let workspace = Workspace::open(workspace.root()).unwrap();
        let profiles = Profiles::new(&store, &workspace).with_places(places.clone());
        let changes = match profiles.profile_target(&id).unwrap_err() {
            ProfileError::AddressChanged(changes) => changes.changes,
            other => panic!("expected the change asked about, got {other}"),
        };
        let said = changes[0].to_string();
        assert!(said.contains("through the proxy command"), "{said}");
        profiles.accept_address(&id, &changes).unwrap();
        profiles.profile_target(&id).unwrap();
    }
}

/// A quick connection never runs a proxy command, even its jump host's.
#[test]
fn a_quick_connection_never_runs_a_command() {
    let (_temp, workspace) = workspace(&[(
        "bastion.yaml",
        format!(
            "address: {DEVICE}\ncredential_profile: lab\n{}",
            setting("")
        ),
    )]);
    let store = store(&workspace);
    let profiles = Profiles::new(&store, &workspace);
    let refused = quick_ssh_target(
        Some(&profiles),
        QuickSsh {
            host: "10.0.0.1".into(),
            port: 22,
            username: USERNAME.into(),
            login: QuickLogin::Password(PASSWORD.into()),
            jump_host: Some(HostId::new("bastion.yaml")),
            legacy_crypto: false,
            terminal_type: Default::default(),
        },
    )
    .unwrap_err();
    assert!(refused.to_string().contains("never runs"), "{refused}");
}

/// The setting is split into arguments here, never by a shell: what a
/// shell would treat specially is refused when the workspace is read and
/// when the editor saves; `proxy` and `proxy_command` are never set
/// together; the nearer of the two counts.
#[test]
fn shell_metacharacters_are_refused_and_the_nearer_setting_counts() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("bad");
    fs::create_dir_all(&root).unwrap();
    for (index, bad) in [
        "nc %h %p | tee /tmp/x",
        "nc %h %p; calc",
        "nc $(whoami) %p",
        "nc %h %p > out",
        "nc %h %p & calc",
        "cmd /c nc %h ^& calc",
        "nc %USERPROFILE% %p",
        "bin/nc %h %p",
    ]
    .iter()
    .enumerate()
    {
        fs::write(
            root.join(format!("r{index}.yaml")),
            format!("address: 10.0.0.1\nproxy_command: '{bad}'\n"),
        )
        .unwrap();
    }
    fs::write(
        root.join("both.yaml"),
        "address: 10.0.0.1\nproxy: socks5://127.0.0.1:1080\nproxy_command: nc %h %p\n",
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(|problem| format!("{problem:?}"))
        .collect();
    assert_eq!(problems.len(), 9, "{problems:?}");
    assert!(
        problems.iter().all(|p| p.contains("proxy_command")),
        "{problems:?}"
    );

    let (_temp, mut workspace) = workspace_with_folder();
    let id = HostId::new("Site/r1.yaml");
    // The host's own command wins over its folder's proxy...
    let resolved = workspace.resolve_host(&id).unwrap();
    assert!(resolved.settings.proxy.is_none());
    assert_eq!(
        resolved.proxy_route().unwrap().to_string(),
        "command nc %h %p"
    );
    // ... and its own `proxy: off` over its folder's command.
    let other = workspace
        .resolve_host(&HostId::new("Jump/r2.yaml"))
        .unwrap();
    assert!(other.proxy_route().is_none());

    let mut host = workspace.host(&id).unwrap().clone();
    host.settings.proxy_command = Some("nc %h %p && calc".into());
    let refused = workspace.write_host(&host).unwrap_err();
    assert!(refused.to_string().contains("shell"), "{refused}");
    host.settings.proxy_command = Some("nc %h %p".into());
    host.settings.proxy = Some("socks5://127.0.0.1:1080".into());
    let refused = workspace.write_host(&host).unwrap_err();
    assert!(
        refused.to_string().contains("not set together"),
        "{refused}"
    );
    host.settings.proxy = None;
    host.settings.proxy_command = Some(" ssh -W %h:%p bastion ".into());
    workspace.write_host(&host).unwrap();
    let text = fs::read_to_string(workspace.root().join("Site/r1.yaml")).unwrap();
    assert!(
        text.contains("proxy_command: ssh -W %h:%p bastion\n"),
        "{text}"
    );
}

/// A folder with a proxy and a host with its own command; a folder with a
/// command and a host with `proxy: off`.
fn workspace_with_folder() -> (TempDir, Workspace) {
    workspace(&[
        (
            "Site/_folder.yaml",
            "proxy: socks5://127.0.0.1:1080\n".into(),
        ),
        (
            "Site/r1.yaml",
            "address: 10.0.0.1\nproxy_command: nc %h %p\n".into(),
        ),
        ("Jump/_folder.yaml", "proxy_command: nc %h %p\n".into()),
        ("Jump/r2.yaml", "address: 10.0.0.2\nproxy: off\n".into()),
    ])
}
