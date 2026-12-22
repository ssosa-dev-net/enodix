//! Logging in with the key file of a FIDO security key (#124): the
//! `ed25519-sk` and `ecdsa-sk` files `ssh-keygen` makes. The security key is
//! the software one of `support::security_key`, which signs as OpenSSH's
//! `PROTOCOL.u2f` says; the test server checks the signature as OpenSSH
//! does. No test talks to a real one.

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use enodix_core::credentials::{ManagedLogin, ProfileAuth, Profiles, SecretReference};
use enodix_core::files::{BrowserEvent, ConnectError, FileBrowsers, FileConnection, TransferState};
use enodix_core::job::{JobStep, JobTarget, SkipReason};
use enodix_core::session::{
    CloseReason, ForwardConnectionEvent, ForwardConnections, HostWay, JumpHost, KeyOwner,
    LoginPrompt, OpenError, OpenOptions, RemoteForwardDecision, SecurityKeyFailure, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth, SshTarget,
    TerminalSize, TOUCH_LIMIT,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::HostId;
use russh::keys::PrivateKey;
use support::jobs::{host, profile, snippet, Lab};
use support::security_key::{most_at_once, Does, SoftwareKey, NEEDS_TOUCH};
use support::{
    known_hosts, manager, user_ca, user_certificate, write_certificate_beside, TestSshServer,
    CERT_USERNAME, KEY_THEN_PASSWORD_USERNAME, PASSWORD, PASSWORD_QUESTION, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::sync::{Mutex, OwnedMutexGuard};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const PIN: &str = "271828";
const QUEUED: &str = "another login is using your security key";

/// One test at a time in this process: the app's logins share one turn at
/// the security key, so a test beside another would be told to wait for it
/// (`cargo test`; nextest gives each test a process).
async fn alone() -> OwnedMutexGuard<()> {
    static ONE: OnceLock<Arc<Mutex<()>>> = OnceLock::new();
    ONE.get_or_init(Arc::default).clone().lock_owned().await
}

/// A security key's file for a server that knows it.
struct Site {
    server: TestSshServer,
    key: SoftwareKey,
    file: PathBuf,
    _temp: TempDir,
    /// Kept by the first site of a test ([`Site::beside`]).
    _alone: Option<OwnedMutexGuard<()>>,
}

impl Site {
    async fn new(key: SoftwareKey) -> Self {
        let site = Self::unknown(key).await;
        site.server.quirks().authorize(&site.key.public());
        site
    }

    /// A second site for the test that has `_first`.
    async fn beside(_first: &Self, key: SoftwareKey) -> Self {
        let site = Self::start(key, None).await;
        site.server.quirks().authorize(&site.key.public());
        site
    }

    /// The server does not know the key.
    async fn unknown(key: SoftwareKey) -> Self {
        let alone = alone().await;
        Self::start(key, Some(alone)).await
    }

    async fn start(key: SoftwareKey, alone: Option<OwnedMutexGuard<()>>) -> Self {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("id_sk");
        key.write(&file, None);
        Self {
            server: TestSshServer::start().await,
            key,
            file,
            _temp: temp,
            _alone: alone,
        }
    }

    fn target(&self) -> SshTarget {
        with_key(self.server.target(), &self.file)
    }

    /// The host as the messages name it.
    fn touch(&self) -> String {
        touch_for(&self.target().host)
    }

    fn open(&self, manager: &SessionManager) -> (SessionId, SessionEvents) {
        open(manager, self.target())
    }
}

fn touch_for(whom: &str) -> String {
    format!("touch your security key (id_sk) for {whom}")
}

fn with_key(target: SshTarget, file: &Path) -> SshTarget {
    SshTarget {
        username: USERNAME.into(),
        auth: key_auth(file),
        ..target
    }
}

fn key_auth(file: &Path) -> SshAuth {
    SshAuth::PrivateKey {
        key_file: file.to_owned(),
        passphrase: None,
        owner: None,
    }
}

/// Opens a terminal somebody sits at.
fn open(manager: &SessionManager, target: SshTarget) -> (SessionId, SessionEvents) {
    let options = OpenOptions {
        attended: true,
        ..OpenOptions::default()
    };
    manager.open_with(SessionTarget::Ssh(target), SIZE, options)
}

/// What a session told while it logged in.
#[derive(Default, Debug)]
struct Told {
    waits: Vec<Option<String>>,
    pane: String,
    questions: Vec<LoginPrompt>,
}

/// Follows `events` up to a question, `Connected` or `Closed` (`Err`).
async fn follow(events: &mut SessionEvents, told: &mut Told) -> Option<Result<(), CloseReason>> {
    let step = async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Waiting(what) => told.waits.push(what),
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    told.pane.push_str(&String::from_utf8_lossy(&bytes));
                }
                SessionEvent::Prompt(prompt) => {
                    told.questions.push(prompt);
                    return None;
                }
                SessionEvent::State(SessionState::Connected) => return Some(Ok(())),
                SessionEvent::State(SessionState::Closed(reason)) => return Some(Err(reason)),
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, step)
        .await
        .expect("the login goes on in time")
}

async fn logged_in(events: &mut SessionEvents) -> Told {
    let mut told = Told::default();
    let end = follow(events, &mut told).await;
    assert!(matches!(end, Some(Ok(()))), "{end:?}, {told:?}");
    told
}

/// The failure of a login's security key.
async fn refused(events: &mut SessionEvents) -> (SecurityKeyFailure, CloseReason, Told) {
    let mut told = Told::default();
    let end = follow(events, &mut told).await;
    let Some(Err(reason)) = end else {
        panic!("the login did not fail: {end:?}, {told:?}")
    };
    let CloseReason::Failed(OpenError::SecurityKey { failure, .. }) = &reason else {
        panic!("another failure: {reason:?}")
    };
    (failure.clone(), reason, told)
}

/// Waits until the session says it waits for `what`.
async fn waits_for(events: &mut SessionEvents, what: &str) {
    let waiting = async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Waiting(Some(told)) if told == what => return,
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                SessionEvent::State(SessionState::Closed(reason)) => panic!("closed: {reason:?}"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, waiting)
        .await
        .expect("the session says what it waits for");
}

#[tokio::test]
async fn both_kinds_of_key_log_in_once_touched_and_the_user_is_told() {
    for key in [SoftwareKey::ed25519(), SoftwareKey::ecdsa()] {
        let site = Site::new(key).await;
        site.key.does(Does::WaitsForTouch);
        let manager = manager();
        let (_id, mut events) = site.open(&manager);
        waits_for(&mut events, &site.touch()).await;
        assert_eq!(site.server.logins(), 0);
        site.key.touch();
        let told = logged_in(&mut events).await;
        // The wait is over, and one touch was enough.
        assert_eq!(told.waits, [None]);
        assert_eq!(site.key.asked(), [None]);
    }
}

#[tokio::test]
async fn the_touch_is_asked_for_in_the_pane_too() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let manager = manager();
    let (_id, mut events) = site.open(&manager);
    let told = logged_in(&mut events).await;
    let line = format!("--- {} ---", site.touch());
    assert_eq!(told.pane.matches(&line).count(), 1, "{:?}", told.pane);
}

/// `ssh-keygen -O no-touch-required`: the key signs at once, and the user
/// is not told to touch it.
#[tokio::test]
async fn a_key_that_needs_no_touch_does_not_ask_for_one() {
    let site = Site::new(SoftwareKey::ed25519().with_flags(0)).await;
    let manager = manager();
    let (_id, mut events) = site.open(&manager);
    let told = logged_in(&mut events).await;
    let host = site.target().host;
    let using = format!("using your security key (id_sk) for {host}");
    assert_eq!(told.waits, [Some(using), None]);
}

#[tokio::test]
async fn a_key_the_device_does_not_know_asks_for_no_touch() {
    let site = Site::unknown(SoftwareKey::ed25519()).await;
    let manager = manager();
    let (_id, mut events) = site.open(&manager);
    let mut told = Told::default();
    let end = follow(&mut events, &mut told).await;
    assert!(
        matches!(
            end,
            Some(Err(CloseReason::Failed(OpenError::AuthenticationFailed)))
        ),
        "{end:?}"
    );
    assert_eq!(told.waits, []);
    assert!(site.key.asked().is_empty());
}

#[tokio::test]
async fn a_certificate_beside_the_file_logs_in() {
    for key in [SoftwareKey::ed25519(), SoftwareKey::ecdsa()] {
        let site = Site::unknown(key).await;
        let certificate = user_certificate(&site.key.public(), CERT_USERNAME, user_ca());
        write_certificate_beside(&site.file, &certificate);
        let manager = manager();
        let target = SshTarget {
            username: CERT_USERNAME.into(),
            ..site.target()
        };
        let (_id, mut events) = open(&manager, target);
        logged_in(&mut events).await;
        assert_eq!(site.key.asked().len(), 1);
    }
}

/// The certificate is refused only once signed for: a second signature,
/// and the pane says it once.
#[tokio::test]
async fn a_refused_certificate_leaves_the_key_to_log_in() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let stranger = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let certificate = user_certificate(&site.key.public(), USERNAME, &stranger);
    write_certificate_beside(&site.file, &certificate);
    let manager = manager();
    let (_id, mut events) = site.open(&manager);
    let told = logged_in(&mut events).await;
    assert_eq!(site.key.asked().len(), 2);
    assert_eq!(told.pane.matches("security key").count(), 1);
}

#[tokio::test]
async fn an_encrypted_file_asks_for_its_passphrase_before_the_touch() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    site.key.write(&site.file, Some("open sesame"));
    let manager = manager();
    let (id, mut events) = site.open(&manager);
    let mut told = Told::default();
    assert!(follow(&mut events, &mut told).await.is_none());
    let question = told.questions.pop().unwrap();
    assert!(question.passphrase.is_some(), "{question:?}");
    assert!(told.waits.is_empty() && site.key.asked().is_empty());
    manager
        .answer_prompt(id, question.id, vec!["open sesame".into(), String::new()])
        .unwrap();
    let told = logged_in(&mut events).await;
    assert_eq!(told.waits, [Some(site.touch()), None]);
}

/// The key as a first step, then the device's own password question.
#[tokio::test]
async fn a_password_may_follow_the_key() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let manager = manager();
    let target = SshTarget {
        username: KEY_THEN_PASSWORD_USERNAME.into(),
        ..site.target()
    };
    let (id, mut events) = open(&manager, target);
    let mut told = Told::default();
    assert!(follow(&mut events, &mut told).await.is_none());
    let question = told.questions.pop().unwrap();
    assert_eq!(question.questions[0].text.trim(), PASSWORD_QUESTION.trim());
    manager
        .answer_prompt(id, question.id, vec![PASSWORD.into()])
        .unwrap();
    logged_in(&mut events).await;
}

#[tokio::test]
async fn a_pin_is_asked_for_once_hidden_and_stays_here() {
    let site = Site::new(SoftwareKey::ed25519().with_pin(PIN)).await;
    let manager = manager();
    let (id, mut events) = site.open(&manager);
    let mut told = Told::default();
    assert!(follow(&mut events, &mut told).await.is_none());
    let [question] = told.questions.as_slice() else {
        panic!("{:?}", told.questions)
    };
    assert_eq!(question.name, "Security key PIN");
    assert!(question
        .instructions
        .contains(&site.file.display().to_string()));
    assert_eq!(question.questions.len(), 1);
    assert!(!question.questions[0].echo);
    assert!(!question.instructions.contains("touched in time"));
    // The app's own question, whose answer goes nowhere else.
    assert_eq!(question.device, None);
    assert_eq!(question.sent_to, None);
    assert_eq!(question.passphrase, None);
    manager
        .answer_prompt(id, question.id, vec![PIN.into()])
        .unwrap();
    let told = logged_in(&mut events).await;
    assert_eq!(site.key.asked(), [None, Some(PIN.to_owned())]);
    assert!(!told.pane.contains(PIN));
}

/// A key whose file does not say that it wants a PIN: on Linux the answer is
/// the same for one that wants it all the same and for one that was not
/// touched before it gave up, so the question says both.
#[tokio::test]
async fn a_pin_the_key_file_does_not_speak_of_may_be_a_missed_touch() {
    let key = SoftwareKey::ed25519().with_pin(PIN).with_flags(NEEDS_TOUCH);
    let site = Site::new(key).await;
    let manager = manager();
    let (id, mut events) = site.open(&manager);
    let mut told = Told::default();
    assert!(follow(&mut events, &mut told).await.is_none());
    let question = &told.questions[0];
    assert!(
        question.instructions.contains("was not touched in time")
            && question.instructions.contains("If it has no PIN"),
        "{}",
        question.instructions
    );
    manager
        .answer_prompt(id, question.id, vec![PIN.into()])
        .unwrap();
    logged_in(&mut events).await;
}

/// Eight wrong PINs lock a security key for good: one is asked for a login.
#[tokio::test]
async fn a_wrong_pin_ends_the_login() {
    let site = Site::new(SoftwareKey::ed25519().with_pin(PIN)).await;
    let manager = manager();
    let (id, mut events) = site.open(&manager);
    let mut told = Told::default();
    assert!(follow(&mut events, &mut told).await.is_none());
    manager
        .answer_prompt(id, told.questions[0].id, vec!["000000".into()])
        .unwrap();
    let (failure, reason, told) = refused(&mut events).await;
    assert_eq!(failure, SecurityKeyFailure::PinRefused);
    // The PIN may have been right and the touch missed.
    let says = failure.to_string();
    assert!(
        says.contains("refused the PIN or was not touched in time"),
        "{says}"
    );
    assert!(told.questions.is_empty());
    assert_eq!(site.key.asked().len(), 2);
    assert!(!format!("{reason:?}").contains("000000"));
    assert_eq!(site.server.logins(), 0);
}

#[tokio::test]
async fn closing_the_tab_gives_the_request_up_and_the_next_login_gets_its_turn() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    site.key.does(Does::WaitsForTouch);
    let manager = manager();
    let (id, mut events) = site.open(&manager);
    waits_for(&mut events, &site.touch()).await;
    site.key.wait_until_asked(1).await;
    manager.close(id).unwrap();
    site.key.wait_until_given_up(1).await;

    site.key.does(Does::Signs);
    let (_id, mut events) = site.open(&manager);
    logged_in(&mut events).await;
}

/// A profile's key signs nothing once the vault is locked (#355).
#[tokio::test]
async fn a_lock_of_the_vault_ends_the_wait_for_the_touch() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    site.key.does(Does::WaitsForTouch);
    let manager = manager();
    let owner = KeyOwner {
        scope: "workspace".into(),
        profile: "lab".into(),
    };
    let target = SshTarget {
        auth: SshAuth::PrivateKey {
            key_file: site.file.clone(),
            passphrase: None,
            owner: Some(Box::new(owner)),
        },
        ..site.target()
    };
    let (_id, mut events) = open(&manager, target);
    waits_for(&mut events, &site.touch()).await;
    site.key.wait_until_asked(1).await;
    manager.forget_logins();
    let end = follow(&mut events, &mut Told::default()).await;
    assert!(
        matches!(end, Some(Err(CloseReason::Failed(OpenError::VaultLocked)))),
        "{end:?}"
    );
    site.key.wait_until_given_up(1).await;
    assert_eq!(site.server.logins(), 0);
}

#[tokio::test]
async fn two_logins_at_once_ask_one_after_the_other() {
    let first = Site::new(SoftwareKey::ed25519()).await;
    let second = Site::beside(&first, SoftwareKey::ecdsa()).await;
    first.key.does(Does::WaitsForTouch);
    let manager = manager();
    let (_id, mut first_events) = first.open(&manager);
    first.key.wait_until_asked(1).await;
    let (_id, mut second_events) = second.open(&manager);
    waits_for(&mut second_events, QUEUED).await;
    assert!(second.key.asked().is_empty());

    first.key.touch();
    logged_in(&mut first_events).await;
    let told = logged_in(&mut second_events).await;
    assert_eq!(told.waits, [None, Some(second.touch()), None]);
    assert_eq!(most_at_once(), 1);
}

#[tokio::test]
async fn a_security_key_that_does_not_sign_ends_the_login_saying_why() {
    let failures = [
        (
            SecurityKeyFailure::NotFound,
            "not plugged in; plug it in and connect again",
        ),
        (SecurityKeyFailure::Cancelled, "the request was cancelled"),
        (SecurityKeyFailure::TimedOut, "not touched in time"),
        (
            SecurityKeyFailure::Unavailable("no such thing here".into()),
            "no such thing here",
        ),
    ];
    for (failure, says) in failures {
        let site = Site::new(SoftwareKey::ed25519()).await;
        site.key.does(Does::Fails(failure.clone()));
        let manager = manager();
        let (_id, mut events) = site.open(&manager);
        let (failed, reason, told) = refused(&mut events).await;
        assert_eq!(failed, failure);
        let CloseReason::Failed(error) = &reason else {
            unreachable!()
        };
        let message = error.to_string();
        assert!(
            message.contains(&site.file.display().to_string()) && message.contains(says),
            "{message}"
        );
        assert_eq!(told.waits, [Some(site.touch()), None]);
        // Asked once: no second touch, no other method, and no other try
        // by itself.
        assert_eq!(site.key.asked().len(), 1);
        assert_eq!(site.server.quirks().interactive_attempts(), 0);
        assert!(!reason.allows_auto_reconnect());
        assert!(reason.offers_password_login());
    }
}

/// A signature the device would refuse is not sent: it would count as a
/// failed login of the account.
#[tokio::test]
async fn a_wrong_signature_never_reaches_the_device() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    site.key.does(Does::SignsOtherData);
    let manager = manager();
    let (_id, mut events) = site.open(&manager);
    let (failure, ..) = refused(&mut events).await;
    assert!(
        matches!(&failure, SecurityKeyFailure::Failed(why) if why.contains("not a signature")),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_slow_touch_outlives_the_connect_timeout() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    site.key.does(Does::WaitsForTouch);
    let manager = manager();
    let target = SshTarget {
        connect_timeout: Duration::from_secs(2),
        ..site.target()
    };
    assert!(target.connect_timeout < TOUCH_LIMIT);
    let (_id, mut events) = open(&manager, target);
    waits_for(&mut events, &site.touch()).await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    site.key.touch();
    logged_in(&mut events).await;
}

/// A key made for a web site must not sign for anything else; the device
/// is not even connected to.
#[tokio::test]
async fn a_key_made_for_a_web_site_is_refused_before_anything_is_asked() {
    let key = SoftwareKey::ed25519().made_for("https://example.com");
    let site = Site::new(key).await;
    let manager = manager();
    for passphrase in [None, Some("open sesame")] {
        site.key.write(&site.file, passphrase);
        let (_id, mut events) = site.open(&manager);
        let (failure, _, told) = refused(&mut events).await;
        assert_eq!(
            failure,
            SecurityKeyFailure::NotForSsh {
                application: "https://example.com".into()
            }
        );
        assert!(told.waits.is_empty() && told.questions.is_empty());
    }
    assert!(site.key.asked().is_empty());
    assert_eq!(site.server.connections(), 0);
}

#[tokio::test]
async fn where_nobody_can_touch_the_key_it_is_not_asked() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    // A session nobody sits at, as a job's.
    let manager = manager();
    let (_id, mut events) = manager.open(SessionTarget::Ssh(site.target()), SIZE);
    let (failure, reason, _) = refused(&mut events).await;
    assert_eq!(failure, SecurityKeyFailure::NobodyToTouch);
    assert!(!reason.allows_auto_reconnect());
    // A file job's connection.
    let unattended = FileConnection::open_unattended(site.target(), known_hosts()).await;
    assert!(
        matches!(
            &unattended,
            Err(ConnectError::Failed(OpenError::SecurityKey {
                failure: SecurityKeyFailure::NobodyToTouch,
                ..
            }))
        ),
        "{unattended:?}"
    );
    assert!(site.key.asked().is_empty());
}

/// `router.yaml` behind `bastion.yaml`, whose profile `hop` logs in with
/// the site's key.
fn behind(site: &Site, router: &TestSshServer, key: ProfileAuth) -> Lab {
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            host(&site.server, "frr", "credential_profile: hop\n"),
        ),
        (
            "router.yaml",
            host(router, "frr", "jump_host: bastion.yaml\n"),
        ),
        ("scripts/show.py", "print('hello')\n".into()),
        ("_snippets.yaml", "Run: echo hi\n".into()),
    ]);
    let mut hop = profile("hop", USERNAME);
    hop.auth = key;
    lab.put(hop);
    lab
}

fn key_profile(file: &Path) -> ProfileAuth {
    ProfileAuth::PrivateKey {
        key_file: file.to_owned(),
        passphrase: None,
    }
}

#[tokio::test]
async fn a_jump_hosts_key_names_the_jump_host() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let router = TestSshServer::start().await;
    let target = SshTarget {
        jump_hosts: vec![JumpHost {
            name: "bastion".into(),
            host: site.target().host,
            port: site.server.port(),
            username: USERNAME.into(),
            auth: key_auth(&site.file),
            legacy_crypto: false,
            connect_timeout: WAIT,
            owner: None,
        }],
        ..router.target()
    };
    let manager = manager();
    let (_id, mut events) = open(&manager, target);
    let told = logged_in(&mut events).await;
    assert_eq!(told.waits, [Some(touch_for("the jump host bastion")), None]);
}

#[tokio::test]
async fn a_scripts_tunnel_does_not_ask_for_a_touch() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let router = TestSshServer::start().await;
    let lab = behind(&site, &router, key_profile(&site.file));
    let plan = tunnel::plan(
        &lab.workspace,
        &Profiles::new(&lab.store, &lab.workspace),
        &known_hosts(),
        &[HostId::new("router.yaml")],
        &[],
    );
    let tunnels = Tunnels::open(plan, known_hosts(), TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    // Refused when it opens, or when something connects through it.
    if let TunnelState::Listening { port, .. } = tunnels.status()[0].state {
        use tokio::io::AsyncReadExt;
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut read = Vec::new();
        let _ = tokio::time::timeout(WAIT, socket.read_to_end(&mut read))
            .await
            .expect("the tunnel refuses");
        assert_eq!(read, b"");
    }
    assert!(site.key.asked().is_empty());
}

#[tokio::test]
async fn jobs_leave_out_a_host_whose_login_needs_a_touch() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let router = TestSshServer::start().await;
    let expected = |id: &str| SkipReason::KeyNeedsTouch {
        key_file: site.file.display().to_string(),
        jump_host: (id != "bastion.yaml").then(|| "bastion.yaml".into()),
    };
    let local = TempDir::new().unwrap();
    let config = local.path().join("config.txt");
    std::fs::write(&config, "hello").unwrap();
    let managed = ProfileAuth::Managed(Box::new(ManagedLogin {
        auth: key_profile(&site.file),
        secret: Some(SecretReference::Pass {
            entry: "lab/passphrase".into(),
        }),
        enable_secret: None,
    }));
    let send = || JobStep::SendFile {
        file: config.display().to_string(),
        destination: "/tmp".into(),
        overwrite: false,
    };
    let script = JobStep::Script {
        path: "scripts/show.py".into(),
    };
    // Its own login, or a jump host's; the file as it is, encrypted, with
    // its passphrase in a secret manager, and made to need no touch.
    let checks = |lab: &Lab, steps: &[(&str, JobStep)]| {
        for (id, step) in steps {
            let target = JobTarget::Hosts {
                ids: vec![HostId::new(*id)],
            };
            let plan = lab.plan(&target, step);
            assert!(plan.hosts.is_empty(), "{id}: {:?}", plan.hosts);
            assert_eq!(plan.skipped[0].reason, expected(id), "{id}");
            assert!(
                plan.skipped[0].message.contains("needs a touch"),
                "{}",
                plan.skipped[0].message
            );
        }
    };
    let all = [
        ("bastion.yaml", snippet("Run")),
        ("bastion.yaml", send()),
        ("router.yaml", snippet("Run")),
        ("router.yaml", send()),
        ("router.yaml", script),
    ];
    let lab = behind(&site, &router, key_profile(&site.file));
    checks(&lab, &all);
    site.key.write(&site.file, Some("open sesame"));
    checks(&lab, &all);
    checks(&behind(&site, &router, managed), &all);
    let site_key = SoftwareKey::ed25519().with_flags(0);
    site_key.write(&site.file, None);
    checks(&lab, &all);
}

/// A key that signs without the security key is no reason to leave a host
/// out.
#[tokio::test]
async fn jobs_keep_a_host_with_an_ordinary_key() {
    let site = Site::unknown(SoftwareKey::ed25519()).await;
    let router = TestSshServer::start().await;
    site.server.write_client_key(&site.file, None);
    let lab = behind(&site, &router, key_profile(&site.file));
    let target = JobTarget::Hosts {
        ids: vec![HostId::new("router.yaml")],
    };
    let plan = lab.plan(&target, &snippet("Run"));
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
}

async fn next<T>(events: &mut tokio::sync::mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// The next event says what is waited for.
macro_rules! assert_waiting {
    ($events:expr, $kind:path, $what:expr) => {
        match next($events).await {
            $kind { text } => assert_eq!(text, $what),
            other => panic!("expected what is waited for, got {other:?}"),
        }
    };
}

#[tokio::test]
async fn the_files_tab_says_what_it_waits_for() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let remote = TempDir::new().unwrap();
    site.server.serve_sftp(remote.path());
    let browsers = FileBrowsers::new();
    let (_id, mut events) = browsers.open("r1", site.target(), known_hosts(), None, None);
    assert_waiting!(&mut events, BrowserEvent::Waiting, Some(site.touch()));
    assert_waiting!(&mut events, BrowserEvent::Waiting, None);
    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
}

/// Over SCP each transfer logs in, so each asks for a touch.
#[tokio::test]
async fn over_scp_a_transfer_cancelled_at_the_touch_takes_its_notice_with_it() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let remote = TempDir::new().unwrap();
    site.server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open("r1", site.target(), known_hosts(), None, None);
    assert_waiting!(&mut events, BrowserEvent::Waiting, Some(site.touch()));
    assert_waiting!(&mut events, BrowserEvent::Waiting, None);
    let event = next(&mut events).await;
    assert!(
        matches!(event, BrowserEvent::TransferOnly { .. }),
        "{event:?}"
    );

    let local = TempDir::new().unwrap();
    let file = local.path().join("a.cfg");
    std::fs::write(&file, "hostname a\n").unwrap();
    site.key.does(Does::WaitsForTouch);
    let (added, _watch) = browsers.send(id, file.clone(), "/a.cfg").unwrap();
    assert_waiting!(&mut events, BrowserEvent::Waiting, Some(site.touch()));
    assert!(browsers.cancel_transfer(added.id));
    assert_waiting!(&mut events, BrowserEvent::Waiting, None);
    site.key.wait_until_given_up(1).await;

    // The next one asks again, and goes through once touched.
    let (_, mut watch) = browsers.send(id, file, "/a.cfg").unwrap();
    assert_waiting!(&mut events, BrowserEvent::Waiting, Some(site.touch()));
    site.key.touch();
    assert_waiting!(&mut events, BrowserEvent::Waiting, None);
    let done = async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Done { .. }
        ) {
            watch.changed().await;
        }
    };
    tokio::time::timeout(WAIT, done).await.expect("it is sent");
}

#[tokio::test]
async fn the_forwards_tab_says_what_it_waits_for() {
    let site = Site::new(SoftwareKey::ed25519()).await;
    let forwards = "credential_profile: keyed\nforwards:\n  web: L 0:127.0.0.1:9\n";
    let lab = Lab::new(&[("r1.yaml", host(&site.server, "frr", forwards))]);
    let mut keyed = profile("keyed", USERNAME);
    keyed.auth = key_profile(&site.file);
    lab.put(keyed);
    let manager = manager();
    let tabs = ForwardConnections::new(&manager);
    let id = HostId::new("r1.yaml");
    let session = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&id, HostWay::Ssh { typed: None })
        .unwrap();
    let forwards = lab.workspace.resolve_host(&id).unwrap().port_forwards();
    let (tab, mut events) = tabs.open(session, forwards, tabs.locks(), None).unwrap();
    let mut waits = Vec::new();
    loop {
        match next(&mut events).await {
            ForwardConnectionEvent::Forward { question } => tabs.decide_forward(
                tab,
                question.id,
                &question.spec,
                RemoteForwardDecision::OpenThisSession,
            ),
            ForwardConnectionEvent::Waiting { text } => waits.push(text),
            ForwardConnectionEvent::Connected { .. } => break,
            ForwardConnectionEvent::Forwards { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(waits, [Some(site.touch()), None]);
}
