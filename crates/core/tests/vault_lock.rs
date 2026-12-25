//! Locking the vault while the app runs (#96): on demand, after so many
//! minutes without input, and when the computer locks or sleeps. Locking wipes the vault's key and what was read
//! from it, the credential agent answers "locked", open sessions stay
//! connected, and the logins sessions keep for their reconnects are
//! dropped: a reconnect with a stored login waits for the master password,
//! one with a typed login asks for the password again.

mod support;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::credentials::{
    vault_file, ActiveStore, AgentAccess, AgentEndpoint, AgentServer, AgentStore,
    CredentialProfile, CredentialStore, KdfParams, MemoryStore, Moment, ProfileAuth, Profiles,
    StoreContents, Vault, VaultError, VaultLocker, VaultStatus, MAX_IDLE_LOCK_MINUTES,
};
use enodix_core::job::{self, HostState, JobEvent, HOST_VAULT_LOCKED};
use enodix_core::preferences::Preferences;
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostWay, OpenError, OpenOptions, OutputOptions, ReconnectRefused,
    Reconnection, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth,
    SshTarget, TerminalSize, TypedLogin,
};
use enodix_core::workspace::{HostId, Workspace};
use support::jobs::{
    approved, folder as jobs_folder, follow, host_at, profile as job_profile, snippet,
    Lab as JobLab, Ran,
};
use support::{
    next_prompt, next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const MASTER: &str = "correct horse battery staple";

/// A workspace with the host `r1` (a test server at `port`, logging in with
/// the profile `lab`), and the app's store with the vault on and unlocked,
/// holding that profile.
struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: Arc<ActiveStore>,
}

impl Lab {
    fn new(port: u16) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("lab");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("r1.yaml"),
            format!("address: 127.0.0.1\nport: {port}\ncredential_profile: lab\n"),
        )
        .unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let store = Arc::new(ActiveStore::new(
            Box::new(MemoryStore::new()),
            vault_file(&data),
        ));
        store.turn_on(MASTER, MASTER).unwrap();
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
        Self {
            temp,
            workspace,
            store,
        }
    }

    fn data(&self) -> std::path::PathBuf {
        self.temp.path().join("data")
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&*self.store, &self.workspace)
    }

    fn open(&self, manager: &SessionManager, way: HostWay) -> (SessionId, SessionEvents) {
        let session = self
            .profiles()
            .host_session(&HostId::new("r1.yaml"), way)
            .unwrap();
        manager.open_host(session, SIZE, OpenOptions::default())
    }

    fn reconnection(
        &self,
        manager: &SessionManager,
        id: SessionId,
    ) -> Result<Reconnection, ReconnectRefused> {
        let origin = manager.origin(id).unwrap().expect("a session to a host");
        Reconnection::work_out(&origin, Some(&self.profiles()))
    }
}

const PROFILE: HostWay = HostWay::Ssh { typed: None };

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

/// Ends a connected session from the device's side.
async fn exit(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.write(id, b"exit\r".to_vec()).unwrap();
    loop {
        if let SessionState::Closed(_) = next_state(events).await {
            return;
        }
    }
}

/// The session asks for the password alone (the username is kept), is
/// given it, and connects.
async fn asks_for_the_password(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    let prompt = next_prompt(events).await;
    let questions: Vec<_> = prompt.questions.iter().map(|q| q.text.as_str()).collect();
    assert_eq!(questions, ["Password: "]);
    manager.answer(id, vec![PASSWORD.into()]).unwrap();
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

fn serve(folder: &Path, store: Arc<dyn CredentialStore>, scope: &str) -> AgentServer {
    let access = AgentAccess::open_to(scope);
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    AgentServer::start(AgentEndpoint::for_data_folder(folder), store, access)
        .expect("the agent starts")
}

#[test]
fn locking_wipes_the_vault_and_the_agent_answers_locked() {
    let lab = Lab::new(1);
    let _server = serve(
        &lab.data(),
        lab.store.clone(),
        &lab.workspace.credential_scope(),
    );
    let agent = AgentStore::connect(&AgentEndpoint::for_data_folder(&lab.data()))
        .unwrap()
        .expect("an agent is listening");
    let host = HostId::new("r1.yaml");
    assert_eq!(
        Profiles::new(&agent, &lab.workspace)
            .host_profile(&host)
            .unwrap()
            .username,
        USERNAME
    );
    let locker = VaultLocker::new(lab.store.clone(), support::manager());

    assert!(locker.lock().unwrap(), "it was unlocked");

    assert_eq!(lab.store.status(), VaultStatus::Locked);
    assert_eq!(agent.status().unwrap(), VaultStatus::Locked);
    let refused = Profiles::new(&agent, &lab.workspace)
        .host_profile(&host)
        .unwrap_err();
    assert!(refused.to_string().contains("locked"), "{refused}");
    let refused = lab.profiles().host_profile(&host).unwrap_err();
    assert!(refused.to_string().contains("locked"), "{refused}");
    assert!(lab.profiles().vault_locked());
    // Locking a locked vault changes nothing.
    assert!(!locker.lock().unwrap());

    // The master password opens it again, for the agent too.
    lab.store.unlock(MASTER).unwrap();
    assert_eq!(agent.status().unwrap(), VaultStatus::Unlocked);
    assert_eq!(
        Profiles::new(&agent, &lab.workspace)
            .host_profile(&host)
            .unwrap()
            .username,
        USERNAME
    );
}

#[test]
fn there_is_nothing_to_lock_with_the_vault_off() {
    let temp = TempDir::new().unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(temp.path()),
    ));
    let locker = VaultLocker::new(store.clone(), support::manager());
    assert!(matches!(locker.lock(), Err(VaultError::NoVault)));
    assert_eq!(store.status(), VaultStatus::Off);
}

#[tokio::test]
async fn an_open_session_stays_connected_and_its_reconnect_waits_for_the_master_password() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = lab.open(&manager, PROFILE);
    connected(&mut events).await;

    locker.lock().unwrap();

    // Still connected: it answers.
    manager.write(id, b"echo still here\r".to_vec()).unwrap();
    output_ending_with(&mut events, PROMPT).await;
    exit(&manager, id, &mut events).await;

    // Its login is the profile's, which the locked vault keeps.
    let refused = lab.reconnection(&manager, id).unwrap_err();
    assert_eq!(refused, ReconnectRefused::VaultLocked { name: "r1".into() });
    assert!(refused.advice().unwrap().contains("master password"));

    lab.store.unlock(MASTER).unwrap();
    let Reconnection::Again(session) = lab.reconnection(&manager, id).unwrap() else {
        panic!("the host is in the open workspace");
    };
    let mut events = manager
        .reconnect_host(id, session, SIZE, OpenOptions::default())
        .unwrap();
    connected(&mut events).await;
}

#[tokio::test]
async fn a_typed_password_is_dropped_on_lock_and_asked_again() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = lab.open(
        &manager,
        HostWay::Ssh {
            typed: Some(TypedLogin {
                username: USERNAME.into(),
                password: PASSWORD.into(),
            }),
        },
    );
    connected(&mut events).await;
    exit(&manager, id, &mut events).await;

    locker.lock().unwrap();

    let Reconnection::Again(session) = lab.reconnection(&manager, id).unwrap() else {
        panic!("the host is in the open workspace");
    };
    let SessionTarget::Ssh(target) = &session.target else {
        panic!("an SSH session");
    };
    assert_eq!(target.auth, SshAuth::Prompt);
    assert_eq!(target.username, USERNAME);
    assert!(session
        .note
        .as_deref()
        .unwrap()
        .contains("dropped when the vault was locked"));
    let mut events = manager
        .reconnect_host(id, session, SIZE, OpenOptions::default())
        .unwrap();
    asks_for_the_password(&manager, id, &mut events).await;
}

#[tokio::test]
async fn a_quick_connections_password_is_dropped_on_lock_and_asked_again() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(1);
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    connected(&mut events).await;
    exit(&manager, id, &mut events).await;

    locker.lock().unwrap();

    let mut events = manager.reconnect(id, SIZE).unwrap();
    asks_for_the_password(&manager, id, &mut events).await;
    // A duplicate asks too: the password is gone from the session.
    let (copy, mut events) = manager.duplicate(id, SIZE).unwrap();
    asks_for_the_password(&manager, copy, &mut events).await;
}

#[test]
fn the_vault_locks_after_the_minutes_without_input() {
    let lab = Lab::new(1);
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let start = Moment::now();
    let minutes = |n: u64| start.after(Duration::from_secs(n * 60));

    // Off as it starts: never locks.
    assert_eq!(locker.idle_minutes(), 0);
    assert!(!locker.lock_if_idle(minutes(10_000)));

    locker.set_idle_minutes(5);
    locker.input_at(start);
    assert!(!locker.lock_if_idle(minutes(4)));
    // Input puts it off.
    locker.input_at(minutes(3));
    assert!(!locker.lock_if_idle(minutes(7)));
    assert_eq!(lab.store.status(), VaultStatus::Unlocked);
    assert!(locker.lock_if_idle(minutes(8)));
    assert_eq!(lab.store.status(), VaultStatus::Locked);
    // Locked already: nothing more to do.
    assert!(!locker.lock_if_idle(minutes(20)));

    locker.set_idle_minutes(MAX_IDLE_LOCK_MINUTES + 1);
    assert_eq!(locker.idle_minutes(), MAX_IDLE_LOCK_MINUTES);
}

#[test]
fn the_idle_lock_is_a_preference() {
    let temp = TempDir::new().unwrap();
    assert_eq!(Preferences::load(temp.path()).vault_lock_minutes, 0);
    let preferences = Preferences {
        vault_lock_minutes: 15,
        ..Preferences::default()
    };
    preferences.save(temp.path()).unwrap();
    assert_eq!(Preferences::load(temp.path()).vault_lock_minutes, 15);

    let too_long = Preferences {
        vault_lock_minutes: 1_000_000,
        ..Preferences::default()
    };
    too_long.save(temp.path()).unwrap();
    assert_eq!(
        Preferences::load(temp.path()).vault_lock_minutes,
        MAX_IDLE_LOCK_MINUTES
    );
}

/// The computer locking or going to sleep locks the vault when the user
/// wants that, as the Lock command does; noticing it is the caller's.
#[test]
fn the_computer_locking_or_sleeping_locks_the_vault_when_wanted() {
    let lab = Lab::new(1);
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let told = Arc::new(std::sync::Mutex::new(0));
    let telling = told.clone();
    locker.on_lock(move || *telling.lock().unwrap() += 1);

    // Off until the caller says (the preference is read by the caller).
    assert!(!locker.locks_with_computer());
    assert!(!locker.computer_locked());
    assert_eq!(lab.store.status(), VaultStatus::Unlocked);
    assert_eq!(*told.lock().unwrap(), 0, "nothing is dropped");

    locker.set_lock_with_computer(true);
    assert!(locker.locks_with_computer());
    assert!(locker.computer_locked());
    assert_eq!(lab.store.status(), VaultStatus::Locked);
    assert_eq!(*told.lock().unwrap(), 1, "the logins kept elsewhere go too");
    // Locked already: nothing more to do (sleep often follows the lock).
    assert!(!locker.computer_locked());
    assert_eq!(*told.lock().unwrap(), 1);

    lab.store.unlock(MASTER).unwrap();
    locker.set_lock_with_computer(false);
    assert!(!locker.computer_locked());
    assert_eq!(lab.store.status(), VaultStatus::Unlocked);
}

#[test]
fn with_the_vault_off_the_computer_locking_does_nothing() {
    let temp = TempDir::new().unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(temp.path()),
    ));
    let locker = VaultLocker::new(store.clone(), support::manager());
    locker.set_lock_with_computer(true);
    assert!(!locker.computer_locked());
    assert_eq!(store.status(), VaultStatus::Off);
}

/// On as it starts, and kept across restarts once turned off.
#[test]
fn locking_with_the_computer_is_a_preference_on_by_default() {
    let temp = TempDir::new().unwrap();
    assert!(Preferences::load(temp.path()).vault_lock_with_computer);
    assert!(Preferences::default().vault_lock_with_computer);

    let off = Preferences {
        vault_lock_with_computer: false,
        ..Preferences::default()
    };
    off.save(temp.path()).unwrap();
    let text = fs::read_to_string(temp.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("vault_lock_with_computer: false"), "{text}");
    assert!(!Preferences::load(temp.path()).vault_lock_with_computer);

    // A value of the wrong kind is the default.
    fs::write(
        temp.path().join("preferences.yaml"),
        "vault_lock_with_computer: sometimes
",
    )
    .unwrap();
    assert!(Preferences::load(temp.path()).vault_lock_with_computer);
}

/// The monotonic clock does not count time asleep on every system: a wall
/// clock past the wait locks too, and one set back does not count.
#[test]
fn time_asleep_counts_on_the_wall_clock() {
    let lab = Lab::new(1);
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    locker.set_idle_minutes(5);
    let start = Moment::now();
    locker.input_at(start);

    // A minute on the monotonic clock, the wall clock set back an hour.
    let set_back = Moment {
        monotonic: start.monotonic + Duration::from_secs(60),
        wall: start.wall - Duration::from_secs(3600),
    };
    assert!(!locker.lock_if_idle(set_back));
    // A minute on the monotonic clock, an hour asleep on the wall clock.
    let woke = Moment {
        monotonic: start.monotonic + Duration::from_secs(60),
        wall: start.wall + Duration::from_secs(3600),
    };
    assert!(locker.lock_if_idle(woke));
    assert_eq!(lab.store.status(), VaultStatus::Locked);
}

/// What else keeps logins is told at each lock (the job plans on screen,
/// the Files tabs), after the vault is locked.
#[test]
fn each_lock_tells_what_else_keeps_logins() {
    let lab = Lab::new(1);
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let store = lab.store.clone();
    let telling = told.clone();
    locker.on_lock(move || telling.lock().unwrap().push(store.status()));

    locker.lock().unwrap();

    assert_eq!(*told.lock().unwrap(), [VaultStatus::Locked]);
}

/// A lock that comes between working a reconnect's login out and keeping
/// it leaves no password behind: the reconnect is refused, as locked.
#[tokio::test]
async fn a_lock_while_a_reconnect_is_worked_out_keeps_nothing() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = lab.open(&manager, PROFILE);
    connected(&mut events).await;
    exit(&manager, id, &mut events).await;

    let as_of = manager.logins_generation();
    let Reconnection::Again(session) = lab.reconnection(&manager, id).unwrap() else {
        panic!("the host is in the open workspace");
    };
    locker.lock().unwrap();
    let Err(refused) =
        manager.reconnect_host_as_of(id, session, SIZE, OpenOptions::default(), as_of)
    else {
        panic!("a reconnect worked out before the lock was kept");
    };
    assert_eq!(refused, enodix_core::session::SessionError::VaultLocked);

    // What the session keeps is still the old, dropped login: it asks.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    asks_for_the_password(&manager, id, &mut events).await;
}

// A remembered key passphrase asked again after a lock is tested in
// `vault_lock_passphrase.rs`, a binary of its own: every lock here forgets
// the process's remembered passphrases, whichever test it belongs to.

/// A Files tab on a device with SCP only keeps its login for each
/// transfer's connection: a lock drops it, the tab is told, and its
/// transfers are refused until it logs in again.
#[tokio::test]
async fn a_files_tabs_scp_login_is_dropped_on_lock() {
    use enodix_core::files::{BrowserEvent, FileBrowsers, TransferState, VAULT_LOCKED_LOGIN};
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let lab = Lab::new(1);
    let browsers = Arc::new(FileBrowsers::new());
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let forgetting = browsers.clone();
    locker.on_lock(move || forgetting.forget_logins());
    let (id, mut events) = browsers.open("r1", server.target(), support::known_hosts(), None, None);
    async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
        tokio::time::timeout(support::WAIT, events.recv())
            .await
            .expect("an event in time")
            .expect("an event")
    }
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected transfer only, got {other:?}"),
    }

    locker.lock().unwrap();

    match next(&mut events).await {
        BrowserEvent::Lost { reason, .. } => assert_eq!(reason, VAULT_LOCKED_LOGIN),
        other => panic!("expected the login lost, got {other:?}"),
    }
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("new.cfg"), b"hostname n").unwrap();
    let (_, mut watch) = browsers
        .send(id, local.path().join("new.cfg"), "/new.cfg")
        .unwrap();
    let reason = tokio::time::timeout(support::WAIT, async {
        loop {
            if let TransferState::Failed { reason, .. } = TransferState::from(&watch.status()) {
                return reason;
            }
            watch.changed().await;
        }
    })
    .await
    .expect("the transfer ends");
    assert!(reason.contains("vault was locked"), "{reason}");
    assert!(!remote.path().join("new.cfg").exists());
}

/// A telnet host that answers its device's login from the profile (#131)
/// keeps those answers for its reconnects: a lock drops them. Worked out
/// again, the reconnect waits for the master password; made as before, it
/// leaves the device's questions to the user.
#[tokio::test]
async fn a_telnet_hosts_login_answers_are_dropped_on_lock() {
    use enodix_core::session::SessionEvent;
    use support::telnet::{
        TestTelnetServer, ENABLE_SECRET, PASSWORD_PROMPT, TELNET_PRIVILEGED_PROMPT, TELNET_PROMPT,
        USERNAME_PROMPT,
    };

    /// The output until it ends with `expected`, acknowledged, and how
    /// many login answers were reported meanwhile.
    async fn shown_until(events: &mut SessionEvents, expected: &[u8]) -> usize {
        let mut shown = Vec::new();
        let mut answered = 0;
        tokio::time::timeout(support::WAIT, async {
            while !shown.ends_with(expected) {
                match events.next().await {
                    Some(SessionEvent::Output(bytes)) => {
                        events.acknowledge(bytes.len());
                        shown.extend_from_slice(&bytes);
                    }
                    Some(SessionEvent::LoginAnswered(_)) => answered += 1,
                    Some(_) => {}
                    None => panic!("the session went away"),
                }
            }
        })
        .await
        .expect("the output in time");
        answered
    }

    let server = TestTelnetServer::start().await;
    let mut lab = Lab::new(1);
    fs::write(
        lab.workspace.root().join("t1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: telnet\ncredential_profile: lab\nplatform: ios\nanswer_login: true\nenter_enable: true\n",
            server.port()
        ),
    )
    .unwrap();
    assert!(lab.workspace.refresh().unwrap());
    // The profile with an enable secret: entering enable mode keeps it in
    // the login answers too (#131).
    lab.store
        .put(
            &lab.workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: Some(ENABLE_SECRET.into()),
            },
        )
        .unwrap();
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let session = lab
        .profiles()
        .host_session(&HostId::new("t1.yaml"), HostWay::Telnet)
        .unwrap();
    let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    assert!(shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await >= 2);
    assert_eq!(server.logins().len(), 1);
    assert_eq!(server.enables(), [ENABLE_SECRET]);
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}

    locker.lock().unwrap();

    let origin = manager.origin(id).unwrap().expect("a session to a host");
    assert!(origin.login_answers().is_none());
    assert!(matches!(
        Reconnection::work_out(&origin, Some(&lab.profiles())),
        Err(ReconnectRefused::VaultLocked { .. })
    ));
    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(shown_until(&mut events, USERNAME_PROMPT).await, 0);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(server.logins().len(), 1, "nothing was answered");
    // Logged in by hand: the enable secret is not sent either.
    manager
        .write(id, format!("{USERNAME}\r").into_bytes())
        .unwrap();
    assert_eq!(shown_until(&mut events, PASSWORD_PROMPT).await, 0);
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    assert_eq!(shown_until(&mut events, TELNET_PROMPT).await, 0);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(server.enables().len(), 1, "no enable secret was sent");
}

/// A session whose login was worked out just before a lock is not opened
/// after it: nothing of that login is kept (#96).
#[tokio::test]
async fn a_session_worked_out_before_a_lock_is_not_opened_after_it() {
    let lab = Lab::new(1);
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let as_of = manager.logins_generation();
    let session = lab
        .profiles()
        .host_session(&HostId::new("r1.yaml"), PROFILE)
        .unwrap();

    locker.lock().unwrap();

    let Err(refused) = manager.open_host_as_of(session, SIZE, OpenOptions::default(), as_of) else {
        panic!("a session worked out before the lock was opened");
    };
    assert_eq!(refused, enodix_core::session::SessionError::VaultLocked);
    let quick = SessionTarget::Ssh(SshTarget {
        auth: SshAuth::Password(PASSWORD.into()),
        ..support::target_at("127.0.0.1", 1)
    });
    assert!(manager
        .open_with_as_of(quick, SIZE, OpenOptions::default(), as_of)
        .is_err());
}

/// A Files tab still logging in when the vault is locked (here, waiting
/// on its host-key question) does not go on with the login it read: over
/// SFTP it fails saying so, and an SCP-only device's login starts dropped.
/// Waiting at its host-key card, it ends at the lock and sends nothing
/// (#355).
#[tokio::test]
async fn a_files_tab_logging_in_at_a_lock_keeps_nothing() {
    use enodix_core::files::{BrowserEvent, FileBrowsers};
    use enodix_core::known_hosts::KnownHosts;
    use enodix_core::session::HostKeyDecision;
    async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
        tokio::time::timeout(support::WAIT, events.recv())
            .await
            .expect("an event in time")
            .expect("an event")
    }
    let lab = Lab::new(1);
    let browsers = Arc::new(FileBrowsers::new());
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let forgetting = browsers.clone();
    locker.on_lock(move || forgetting.forget_logins());

    // SFTP.
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    let (id, mut events) =
        browsers.open("r1", server.target(), KnownHosts::in_memory(), None, None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::HostKey { .. }
    ));
    locker.lock().unwrap();
    // Too late: the card ended at the lock, and its stored password is
    // never sent (#355).
    browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
    match next(&mut events).await {
        BrowserEvent::Failed { reason, .. } => {
            assert_eq!(reason, OpenError::VaultLocked.to_string())
        }
        other => panic!("expected a failure, got {other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.logins(), 0, "the stored password was not sent");

    // SCP only.
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let (id, mut events) =
        browsers.open("r2", server.target(), KnownHosts::in_memory(), None, None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::HostKey { .. }
    ));
    locker.lock().unwrap();
    // Too late: the card ended at the lock, and its stored password is
    // never sent (#355).
    browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
    match next(&mut events).await {
        BrowserEvent::Failed { reason, .. } => {
            assert_eq!(reason, OpenError::VaultLocked.to_string())
        }
        other => panic!("expected a failure, got {other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.logins(), 0, "the stored password was not sent");
}

/// A Files tab whose target was read just before a lock (the shell reads
/// `locks` before the profile) does not go on with it once logged in.
#[tokio::test]
async fn a_files_tab_whose_login_was_read_before_a_lock_keeps_nothing() {
    use enodix_core::files::{BrowserEvent, FileBrowsers, VAULT_LOCKED_WHILE_LOGGING_IN};
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    let browsers = FileBrowsers::new();
    let as_of = browsers.locks();
    let target = server.target();

    browsers.forget_logins();

    let (_, mut events) = browsers.open_checking_as_of(
        "r1",
        target,
        support::known_hosts(),
        None,
        None,
        Default::default(),
        Vec::new(),
        as_of,
    );
    let event = tokio::time::timeout(support::WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event");
    match event {
        BrowserEvent::Failed { reason, .. } => assert_eq!(reason, VAULT_LOCKED_WHILE_LOGGING_IN),
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// A folder sent from an SCP-only Files tab (#165) goes through the tab's
/// own login: a lock between its plan and its start drops that login, and
/// every file of it is refused, nothing sent.
#[tokio::test]
async fn a_folder_transfer_after_a_lock_sends_nothing() {
    use enodix_core::files::{BrowserEvent, FileBrowsers};
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let lab = Lab::new(1);
    let browsers = Arc::new(FileBrowsers::new());
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let forgetting = browsers.clone();
    locker.on_lock(move || forgetting.forget_logins());
    let (id, mut events) = browsers.open(
        "r1",
        server.target(),
        support::known_hosts(),
        Some("/".into()),
        None,
    );
    let event = tokio::time::timeout(support::WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event");
    assert!(
        matches!(event, BrowserEvent::TransferOnly { .. }),
        "{event:?}"
    );
    let local = TempDir::new().unwrap();
    let top = local.path().join("top");
    fs::create_dir_all(&top).unwrap();
    fs::write(top.join("a.cfg"), b"hostname a").unwrap();
    fs::write(top.join("b.cfg"), b"hostname b").unwrap();
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();

    locker.lock().unwrap();

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = tokio::time::timeout(support::WAIT, browsers.folder_summary(started.run))
        .await
        .expect("the folder ends in time")
        .expect("a summary");
    assert_eq!(summary.done, 0);
    assert_eq!(summary.failed_count, 2);
    assert!(
        summary
            .failed
            .iter()
            .all(|failure| failure.reason.contains("vault was locked")),
        "{:?}",
        summary.failed
    );
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);
}

/// A synchronisation (#165) on a Files tab connected over SFTP: the
/// connection stays after a lock, as an open session does, but nothing is
/// deleted once the vault was locked since the comparison.
#[tokio::test]
async fn a_sync_deletes_nothing_after_a_lock() {
    use enodix_core::files::{BrowserEvent, FileBrowsers, SyncMode};
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_sftp(remote.path());
    fs::write(remote.path().join("extra.cfg"), b"only on the device").unwrap();
    let lab = Lab::new(1);
    let browsers = Arc::new(FileBrowsers::new());
    let locker = VaultLocker::new(lab.store.clone(), support::manager());
    let forgetting = browsers.clone();
    locker.on_lock(move || forgetting.forget_logins());
    let (id, mut events) = browsers.open(
        "r1",
        server.target(),
        support::known_hosts(),
        Some("/".into()),
        None,
    );
    let event = tokio::time::timeout(support::WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event");
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"hostname a").unwrap();
    let plan = browsers
        .plan_sync(id, local.path(), "/", SyncMode::Up, true)
        .await
        .unwrap();
    assert_eq!(plan.delete_count, 1);

    locker.lock().unwrap();

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = tokio::time::timeout(support::WAIT, browsers.folder_summary(started.run))
        .await
        .expect("the run ends in time")
        .expect("a summary");
    assert_eq!(summary.deleted, 0, "{summary:?}");
    assert!(
        summary
            .deletes_held
            .as_deref()
            .is_some_and(|why| why.contains("vault was locked")),
        "{summary:?}"
    );
    assert!(remote.path().join("extra.cfg").exists());
}

// A running job (#96, part 3): its hosts that have not connected yet lose
// their logins at the lock and fail without connecting; the host running
// finishes.

/// Long enough for any of these jobs.
const JOB_WITHIN: Duration = Duration::from_secs(60);

/// Runs `plan` one host at a time and locks (as the vault does, through
/// the session manager) once a host's output shows `pausing`: the host
/// running then, whose id comes back with the run.
async fn locked_mid_run(
    manager: &SessionManager,
    plan: job::JobPlan,
    pausing: &str,
) -> (Ran, HostId) {
    let options = job::JobOptions {
        parallel: 1,
        command_timeout: Duration::from_secs(20),
        ..approved(&plan)
    };
    let started = job::start(manager, plan, options).unwrap();
    let mut shown: std::collections::HashMap<HostId, String> = Default::default();
    let mut running = None;
    let ran = follow(started, JOB_WITHIN, |_, event| {
        if let JobEvent::Output { host, text } = event {
            let seen = shown.entry(host.clone()).or_default();
            seen.push_str(text);
            if running.is_none() && seen.contains(pausing) {
                manager.forget_logins();
                running = Some(host.clone());
            }
        }
    })
    .await;
    (ran, running.expect("a host paused"))
}

/// The host running at the lock finished; every other one failed without
/// connecting, saying the vault was locked.
fn only_the_running_host_ran(ran: &Ran, running: &HostId) {
    assert_eq!(ran.report.hosts.len(), 2);
    for host in &ran.report.hosts {
        if host.id == *running {
            assert_eq!(host.state, HostState::Done, "{}", host.output);
            continue;
        }
        assert_eq!(ran.failure(host.id.as_str()), HOST_VAULT_LOCKED);
        let states = &ran.states()[&host.id];
        assert!(
            !states.contains(&HostState::Connecting),
            "{} connected: {states:?}",
            host.id
        );
    }
}

/// The profile `lab` with `enable_secret`.
fn enabling(enable_secret: &str) -> CredentialProfile {
    job_profile("lab", USERNAME).with_enable_secret(enable_secret)
}

/// A host on the serial port `port` that answers its login from `lab`.
fn console_host(port: &str) -> String {
    format!(
        "address: 192.0.2.10\nplatform: ios\nprotocol: serial\nserial:\n  port: {port}\nanswer_login: true\ncredential_profile: lab\n"
    )
}

#[tokio::test]
async fn a_lock_mid_job_stops_the_telnet_hosts_still_waiting() {
    use support::telnet::{TestTelnetServer, ENABLE_SECRET};
    let device = TestTelnetServer::start().await;
    let telnet = host_at(
        device.port(),
        "ios",
        "protocol: telnet\nanswer_login: true\n",
    );
    let lab = JobLab::new(&[
        ("Site/t1.yaml", telnet.clone()),
        ("Site/t2.yaml", telnet),
        ("_snippets.yaml", "Pause: pause 1500\n".into()),
    ]);
    lab.put(enabling(ENABLE_SECRET));
    let plan = lab.plan(&jobs_folder("Site"), &snippet("Pause"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);

    let (ran, running) = locked_mid_run(&support::manager(), plan, "pause 1500").await;

    only_the_running_host_ran(&ran, &running);
    assert_eq!(device.logins().len(), 1, "the waiting host never logged in");
    assert_eq!(device.enables().len(), 1);
}

#[tokio::test]
async fn a_lock_mid_job_stops_the_serial_hosts_still_waiting() {
    use support::console::{TestConsole, ENABLE_SECRET};
    use support::serial::VirtualSerialPorts;
    let ports = VirtualSerialPorts::new();
    let consoles = [
        TestConsole::start(ports.add("COM3", "USB Serial Port")),
        TestConsole::start(ports.add("COM4", "USB Serial Port")),
    ];
    let lab = JobLab::new(&[
        ("Site/sw1.yaml", console_host("COM3")),
        ("Site/sw2.yaml", console_host("COM4")),
        ("_snippets.yaml", "Pause: pause 1500\n".into()),
    ]);
    lab.put(enabling(ENABLE_SECRET));
    let plan = lab.plan(&jobs_folder("Site"), &snippet("Pause"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let manager = SessionManager::with_serial_ports(
        support::known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );

    let (ran, running) = locked_mid_run(&manager, plan, "pause 1500").await;

    only_the_running_host_ran(&ran, &running);
    let logins: Vec<usize> = consoles.iter().map(|c| c.logins().len()).collect();
    let ran_on = usize::from(running.as_str() != "Site/sw1.yaml");
    assert_eq!(logins[ran_on], 1, "{logins:?}");
    assert_eq!(logins[1 - ran_on], 0, "the waiting host never logged in");
    assert_eq!(consoles[ran_on].logouts(), 1, "the running host logged out");
}

#[tokio::test]
async fn a_lock_mid_job_stops_the_ssh_hosts_still_waiting() {
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let lab = JobLab::new(&[
        ("Site/r1.yaml", host_at(r1.port(), "frr", "")),
        ("Site/r2.yaml", host_at(r2.port(), "frr", "")),
        ("_snippets.yaml", "Slow: slowly 150 abcdefghij\n".into()),
    ]);
    let plan = lab.plan(&jobs_folder("Site"), &snippet("Slow"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);

    let (ran, running) = locked_mid_run(&support::manager(), plan, "slowly 150").await;

    only_the_running_host_ran(&ran, &running);
    let (ran_on, waited) = if running.as_str() == "Site/r1.yaml" {
        (&r1, &r2)
    } else {
        (&r2, &r1)
    };
    assert_eq!(ran_on.logins(), 1);
    assert_eq!(waited.logins(), 0, "the waiting host never logged in");
}

/// The record of a job keeps no telnet or serial login answers: dropping
/// a plan's logins drops them too (#96).
#[test]
fn a_plans_logins_include_its_consoles_login_answers() {
    let lab = JobLab::new(&[
        (
            "t1.yaml",
            host_at(9, "ios", "protocol: telnet\nanswer_login: true\n"),
        ),
        ("sw1.yaml", console_host("COM3")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let mut plan = lab.plan(&jobs_folder(""), &snippet("Size"));
    assert_eq!(plan.hosts.len(), 2, "{:?}", plan.skipped);
    for host in &plan.hosts {
        let mut alone = plan.clone();
        alone.hosts.retain(|other| other.id == host.id);
        assert!(alone.holds_logins(), "{} holds its answers", host.id);
    }
    plan.forget_logins();
    assert!(!plan.holds_logins());
}

/// A job planned before a lock and started after it (the lock had counted
/// but not yet dropped the plans) connects to nothing (#96).
#[tokio::test]
async fn a_job_planned_before_a_lock_connects_to_nothing_after_it() {
    use support::telnet::TestTelnetServer;
    let device = TestTelnetServer::start().await;
    let ssh = TestSshServer::start_device("r1").await;
    let lab = JobLab::new(&[
        (
            "Site/t1.yaml",
            host_at(
                device.port(),
                "ios",
                "protocol: telnet\nanswer_login: true\n",
            ),
        ),
        ("Site/r1.yaml", host_at(ssh.port(), "frr", "")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let manager = support::manager();
    let as_of = manager.logins_generation();
    let plan = lab.plan(&jobs_folder("Site"), &snippet("Size"));
    assert_eq!(plan.hosts.len(), 2, "{:?}", plan.skipped);

    manager.forget_logins();

    let options = job::JobOptions {
        logins_as_of: Some(as_of),
        ..approved(&plan)
    };
    let started = job::start(&manager, plan, options).unwrap();
    let ran = follow(started, JOB_WITHIN, |_, _| {}).await;
    for host in &ran.report.hosts {
        assert_eq!(ran.failure(host.id.as_str()), HOST_VAULT_LOCKED);
    }
    assert!(device.logins().is_empty());
    assert_eq!(ssh.logins(), 0);
}

/// The same for a job that sends a file: the host never connects.
#[tokio::test]
async fn a_file_job_planned_before_a_lock_sends_nothing_after_it() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("images")).unwrap();
    server.serve_sftp(remote.path());
    let lab = JobLab::new(&[
        (
            "_platforms.yaml",
            "imaging:\n  prompt: '#'\n  file_folder: /images\n".into(),
        ),
        ("r1.yaml", host_at(server.port(), "imaging", "")),
    ]);
    let local = lab.folder("local").join("image.bin");
    fs::write(&local, b"an image").unwrap();
    let manager = support::manager();
    let as_of = manager.logins_generation();
    let plan = lab.plan(
        &jobs_folder(""),
        &job::JobStep::SendFile {
            file: local.to_string_lossy().into_owned(),
            destination: String::new(),
            overwrite: false,
        },
    );
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);

    manager.forget_logins();

    let options = job::JobOptions {
        logins_as_of: Some(as_of),
        ..approved(&plan)
    };
    let started = job::start(&manager, plan, options).unwrap();
    let ran = follow(started, JOB_WITHIN, |_, _| {}).await;
    assert_eq!(ran.failure("r1.yaml"), HOST_VAULT_LOCKED);
    assert_eq!(server.logins(), 0, "no stored password logged in");
    assert!(!remote.path().join("images/image.bin").exists());
}

/// A file job's host whose login was under way at the lock: its
/// connection is not the session manager's, so it is closed once logged
/// in, and nothing is sent (#96).
#[tokio::test]
async fn a_file_job_logging_in_at_a_lock_sends_nothing() {
    use support::{Misbehaviour, Stage};
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("images")).unwrap();
    server.serve_sftp(remote.path());
    server.quirks().misbehave_at(
        Stage::Login,
        Misbehaviour::Pause(Duration::from_millis(1500)),
    );
    let lab = JobLab::new(&[
        (
            "_platforms.yaml",
            "imaging:\n  prompt: '#'\n  file_folder: /images\n".into(),
        ),
        ("r1.yaml", host_at(server.port(), "imaging", "")),
    ]);
    let local = lab.folder("local").join("image.bin");
    fs::write(&local, b"an image").unwrap();
    let manager = support::manager();
    let plan = lab.plan(
        &jobs_folder(""),
        &job::JobStep::SendFile {
            file: local.to_string_lossy().into_owned(),
            destination: String::new(),
            overwrite: false,
        },
    );
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
    let options = approved(&plan);
    let started = job::start(&manager, plan, options).unwrap();
    let ran = follow(started, JOB_WITHIN, |_, event| {
        if let JobEvent::State {
            state: HostState::Connecting,
            ..
        } = event
        {
            manager.forget_logins();
        }
    })
    .await;
    assert_eq!(ran.failure("r1.yaml"), HOST_VAULT_LOCKED);
    assert!(!remote.path().join("images/image.bin").exists());
}

/// Plans fetching `/config.txt` from a test server into a folder, and
/// starts it with `logins_as_of`, locking at `Connecting` if `at_login`.
/// The run, and the folder fetched into.
async fn fetch_with_a_lock(at_login: bool) -> (Ran, TempDir) {
    use support::{Misbehaviour, Stage};
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("config.txt"), b"hostname r1").unwrap();
    server.serve_sftp(remote.path());
    if at_login {
        server.quirks().misbehave_at(
            Stage::Login,
            Misbehaviour::Pause(Duration::from_millis(1500)),
        );
    }
    let lab = JobLab::new(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            server.port()
        ),
    )]);
    let into = TempDir::new().unwrap();
    let manager = support::manager();
    let as_of = manager.logins_generation();
    let plan = lab.plan(
        &jobs_folder(""),
        &job::JobStep::FetchFile {
            path: "/config.txt".into(),
            folder: into.path().to_string_lossy().into_owned(),
            overwrite: false,
        },
    );
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
    if !at_login {
        manager.forget_logins();
    }
    let options = job::JobOptions {
        logins_as_of: Some(as_of),
        ..approved(&plan)
    };
    let started = job::start(&manager, plan, options).unwrap();
    let ran = follow(started, JOB_WITHIN, |_, event| {
        if let JobEvent::State {
            state: HostState::Connecting,
            ..
        } = event
        {
            if at_login {
                manager.forget_logins();
            }
        }
    })
    .await;
    (ran, into)
}

/// Nothing is fetched to the folder (only a folder per host may be there).
fn fetched_nothing(into: &TempDir) {
    for entry in walk(into.path()) {
        assert!(entry.is_dir(), "{} was fetched", entry.display());
    }
}

fn walk(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(walk(&path));
        }
        found.push(path);
    }
    found
}

/// A fetch job planned before a lock and started after it connects to
/// nothing (#96).
#[tokio::test]
async fn a_fetch_job_planned_before_a_lock_fetches_nothing_after_it() {
    let (ran, into) = fetch_with_a_lock(false).await;
    assert_eq!(ran.failure("r1.yaml"), HOST_VAULT_LOCKED);
    let states = &ran.states()[&HostId::new("r1.yaml")];
    assert!(!states.contains(&HostState::Connecting), "{states:?}");
    fetched_nothing(&into);
}

/// A fetch job's host whose login was under way at the lock: its
/// connection is closed once logged in, and nothing is fetched (#96).
#[tokio::test]
async fn a_fetch_job_logging_in_at_a_lock_fetches_nothing() {
    let (ran, into) = fetch_with_a_lock(true).await;
    assert_eq!(ran.failure("r1.yaml"), HOST_VAULT_LOCKED);
    fetched_nothing(&into);
}

/// A session waiting at its host-key card when the vault locks ends as
/// locked: trusting the key afterwards sends no stored password (#355).
#[tokio::test]
async fn a_lock_during_a_host_key_card_ends_the_session_and_sends_nothing() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    // Trusts no key: the session asks.
    let manager = SessionManager::new(enodix_core::known_hosts::KnownHosts::in_memory());
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = lab.open(&manager, PROFILE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = support::next_host_key_question(&mut events).await;

    locker.lock().unwrap();
    // Too late: the session has ended, or ends now.
    let _ = manager.decide_host_key_question(id, question.id, HostKeyDecision::TrustOnce);

    let SessionState::Closed(reason) = next_state(&mut events).await else {
        panic!("the session ends");
    };
    assert_eq!(reason, CloseReason::Failed(OpenError::VaultLocked));
    assert!(reason.to_string().contains("vault was locked"), "{reason}");
    assert_eq!(server.logins(), 0, "no stored password logged in");
}

/// A session with no stored login (asked for while connecting) goes on at
/// its card through a lock: the lock ends only waits that lead to a stored
/// secret (#355).
#[tokio::test]
async fn a_lock_leaves_a_card_alone_when_no_stored_login_follows() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    let manager = SessionManager::new(enodix_core::known_hosts::KnownHosts::in_memory());
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = manager.open(
        SessionTarget::Ssh(SshTarget {
            username: USERNAME.into(),
            auth: SshAuth::Prompt,
            ..server.target()
        }),
        SIZE,
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = support::next_host_key_question(&mut events).await;
    locker.lock().unwrap();
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustOnce)
        .unwrap();
    let prompt = next_prompt(&mut events).await;
    manager
        .answer_prompt(id, prompt.id, vec![PASSWORD.into()])
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
}

/// The vault at `data` with a key derivation slow enough to watch (#355).
fn slow_vault(data: &Path) -> Arc<ActiveStore> {
    fs::create_dir_all(data).unwrap();
    let slow = KdfParams {
        memory_kib: 256 * 1024,
        iterations: 6,
        parallelism: 1,
    };
    drop(Vault::create_with(&vault_file(data), MASTER, slow, StoreContents::default()).unwrap());
    Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(data),
    ))
}

/// The key is derived before the store's state is held: its status (what
/// the window asks) answers while an unlock runs (#355).
#[test]
fn the_status_answers_while_an_unlock_runs() {
    let temp = TempDir::new().unwrap();
    let store = slow_vault(&temp.path().join("data"));
    let (began, begun) = std::sync::mpsc::channel();
    let unlocking = {
        let store = store.clone();
        std::thread::spawn(move || {
            began.send(()).unwrap();
            store.unlock(MASTER)
        })
    };
    begun.recv().unwrap();
    // Asked over and over until the unlock is done: one that waited for the
    // unlock would answer once, and say unlocked.
    let mut answers_meanwhile = 0;
    while !unlocking.is_finished() {
        if store.status() == VaultStatus::Locked {
            answers_meanwhile += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        answers_meanwhile >= 5,
        "{answers_meanwhile} answers before the unlock was done"
    );
    unlocking.join().unwrap().unwrap();
    assert_eq!(store.status(), VaultStatus::Unlocked);
}

/// A lock while an unlock derives its key wins: the vault stays locked
/// (#355).
#[test]
fn a_lock_during_an_unlock_keeps_the_vault_locked() {
    let temp = TempDir::new().unwrap();
    let store = slow_vault(&temp.path().join("data"));
    // On a busy machine (#255) the unlock may not have begun as the lock
    // comes, or be done by then: neither says anything, so it is tried again,
    // the lock a little later each time.
    for wait in [50, 100, 200, 400, 800] {
        let unlocking = {
            let store = store.clone();
            std::thread::spawn(move || store.unlock(MASTER))
        };
        std::thread::sleep(Duration::from_millis(wait));
        let was_unlocked = store.lock().unwrap();
        let Err(refused) = unlocking.join().unwrap() else {
            store.lock().unwrap();
            continue;
        };
        assert!(!was_unlocked, "it was not unlocked yet");
        assert!(refused.to_string().contains("locked again"), "{refused}");
        assert_eq!(store.status(), VaultStatus::Locked);
        store.unlock(MASTER).unwrap();
        return;
    }
    panic!("a lock never stopped an unlock that was running");
}

/// The computer locking while an unlock derives its key wins as well: the
/// vault is not left unlocked on a locked computer (#615).
#[test]
fn the_computer_locking_during_an_unlock_keeps_the_vault_locked() {
    let temp = TempDir::new().unwrap();
    let store = slow_vault(&temp.path().join("data"));
    let locker = VaultLocker::new(store.clone(), support::manager());
    // An unlock that the computer locks in the middle of, `wait` after it
    // was asked for, and whether the vault was unlocked by then.
    let locked_after = |wait| {
        let unlocking = {
            let store = store.clone();
            std::thread::spawn(move || store.unlock(MASTER))
        };
        std::thread::sleep(Duration::from_millis(wait));
        let was_unlocked = locker.computer_locked();
        (was_unlocked, unlocking.join().unwrap())
    };

    // Not wanted: the unlock stands.
    let (_, unlocked) = locked_after(50);
    unlocked.unwrap();
    assert_eq!(store.status(), VaultStatus::Unlocked);
    store.lock().unwrap();

    locker.set_lock_with_computer(true);
    // On a busy machine the unlock may not have begun as the computer locks,
    // or be done by then: neither says anything, so it is tried again, the
    // computer locking a little later each time.
    for wait in [50, 100, 200, 400, 800] {
        let (was_unlocked, unlocked) = locked_after(wait);
        let Err(refused) = unlocked else {
            store.lock().unwrap();
            continue;
        };
        assert!(!was_unlocked, "it was not unlocked yet");
        assert!(refused.to_string().contains("locked again"), "{refused}");
        assert_eq!(store.status(), VaultStatus::Locked);
        store.unlock(MASTER).unwrap();
        return;
    }
    panic!("the computer locking never stopped an unlock that was running");
}

/// A key passphrase card for a key read from a credential profile ends at
/// a lock: the passphrase given afterwards opens nothing (#355).
#[tokio::test]
async fn a_lock_during_a_profile_keys_passphrase_card_ends_the_session() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let lab = Lab::new(server.port());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let key = temp.path().join("id_ed25519");
    server.write_client_key(&key, Some("open sesame"));
    let (id, mut events) = manager.open(
        SessionTarget::Ssh(SshTarget {
            username: USERNAME.into(),
            auth: SshAuth::PrivateKey {
                key_file: key,
                passphrase: None,
                owner: Some(Box::new(enodix_core::session::KeyOwner {
                    scope: lab.workspace.credential_scope(),
                    profile: "lab".into(),
                })),
            },
            ..server.target()
        }),
        SIZE,
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    assert!(prompt.passphrase.is_some(), "{prompt:?}");

    locker.lock().unwrap();
    let _ = manager.answer_prompt(id, prompt.id, vec!["open sesame".into(), "session".into()]);

    let SessionState::Closed(reason) = next_state(&mut events).await else {
        panic!("the session ends");
    };
    assert_eq!(reason, CloseReason::Failed(OpenError::VaultLocked));
    assert_eq!(server.logins(), 0);
}

/// A keyboard-interactive question (a one-time code after the stored
/// password) waiting at a lock ends the session: nothing more is sent
/// (#355).
#[tokio::test]
async fn a_lock_during_a_keyboard_interactive_question_ends_the_session() {
    let server = TestSshServer::start().await;
    let lab = Lab::new(server.port());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let (id, mut events) = manager.open(
        SessionTarget::Ssh(SshTarget {
            username: support::OTP_USERNAME.into(),
            auth: SshAuth::Password(PASSWORD.into()),
            ..server.target()
        }),
        SIZE,
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    assert_eq!(prompt.name, support::CODE_NAME);

    locker.lock().unwrap();
    let _ = manager.answer_prompt(id, prompt.id, vec![support::ONE_TIME_CODE.into()]);

    let SessionState::Closed(reason) = next_state(&mut events).await else {
        panic!("the session ends");
    };
    assert_eq!(reason, CloseReason::Failed(OpenError::VaultLocked));
    assert_eq!(server.logins(), 0, "the code was not sent");
}

/// A telnet session locked after it connected and before the device asks
/// answers nothing: its login watch ends at the lock (#355).
#[tokio::test]
async fn a_telnet_login_watch_answers_nothing_after_a_lock() {
    use enodix_core::session::SessionEvent;
    use support::telnet::{EchoMode, TestTelnetServer, USERNAME_PROMPT};

    // A banner in pieces: the question comes about half a second after
    // the connection.
    let banner: Vec<&[u8]> = vec![b"Welcome\r\n"; 8];
    let server = TestTelnetServer::start_with_banner(EchoMode::Remote, &banner).await;
    let mut lab = Lab::new(1);
    fs::write(
        lab.workspace.root().join("t1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: telnet\ncredential_profile: lab\nplatform: ios\nanswer_login: true\n",
            server.port()
        ),
    )
    .unwrap();
    assert!(lab.workspace.refresh().unwrap());
    let manager = support::manager();
    let locker = VaultLocker::new(lab.store.clone(), manager.clone());
    let session = lab
        .profiles()
        .host_session(&HostId::new("t1.yaml"), HostWay::Telnet)
        .unwrap();
    let (_id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    locker.lock().unwrap();

    let mut shown = Vec::new();
    let mut answered = 0;
    tokio::time::timeout(support::WAIT, async {
        while !shown.ends_with(USERNAME_PROMPT) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                Some(SessionEvent::LoginAnswered(_)) => answered += 1,
                Some(_) => {}
                None => panic!("the session went away"),
            }
        }
    })
    .await
    .expect("the question in time");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(answered, 0);
    assert!(server.logins().is_empty(), "nothing was answered");
}

/// Another copy of the app turned the vault on, and this one finds out only as
/// the user unlocks it here: what the app remembers goes (as the shell does,
/// told by `on_noticed`), and the unlock stands (#255). Locking the vault once
/// more for it refused the unlock, or undid it.
#[test]
fn an_unlock_that_finds_the_vault_turned_on_elsewhere_stands() {
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&data),
    ));
    let locker = Arc::new(VaultLocker::new(store.clone(), support::manager()));
    let forgotten = Arc::new(AtomicUsize::new(0));
    let count = forgotten.clone();
    locker.on_lock(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let told = locker.clone();
    store.on_noticed(move |now| {
        assert_eq!(now, VaultStatus::Locked);
        told.store_has_locked();
    });
    assert_eq!(store.status(), VaultStatus::Off);
    drop(
        Vault::create_with(
            &vault_file(&data),
            MASTER,
            KdfParams {
                memory_kib: 8 * 1024,
                iterations: 1,
                parallelism: 1,
            },
            StoreContents::default(),
        )
        .unwrap(),
    );

    store.unlock(MASTER).unwrap();
    assert_eq!(store.status(), VaultStatus::Unlocked);
    assert_eq!(forgotten.load(Ordering::SeqCst), 1);

    // However late it comes, too.
    locker.store_has_locked();
    assert_eq!(store.status(), VaultStatus::Unlocked);
    // What the user locks is locked.
    assert!(locker.lock().unwrap());
    assert_eq!(store.status(), VaultStatus::Locked);
}
