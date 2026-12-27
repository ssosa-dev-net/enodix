//! What a policy (#176) does, setting by setting, on every way the program
//! connects: a session, a file connection, a job, a tunnel, a jump host.
//! Judged by what the server saw and what the user reads; for logs by the
//! files and what a syslog server got.
//!
//! The policy is replaced for the whole process, so the tests take turns.

#[path = "support/log_world.rs"]
mod log_world;
#[path = "support/policy.rs"]
mod policy_here;
mod support;
#[path = "support/syslog.rs"]
mod syslog;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use enodix_core::activity::ActivityLog;
use enodix_core::approvals::{Approvals, LogFolderKey};
use enodix_core::credentials::{
    vault_file, ActiveStore, CredentialStore, HostLogin, LoginPlaces, MemoryStore, Moment,
    Profiles, SecretValue, StoreError, VaultLocker, VaultStatus,
};
use enodix_core::files::FileConnection;
use enodix_core::job::results::{RunRecorder, RunStore};
use enodix_core::job::{self, HostState, JobEvent, JobOptions, JobPlan, JobStep, StartError};
use enodix_core::logging::{
    choose_root, read_copy_settings, wait_until_recorded, ActionRecord, LogCopies, LogFolder,
    LogRootSource, SessionLog,
};
use enodix_core::preferences::Preferences;
use enodix_core::session::{
    system_ssh_target_asking, AlgorithmKind, CloseReason, HostSession, HostWay, LocalTarget,
    NegotiationFailure, OpenError, OpenOptions, Reconnection, SessionEvent, SessionEvents,
    SessionId, SessionManager, SessionState, SessionTarget, Sha1Login, SshAuth, SshTarget,
    TerminalSize, TypedLogin, LEGACY_ALGORITHMS, LOGIN_ANSWER_SETTLE,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::update::{InstallKind, InstallRefused, UpdateChecker, UpdateSource, UpdateStatus};
use enodix_core::workspace::HostId;
use policy_here::policy;
use russh::kex::dh::groups::{DH_GROUP1, DH_GROUP14};
use russh::keys::Algorithm;
use russh::{kex, Preferred};
use serde_json::Value;
use support::algorithms::{old_device, FakeDevice, Offer};
use support::http::TestHttpServer;
use support::jobs::{approved, folder, follow, run, snippet, Lab};
use support::telnet::{TestTelnetServer, USERNAME_PROMPT};
use support::{
    known_hosts, manager, output_ending_with, output_until_closed, TestSshServer, PASSWORD, PROMPT,
    USERNAME, WAIT,
};
use syslog::{kinds, SyslogServer};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const SOON: Duration = Duration::from_secs(30);

const NO_LEGACY: &str = "legacy_crypto: forbidden\n";
const NOT_ALLOWED: &str = "it needs outdated algorithms, which your organisation does not allow";

/// How a session ends up: connected, or why not.
async fn settled(events: &mut SessionEvents) -> Result<(), CloseReason> {
    let settling = async {
        loop {
            match events.next().await.expect("it goes on") {
                SessionEvent::State(SessionState::Connected) => return Ok(()),
                SessionEvent::State(SessionState::Closed(reason)) => return Err(reason),
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                _ => {}
            }
        }
    };
    tokio::time::timeout(SOON, settling).await.expect("in time")
}

async fn opens(manager: &SessionManager, target: SshTarget) -> Result<(), CloseReason> {
    let options = OpenOptions::default();
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    let settled = settled(&mut events).await;
    let _ = manager.close(id);
    settled
}

fn asking_for_legacy(port: u16) -> SshTarget {
    SshTarget {
        legacy_crypto: true,
        ..support::target_at("127.0.0.1", port)
    }
}

async fn fails(target: SshTarget) -> Box<NegotiationFailure> {
    match opens(&manager(), target).await {
        Err(CloseReason::Failed(OpenError::Negotiation(failure))) => failure,
        other => panic!("expected a failed negotiation, got {other:?}"),
    }
}

fn no_way_out(text: &str) {
    for never in ["turning on", "legacy crypto", "system"] {
        assert!(!text.contains(never), "{never}: {text}");
    }
}

/// Whether the last client offered outdated algorithms.
fn offered_legacy(server: &TestSshServer) -> bool {
    let offer = server.client_offer().expect("the client's offer");
    let all = offer.all();
    let some = LEGACY_ALGORITHMS.iter().any(|name| all.contains(name));
    let every = LEGACY_ALGORITHMS.iter().all(|name| all.contains(name));
    assert_eq!(some, every, "{offer:?}");
    some
}

fn host(server: &TestSshServer, extra: &str) -> String {
    support::jobs::host(server, "ios", &format!("legacy_crypto: true\n{extra}"))
}

// ---- Outdated algorithms ----

/// The host asks for them, the policy does not allow them: a device that
/// has been upgraded since simply connects.
#[tokio::test]
async fn legacy_crypto_forbidden_offers_modern_algorithms_only() {
    let in_force = policy("");
    let server = TestSshServer::start().await;
    opens(&manager(), asking_for_legacy(server.port()))
        .await
        .unwrap();
    assert!(offered_legacy(&server), "without a policy, as before");

    in_force.becomes(NO_LEGACY);
    opens(&manager(), asking_for_legacy(server.port()))
        .await
        .unwrap();
    assert!(!offered_legacy(&server));

    // Taken away again, the workspace's word counts again.
    in_force.becomes("legacy_crypto: allowed\n");
    opens(&manager(), asking_for_legacy(server.port()))
        .await
        .unwrap();
    assert!(offered_legacy(&server));
}

/// With nothing in common the message says why, and names no way out: the
/// switch would not help, nor would the system's ssh.
#[tokio::test]
async fn legacy_crypto_forbidden_says_so_when_nothing_is_in_common() {
    let in_force = policy(NO_LEGACY);
    let old = TestSshServer::start_with_algorithms(old_device()).await;
    for target in [
        asking_for_legacy(old.port()),
        support::target_at("127.0.0.1", old.port()),
    ] {
        let failure = fails(target).await;
        assert_eq!(failure.kind, AlgorithmKind::KeyExchange);
        assert!(failure.not_allowed && !failure.legacy_crypto);
        assert!(!failure.legacy_crypto_would_help());
        let text = failure.to_string();
        assert!(
            text.starts_with(&format!(
                "no key-exchange algorithm in common with the device; {NOT_ALLOWED}. "
            )),
            "{text}"
        );
        no_way_out(&text);
        let json = serde_json::to_value(&failure).unwrap();
        assert_eq!(json["notAllowed"], true);
    }

    // Older still than what this program has: the system's ssh is closed
    // too, so it is the same.
    let modern = |mac: &str| Offer {
        kex: vec!["curve25519-sha256".into()],
        host_key: vec!["ssh-ed25519".into()],
        cipher: vec!["aes128-ctr".into()],
        mac: vec![mac.into()],
    };
    let ancient = FakeDevice::start(modern("hmac-md5")).await;
    let text = fails(asking_for_legacy(ancient.port())).await.to_string();
    assert!(text.contains(NOT_ALLOWED), "{text}");
    no_way_out(&text);
    // Nothing outdated about this one: the policy is not to blame.
    let strange = FakeDevice::start(modern("hmac-of-tomorrow")).await;
    let text = fails(asking_for_legacy(strange.port())).await.to_string();
    assert!(!text.contains("organisation"), "{text}");
    assert!(
        text.contains("(none of the device's MAC algorithms is supported)"),
        "{text}"
    );
    no_way_out(&text);

    in_force.becomes("");
    let failure = fails(support::target_at("127.0.0.1", old.port())).await;
    assert!(!failure.not_allowed && failure.legacy_crypto_would_help());
}

/// The smaller groups of a group exchange belong to the switch as well.
#[tokio::test]
async fn legacy_crypto_forbidden_takes_no_small_group() {
    let _in_force = policy(NO_LEGACY);
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: vec![kex::DH_GEX_SHA256].into(),
        ..Preferred::default()
    })
    .await;
    server.quirks().send_group(DH_GROUP14);

    let failure = fails(asking_for_legacy(server.port())).await;

    assert_eq!(failure.refused_group_size, Some(2048));
    let text = failure.to_string();
    assert!(
        text.contains("groups of at least 3072 bits; it needs outdated algorithms"),
        "{text}"
    );
    no_way_out(&text);
}

/// Connecting again without the group exchange (#130) offers no more than
/// the policy allows.
#[tokio::test]
async fn legacy_crypto_forbidden_takes_only_a_modern_fixed_group_instead() {
    let _in_force = policy(NO_LEGACY);
    let device = |fixed: Vec<kex::Name>| async {
        let mut exchanges = vec![kex::DH_GEX_SHA256];
        exchanges.extend(fixed);
        let server = TestSshServer::start_with_algorithms(Preferred {
            kex: exchanges.into(),
            ..Preferred::default()
        })
        .await;
        server.quirks().send_group(DH_GROUP1);
        server
    };

    let old = device(vec![kex::DH_G14_SHA1]).await;
    let failure = fails(asking_for_legacy(old.port())).await;
    assert_eq!(failure.refused_group_size, Some(1024));
    assert_eq!(old.connections(), 1, "not tried again");
    let text = failure.to_string();
    assert!(text.contains(NOT_ALLOWED), "{text}");
    no_way_out(&text);

    let newer = device(vec![kex::DH_G14_SHA256, kex::DH_G14_SHA1]).await;
    opens(&manager(), asking_for_legacy(newer.port()))
        .await
        .unwrap();
    assert_eq!(newer.connections(), 2);
    assert!(!offered_legacy(&newer));
}

/// Files, a job's host, a tunnel's jump host, and a jump host on the way to
/// each: every hop asks.
#[tokio::test]
async fn legacy_crypto_forbidden_holds_on_every_way_to_connect() {
    let in_force = policy("");
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let files = tempfile::TempDir::new().unwrap();
    device.serve_sftp(files.path());
    let lab = Lab::new(&[
        ("bastion.yaml", host(&bastion, "")),
        ("Site/r1.yaml", host(&device, "jump_host: bastion.yaml\n")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let id = HostId::new("Site/r1.yaml");
    let profiles = || Profiles::new(&lab.store, &lab.workspace);

    for (text, legacy) in [("", true), (NO_LEGACY, false)] {
        in_force.becomes(text);

        opens(&manager(), profiles().profile_target(&id).unwrap())
            .await
            .unwrap();
        assert_eq!(offered_legacy(&bastion), legacy, "a session's jump host");
        assert_eq!(offered_legacy(&device), legacy, "a session's device");

        let target = profiles().profile_target(&id).unwrap();
        let files = FileConnection::open_unattended(target, known_hosts())
            .await
            .unwrap();
        files.start_sftp().await.unwrap();
        assert_eq!(offered_legacy(&bastion), legacy, "the files' jump host");
        assert_eq!(offered_legacy(&device), legacy, "the files' device");
        drop(files);

        let plan = lab.plan(&folder("Site"), &snippet("Size"));
        let options = approved(&plan);
        let ran = run(&manager(), plan, options, SOON).await;
        let state = ran.state("Site/r1.yaml");
        assert_eq!(*state, HostState::Done);
        assert_eq!(offered_legacy(&bastion), legacy, "a job's jump host");
        assert_eq!(offered_legacy(&device), legacy, "a job's device");

        let plan = tunnel::plan(
            &lab.workspace,
            &profiles(),
            &known_hosts(),
            std::slice::from_ref(&id),
            &[],
        );
        let tunnels = Tunnels::open(plan, known_hosts(), TunnelOptions::default(), |_| {})
            .await
            .unwrap();
        let TunnelState::Listening { port, .. } = tunnels.status()[0].state else {
            panic!("{:?}", tunnels.status())
        };
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut greeting = [0u8; 8];
        tokio::time::timeout(SOON, socket.read_exact(&mut greeting))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(offered_legacy(&bastion), legacy, "a tunnel's jump host");
    }
}

/// An old device in a job, and an old jump host: the sentence is the same,
/// and names the hop.
#[tokio::test]
async fn legacy_crypto_forbidden_is_the_reason_in_a_job_and_at_a_jump_host() {
    let _in_force = policy(NO_LEGACY);
    let old = TestSshServer::start_with_algorithms(old_device()).await;
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("bastion.yaml", host(&old, "")),
        ("Site/old.yaml", host(&old, "")),
        ("Site/r1.yaml", host(&device, "jump_host: bastion.yaml\n")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, SOON).await;

    let direct = ran.failure("Site/old.yaml");
    assert!(direct.contains(NOT_ALLOWED), "{direct}");
    let behind = ran.failure("Site/r1.yaml");
    assert!(
        behind.contains("jump host bastion.yaml: ") && behind.contains(NOT_ALLOWED),
        "{behind}"
    );
    assert_eq!(device.connections(), 0);
}

/// A connection to a jump host that is shared was logged in to under the
/// old rules: who uses it goes on, and nobody new does.
#[tokio::test]
async fn legacy_crypto_forbidden_leaves_what_runs_alone_and_holds_from_the_next() {
    let in_force = policy("");
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let lab = Lab::new(&[
        ("bastion.yaml", host(&bastion, "")),
        ("r1.yaml", host(&device, "jump_host: bastion.yaml\n")),
    ]);
    let manager = manager();
    let target = || {
        Profiles::new(&lab.store, &lab.workspace)
            .with_shared_jumps(&manager.shared_jumps())
            .profile_target(&HostId::new("r1.yaml"))
            .unwrap()
    };
    let (first, mut events) = manager.open(SessionTarget::Ssh(target()), SIZE);
    settled(&mut events).await.unwrap();
    opens(&manager, target()).await.unwrap();
    assert_eq!(bastion.logins(), 1, "shared, as before");

    in_force.becomes(NO_LEGACY);
    opens(&manager, target()).await.unwrap();
    assert_eq!(bastion.logins(), 2, "logged in to anew");
    assert!(!offered_legacy(&bastion));
    // The one from before still has its connection.
    manager.write(first, b"size\r".to_vec()).unwrap();
    support::output_ending_with(&mut events, support::PROMPT).await;
}

/// The tab with the system's ssh exists only for outdated algorithms: it
/// starts nothing, and asks nothing.
#[tokio::test]
async fn legacy_crypto_forbidden_closes_the_system_ssh_tab() {
    let in_force = policy(NO_LEGACY);
    let server = TestSshServer::start().await;
    let lab = Lab::new(&[("r1.yaml", host(&server, ""))]);
    let started = lab.folder("started").join("yes");
    let program = marking_program(&lab.folder("program"), &started);
    let tab = || {
        let host = Profiles::new(&lab.store, &lab.workspace)
            .system_ssh_host(&HostId::new("r1.yaml"))
            .unwrap();
        SessionTarget::SystemSsh(system_ssh_target_asking(
            Some(program.to_str().unwrap()),
            &host,
            Vec::new(),
        ))
    };

    let manager = manager();
    let (_id, mut events) = manager.open(tab(), SIZE);
    let reason = settled(&mut events).await.unwrap_err();
    assert_eq!(
        reason.to_string(),
        "Your organisation does not allow outdated algorithms, and this tab exists only for them."
    );
    assert!(!reason.allows_auto_reconnect());
    assert!(!started.exists(), "the client was started");

    // Without the policy the same tab runs the client.
    in_force.becomes("update_check: forbidden\n");
    let (id, mut events) = manager.open(tab(), SIZE);
    let _ = settled(&mut events).await;
    let _ = manager.close(id);
    assert!(started.exists(), "the client was not even asked");
}

/// A stand-in for the client that writes `mark` whenever it is run.
fn marking_program(folder: &std::path::Path, mark: &std::path::Path) -> PathBuf {
    let mark = mark.display();
    #[cfg(windows)]
    {
        let program = folder.join("client.cmd");
        fs::write(&program, format!("@echo off\r\necho yes>\"{mark}\"\r\n")).unwrap();
        program
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let program = folder.join("client");
        fs::write(&program, format!("#!/bin/sh\necho yes > '{mark}'\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    }
}

/// RSA login keys may still sign with SHA-1 on a server that offers no
/// SHA-2, for one more release (#497, the guide says so): the user is told
/// that this login will be refused, and not to turn on what is not allowed.
#[tokio::test]
async fn legacy_crypto_forbidden_leaves_rsa_login_keys_alone() {
    let _in_force = policy(NO_LEGACY);
    // A server that says it takes no RSA with SHA-2.
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: vec![kex::CURVE25519].into(),
        key: vec![Algorithm::Ed25519].into(),
        ..Preferred::default()
    })
    .await;
    let key = support::rsa_client_key();
    let private = russh::keys::load_secret_key(&key, None).unwrap();
    server.quirks().authorize(private.public_key());
    let target = SshTarget {
        auth: SshAuth::PrivateKey {
            owner: None,
            key_file: key,
            passphrase: None,
        },
        ..asking_for_legacy(server.port())
    };
    let manager = manager();
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    let mut shown = Vec::new();
    let agreed = tokio::time::timeout(SOON, async {
        loop {
            match events.next().await.expect("it goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend(bytes);
                }
                SessionEvent::Algorithms(algorithms) => return algorithms,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason:?}"),
                _ => {}
            }
        }
    })
    .await
    .expect("in time");
    assert!(settled(&mut events).await.is_ok());
    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NotAllowed));
    let shown = String::from_utf8(shown).unwrap();
    assert!(
        shown.contains("your organisation does not allow outdated algorithms"),
        "{shown}"
    );
    assert!(!shown.contains("Legacy crypto"), "{shown}");
}

// ---- Updates ----

async fn release_server() -> (TestHttpServer, UpdateChecker) {
    let server = TestHttpServer::serving(r#"{"version": "9.0.0"}"#).await;
    let source = UpdateSource::new(&server.url("/latest.json")).unwrap();
    let checker = UpdateChecker::new(Some(source), "0.1.0", InstallKind::Installed).unwrap();
    (server, checker)
}

fn checking(on: bool) -> Preferences {
    Preferences {
        check_for_updates: on,
        ..Preferences::default()
    }
}

/// No check, neither at start nor asked for, and nothing is installed, not
/// even what was found before.
#[tokio::test]
async fn update_check_forbidden_asks_nobody_and_installs_nothing() {
    let in_force = policy("");
    let (server, checker) = release_server().await;
    assert!(matches!(
        checker.check_now().await,
        UpdateStatus::Available(_)
    ));
    checker.installable(true).unwrap();
    let asked = server.requests().len();

    in_force.becomes("update_check: forbidden\n");
    let refused = UpdateStatus::Forbidden {
        reason: "Your organisation installs updates of this program.".into(),
    };
    assert_eq!(checker.automatic(&checking(true)).await, refused);
    assert_eq!(checker.automatic(&checking(false)).await, refused);
    assert_eq!(checker.check_now().await, refused);
    assert_eq!(server.requests().len(), asked);
    let error = checker.installable(true).unwrap_err();
    assert!(matches!(error, InstallRefused::Forbidden(_)));
    assert_eq!(
        error.to_string(),
        "Your organisation installs updates of this program."
    );
    assert_eq!(
        serde_json::to_value(&refused).unwrap(),
        serde_json::json!({
            "kind": "forbidden",
            "reason": "Your organisation installs updates of this program."
        })
    );

    in_force.becomes("");
    checker.installable(true).unwrap();
}

/// The check at start is made whatever the user chose.
#[tokio::test]
async fn update_check_required_asks_although_it_is_turned_off() {
    let in_force = policy("");
    let (server, checker) = release_server().await;
    assert_eq!(
        checker.automatic(&checking(false)).await,
        UpdateStatus::Disabled
    );
    assert!(server.requests().is_empty());

    in_force.becomes("update_check: required\n");
    assert!(matches!(
        checker.automatic(&checking(false)).await,
        UpdateStatus::Available(_)
    ));
    assert_eq!(server.requests().len(), 1);
}

// ---- Session logs ----

const LOGS: &str = "session_logs: required\n";

/// The policy line that names `folder`. In single quotes a `\` is one.
fn log_folder(folder: &Path) -> String {
    format!("log_folder: '{}'\n", folder.display())
}

fn is_not_logged(reason: &CloseReason) -> bool {
    matches!(reason, CloseReason::Failed(OpenError::NotLogged { .. }))
}

/// The one log there is below `root`.
fn the_log(root: &Path) -> String {
    let [file] = &log_world::log_files(root)[..] else {
        panic!("{:?}", log_world::log_files(root))
    };
    fs::read_to_string(root.join(file)).unwrap()
}

/// The lines of the record in `root`.
fn recorded(root: &Path) -> Vec<Value> {
    assert!(wait_until_recorded(root, SOON));
    let text = log_world::records(root)
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect::<String>();
    let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
    lines.collect()
}

/// Something another program holds up: a disk whose log files are not there
/// until it is let go.
#[derive(Clone, Default)]
struct Held(Arc<(Mutex<bool>, Condvar)>);

impl Held {
    fn holds(&self, log: SessionLog) -> SessionLog {
        let held = self.clone();
        log.with_sink(move |file| {
            let (free, freed) = &*held.0;
            let free = free.lock().unwrap();
            // Not for ever, so that a test that fails ends.
            drop(freed.wait_timeout_while(free, 6 * WAIT, |free| !*free));
            Box::new(file)
        })
    }

    fn let_go(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }
}

/// Whatever the workspace says of its hosts, a session has a log; without
/// the policy it counts again.
#[tokio::test]
async fn session_logs_required_logs_a_host_whose_logs_a_workspace_turns_off() {
    let in_force = policy("");
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("Site/_folder.yaml", "logging: false\n".into()),
        ("Site/r1.yaml", host(&device, "")),
    ]);
    let root = lab.temp.path().join("logs");
    let logs = LogFolder::new(&root);
    let id = HostId::new("Site/r1.yaml");
    assert!(logs.host_log(&lab.workspace, &id).is_none());

    in_force.becomes(LOGS);
    let log = logs.host_log(&lab.workspace, &id);
    let target = Profiles::new(&lab.store, &lab.workspace)
        .profile_target(&id)
        .unwrap();
    let manager = manager();
    let (session, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, log);
    settled(&mut events).await.unwrap();
    manager.write(session, b"exit\r".to_vec()).unwrap();
    let (_, reason) = output_until_closed(&mut events, SOON).await;
    assert!(
        matches!(reason, CloseReason::RemoteExited { .. }),
        "{reason}"
    );
    let log = the_log(&root);
    assert!(support::log_body(&log).contains("exit"), "{log}");
    assert!(log.contains("# Reason: closed by the device"), "{log}");

    in_force.becomes("session_logs: allowed\n");
    assert!(logs.host_log(&lab.workspace, &id).is_none());
}

/// The device is not even connected to, and the message says which folder
/// and what to do; so for a session that connects again.
#[tokio::test]
async fn session_logs_required_refuses_a_session_whose_log_cannot_be_written() {
    let in_force = policy(LOGS);
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    // A file where the log folder should be, as good as a read-only disk.
    let root = temp.path().join("logs");
    fs::write(&root, "not a folder").unwrap();
    let logs = LogFolder::new(&root);
    let manager = manager();
    let open = || {
        let target = SessionTarget::Ssh(server.target());
        manager.open_logged(target, SIZE, Some(logs.quick_log("r1")))
    };

    let (_id, mut events) = open();
    let reason = settled(&mut events).await.unwrap_err();
    assert!(is_not_logged(&reason), "{reason}");
    let text = reason.to_string();
    assert!(
        text.starts_with(&format!(
            "your organisation requires a log of every session, and the log folder {} cannot be \
             written (",
            root.display()
        )),
        "{text}"
    );
    let advice = reason.advice().unwrap();
    assert!(advice.contains("tell your administrator"), "{advice}");
    assert!(!reason.allows_auto_reconnect());
    assert_eq!(server.connections(), 0);

    // It can be written: the same tab connects, and its log is there.
    fs::remove_file(&root).unwrap();
    let (id, mut events) = open();
    settled(&mut events).await.unwrap();
    manager.write(id, b"exit\r".to_vec()).unwrap();
    output_until_closed(&mut events, SOON).await;
    assert!(the_log(&root).contains("exit"));

    // And not any more. The log's end is recorded after the session closed,
    // which would make the folder again. Windows moves no folder while a file
    // in it is open, and the log may still be closing.
    assert!(enodix_core::logging::wait_until_recorded(&root, SOON));
    let deadline = std::time::Instant::now() + SOON;
    while let Err(error) = fs::rename(&root, temp.path().join("moved")) {
        assert!(std::time::Instant::now() < deadline, "{error}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    fs::write(&root, "not a folder").unwrap();
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let reason = settled(&mut events).await.unwrap_err();
    assert!(is_not_logged(&reason), "{reason}");
    assert_eq!(server.connections(), 1);

    in_force.becomes("");
    let mut events = manager.reconnect(id, SIZE).unwrap();
    settled(&mut events).await.unwrap();
}

/// A session that was opened before the policy without a log has nowhere to
/// be logged to: it goes on, and does not connect again.
#[tokio::test]
async fn session_logs_required_refuses_a_session_that_has_no_log() {
    let in_force = policy("");
    let ssh = TestSshServer::start().await;
    let manager = manager();
    let target = || SessionTarget::Ssh(ssh.target());
    let (id, mut events) = manager.open(target(), SIZE);
    settled(&mut events).await.unwrap();

    in_force.becomes(LOGS);
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"lines 1\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 1\r\n", PROMPT].concat()).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    output_until_closed(&mut events, SOON).await;

    let telnet = TestTelnetServer::start().await;
    let text = "your organisation requires a log of every session, and this one was opened \
                without one; open it in a new tab";
    let mut again = manager.reconnect(id, SIZE).unwrap();
    let (_, mut copy) = manager.duplicate(id, SIZE).unwrap();
    let (_, mut other) = manager.open(SessionTarget::Telnet(telnet.target()), SIZE);
    for events in [&mut again, &mut copy, &mut other] {
        let reason = settled(events).await.unwrap_err();
        assert_eq!(reason.to_string(), text);
    }
    assert_eq!(ssh.connections(), 1);
    assert!(telnet.lines().is_empty());
}

/// Nothing of a device is shown in a shell of this computer, and files have
/// no log: both are as before, and the guide says so.
#[tokio::test]
async fn session_logs_required_leaves_local_shells_and_files_alone() {
    let _in_force = policy(LOGS);
    let temp = tempfile::TempDir::new().unwrap();
    let mark = temp.path().join("started");
    let program = marking_program(temp.path(), &mark);
    let manager = manager();
    let shell = LocalTarget {
        program: program.display().to_string(),
        args: Vec::new(),
        folder: None,
        environment: Vec::new(),
    };
    let (id, mut events) = manager.open(SessionTarget::Local(shell), SIZE);
    let _ = settled(&mut events).await;
    // Windows asks the terminal where the cursor is, and holds the program
    // until it is answered (`local_session_windows.rs`).
    let mut asked = Vec::new();
    let started = async {
        while !mark.exists() {
            tokio::select! {
                Some(event) = events.next() => {
                    if let SessionEvent::Output(bytes) = event {
                        events.acknowledge(bytes.len());
                        asked.extend_from_slice(&bytes);
                    }
                    if asked.windows(4).any(|part| part == b"\x1b[6n") {
                        asked.clear();
                        manager.write(id, b"\x1b[1;1R".to_vec()).unwrap();
                    }
                }
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    };
    let in_time = tokio::time::timeout(SOON, started).await;
    assert!(in_time.is_ok(), "it was not started");

    let device = TestSshServer::start().await;
    device.serve_sftp(temp.path());
    let files = FileConnection::open_unattended(device.target(), known_hosts())
        .await
        .unwrap();
    files.start_sftp().await.unwrap();
}

/// The folder can be written, and the log's own file cannot be made: the
/// session ends, and what was typed meanwhile never reached the device.
#[tokio::test]
async fn session_logs_required_ends_a_session_whose_log_does_not_start() {
    let _in_force = policy(LOGS);
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    fs::write(temp.path().join("quick connect"), "not a folder").unwrap();
    let log = LogFolder::new(temp.path()).quick_log("r1");
    let manager = manager();
    let target = SessionTarget::Ssh(server.target());
    let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
    settled(&mut events).await.unwrap();
    // It may have ended already.
    let _ = manager.write(id, b"lines 3\r".to_vec());

    let mut shown = Vec::new();
    let reason = tokio::time::timeout(SOON, async {
        loop {
            match events.next().await.expect("it goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                SessionEvent::State(SessionState::Closed(reason)) => return reason,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(is_not_logged(&reason), "{reason}");
    assert!(reason.to_string().contains("cannot be written"), "{reason}");
    let shown = String::from_utf8_lossy(&shown);
    assert!(
        !shown.contains("lines") && !shown.contains("line 1"),
        "{shown}"
    );
}

/// A disk that takes its time: what is typed waits until the log is there,
/// and then goes to the device in order.
#[tokio::test]
async fn session_logs_required_holds_what_is_typed_until_the_log_is_there() {
    let _in_force = policy(LOGS);
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let disk = Held::default();
    let log = disk.holds(LogFolder::new(temp.path()).quick_log("r1"));
    let manager = manager();
    let target = SessionTarget::Ssh(server.target());
    let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
    settled(&mut events).await.unwrap();
    output_ending_with(&mut events, PROMPT).await;
    for typed in ["lines 1\r", "lines 2\r"] {
        manager.write(id, typed.into()).unwrap();
    }
    let meanwhile = tokio::time::timeout(Duration::from_millis(500), events.next()).await;
    assert!(meanwhile.is_err(), "{meanwhile:?}");

    disk.let_go();
    let end = [b"lines 2\r\nline 1\r\nline 2\r\n", PROMPT].concat();
    let shown = output_ending_with(&mut events, &end).await;
    assert!(shown.starts_with(b"lines 1\r\nline 1\r\n"), "{shown:?}");
    manager.write(id, b"exit\r".to_vec()).unwrap();
    output_until_closed(&mut events, SOON).await;
    assert_eq!(
        support::log_body(&the_log(temp.path())),
        "test-ssh$ lines 1\nline 1\ntest-ssh$ lines 2\nline 1\nline 2\ntest-ssh$ exit\n"
    );
}

/// A telnet host whose login questions are answered from its profile.
fn answering(server: &TestTelnetServer) -> Lab {
    let file = format!(
        "address: 127.0.0.1\nport: {}\nprotocol: telnet\nanswer_login: true\ncredential_profile: lab\n",
        server.port()
    );
    Lab::new(&[("r1.yaml", file)])
}

/// A session to that host, which asks for a username by now; `disk` holds its
/// log.
async fn opened_telnet(
    manager: &SessionManager,
    lab: &Lab,
    disk: &Held,
) -> (SessionId, SessionEvents) {
    let id = HostId::new("r1.yaml");
    let logs = LogFolder::new(lab.temp.path().join("logs"));
    let log = logs.host_log(&lab.workspace, &id).unwrap();
    let session = Profiles::new(&lab.store, &lab.workspace).host_session(&id, HostWay::Telnet);
    let options = OpenOptions {
        log: Some(disk.holds(log)),
        ..OpenOptions::default()
    };
    let (id, mut events) = manager.open_host(session.unwrap(), SIZE, options);
    settled(&mut events).await.unwrap();
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    (id, events)
}

/// The first username and password the device got.
async fn first_login(server: &TestTelnetServer, events: &mut SessionEvents) -> (String, String) {
    let given = async {
        while server.logins().is_empty() {
            match events.next().await.expect("it goes on") {
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                SessionEvent::LoginAnswered(_) => {}
                other => panic!("{other:?}"),
            }
        }
        server.logins().remove(0)
    };
    tokio::time::timeout(SOON, given).await.unwrap()
}

/// A stored login that the session types is sent once the log is there too.
#[tokio::test]
async fn session_logs_required_sends_no_stored_login_before_the_log_is_there() {
    let _in_force = policy(LOGS);
    let (server, disk) = (TestTelnetServer::start().await, Held::default());
    let lab = answering(&server);
    let manager = manager();
    let (_id, mut events) = opened_telnet(&manager, &lab, &disk).await;
    let meanwhile = tokio::time::timeout(3 * LOGIN_ANSWER_SETTLE, events.next()).await;
    assert!(meanwhile.is_err(), "{meanwhile:?}");

    disk.let_go();
    let login = first_login(&server, &mut events).await;
    assert_eq!(login, (USERNAME.to_owned(), PASSWORD.to_owned()));
}

/// What the user typed meanwhile, as nothing seemed to happen, goes first and
/// ends that login: it is no answer to the questions after a stored username.
#[tokio::test]
async fn session_logs_required_sends_what_was_typed_before_a_stored_login() {
    let _in_force = policy(LOGS);
    let typed = ("typed".to_owned(), "by hand".to_owned());
    // Whichever comes first when the log is there, by chance.
    for _ in 0..8 {
        let (server, disk) = (TestTelnetServer::start().await, Held::default());
        let lab = answering(&server);
        let manager = manager();
        let (id, mut events) = opened_telnet(&manager, &lab, &disk).await;
        tokio::time::sleep(LOGIN_ANSWER_SETTLE).await;
        for line in [&typed.0, &typed.1] {
            manager.write(id, format!("{line}\r").into()).unwrap();
        }
        tokio::time::sleep(LOGIN_ANSWER_SETTLE).await;
        disk.let_go();
        assert_eq!(first_login(&server, &mut events).await, typed);
    }
}

/// The log stops while the session is open (a full disk): the session stays
/// open, with the usual warning.
#[tokio::test]
async fn session_logs_required_keeps_an_open_session_whose_log_fails_later() {
    struct Disk(File, Arc<AtomicBool>);
    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.1.load(Ordering::Acquire) {
                return Err(io::Error::other("the disk is full"));
            }
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    let _in_force = policy(LOGS);
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let full = Arc::new(AtomicBool::new(false));
    let fills = full.clone();
    let log = LogFolder::new(temp.path())
        .quick_log("r1")
        .with_sink(move |file| Box::new(Disk(file, fills.clone())));
    let manager = manager();
    let target = SessionTarget::Ssh(server.target());
    let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
    settled(&mut events).await.unwrap();
    manager.write(id, b"lines 1\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 1\r\n", PROMPT].concat()).await;

    full.store(true, Ordering::Release);
    manager.write(id, b"lines 2\r".to_vec()).unwrap();
    let failure = tokio::time::timeout(SOON, async {
        loop {
            match events.next().await.expect("it goes on") {
                SessionEvent::LogFailed(failure) => return failure,
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                other => panic!("{other:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(
        failure.to_string().contains("the disk is full"),
        "{failure}"
    );
    manager.write(id, b"lines 3\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 3\r\n", PROMPT].concat()).await;
}

/// A device, and jobs on it that are recorded beside the logs.
struct Jobs {
    device: TestSshServer,
    lab: Lab,
    logs: PathBuf,
    runs: RunStore,
}

impl Jobs {
    async fn new() -> Self {
        let device = TestSshServer::start_device("r1").await;
        let lab = Lab::new(&[
            ("Site/r1.yaml", host(&device, "")),
            ("_snippets.yaml", "Size: size\n".into()),
        ]);
        let logs = lab.temp.path().join("logs");
        let record = ActionRecord::default();
        record.start(LogFolder::new(&logs), "1.2.3", Approvals::in_memory());
        let runs = RunStore::new(lab.temp.path().join("jobs")).with_record(record);
        Self {
            device,
            lab,
            logs,
            runs,
        }
    }

    /// A run that begins: its plan, its recorder and its options.
    fn begin(&self) -> (JobPlan, RunRecorder, JobOptions) {
        let plan = self.lab.plan(&folder("Site"), &snippet("Size"));
        let recorder = self.runs.begin(&self.lab.id(), &folder("Site"), &plan);
        let recorder = recorder.unwrap();
        let options = JobOptions {
            recorded: recorder.recorded(),
            ..approved(&plan)
        };
        (plan, recorder, options)
    }

    fn state(ran: &support::jobs::Ran) -> &HostState {
        ran.state("Site/r1.yaml")
    }
}

/// A job waits for its own line, and not until nobody records anything.
#[tokio::test(flavor = "multi_thread")]
async fn session_logs_required_starts_a_job_while_others_record() {
    let _in_force = policy(LOGS);
    let jobs = Jobs::new().await;
    let record = ActionRecord::default();
    record.start(LogFolder::new(&jobs.logs), "1.2.3", Approvals::in_memory());
    let runs = RunStore::new(jobs.lab.temp.path().join("other"));
    let activity = ActivityLog::new(runs).with_record(record);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    activity.steps_started("busy", 1, "r1").unwrap();
                }
            });
        }
        let (plan, _recorder, options) = jobs.begin();
        let ran = tokio::runtime::Handle::current();
        let ran = tokio::task::block_in_place(|| {
            ran.block_on(async {
                let job = job::start(&manager(), plan, options).unwrap();
                follow(job, SOON, |_, _| {}).await
            })
        });
        stop.store(true, Ordering::Release);
        assert_eq!(*Jobs::state(&ran), HostState::Done);
    });
}

/// A job has no log of its own: it starts once the record beside the logs
/// says that it began, and not at all without such a record.
#[tokio::test(flavor = "multi_thread")]
async fn session_logs_required_starts_a_job_once_it_is_recorded() {
    let in_force = policy(LOGS);
    let jobs = Jobs::new().await;
    let manager = manager();

    // Another program holds the record: the job waits, and so does the device.
    let held = log_world::hold(&jobs.logs);
    let (plan, _recorder, options) = jobs.begin();
    let job = job::start(&manager, plan, options).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(jobs.device.connections(), 0);
    drop(held);
    let ran = follow(job, SOON, |_, _| {}).await;
    assert_eq!(*Jobs::state(&ran), HostState::Done);
    let lines = recorded(&jobs.logs);
    assert_eq!(kinds(&lines), ["begin", "jobStarted"]);

    // Its sessions are not refused for having no log, and nothing else is
    // needed without the policy.
    let (plan, _recorder, options) = jobs.begin();
    let unrecorded = JobOptions {
        recorded: None,
        ..options
    };
    let again = jobs.lab.plan(&folder("Site"), &snippet("Size"));
    let refused = job::start(&manager, plan, unrecorded.clone()).err();
    assert_eq!(refused, Some(StartError::NotRecorded));
    in_force.becomes("");
    let ran = run(&manager, again, unrecorded, SOON).await;
    assert_eq!(*Jobs::state(&ran), HostState::Done);
}

/// The record cannot be written: no host is connected to, and each says why.
#[tokio::test(flavor = "multi_thread")]
async fn session_logs_required_sends_nothing_for_a_job_that_cannot_be_recorded() {
    let _in_force = policy(LOGS);
    let jobs = Jobs::new().await;
    fs::write(&jobs.logs, "not a folder").unwrap();
    let (plan, mut recorder, options) = jobs.begin();
    let ran = run(&manager(), plan, options, SOON).await;
    let reason = ran.failure("Site/r1.yaml");
    assert!(
        reason.starts_with(&format!(
            "nothing was sent: your organisation requires a record of every job, \
             and the one in {} cannot be written (",
            jobs.logs.display()
        )),
        "{reason}"
    );
    assert_eq!(jobs.device.connections(), 0);
    // The run is kept as any other.
    for event in &ran.events {
        recorder.record(event).unwrap();
    }
    recorder
        .record(&JobEvent::Finished(ran.report.clone()))
        .unwrap();
    let kept = jobs.runs.run(&jobs.lab.id(), recorder.id()).unwrap();
    assert_eq!(kept.hosts[0].state, *Jobs::state(&ran));
}

/// While it waits for its record it can be cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn session_logs_required_lets_a_job_that_waits_be_cancelled() {
    let _in_force = policy(LOGS);
    let jobs = Jobs::new().await;
    let _held = log_world::hold(&jobs.logs);
    let (plan, _recorder, options) = jobs.begin();
    let job = job::start(&manager(), plan, options).unwrap();
    let ran = follow(job, SOON, |job, _| job.cancel()).await;
    assert_eq!(*Jobs::state(&ran), HostState::Cancelled);
    assert_eq!(jobs.device.connections(), 0);
}

/// Logs, their record and that of jobs go to a folder of this user's in the
/// policy's, whatever the user or a workspace chose, and back again.
#[tokio::test]
async fn log_folder_set_is_where_logs_go_whatever_else_was_chosen() {
    let in_force = policy("");
    let server = TestSshServer::start().await;
    let lab = Lab::new(&[]);
    let suggested = lab.temp.path().join("suggested").display().to_string();
    let file = lab.root().join("_workspace.yaml");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        format!("{text}{}", log_folder(Path::new(&suggested))),
    )
    .unwrap();
    let approvals = Approvals::in_memory();
    approvals
        .approve_log_folder(LogFolderKey {
            workspace: lab.id(),
            path: suggested.clone(),
        })
        .unwrap();
    let (own, chosen) = (lab.folder("own"), lab.folder("chosen"));
    let root = |preference: &str| {
        let root = choose_root(&own, preference, Some(&lab.workspace), &approvals);
        (root.source, root.folder)
    };
    let preferences = ["", chosen.to_str().unwrap(), "not a full path"];
    let sources = [
        (LogRootSource::Workspace, PathBuf::from(&suggested)),
        (LogRootSource::Preference, chosen.clone()),
        (LogRootSource::Workspace, PathBuf::from(&suggested)),
    ];
    assert_eq!(preferences.map(root), sources);

    // A session of before the policy, in the user's own folder.
    let logs = LogFolder::new(&own).with_chosen_root(
        chosen.to_str().unwrap(),
        Some(&lab.workspace),
        &approvals,
    );
    let manager = manager();
    let target = SessionTarget::Ssh(server.target());
    let (id, mut events) = manager.open_logged(target, SIZE, Some(logs.quick_log("r1")));
    settled(&mut events).await.unwrap();
    manager.write(id, b"exit\r".to_vec()).unwrap();
    output_until_closed(&mut events, SOON).await;
    assert_eq!(log_world::log_files(&chosen).len(), 1);

    let shared = lab.temp.path().join("shared logs");
    in_force.becomes(&log_folder(&shared));
    let (source, mine) = root("");
    assert_eq!(source, LogRootSource::Policy);
    assert_eq!(mine.parent(), Some(shared.as_path()), "one for each user");
    assert_eq!(
        preferences.map(root),
        [(); 3].map(|()| (source, mine.clone()))
    );
    let record = ActionRecord::default();
    record.start(LogFolder::new(&own), "1.2.3", approvals.clone());
    record.set_preference(chosen.to_str().unwrap());
    assert_eq!(record.folder(), Some(mine.clone()));

    // The session of before goes there too when it connects again.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    settled(&mut events).await.unwrap();
    manager.write(id, b"exit\r".to_vec()).unwrap();
    output_until_closed(&mut events, SOON).await;
    assert_eq!(log_world::log_files(&chosen).len(), 1, "no other one");
    let [file] = &log_world::log_files(&mine)[..] else {
        panic!("{:?}", log_world::log_files(&mine))
    };
    assert!(file.starts_with("quick connect/r1/"), "{file}");
    assert!(recorded(&mine).len() > 1);

    in_force.becomes("log_folder: allowed\n");
    assert_eq!(preferences.map(root), sources);
    assert!(!Path::new(&suggested).exists());
}

/// Everybody may make folders in the policy's: another account that makes the
/// one of this user first could take their logs away.
#[cfg(unix)]
#[tokio::test]
async fn log_folder_set_holds_no_folder_that_somebody_else_made() {
    let temp = tempfile::TempDir::new().unwrap();
    let shared = temp.path().join("logs");
    let _in_force = policy(&format!("{LOGS}{}", log_folder(&shared)));
    let server = TestSshServer::start().await;
    let manager = manager();
    let opens = || async {
        let logs = LogFolder::new("/own").with_chosen_root("", None, &Approvals::in_memory());
        let target = SessionTarget::Ssh(server.target());
        let (_id, mut events) = manager.open_logged(target, SIZE, Some(logs.quick_log("r1")));
        settled(&mut events).await
    };
    // The administrator, or this user, may have made it before.
    let mine = choose_root(Path::new("/own"), "", None, &Approvals::in_memory()).folder;
    fs::create_dir_all(&mine).unwrap();
    opens().await.unwrap();
    // Only root can give a folder to somebody else.
    if std::os::unix::fs::chown(&mine, Some(65534), None).is_err() {
        return;
    }
    let reason = opens().await.unwrap_err();
    assert!(is_not_logged(&reason), "{reason}");
    let said = reason.to_string();
    assert!(said.contains("belongs to another account"), "{said}");
    std::os::unix::fs::chown(&shared, Some(65534), None).unwrap();
    opens().await.unwrap();
}

/// Both together, on a folder that is not there: that is what an
/// administrator must know of.
#[tokio::test]
async fn log_folder_set_to_one_that_cannot_be_written_refuses_only_where_logs_are_required() {
    let temp = tempfile::TempDir::new().unwrap();
    let shared = temp.path().join("logs");
    fs::write(&shared, "not a folder").unwrap();
    let in_force = policy(&log_folder(&shared));
    let server = TestSshServer::start().await;
    let manager = manager();
    let own = temp.path().join("own");
    let open = || {
        let logs = LogFolder::new(&own).with_chosen_root("", None, &Approvals::in_memory());
        let target = SessionTarget::Ssh(server.target());
        manager.open_logged(target, SIZE, Some(logs.quick_log("r1")))
    };
    let (_id, mut events) = open();
    settled(&mut events).await.unwrap();

    in_force.becomes(&format!("{LOGS}{}", log_folder(&shared)));
    let (_id, mut events) = open();
    let reason = settled(&mut events).await.unwrap_err();
    assert!(is_not_logged(&reason), "{reason}");
    assert!(
        reason.to_string().contains(&shared.display().to_string()),
        "{reason}"
    );
    assert!(!own.exists(), "never the user's own folder instead");
}

/// The policy's server gets the lines, not the one the user chose, which
/// gets them again once the policy is gone. Nobody has to tell of it.
#[tokio::test(flavor = "multi_thread")]
async fn log_syslog_set_is_sent_to_whatever_the_user_chose() {
    let in_force = policy("");
    let temp = tempfile::TempDir::new().unwrap();
    let copies = LogCopies::default();
    let record = ActionRecord::default();
    let logs = LogFolder::new(temp.path().join("logs")).with_copies(copies.clone());
    record.start(logs, "1.2.3", Approvals::in_memory());
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs"))).with_record(record);
    let does = |what: &str| activity.steps_started(what, 1, "r1").unwrap();
    let got = |server: &SyslogServer| {
        let line = server.next().line;
        line["what"].as_str().map(str::to_owned)
    };
    let [mine, theirs, other] = [(); 3].map(|()| SyslogServer::start());
    copies.set(None, Some(mine.address().parse().unwrap()));
    does("first");
    assert_eq!(got(&mine), None, "the record begins");
    assert!(got(&mine).unwrap().contains("first"));

    in_force.becomes(&format!("log_syslog: {}\n", theirs.address()));
    does("second");
    assert!(got(&theirs).unwrap().contains("second"));
    assert_eq!(copies.status().syslog.unwrap().target, theirs.address());
    // Chosen anew, or none at all: the same.
    copies.set(None, None);
    does("third");
    assert!(got(&theirs).unwrap().contains("third"));
    copies.set(None, Some(mine.address().parse().unwrap()));

    in_force.becomes(&format!("log_syslog: {}\n", other.address()));
    does("fourth");
    assert!(got(&other).unwrap().contains("fourth"));

    in_force.becomes("log_syslog: allowed\n");
    does("fifth");
    assert!(got(&mine).unwrap().contains("fifth"), "nothing in between");
}

/// The user's settings are read while the policy names a server, as when the
/// program starts: theirs is used once the policy is gone. Until then nothing
/// wrong with it is in the way.
#[tokio::test]
async fn log_syslog_set_leaves_what_the_user_chose_for_later() {
    let in_force = policy("log_syslog: tls://logs.example.com\n");
    let logs = Path::new(if cfg!(windows) { r"C:\logs" } else { "/logs" });
    let copies = LogCopies::default();
    let target = || copies.status().syslog.map(|syslog| syslog.target);
    let (folder, server) = read_copy_settings(logs, "", "udp://192.0.2.1:5514").unwrap();
    copies.set(folder, server);
    assert_eq!(target().unwrap(), "tls://logs.example.com:6514");
    let broken = "no server";
    assert_eq!(read_copy_settings(logs, "", broken), Ok((None, None)));

    in_force.becomes("");
    assert_eq!(target().unwrap(), "udp://192.0.2.1:5514");
    read_copy_settings(logs, "", broken).unwrap_err();
}

/// A server that does not answer costs no session: its logs are here.
#[tokio::test]
async fn log_syslog_set_to_a_server_that_is_away_refuses_nothing() {
    let nobody = support::unlistened_port();
    let _in_force = policy(&format!("{LOGS}log_syslog: tcp://127.0.0.1:{nobody}\n"));
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path()).with_copies(LogCopies::default());
    let manager = manager();
    let target = SessionTarget::Ssh(server.target());
    let (id, mut events) = manager.open_logged(target, SIZE, Some(logs.quick_log("r1")));
    settled(&mut events).await.unwrap();
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"lines 1\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 1\r\n", PROMPT].concat()).await;
}

// ---- The vault ----

const MASTER: &str = "correct horse battery staple";
const VAULT: &str = "vault: required\n";
const VAULT_NEEDED: &str = "your organisation requires the vault, and it is off: turn it on";

/// A workspace whose host `r1` logs in with the profile `lab`, and the app's
/// store with that profile and a secret in the keychain.
struct Logins {
    lab: Lab,
    device: TestSshServer,
    store: Arc<ActiveStore>,
}

impl Logins {
    async fn new() -> Self {
        let device = TestSshServer::start().await;
        let lab = Lab::new(&[
            ("r1.yaml", host(&device, "")),
            ("_snippets.yaml", "Size: size\n".into()),
        ]);
        let scope = lab.workspace.credential_scope();
        let keychain = MemoryStore::new();
        for saved in lab.store.contents().unwrap().profiles {
            keychain.put(&saved.scope, &saved.profile).unwrap();
        }
        keychain
            .put_secret(&scope, "snmp", &SecretValue::new("public"))
            .unwrap();
        let data = lab.folder("data");
        let store = ActiveStore::new(Box::new(keychain), vault_file(&data))
            .with_record(data.join("record"))
            .offering_vault(data.join("offer"));
        Self {
            lab,
            device,
            store: Arc::new(store),
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&*self.store, &self.lab.workspace)
    }

    /// Logs in to the host with its saved login, or why there is none.
    async fn log_in(&self) -> Result<(), String> {
        let target = self
            .profiles()
            .profile_target(&HostId::new("r1.yaml"))
            .map_err(|error| error.to_string())?;
        opens(&manager(), target)
            .await
            .map_err(|reason| reason.to_string())
    }

    /// What reading and saving logins is refused with.
    fn refusals(&self) -> Vec<String> {
        let scope = self.lab.workspace.credential_scope();
        let said = |error: StoreError| error.to_string();
        let other = support::jobs::profile("other", "admin");
        [
            self.store.get(&scope, "lab").map(drop),
            self.store.get_secret(&scope, "snmp").map(drop),
            self.store.contents().map(drop),
            self.store.put(&scope, &other),
            self.store
                .put_secret(&scope, "other", &SecretValue::new("secret")),
        ]
        .into_iter()
        .filter_map(|done| done.err().map(said))
        .collect()
    }
}

/// Logins in the keychain are neither used nor added to until the vault is
/// on, which takes them in; and it stays on.
#[tokio::test(flavor = "multi_thread")]
async fn vault_required_leaves_saved_logins_unused_until_it_is_on() {
    let in_force = policy("");
    let logins = Logins::new().await;
    logins.log_in().await.unwrap();
    assert_eq!(logins.refusals(), Vec::<String>::new());
    assert!(!logins.store.needs_vault());

    in_force.becomes(VAULT);
    let connections = logins.device.connections();
    let why = VAULT_NEEDED;
    let refused = logins.log_in().await.unwrap_err();
    assert!(refused.contains(why), "{refused}");
    assert_eq!(logins.device.connections(), connections);
    let refusals = logins.refusals();
    assert_eq!(refusals.len(), 5, "{refusals:?}");
    assert!(refusals.iter().all(|said| said.starts_with(why)));
    // No job logs in with it either.
    let plan = job::plan(
        &logins.lab.workspace,
        &logins.profiles(),
        &folder(""),
        &snippet("Size"),
    );
    let said = format!("{plan:?}");
    assert!(said.contains(why), "{said}");
    // Nothing looks lost, and what is there can be deleted.
    let names = logins.profiles().list().unwrap();
    assert_eq!(names.len(), 2, "{names:?}");
    let scope = logins.lab.workspace.credential_scope();
    assert!(logins.store.delete(&scope, "other").unwrap());
    // Not asked whether the vault is wanted, but told that it is.
    assert!(!logins.store.offers_vault() && logins.store.needs_vault());

    logins.store.turn_on(MASTER, MASTER).unwrap();
    assert!(!logins.store.needs_vault());
    logins.log_in().await.unwrap();
    assert_eq!(logins.refusals(), Vec::<String>::new());
    let refused = logins.store.turn_off(MASTER).unwrap_err().to_string();
    assert_eq!(
        refused,
        "your organisation requires the vault, so it stays on"
    );
    assert_eq!(logins.store.status(), VaultStatus::Unlocked);

    in_force.becomes("");
    logins.store.turn_off(MASTER).unwrap();
    logins.log_in().await.unwrap();
}

/// Until the vault is on, a host whose login is saved is reached all the same
/// by typing one, itself and behind a jump host: as the app opens it, with
/// where each login went before kept.
#[tokio::test(flavor = "multi_thread")]
async fn vault_required_leaves_a_login_to_be_typed() {
    let in_force = policy("");
    let device = TestSshServer::start().await;
    let telnet = TestTelnetServer::start().await;
    let other = |protocol: &str, extra: &str| {
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: {protocol}\ncredential_profile: lab\n{extra}",
            telnet.port()
        )
    };
    let lab = Lab::new(&[
        ("r1.yaml", host(&device, "")),
        (
            "behind.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\njump_host: r1.yaml\n",
                device.port()
            ),
        ),
        (
            "new.yaml",
            "address: 127.0.0.1\ncredential_profile: elsewhere\n".into(),
        ),
        ("scripts/show.py", "print()\n".into()),
        ("_snippets.yaml", "Size: size\n".into()),
        ("Consoles/_folder.yaml", "platform: ios\n".into()),
        (
            "Consoles/new.yaml",
            other("telnet", "answer_login: true\n").replace("lab", "elsewhere"),
        ),
        (
            "Consoles/saved.yaml",
            other("telnet", "answer_login: true\n"),
        ),
        ("console.yaml", other("telnet", "answer_login: true\n")),
        ("raw.yaml", other("raw", "")),
    ]);
    let keychain = MemoryStore::new();
    for saved in lab.store.contents().unwrap().profiles {
        keychain.put(&saved.scope, &saved.profile).unwrap();
    }
    let vault = vault_file(&lab.folder("data"));
    let store = ActiveStore::new(Box::new(keychain), vault);
    let places = LoginPlaces::in_memory();
    let profiles = || Profiles::new(&store, &lab.workspace).with_places(places.clone());
    let session = |host: &str, way: HostWay| {
        let session = profiles().host_session(&HostId::new(host), way);
        session.map_err(|error| error.to_string())
    };
    let typed = || HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let jumps = |session: HostSession| match session.target {
        SessionTarget::Ssh(target) => target.jump_hosts,
        _ => unreachable!("an SSH session"),
    };
    let saved = session("r1.yaml", HostWay::Ssh { typed: None }).unwrap();
    assert!(session("console.yaml", HostWay::Telnet)
        .unwrap()
        .origin
        .login_answers()
        .is_some());

    in_force.becomes(VAULT);
    let manager = manager();
    let r1 = session("r1.yaml", typed()).unwrap();
    let (_id, mut events) = manager.open_host(r1, SIZE, OpenOptions::default());
    settled(&mut events).await.unwrap();
    output_ending_with(&mut events, PROMPT).await;
    let on_the_way = jumps(session("behind.yaml", typed()).unwrap());
    assert_eq!(on_the_way.len(), 1);
    assert!(matches!(on_the_way[0].auth, SshAuth::Prompt));
    let console = session("console.yaml", HostWay::Telnet).unwrap();
    assert!(console.origin.login_answers().is_none());
    session("raw.yaml", HostWay::Raw).unwrap();
    profiles().logins_waiting().unwrap();

    // An open session asks for a login when it reconnects.
    let again = Reconnection::work_out(&saved.origin, Some(&profiles())).unwrap();
    let Reconnection::Again(again) = again else {
        panic!("not worked out again");
    };
    let SessionTarget::Ssh(target) = &again.target else {
        panic!("no SSH session");
    };
    assert!(matches!(target.auth, SshAuth::Prompt));
    let note = again.note.unwrap();
    assert!(note.contains("lab is not used, so type"), "{note}");
    assert!(note.contains(VAULT_NEEDED), "{note}");

    // A tab that logs in by itself is told to ask for a login; a profile that
    // was never set up here is still that.
    let login = |host: &str| profiles().login(&HostId::new(host)).unwrap();
    let HostLogin::Withheld { profile, why } = login("r1.yaml") else {
        panic!("{:?}", login("r1.yaml"));
    };
    assert_eq!(profile, "lab");
    assert!(why.to_string().contains(VAULT_NEEDED), "{why}");
    let elsewhere = HostLogin::NotSetUp {
        profile: "elsewhere".into(),
    };
    assert_eq!(login("new.yaml"), elsewhere);

    // Nowhere to type a username for the system's ssh.
    let system = |host: &str| profiles().system_ssh_host(&HostId::new(host));
    let refused = system("r1.yaml").unwrap_err().to_string();
    assert!(refused.contains(VAULT_NEEDED), "{refused}");
    system("new.yaml").unwrap();

    // Nor for a jump host on the way of a script.
    let behind = HostId::new("behind.yaml");
    let plan = tunnel::plan(
        &lab.workspace,
        &profiles(),
        &known_hosts(),
        std::slice::from_ref(&behind),
        &[],
    );
    let [tunnel::Planned::Refused { reason, .. }] = &plan.hosts[..] else {
        panic!("{plan:?}");
    };
    assert!(reason.contains("its jump host r1.yaml: "), "{reason}");
    assert!(reason.contains(VAULT_NEEDED), "{reason}");
    let plan = job::plan(
        &lab.workspace,
        &profiles(),
        &job::JobTarget::Hosts { ids: vec![behind] },
        &JobStep::Script {
            path: "scripts/show.py".into(),
        },
    )
    .unwrap();
    let reason = &plan.skipped[0].message;
    assert!(reason.contains("its jump host r1.yaml: "), "{reason}");
    assert!(reason.contains(VAULT_NEEDED), "{reason}");

    // A job names what is wrong with the profile over telnet too.
    let console = folder("Consoles");
    let plan = job::plan(&lab.workspace, &profiles(), &console, &snippet("Size")).unwrap();
    let [new, saved] = &plan.skipped[..] else {
        panic!("{plan:?}");
    };
    assert!(new.message.contains("elsewhere is not set up"), "{new:?}");
    assert!(saved.message.contains(VAULT_NEEDED), "{saved:?}");

    store.turn_on(MASTER, MASTER).unwrap();
    session("r1.yaml", HostWay::Ssh { typed: None }).unwrap();
    assert!(matches!(
        jumps(session("behind.yaml", typed()).unwrap())[0].auth,
        SshAuth::Password(_)
    ));
}

/// What was read from the keychain before the rule came goes with it, once:
/// what a session keeps for its reconnects, and what else holds logins.
#[tokio::test(flavor = "multi_thread")]
async fn vault_required_drops_the_logins_read_before() {
    let in_force = policy("");
    let logins = Logins::new().await;
    let manager = manager();
    let locker = VaultLocker::new(logins.store.clone(), manager.clone());
    let dropped = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = dropped.clone();
    locker.on_lock(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let profile_of = HostWay::Ssh { typed: None };
    let session = logins
        .profiles()
        .host_session(&HostId::new("r1.yaml"), profile_of)
        .unwrap();
    let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    settled(&mut events).await.unwrap();
    output_ending_with(&mut events, PROMPT).await;
    let plan = job::plan(
        &logins.lab.workspace,
        &logins.profiles(),
        &folder(""),
        &snippet("Size"),
    )
    .unwrap();
    let as_of = manager.logins_generation();

    // Another rule is no reason.
    in_force.becomes("vault_lock_minutes: 15\n");
    locker.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);

    in_force.becomes(VAULT);
    locker.follow_policy();
    locker.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    let connections = logins.device.connections();
    let options = JobOptions {
        logins_as_of: Some(as_of),
        ..JobOptions::default()
    };
    let report = run(&manager, plan, options, SOON).await.report;
    let said = format!("{:?}", report.hosts[0].state);
    assert!(said.contains("nothing was sent to it"), "{said}");
    assert_eq!(logins.device.connections(), connections);
    // The open session goes on, without a login to use again.
    manager.write(id, b"lines 1\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 1\r\n", PROMPT].concat()).await;
    assert_eq!(manager.forget_logins(), 0);
}

/// A login typed under the rule is kept, whatever else of the policy changes
/// and however the vault came to be off; and nothing goes for a policy that
/// only cannot be read.
#[tokio::test]
async fn vault_required_keeps_what_was_typed_since() {
    let in_force = policy(VAULT);
    let logins = Logins::new().await;
    let locker = VaultLocker::new(logins.store.clone(), manager());
    // As the app starts.
    locker.follow_policy();
    let dropped = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = dropped.clone();
    locker.on_lock(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    in_force.becomes(&format!("{VAULT}vault_lock_minutes: 15\n"));
    locker.follow_policy();
    in_force.cannot_be_read();
    locker.follow_policy();
    in_force.becomes(VAULT);
    locker.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);

    // Nor what was typed before the policy could be read at all.
    in_force.cannot_be_read();
    let late = VaultLocker::new(logins.store.clone(), manager());
    late.follow_policy();
    let counted = dropped.clone();
    late.on_lock(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    in_force.becomes(VAULT);
    late.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);

    // Once the rule went, what is read from the keychain goes with the next.
    in_force.becomes("");
    locker.follow_policy();
    in_force.cannot_be_read();
    locker.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    in_force.becomes(VAULT);
    locker.follow_policy();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

/// The same for what was typed once a vault was given up for its forgotten
/// password: the window says so, as it does for every change of the vault.
#[tokio::test]
async fn vault_required_keeps_what_was_typed_after_starting_over() {
    let in_force = policy(VAULT);
    let logins = Logins::new().await;
    logins.store.turn_on(MASTER, MASTER).unwrap();
    let locker = VaultLocker::new(logins.store.clone(), manager());
    locker.follow_policy();
    locker.lock().unwrap();
    logins.store.start_over().unwrap();
    locker.follow_policy();
    let dropped = Arc::new(AtomicBool::new(false));
    let noticed = dropped.clone();
    locker.on_lock(move || noticed.store(true, Ordering::SeqCst));
    in_force.becomes(&format!("{VAULT}vault_lock_minutes: 15\n"));
    locker.follow_policy();
    assert!(!dropped.load(Ordering::SeqCst));
}

/// Who forgot the master password can start over, and turns on another vault.
#[tokio::test]
async fn vault_required_lets_a_forgotten_password_be_started_over() {
    let _in_force = policy(VAULT);
    let logins = Logins::new().await;
    logins.store.turn_on(MASTER, MASTER).unwrap();
    logins.store.lock().unwrap();
    logins.store.start_over().unwrap();
    assert!(logins.store.needs_vault());
    let other = "another master password";
    logins.store.turn_on(other, other).unwrap();
    assert_eq!(logins.store.status(), VaultStatus::Unlocked);
}

/// An unlocked vault, and what locks it.
fn vault_to_lock() -> (tempfile::TempDir, Arc<ActiveStore>, VaultLocker) {
    let data = tempfile::TempDir::new().unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(data.path()),
    ));
    store.turn_on(MASTER, MASTER).unwrap();
    let locker = VaultLocker::new(store.clone(), manager());
    (data, store, locker)
}

/// However long the user wanted it to stay open, unless that is shorter; and
/// with a policy that comes while it is open.
#[tokio::test]
async fn vault_lock_minutes_set_are_the_most_it_stays_open() {
    let in_force = policy("");
    let (_data, store, locker) = vault_to_lock();
    let start = Moment::now();
    let after = |minutes: u64| start.after(Duration::from_secs(minutes * 60));
    locker.input_at(start);
    assert!(!locker.lock_if_idle(after(100_000)));
    in_force.becomes("vault_lock_minutes: 15\n");
    assert!(!locker.lock_if_idle(after(14)));
    assert!(locker.lock_if_idle(after(16)));
    assert_eq!(store.status(), VaultStatus::Locked);
    for (chosen, holds) in [(0, 15), (5, 5), (15, 15), (60, 15)] {
        locker.set_idle_minutes(chosen);
        assert_eq!(locker.idle_minutes(), holds);
    }
    in_force.becomes("");
    assert_eq!(locker.idle_minutes(), 60);
}

#[tokio::test]
async fn vault_lock_with_computer_required_locks_it_whatever_the_user_chose() {
    let in_force = policy("");
    let (_data, store, locker) = vault_to_lock();
    locker.set_lock_with_computer(false);
    assert!(!locker.computer_locked());
    in_force.becomes("vault_lock_with_computer: required\n");
    assert!(locker.computer_locked());
    assert_eq!(store.status(), VaultStatus::Locked);
    in_force.becomes("");
    assert!(!locker.locks_with_computer());
}

/// While the policy is kept from being read, it is as if it forbade
/// everything it might: checked at one sink, as the rules are the same.
#[tokio::test]
async fn a_policy_kept_from_being_read_is_enforced() {
    let in_force = policy("");
    in_force.cannot_be_read();
    let server = TestSshServer::start().await;
    let target = asking_for_legacy(server.port());
    let refused = opens(&manager(), target.clone()).await.unwrap_err();
    assert!(is_not_logged(&refused), "{refused}");
    assert_eq!(server.connections(), 0);

    let logs = tempfile::TempDir::new().unwrap();
    let log = LogFolder::new(logs.path()).quick_log("r1");
    let manager = manager();
    let (_id, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log));
    settled(&mut events).await.unwrap();
    assert!(!offered_legacy(&server));
}

/// With outdated algorithms forbidden, no tunnel logs in to a device for a
/// script (#667), whatever its host says; one that is open already gets no
/// new connection to it.
#[tokio::test]
async fn no_script_reaches_an_old_device_around_the_policy() {
    let in_force = policy("");
    let device = TestSshServer::start_device_with_algorithms("r1", old_device()).await;
    let lab = Lab::new(&[(
        "r1.yaml",
        support::jobs::host(&device, "ios", "legacy_crypto: true\n"),
    )]);
    let ids = [HostId::new("r1.yaml")];
    let plan = || {
        let profiles = Profiles::new(&lab.store, &lab.workspace);
        tunnel::plan_logging_in(&lab.workspace, &profiles, &known_hosts(), &ids, &[])
    };
    let exported = || {
        let limit = enodix_core::inventory::Limit::All;
        let export = enodix_core::inventory::export(&lab.workspace, &limit).unwrap();
        export.hosts[0].legacy_login
    };
    assert!(exported());
    let report = Arc::new(Mutex::new(Vec::new()));
    let kept = report.clone();
    let open = Tunnels::open(
        plan(),
        known_hosts(),
        TunnelOptions::default(),
        move |event| {
            kept.lock().unwrap().push(event.to_string());
        },
    )
    .await
    .unwrap();
    let TunnelState::Listening {
        port,
        login: Some(login),
        ..
    } = open.status()[0].state.clone()
    else {
        panic!("{:?}", open.status());
    };

    in_force.becomes(NO_LEGACY);
    assert_eq!(plan(), tunnel::TunnelPlan::default());
    assert!(!exported());
    struct Trusting;
    impl russh::client::Handler for Trusting {
        type Error = russh::Error;
        async fn check_server_key(
            &mut self,
            _key: &russh::keys::PublicKeyOrCertificate,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }
    let config = Arc::new(russh::client::Config::default());
    let mut script = russh::client::connect(config, ("127.0.0.1", port), Trusting)
        .await
        .unwrap();
    let taken = script.authenticate_password(&login.username, &login.password);
    assert!(
        taken.await.unwrap().success(),
        "it is the tunnel's own login"
    );
    assert!(script.channel_open_session().await.is_err());
    assert_eq!(device.logins(), 0);
    let said = report.lock().unwrap().join("\n");
    assert!(said.contains("your organisation does not allow"), "{said}");

    in_force.becomes("script_tunnels: forbidden\n");
    let plan = plan();
    assert!(
        matches!(&plan.hosts[..], [tunnel::Planned::Direct { .. }]),
        "{plan:?}"
    );
}
