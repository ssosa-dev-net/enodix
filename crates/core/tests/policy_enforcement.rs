//! What a policy (#176) does, setting by setting, on every way the program
//! connects: a session, a file connection, a job, a tunnel, a jump host.
//! Judged by what the server saw and what the user reads.
//!
//! The policy is replaced for the whole process, so the tests take turns.

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::files::FileConnection;
use enodix_core::policy::{self, Policy, Reading};
use enodix_core::preferences::Preferences;
use enodix_core::session::{
    system_ssh_target_asking, AlgorithmKind, CloseReason, NegotiationFailure, OpenError,
    OpenOptions, SessionEvent, SessionEvents, SessionManager, SessionState, SessionTarget, SshAuth,
    SshTarget, TerminalSize, LEGACY_ALGORITHMS,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::update::{InstallKind, InstallRefused, UpdateChecker, UpdateSource, UpdateStatus};
use enodix_core::workspace::HostId;
use russh::kex::dh::groups::{DH_GROUP1, DH_GROUP14};
use russh::keys::Algorithm;
use russh::{kex, Preferred};
use support::algorithms::{old_device, FakeDevice, Offer};
use support::http::TestHttpServer;
use support::jobs::{approved, folder, run, snippet, Lab};
use support::{known_hosts, manager, TestSshServer};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const SOON: Duration = Duration::from_secs(30);

const NO_LEGACY: &str = "legacy_crypto: forbidden\n";
const NOT_ALLOWED: &str = "it needs outdated algorithms, which your organisation does not allow";

/// The policy of this process while it lives; one test at a time.
struct InForce {
    _turn: MutexGuard<'static, ()>,
}

fn policy(text: &str) -> InForce {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let in_force = InForce { _turn: turn };
    in_force.becomes(text);
    in_force
}

impl InForce {
    fn becomes(&self, text: &str) {
        let policy = if text.is_empty() {
            Policy::default()
        } else {
            Policy::for_tests(text)
        };
        assert!(policy.is_fully_applied());
        policy::replace_for_tests(Some(policy));
    }
}

impl Drop for InForce {
    fn drop(&mut self) {
        policy::replace_for_tests(None);
    }
}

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

async fn fails(target: SshTarget) -> NegotiationFailure {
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
        assert_eq!(*state, enodix_core::job::HostState::Done);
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
/// SHA-2 (the guide says so): refusing them would lock people out of
/// servers that are otherwise modern enough.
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
    opens(&manager(), target).await.unwrap();
    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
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

/// While the policy is kept from being read, it is as if it forbade
/// everything it might: checked at one sink, as the rules are the same.
#[tokio::test]
async fn a_policy_kept_from_being_read_is_enforced() {
    let _in_force = policy("");
    let watcher = policy::Watcher::reading_with(
        PathBuf::from("the policy"),
        policy::Timing {
            first_tries: Duration::ZERO,
            ..policy::Timing::default()
        },
        || Reading::KeptAway {
            reason: "in use".into(),
            exists: true,
        },
    );
    policy::replace_for_tests(Some((*watcher.in_force()).clone()));
    let server = TestSshServer::start().await;
    opens(&manager(), asking_for_legacy(server.port()))
        .await
        .unwrap();
    assert!(!offered_legacy(&server));
}
