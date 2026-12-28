//! The system ssh tab through jump hosts (#129): the app connects the jump
//! hosts with its own SSH library (each hop's key checked against the
//! app's list, its own login asked or taken from its profile), and the
//! client goes through a tunnel the app opens: a loopback port that takes
//! one connection, carried from the last jump host to the device. The
//! client checks the device's key there, not the loopback address's.
//!
//! The jump hosts and devices are in-process test servers. Where a real
//! `ssh` is installed, it fetches the device's key and logs in through the
//! tunnel; it never uses the user's agent (its variable points nowhere)
//! or keys (its one identity is a file that does not exist). On Unix a
//! stand-in client shows the port it was given, so that the tunnel itself
//! is tried.

mod support;

use std::time::Duration;

use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::known_hosts::{HostKey, KnownHosts, FILE_NAME};
use enodix_core::session::{
    system_ssh_target, ClientAlgorithms, CloseReason, HostKeyDecision, JumpHost, OpenError,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth,
    SystemSshHost, SystemSshJumps, SystemSshTarget, TerminalSize, SYSTEM_SSH_PROGRAM,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{
    closed_port, next_host_key_question, next_prompt, next_state, output_until_closed,
    TestSshServer, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize {
    cols: 400,
    rows: 50,
};

/// The jump host `bastion`, logging in with the test servers' password.
fn bastion_at(server: &TestSshServer) -> JumpHost {
    JumpHost {
        name: "bastion".into(),
        host: "127.0.0.1".into(),
        port: server.port(),
        username: USERNAME.into(),
        auth: SshAuth::Password(PASSWORD.into()),
        legacy_crypto: false,
        connect_timeout: Duration::from_secs(10),
        owner: None,
    }
}

/// The device at `port` on the loopback address, behind `jump_hosts`.
fn device_behind(port: u16, jump_hosts: Vec<JumpHost>) -> SystemSshHost {
    SystemSshHost {
        host: "127.0.0.1".into(),
        port,
        username: Some(USERNAME.into()),
        identity_file: None,
        agent_key: None,
        jumps: Some(SystemSshJumps {
            jump_hosts,
            connect_timeout: Duration::from_secs(5),
            proxy: None,
        }),
    }
}

/// A client program that is not there: whatever runs it fails.
fn no_client(folder: &TempDir) -> String {
    folder
        .path()
        .join("no-such-ssh")
        .to_string_lossy()
        .into_owned()
}

/// Opens the system ssh tab for `target` and waits for it to start.
async fn open(
    known_hosts: KnownHosts,
    target: SystemSshTarget,
) -> (SessionManager, SessionId, SessionEvents) {
    let manager = SessionManager::new(known_hosts);
    let (id, mut events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (manager, id, events)
}

/// Known hosts that trust `servers`' keys and nothing else.
fn trusting(servers: &[&TestSshServer]) -> KnownHosts {
    let known_hosts = KnownHosts::in_memory();
    for server in servers {
        known_hosts
            .remember("127.0.0.1", server.port(), server.host_key())
            .unwrap();
    }
    known_hosts
}

/// Waits until `check` holds, for up to ten seconds.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A jump host whose key the app has revoked is refused before anything
/// goes through it, and no client is started.
#[tokio::test]
async fn a_revoked_jump_host_is_refused_before_any_client_runs() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    std::fs::write(
        data.path().join(FILE_NAME),
        format!("@revoked * {}\n", bastion.host_key().to_openssh().unwrap()),
    )
    .unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let target = system_ssh_target(
        Some(&no_client(&data)),
        &device_behind(device.port(), vec![bastion_at(&bastion)]),
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let (_manager, _id, mut events) = open(known_hosts, target).await;
    let (output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
    match &reason {
        CloseReason::Failed(OpenError::JumpHost { name, error }) => {
            assert_eq!(name, "bastion");
            assert!(error.to_string().contains("revoked"), "{error}");
        }
        other => panic!("expected the jump host refused, got {other:?}"),
    }
    assert!(output.is_empty());
    assert_eq!(bastion.logins(), 0);
    assert_eq!(bastion.forwarded(), 0);
    assert_eq!(device.connections(), 0);
}

/// A jump host the app has no key for is asked about over the tab, as for
/// an SSH session through it; no is no, and nothing goes through it.
#[tokio::test]
async fn a_new_jump_host_key_is_asked_about_and_a_no_ends_the_tab() {
    let bastion = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_memory();
    let target = system_ssh_target(
        Some(&no_client(&folder)),
        &device_behind(closed_port().await, vec![bastion_at(&bastion)]),
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let (manager, id, mut events) = open(known_hosts.clone(), target).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.port, bastion.port());
    assert_eq!(question.key, HostKey::of(bastion.host_key()));
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
    assert!(
        matches!(
            &reason,
            CloseReason::Failed(OpenError::JumpHost { name, error })
                if name == "bastion" && **error == OpenError::HostKeyNotTrusted
        ),
        "{reason:?}"
    );
    assert!(known_hosts
        .trusted("127.0.0.1", bastion.port())
        .unwrap()
        .is_empty());
    assert_eq!(bastion.forwarded(), 0);
}

/// A workspace host behind a jump host without a profile: the tab asks for
/// the jump host's login (through `Profiles::system_ssh_host`), logs in to
/// it, and a device the jump host cannot reach ends the tab saying so
/// before the client starts.
#[tokio::test]
async fn the_jump_hosts_login_is_asked_and_a_device_it_cannot_reach_ends_the_tab() {
    let bastion = TestSshServer::start().await;
    let device_port = closed_port().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("bastion.yaml"),
        format!("address: 127.0.0.1\nport: {}\n", bastion.port()),
    )
    .unwrap();
    std::fs::write(
        root.join("old.yaml"),
        format!("address: 127.0.0.1\nport: {device_port}\njump_host: bastion.yaml\n"),
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let store = MemoryStore::new();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("old.yaml"))
        .unwrap();
    let target = system_ssh_target(
        Some(&no_client(&temp)),
        &host,
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let (manager, id, mut events) = open(trusting(&[&bastion]), target).await;
    let prompt = next_prompt(&mut events).await;
    assert_eq!(prompt.name, "Jump host bastion.yaml");
    manager
        .answer(id, vec![USERNAME.into(), PASSWORD.into()])
        .unwrap();
    let (output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
    match &reason {
        CloseReason::Failed(error) => {
            let message = error.to_string();
            assert!(message.contains("bastion.yaml"), "{message}");
            assert!(message.contains("could not reach"), "{message}");
        }
        other => panic!("expected the device unreachable, got {other:?}"),
    }
    assert!(output.is_empty());
    assert_eq!(bastion.logins(), 1);
}

/// The jump host's password goes with a lock of the vault, as other sessions'
/// do: the tab's reconnect asks for it.
#[tokio::test]
async fn a_lock_drops_the_jump_hosts_login_and_a_reconnect_asks_for_it() {
    let bastion = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    let target = system_ssh_target(
        Some(&no_client(&folder)),
        &device_behind(closed_port().await, vec![bastion_at(&bastion)]),
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let (manager, id, mut events) = open(trusting(&[&bastion]), target).await;
    output_until_closed(&mut events, Duration::from_secs(20)).await;
    assert_eq!(bastion.logins(), 1);

    assert_eq!(manager.forget_logins(), 1);
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let prompt = next_prompt(&mut events).await;
    assert_eq!(prompt.name, "Jump host bastion");
    assert_eq!(bastion.logins(), 1);
}

/// An installed client, or `None` (the test then says it is skipped). The
/// client must run, too: one that is there but fails `ssh -V` is skipped.
fn installed_client() -> Option<String> {
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|folder| folder.join("ssh").is_file() || folder.join("ssh.exe").is_file())
    });
    let windows = std::path::Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
    let program = if on_path {
        SYSTEM_SSH_PROGRAM.to_owned()
    } else if cfg!(windows) && windows.is_file() {
        windows.to_string_lossy().into_owned()
    } else {
        return None;
    };
    let runs = std::process::Command::new(&program)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    runs.then_some(program)
}

/// The installed client for the device behind the bastion: no agent (its
/// variable points nowhere) and no key of the user's (its one identity is
/// a file that does not exist).
fn real_target(
    program: &str,
    keys: &TempDir,
    device: &TestSshServer,
    bastion: &TestSshServer,
) -> SystemSshTarget {
    system_ssh_target(
        Some(program),
        &SystemSshHost {
            identity_file: Some(keys.path().join("no_such_key")),
            agent_key: None,
            ..device_behind(device.port(), vec![bastion_at(bastion)])
        },
        vec![(
            "SSH_AUTH_SOCK".into(),
            keys.path().join("no-agent").to_string_lossy().into_owned(),
        )],
        &ClientAlgorithms::default(),
    )
}

/// Collects the output until it contains `text`, answering the pseudo
/// terminal's cursor query (Windows' ConPTY asks once and waits).
async fn output_containing(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    text: &str,
) -> String {
    const QUERY: &[u8] = b"\x1b[6n";
    let mut received = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(30), async {
        while !String::from_utf8_lossy(&received).contains(text) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    for _ in bytes.windows(QUERY.len()).filter(|part| *part == QUERY) {
                        manager.write(id, b"\x1b[1;1R".to_vec()).unwrap();
                    }
                    received.extend_from_slice(&bytes);
                }
                Some(SessionEvent::State(SessionState::Closed(reason))) => {
                    panic!(
                        "closed ({reason:?}) before {text:?}: {:?}",
                        String::from_utf8_lossy(&received)
                    )
                }
                Some(_) => {}
                None => panic!("the session's events ended"),
            }
        }
    })
    .await;
    let output = String::from_utf8_lossy(&received).into_owned();
    assert!(found.is_ok(), "no {text:?} in {output:?}");
    output
}

/// The app has no key for the device: the installed client fetches it
/// through its own connection over the jump host, and the card asks about
/// the device's key (not the loopback port's). No: the session's client is
/// never started, and the jump host's connection ends with the tab.
#[tokio::test]
async fn the_installed_client_fetches_the_devices_key_through_the_jump_host() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client that runs (ssh -V)");
        return;
    };
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let keys = TempDir::new().unwrap();
    let known_hosts = trusting(&[&bastion]);
    let (manager, id, mut events) = open(
        known_hosts.clone(),
        real_target(&program, &keys, &device, &bastion),
    )
    .await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.host, "127.0.0.1");
    assert_eq!(question.port, device.port());
    assert_eq!(question.key, HostKey::of(device.host_key()));
    assert_eq!(bastion.forwarded(), 1);
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
    assert_eq!(reason, CloseReason::Failed(OpenError::HostKeyNotTrusted));
    assert!(known_hosts
        .trusted("127.0.0.1", device.port())
        .unwrap()
        .is_empty());
    assert_eq!(device.logins(), 0);
    eventually("the jump host's connection closed", || {
        bastion.connections_alive() == 0
    })
    .await;
}

/// The app trusts the device's key: the installed client goes through the
/// tunnel, accepts that key (looked up as the device's), and logs in to
/// the device with the password typed in the terminal. Closing the tab
/// ends the device's connection and the jump host's.
#[tokio::test]
async fn the_installed_client_logs_in_through_the_jump_host() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client that runs (ssh -V)");
        return;
    };
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let keys = TempDir::new().unwrap();
    let (manager, id, mut events) = open(
        trusting(&[&bastion, &device]),
        real_target(&program, &keys, &device, &bastion),
    )
    .await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let asked = output_containing(&manager, id, &mut events, "assword").await;
    assert!(!asked.contains("Host key verification failed"), "{asked}");
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    output_containing(&manager, id, &mut events, &String::from_utf8_lossy(PROMPT)).await;
    assert_eq!(device.logins(), 1);
    // Nothing fetched: the one connection through the jump host.
    assert_eq!(bastion.forwarded(), 1);

    manager.close(id).unwrap();
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
    assert_eq!(reason, CloseReason::ClosedLocally);
    eventually("the device's connection closed", || {
        device.connections_alive() == 0
    })
    .await;
    eventually("the jump host's connection closed", || {
        bastion.connections_alive() == 0
    })
    .await;
}

/// The device presents a key other than the one the app trusts for it:
/// through the tunnel too, the installed client refuses it before any
/// login.
#[tokio::test]
async fn the_installed_client_refuses_another_device_key_through_the_jump_host() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client that runs (ssh -V)");
        return;
    };
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let keys = TempDir::new().unwrap();
    let known_hosts = trusting(&[&bastion]);
    let wrong =
        russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    known_hosts
        .remember("127.0.0.1", device.port(), wrong.public_key())
        .unwrap();
    let (manager, id, mut events) =
        open(known_hosts, real_target(&program, &keys, &device, &bastion)).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let output = output_containing(&manager, id, &mut events, "Host key verification failed").await;
    assert!(!output.contains("assword"), "{output}");
    assert_eq!(device.logins(), 0);
}

mod stand_in {
    //! A stand-in client that prints its arguments and waits a while, so
    //! that the test can try the port it was given: a shell script on
    //! Unix, a batch file on Windows.

    use std::path::{Path, PathBuf};

    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    use super::*;

    #[cfg(unix)]
    fn write_client(folder: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let script = folder.join("fake-ssh");
        std::fs::write(&script, "#!/bin/sh\nprintf 'ARGS:%s\\n' \"$*\"\nsleep 5\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(windows)]
    fn write_client(folder: &Path) -> PathBuf {
        let script = folder.join("fake-ssh.cmd");
        std::fs::write(
            &script,
            "@echo off\r\necho ARGS:%*\r\nping -n 6 127.0.0.1 >nul\r\n",
        )
        .unwrap();
        script
    }

    /// The tunnel listens on the loopback address alone, carries the first
    /// connection to the device (its SSH banner comes back), and takes no
    /// second one; once the tab closes, the device's connection and the
    /// jump host's end.
    #[tokio::test]
    async fn the_tunnel_takes_one_connection_on_loopback_to_the_device() {
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start().await;
        let folder = TempDir::new().unwrap();
        let script = write_client(folder.path());
        let target = system_ssh_target(
            script.to_str(),
            &device_behind(device.port(), vec![bastion_at(&bastion)]),
            Vec::new(),
            &ClientAlgorithms::default(),
        );
        let (manager, id, mut events) = open(trusting(&[&bastion, &device]), target).await;
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        let output = output_containing(&manager, id, &mut events, "-- 127.0.0.1").await;
        // After whatever the pseudo terminal starts with (ConPTY's own
        // sequences).
        let args = output
            .split("ARGS:")
            .nth(1)
            .and_then(|rest| rest.lines().next())
            .unwrap_or_else(|| panic!("no arguments in {output:?}"));
        assert!(args.contains("HostKeyAlias=127.0.0.1"), "{args}");
        let port: u16 = args
            .split(" -p ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| panic!("no port in {args}"));
        assert_ne!(port, device.port());

        let mut first = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut banner = vec![0; 8];
        tokio::time::timeout(Duration::from_secs(10), first.read_exact(&mut banner))
            .await
            .expect("the device's banner never came")
            .unwrap();
        assert_eq!(&banner, b"SSH-2.0-");
        // A second connection is not carried: refused, or left waiting in
        // the backlog with nothing from the device.
        if let Ok(mut second) = TcpStream::connect(("127.0.0.1", port)).await {
            let mut byte = [0; 1];
            let read = tokio::time::timeout(Duration::from_secs(1), second.read(&mut byte)).await;
            assert!(
                !matches!(read, Ok(Ok(1))),
                "a second connection was carried to the device"
            );
        }
        // The port stays held while its connection runs: nobody can bind
        // it to stand in for the device, not even asking for address reuse.
        let taker =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        taker.set_reuse_address(true).unwrap();
        let address: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
        assert!(
            taker.bind(&address.into()).is_err(),
            "the tunnel's port could be bound by another socket"
        );
        // The first connection still carries.
        drop(first);

        manager.close(id).unwrap();
        let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(20)).await;
        assert_eq!(reason, CloseReason::ClosedLocally);
        eventually("the device's connection closed", || {
            device.connections_alive() == 0
        })
        .await;
        eventually("the jump host's connection closed", || {
            bastion.connections_alive() == 0
        })
        .await;
        assert_eq!(device.logins(), 0);
    }

    /// The log of a system ssh tab through a jump host names the jump host
    /// in its header, as an SSH session's does, and the device's address;
    /// never the jump host's password.
    #[tokio::test]
    async fn the_log_names_the_jump_hosts() {
        use enodix_core::credentials::{CredentialProfile, CredentialStore, ProfileAuth};
        use enodix_core::logging::LogFolder;

        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start().await;
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("bastion.yaml"),
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: gw\n",
                bastion.port()
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("old.yaml"),
            format!(
                "address: 127.0.0.1\nport: {}\njump_host: bastion.yaml\nlogging: true\n",
                device.port()
            ),
        )
        .unwrap();
        let workspace = Workspace::open(&root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let store = MemoryStore::new();
        store
            .put(
                &workspace.credential_scope(),
                &CredentialProfile {
                    name: "gw".into(),
                    username: USERNAME.into(),
                    auth: ProfileAuth::Password {
                        password: PASSWORD.into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        let id = HostId::new("old.yaml");
        let host = Profiles::new(&store, &workspace)
            .system_ssh_host(&id)
            .unwrap();
        let script = write_client(temp.path());
        let target = system_ssh_target(
            script.to_str(),
            &host,
            Vec::new(),
            &ClientAlgorithms::default(),
        );
        let logs = TempDir::new().unwrap();
        let log = LogFolder::new(logs.path()).host_log(&workspace, &id);
        assert!(log.is_some());
        let manager = SessionManager::new(trusting(&[&bastion, &device]));
        let (id, mut events) = manager.open_logged(SessionTarget::SystemSsh(target), SIZE, log);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_containing(&manager, id, &mut events, "-- 127.0.0.1").await;
        manager.close(id).unwrap();
        output_until_closed(&mut events, Duration::from_secs(20)).await;

        let mut files = Vec::new();
        let mut folders = vec![logs.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                    // The record of the logs, not one of them (#154).
                    continue;
                }
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        assert_eq!(files.len(), 1, "{files:?}");
        let text = std::fs::read_to_string(&files[0]).unwrap();
        for wanted in [
            format!(
                "# Jump hosts: bastion.yaml ({USERNAME}@127.0.0.1:{})",
                bastion.port()
            ),
            format!("# Address: 127.0.0.1:{}", device.port()),
            "# Protocol: system ssh".to_owned(),
        ] {
            assert!(text.contains(&wanted), "{wanted:?} not in {text}");
        }
        assert!(!text.contains(PASSWORD), "{text}");
    }
}
