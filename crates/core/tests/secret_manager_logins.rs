//! Logging in with a profile whose secrets a secret manager keeps (#177),
//! wherever a profile is used: terminal sessions and their jump hosts,
//! telnet logins answered from the profile, file connections, jobs, tunnels
//! and the credential agent. Who is asked is said, one client serves every
//! login that waits for the same thing, nothing is sent to a device without
//! the secret, and the lock of the vault, the end of a job and a closed
//! session drop what was read. The clients are stand-ins of the test's own.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::{
    vault_file, ActiveStore, AgentAccess, AgentEndpoint, AgentServer, AgentStore, AuthDraft,
    LoginPlaces, ManagedDraft, MemoryStore, ProfileAuth, ProfileDraft, Profiles, SecretLookups,
    SecretManager, SecretPrograms, SecretReference, VaultLocker,
};
use enodix_core::files::{ConnectError, FileConnection};
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostState, JobEvent, JobPlan, JobStep, JobTarget, LoginBackup, LoginBackupGate,
    LoginBackupOutcome, RunningJobs, SessionLogin, APP_CLOSED,
};
use enodix_core::session::{
    AgentApprovals, CloseReason, HostWay, OpenError, OpenOptions, RemoteForwardApprovals,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, TerminalSize,
    X11Approvals,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::HostId;
use serde_json::json;
use support::jobs::{approved, folder, follow, host, host_at, run, snippet, Lab};
use support::secret_managers::{one_password, SecretManagers};
use support::telnet::{TestTelnetServer, TELNET_PRIVILEGED_PROMPT, TELNET_PROMPT};
use support::{
    known_hosts, manager, TestSshServer, ENABLE_SECRET, PASSWORD, PROMPT, USERNAME, WAIT,
};

const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-test-secret-manager");
const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const SSH: HostWay = HostWay::Ssh { typed: None };
const OP: SecretManager = SecretManager::OnePassword;
const LOGIN: &str = "op://lab/core/password";
const ENABLE: &str = "op://lab/core/enable";
const NOT_SIGNED_IN: &str = "[ERROR] You are not currently signed in.";

/// A job lab whose profiles name what 1Password keeps, and its stand-in.
struct Managed {
    lab: Lab,
    managers: SecretManagers,
    lookups: SecretLookups,
    places: LoginPlaces,
}

impl Managed {
    fn new(files: &[(&str, String)]) -> Self {
        let managers = SecretManagers::new(STAND_IN);
        managers.gives(OP, PASSWORD);
        let managed = Self {
            lab: Lab::new(files),
            lookups: managers.lookups(),
            managers,
            places: LoginPlaces::in_memory(),
        };
        managed.password_at("lab", LOGIN);
        managed
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
            .with_places(self.places.clone())
            .with_secret_lookups(&self.lookups)
    }

    fn password_at(&self, name: &str, reference: &str) {
        let auth = AuthDraft::Password { password: None };
        self.save(name, auth, Some(one_password(reference)), None);
    }

    fn save(
        &self,
        name: &str,
        auth: AuthDraft,
        secret: Option<SecretReference>,
        enable_secret: Option<SecretReference>,
    ) {
        save(&self.profiles(), name, auth, secret, enable_secret);
    }

    fn open(&self, manager: &SessionManager, id: &str, way: HostWay) -> (SessionId, SessionEvents) {
        let session = self.profiles().host_session(&HostId::new(id), way).unwrap();
        manager.open_host(session, SIZE, OpenOptions::default())
    }

    fn plan(&self, target: &JobTarget, step: &JobStep) -> JobPlan {
        let plan = job::plan(&self.lab.workspace, &self.profiles(), target, step).unwrap();
        assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
        plan
    }

    fn calls(&self) -> usize {
        self.managers.calls(OP).len()
    }
}

fn save(
    profiles: &Profiles<'_>,
    name: &str,
    auth: AuthDraft,
    secret: Option<SecretReference>,
    enable_secret: Option<SecretReference>,
) {
    let previous = profiles.profile(name).unwrap().map(|_| name);
    let draft = ProfileDraft {
        name: name.into(),
        username: USERNAME.into(),
        auth,
        enable_secret: None,
    };
    let managed = ManagedDraft {
        secret,
        enable_secret,
    };
    profiles.save_managed(previous, &draft, &managed).unwrap();
}

/// What a session shows until it ends with `expected`, and the states it
/// went through.
async fn shown_until(events: &mut SessionEvents, expected: &[u8]) -> (String, Vec<SessionState>) {
    let mut shown = Vec::new();
    let mut states = Vec::new();
    let waited = tokio::time::timeout(WAIT, async {
        while !shown.ends_with(expected) {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                SessionEvent::State(state) => {
                    assert!(!matches!(state, SessionState::Closed(_)), "{state:?}");
                    states.push(state);
                }
                _ => {}
            }
        }
    })
    .await;
    let shown = String::from_utf8_lossy(&shown).into_owned();
    waited.unwrap_or_else(|_| panic!("only {shown:?} came"));
    (shown, states)
}

/// Why a session ended.
async fn closed(events: &mut SessionEvents) -> CloseReason {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await.expect("the session says why") {
                SessionEvent::State(SessionState::Closed(reason)) => return reason,
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                _ => {}
            }
        }
    })
    .await
    .expect("the session ended")
}

fn secret_manager_failure(reason: CloseReason) -> String {
    match reason {
        CloseReason::Failed(OpenError::SecretManager(failure)) => failure.to_string(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_session_asks_the_manager_and_says_who_is_asked() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    let manager = manager();

    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    let (shown, _) = shown_until(&mut events, PROMPT).await;

    assert!(
        shown.contains("asking 1Password for the password of the profile lab"),
        "{shown}"
    );
    assert!(!shown.contains(PASSWORD), "{shown}");
    assert_eq!(server.logins(), 1);
    assert_eq!(managed.calls(), 1);

    // A second tab a moment later does not ask again.
    let (_id, mut again) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut again, PROMPT).await;
    assert_eq!(managed.calls(), 1);
}

#[tokio::test]
async fn what_was_read_is_held_for_a_short_while_only() {
    let server = TestSshServer::start().await;
    let mut managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    managed.lookups = managed.managers.lookups().with_hold(Duration::ZERO);
    let manager = manager();
    for calls in 1..=2 {
        let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
        shown_until(&mut events, PROMPT).await;
        assert_eq!(managed.calls(), calls);
    }
}

/// The password was changed on the device, then in the manager: the next
/// login asks again rather than send the old one a second time.
#[tokio::test]
async fn a_password_the_device_refused_is_not_held() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    managed.managers.gives(OP, "the-old-one");
    let manager = manager();
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    let reason = closed(&mut events).await;
    assert!(
        matches!(reason, CloseReason::Failed(OpenError::AuthenticationFailed)),
        "{reason:?}"
    );
    let tried = server.quirks().password_attempts();

    managed.managers.gives(OP, PASSWORD);
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut events, PROMPT).await;
    assert_eq!(managed.calls(), 2);
    assert_eq!(server.quirks().password_attempts(), tried + 1);
}

/// A job is not a person trying again: it asks once, refused or not.
#[tokio::test]
async fn a_job_whose_password_is_refused_asks_once_all_the_same() {
    let (server, hosts) = site(3).await;
    let managed = Managed::new(&files(&hosts));
    managed.managers.gives(OP, "the-old-one");
    let ran = one_by_one(&managed).await;
    ran.failure("Site/r1.yaml");
    // The others are not tried with it (#488).
    for id in ["Site/r2.yaml", "Site/r3.yaml"] {
        let state = ran.state(id);
        assert!(matches!(state, HostState::NotTried { .. }), "{state:?}");
    }
    assert_eq!(managed.calls(), 1);
    assert_eq!(server.quirks().password_attempts(), 1);
}

#[tokio::test]
async fn a_key_is_opened_with_the_managers_passphrase() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    let key = managed.lab.folder("keys").join("id");
    server.write_client_key(&key, Some("open sesame"));
    let auth = || AuthDraft::PrivateKey {
        key_file: key.clone(),
        passphrase: None,
    };
    managed.save(
        "lab",
        auth(),
        Some(one_password("op://lab/key/passphrase")),
        None,
    );
    managed.managers.gives(OP, "open sesame");
    let manager = manager();

    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    let (shown, _) = shown_until(&mut events, PROMPT).await;
    assert!(
        shown.contains("asking 1Password for the key passphrase of the profile lab"),
        "{shown}"
    );

    // One that does not open the key is an error: nobody is asked for
    // another, as the profile says where the passphrase is.
    managed.save(
        "lab",
        auth(),
        Some(one_password("op://lab/key/other")),
        None,
    );
    managed.managers.gives(OP, "not this one");
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    let reason = closed(&mut events).await;
    assert!(matches!(reason, CloseReason::Failed(_)), "{reason:?}");
    assert_eq!(server.logins(), 1);
}

#[tokio::test]
async fn a_jump_host_and_the_device_behind_it_share_one_question() {
    let jump = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let managed = Managed::new(&[
        ("bastion.yaml", host(&jump, "frr", "")),
        ("r1.yaml", host(&device, "frr", "jump_host: bastion.yaml\n")),
    ]);
    let manager = manager();
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut events, PROMPT).await;
    assert_eq!((jump.logins(), device.logins()), (1, 1));
    assert_eq!(managed.calls(), 1);
}

#[tokio::test]
async fn a_manager_that_gives_nothing_ends_the_session_before_a_login() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    managed
        .managers
        .fails(OP, &format!("{NOT_SIGNED_IN} {PASSWORD}"));
    let manager = manager();
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    let told = secret_manager_failure(closed(&mut events).await);
    assert!(
        told.starts_with("1Password did not give the password of the profile lab: "),
        "{told}"
    );
    assert!(told.contains("not signed in"), "{told}");
    assert!(!told.contains(PASSWORD), "{told}");
    assert_eq!(server.logins(), 0);
    assert_eq!(server.quirks().password_attempts(), 0);

    // Signed in since: the next try asks again.
    managed.managers.gives(OP, PASSWORD);
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut events, PROMPT).await;
}

#[tokio::test]
async fn closing_the_session_or_stopping_the_lookup_ends_the_client() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    managed.managers.script(OP, json!({ "until": "never" }));
    let manager = manager();

    let (id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    managed.managers.called(OP, 1).await;
    manager.close(id).unwrap();
    assert_eq!(closed(&mut events).await, CloseReason::ClosedLocally);

    // The interface shows who is asked, and can stop it.
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    managed.managers.called(OP, 2).await;
    let waiting = managed.lookups.waiting();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let shown = serde_json::to_value(&waiting[0]).unwrap();
    assert_eq!(shown["title"], "1Password");
    assert_eq!(shown["what"], "password");
    assert_eq!(shown["profile"], "lab");
    assert_eq!(shown["started"], true);
    assert!(managed.lookups.stop(waiting[0].id));
    let told = secret_manager_failure(closed(&mut events).await);
    assert!(told.contains("stopped"), "{told}");
    assert!(!managed.lookups.stop(waiting[0].id), "it is over");
    assert!(managed.lookups.waiting().is_empty());

    let pids: Vec<u32> = managed
        .managers
        .calls(OP)
        .iter()
        .map(|call| call["pid"].as_u64().unwrap() as u32)
        .collect();
    let left = tokio::task::spawn_blocking(move || support::processes::wait_gone(&pids, WAIT))
        .await
        .unwrap();
    assert!(left.is_empty(), "{left:?} still run");
    assert_eq!(server.logins(), 0);
}

/// 1Password and others ask the user something: one question at a time, and
/// one for all the tabs that want the same.
#[tokio::test]
async fn tabs_opened_together_share_one_client_and_clients_take_turns() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[
        ("r1.yaml", host(&server, "frr", "")),
        (
            "r2.yaml",
            host(&server, "frr", "credential_profile: other\n"),
        ),
    ]);
    managed.password_at("other", "op://lab/other/password");
    managed
        .managers
        .script(OP, json!({ "stdout": PASSWORD, "until": "go" }));
    let manager = manager();
    let mut tabs: Vec<_> = ["r1.yaml", "r1.yaml", "r1.yaml", "r2.yaml"]
        .into_iter()
        .map(|id| managed.open(&manager, id, SSH).1)
        .collect();
    managed.managers.called(OP, 1).await;
    tokio::time::timeout(WAIT, async {
        while managed.lookups.waiting().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(managed.calls(), 1, "the other one waits for its turn");
    let started: Vec<bool> = managed
        .lookups
        .waiting()
        .iter()
        .map(|w| w.started)
        .collect();
    assert_eq!(started.iter().filter(|started| **started).count(), 1);

    managed.managers.go("go");
    for events in &mut tabs {
        shown_until(events, PROMPT).await;
    }
    assert_eq!(managed.calls(), 2);
}

#[tokio::test]
async fn a_telnet_login_and_its_enable_are_answered_from_the_manager() {
    let server = TestTelnetServer::start().await;
    let extra = "protocol: telnet\nanswer_login: true\nenter_enable: true\n";
    let managed = Managed::new(&[("t1.yaml", host_at(server.port(), "ios", extra))]);
    managed.save(
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        Some(one_password(ENABLE)),
    );
    managed.managers.script(
        OP,
        json!({ "answers": [
            { "for": LOGIN, "stdout": PASSWORD },
            { "for": ENABLE, "stdout": support::telnet::ENABLE_SECRET },
        ]}),
    );
    let manager = manager();
    let (_id, mut events) = managed.open(&manager, "t1.yaml", HostWay::Telnet);
    let (shown, _) = shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
    assert!(
        shown.contains("asking 1Password for the password"),
        "{shown}"
    );
    assert!(
        shown.contains("asking 1Password for the enable secret"),
        "{shown}"
    );
    let logins = server.logins();
    assert_eq!(logins, [(USERNAME.to_owned(), PASSWORD.to_owned())]);
    assert_eq!(server.enables(), [support::telnet::ENABLE_SECRET]);
    for secret in [PASSWORD, support::telnet::ENABLE_SECRET] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[tokio::test]
async fn a_telnet_login_the_manager_does_not_give_never_connects() {
    let server = TestTelnetServer::start().await;
    let extra = "protocol: telnet\nanswer_login: true\n";
    let managed = Managed::new(&[("t1.yaml", host_at(server.port(), "ios", extra))]);
    managed.managers.fails(OP, NOT_SIGNED_IN);
    let manager = manager();
    let (_id, mut events) = managed.open(&manager, "t1.yaml", HostWay::Telnet);
    let told = secret_manager_failure(closed(&mut events).await);
    assert!(told.contains("not signed in"), "{told}");
    assert!(server.logins().is_empty());
}

/// A telnet host on a definition of the workspace's that says how to enter
/// enable mode, its password and enable secret kept by the manager, and the
/// definition approved in the file given back.
fn on_a_definition_of_its_own(server: &TestTelnetServer) -> (Managed, PathBuf) {
    let definition = "mine:\n  prompt: 'test-telnet[>#]'\n  privilege_command: enable\n  \
                      privilege_prompt: 'Password:'\n";
    let extra = "protocol: telnet\nanswer_login: true\nenter_enable: true\n";
    let managed = Managed::new(&[
        ("_platforms.yaml", definition.into()),
        ("t1.yaml", host_at(server.port(), "mine", extra)),
    ]);
    managed.save(
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        Some(one_password(ENABLE)),
    );
    managed.managers.script(
        OP,
        json!({ "answers": [
            { "for": LOGIN, "stdout": PASSWORD },
            { "for": ENABLE, "stdout": support::telnet::ENABLE_SECRET },
        ]}),
    );
    let data = managed.lab.folder("data");
    Approvals::in_data_folder(&data)
        .approve_platform(managed.lab.workspace.platform("mine").unwrap())
        .unwrap();
    (managed, data.join("approvals.json"))
}

impl Managed {
    /// [`Self::open`] over telnet, with the approvals kept in `file`.
    fn open_approved(&self, manager: &SessionManager, file: &Path) -> (SessionId, SessionEvents) {
        let session = self
            .profiles()
            .with_approvals(Approvals::in_data_folder(file.parent().unwrap()))
            .host_session(&HostId::new("t1.yaml"), HostWay::Telnet)
            .unwrap();
        manager.open_host(session, SIZE, OpenOptions::default())
    }

    /// How often the manager was asked for `reference`.
    fn asked_for(&self, reference: &str) -> usize {
        let calls = self.managers.arguments(OP);
        calls
            .iter()
            .filter(|a| a.contains(&reference.into()))
            .count()
    }
}

/// The definition a login is answered by taken back (#211): the tab's next
/// connection answers the usual questions, sends no enable secret, and does
/// not ask the manager for one.
#[tokio::test]
async fn a_definition_taken_back_asks_the_manager_for_no_enable_secret() {
    let server = TestTelnetServer::start().await;
    let (managed, file) = on_a_definition_of_its_own(&server);
    let manager = manager();
    let (id, mut events) = managed.open_approved(&manager, &file);
    shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
    assert_eq!(server.enables().len(), 1);
    assert_eq!(
        (managed.asked_for(LOGIN), managed.asked_for(ENABLE)),
        (1, 1)
    );
    manager.close(id).unwrap();
    closed(&mut events).await;

    let kept = KeptApprovals::in_data_folder(file.parent().unwrap());
    assert_eq!(kept.take_back_all().taken, 1);
    managed.lookups.forget_recent();
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let (shown, _) = shown_until(&mut events, TELNET_PROMPT).await;
    assert!(!shown.contains("the enable secret"), "{shown}");
    assert_eq!(server.logins().len(), 2);
    assert_eq!(
        (managed.asked_for(LOGIN), managed.asked_for(ENABLE)),
        (2, 1)
    );
    let more = tokio::time::timeout(Duration::from_millis(600), events.next()).await;
    assert!(more.is_err(), "{more:?}");
    assert_eq!(server.enables().len(), 1);
}

/// While the approvals cannot be read, the manager waits to be asked: once
/// they can be, it is, and the login answered. If they stay unreadable, it
/// is not asked at all, nothing is sent, and the session connects and says
/// why, for the user to log in.
#[tokio::test]
async fn approvals_that_cannot_be_read_ask_the_manager_for_nothing() {
    let server = TestTelnetServer::start().await;
    let (managed, file) = on_a_definition_of_its_own(&server);
    let manager = manager();
    let kept = fs::read(&file).unwrap();

    fs::write(&file, "{").unwrap();
    let (_id, mut events) = managed.open_approved(&manager, &file);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(managed.calls(), 0);
    fs::write(&file, &kept).unwrap();
    shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
    assert_eq!(managed.calls(), 2);
    assert_eq!(server.logins().len(), 1);

    managed.lookups.forget_recent();
    fs::write(&file, "{").unwrap();
    let (id, mut events) = managed.open_approved(&manager, &file);
    let (shown, _) = shown_until(&mut events, b"Username: ").await;
    assert!(
        shown.contains("login not answered from the profile")
            && shown.contains("the approvals kept on this computer cannot be read"),
        "{shown}"
    );
    // Nor once they can be read again: the login is the user's.
    fs::write(&file, &kept).unwrap();
    let more = tokio::time::timeout(Duration::from_millis(600), events.next()).await;
    assert!(more.is_err(), "{more:?}");
    assert_eq!(managed.calls(), 2);
    assert_eq!(server.logins().len(), 1);
    manager
        .write(id, format!("{USERNAME}\r").into_bytes())
        .unwrap();
    shown_until(&mut events, b"Password: ").await;
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    shown_until(&mut events, TELNET_PROMPT).await;
    assert_eq!(managed.calls(), 2);
}

/// The definition taken back while a job's second host waits for its turn:
/// that host fails, and the manager is not asked for its enable secret.
#[tokio::test]
async fn a_job_asks_the_manager_for_nothing_once_its_definition_is_taken_back() {
    let server = TestSshServer::start_device("r1").await;
    let definition = "mine:\n  prompt: 'r1[>#]'\n  show_config: show running-config\n  \
                      privilege_command: enable\n  privilege_prompt: 'Password:'\n";
    let on = |profile: &str| {
        let extra = format!("credential_profile: {profile}\n");
        host(&server, "mine", &extra)
    };
    let managed = Managed::new(&[
        ("_platforms.yaml", definition.into()),
        ("Site/r1.yaml", on("one")),
        ("Site/r2.yaml", on("two")),
    ]);
    let enables = ["op://lab/one/enable", "op://lab/two/enable"];
    for (profile, enable) in ["one", "two"].into_iter().zip(enables) {
        managed.save(
            profile,
            AuthDraft::Password { password: None },
            Some(one_password(LOGIN)),
            Some(one_password(enable)),
        );
    }
    managed.managers.script(
        OP,
        json!({ "answers": [
            { "for": LOGIN, "stdout": PASSWORD },
            { "for": enables[0], "stdout": ENABLE_SECRET, "until": "go" },
            { "for": enables[1], "stdout": ENABLE_SECRET, "until": "go" },
        ]}),
    );
    let plan = managed.plan(&folder("Site"), &JobStep::ConfigBackup);
    let mut options = approved(&plan);
    options.parallel = 1;
    options.configs = Some(ConfigStore::new(managed.lab.folder("configs")));
    let kept = KeptApprovals::new(
        &options.approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    let taking_back = async {
        managed.managers.called(OP, 1).await;
        assert_eq!(kept.take_back_all().taken, 1);
        managed.managers.go("go");
    };
    let manager = manager();
    let (ran, ()) = tokio::join!(run(&manager, plan, options, WAIT * 2), taking_back);
    for id in ["Site/r1.yaml", "Site/r2.yaml"] {
        let told = ran.failure(id);
        assert!(told.contains("not approved"), "{told}");
    }
    let asked: usize = enables.iter().map(|enable| managed.asked_for(enable)).sum();
    assert_eq!(asked, 1, "only for the host that had its turn");
    assert_eq!(server.connections(), 0);
}

/// The definition taken back while the manager is asked for the password a
/// host logs in with: whatever the job, nothing the definition says is sent
/// to the device, nor a file to its folder.
#[tokio::test]
async fn a_job_sends_nothing_by_a_definition_taken_back_while_the_manager_is_asked() {
    let definition = "mine:\n  prompt: 'r1[>#]'\n  show_config: show running-config\n  \
                      privilege_command: enable\n  privilege_prompt: 'Password:'\n  \
                      file_folder: /up\n";
    for step in ["snippet", "backup", "file"] {
        let server = TestSshServer::start_device("r1").await;
        let managed = Managed::new(&[
            ("_platforms.yaml", definition.into()),
            ("_snippets.yaml", "Show: show hostname\n".into()),
            ("r1.yaml", host(&server, "mine", "")),
        ]);
        let device = managed.lab.folder("device");
        fs::create_dir(device.join("up")).unwrap();
        server.serve_sftp(&device);
        let image = managed.lab.folder("local").join("image.bin");
        fs::write(&image, b"hello").unwrap();
        managed
            .managers
            .script(OP, json!({ "stdout": PASSWORD, "until": "go" }));
        let plan = managed.plan(
            &folder(""),
            &match step {
                "snippet" => snippet("Show"),
                "backup" => JobStep::ConfigBackup,
                _ => JobStep::SendFile {
                    file: image.to_string_lossy().into_owned(),
                    destination: String::new(),
                    overwrite: true,
                },
            },
        );
        let mut options = approved(&plan);
        options.configs = Some(ConfigStore::new(managed.lab.folder("configs")));
        let kept = KeptApprovals::new(
            &options.approvals,
            &AgentApprovals::in_memory(),
            &X11Approvals::in_memory(),
            &RemoteForwardApprovals::in_memory(),
        );
        let taking_back = async {
            managed.managers.called(OP, 1).await;
            assert_eq!(kept.take_back_all().taken, 1);
            managed.managers.go("go");
        };
        let manager = manager();
        let (ran, ()) = tokio::join!(run(&manager, plan, options, WAIT * 2), taking_back);
        let told = ran.failure("r1.yaml");
        assert!(told.contains("not approved"), "{step}: {told}");
        let output = &ran.result("r1.yaml").output;
        assert!(!output.contains("enable"), "{step}: {output}");
        assert!(!device.join("up/image.bin").exists(), "{step}");
    }
}

/// The same for a backup on login: the approval of the backup taken back
/// while the manager is asked for the enable secret.
#[tokio::test]
async fn a_backup_on_login_taken_back_while_the_manager_is_asked_sends_nothing() {
    let server = TestSshServer::start_unprivileged_device("r1").await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "ios", "backup_on_login: true\n"))]);
    managed.save(
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        Some(one_password(ENABLE)),
    );
    managed.managers.script(
        OP,
        json!({ "answers": [
            { "for": LOGIN, "stdout": PASSWORD },
            { "for": ENABLE, "stdout": ENABLE_SECRET, "until": "go" },
        ]}),
    );
    let gate = LoginBackupGate::new(Approvals::in_memory());
    let backup = LoginBackup::plan(
        &managed.lab.workspace,
        &managed.profiles(),
        &HostId::new("r1.yaml"),
        SessionLogin::Profile,
        ConfigStore::new(managed.lab.folder("configs")),
        &gate,
    )
    .expect("it applies");
    gate.approvals()
        .approve_login_backup(backup.key().clone())
        .unwrap();
    let kept = KeptApprovals::new(
        gate.approvals(),
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    let options = OpenOptions {
        when_connected: Some(Arc::new(backup)),
        ..OpenOptions::default()
    };
    let session = managed
        .profiles()
        .host_session(&HostId::new("r1.yaml"), SSH)
        .unwrap();
    let manager = manager();
    let (_id, mut events) = manager.open_host(session, SIZE, options);
    let taking_back = async {
        managed.managers.called(OP, 2).await;
        assert_eq!(kept.take_back_all().taken, 1);
        managed.managers.go("go");
    };
    let (outcome, ()) = tokio::join!(backed_up(&mut events), taking_back);
    let LoginBackupOutcome::Failed { reason } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(reason.contains("no longer approved"), "{reason}");
    assert_eq!(server.shell_requests(), 1, "only the terminal's");
}

#[tokio::test]
async fn a_file_connection_logs_in_with_a_managed_password() {
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    let folder = managed.lab.folder("device");
    server.serve_sftp(&folder);
    let target = || {
        managed
            .profiles()
            .profile_target(&HostId::new("r1.yaml"))
            .unwrap()
    };
    let connection = FileConnection::open_unattended(target(), known_hosts())
        .await
        .unwrap();
    connection.start_sftp().await.unwrap().home().await.unwrap();
    assert_eq!(managed.calls(), 1);

    managed.lookups.forget_recent();
    managed.managers.fails(OP, "[ERROR] \"core\" isn't an item");
    match FileConnection::open_unattended(target(), known_hosts()).await {
        Err(ConnectError::Failed(OpenError::SecretManager(failure))) => {
            assert!(failure.to_string().contains(LOGIN), "{failure}");
        }
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("it logged in"),
    }
    assert_eq!(server.logins(), 1);
}

/// Five hosts, one of them behind another as its jump host.
async fn site(count: usize) -> (TestSshServer, Vec<(String, String)>) {
    let server = TestSshServer::start_device("r1").await;
    let hosts = (1..=count)
        .map(|n| (format!("Site/r{n}.yaml"), host(&server, "frr", "")))
        .collect();
    (server, hosts)
}

fn files(hosts: &[(String, String)]) -> Vec<(&str, String)> {
    let mut files: Vec<(&str, String)> = hosts
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    files.push(("_snippets.yaml", "Show: show hostname\n".into()));
    files
}

#[tokio::test]
async fn a_job_over_many_hosts_asks_once_and_the_next_job_asks_again() {
    let (server, hosts) = site(12).await;
    let mut managed = Managed::new(&files(&hosts));
    // A job holds what it read whatever the hold for sessions is.
    managed.lookups = managed.managers.lookups().with_hold(Duration::ZERO);
    let manager = manager();
    for calls in 1..=2 {
        let plan = managed.plan(&folder("Site"), &snippet("Show"));
        assert_eq!(managed.calls(), calls - 1, "a plan asks nobody");
        assert!(!format!("{plan:?}").contains(PASSWORD));
        let options = approved(&plan);
        let ran = run(&manager, plan, options, WAIT).await;
        for host in &ran.report.hosts {
            assert_eq!(host.state, HostState::Done, "{}: {}", host.id, host.output);
        }
        assert_eq!(managed.calls(), calls);
    }
    assert_eq!(server.logins(), 24);
}

#[tokio::test]
async fn a_job_the_manager_gives_nothing_asks_once_and_every_host_says_why() {
    let (server, mut hosts) = site(6).await;
    // Another item of the same manager: it is as signed out for that one.
    hosts[5].1 = host(&server, "frr", "credential_profile: other\n");
    let managed = Managed::new(&files(&hosts));
    managed.password_at("other", "op://lab/other/password");
    managed.managers.fails(OP, NOT_SIGNED_IN);
    let plan = managed.plan(&folder("Site"), &snippet("Show"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, WAIT).await;
    for n in 1..=6 {
        let told = ran.failure(&format!("Site/r{n}.yaml"));
        assert!(told.contains("not signed in"), "{told}");
    }
    assert!(ran.failure("Site/r6.yaml").contains("the profile other"));
    assert_eq!(managed.calls(), 1);
    assert_eq!(server.logins(), 0);
}

/// A job of one host at a time, in order: `r1`'s lookup is the first, and
/// what it ends with is known when the others come.
async fn one_by_one(managed: &Managed) -> support::jobs::Ran {
    let plan = managed.plan(&folder("Site"), &snippet("Show"));
    let mut options = approved(&plan);
    options.parallel = 1;
    run(&manager(), plan, options, WAIT).await
}

/// The profile of `r1` names an account that is signed out: the hosts of
/// the other account log in all the same, and the signed-out one is asked
/// once.
#[tokio::test]
async fn an_account_that_is_signed_out_fails_its_own_hosts_only() {
    let (server, mut hosts) = site(4).await;
    for host_file in &mut hosts[..2] {
        host_file.1 = host(&server, "frr", "credential_profile: away\n");
    }
    let managed = Managed::new(&files(&hosts));
    let at = |account: &str| SecretReference::OnePassword {
        reference: LOGIN.into(),
        account: Some(account.into()),
    };
    let password = || AuthDraft::Password { password: None };
    managed.save("away", password(), Some(at("away.example")), None);
    managed.save("lab", password(), Some(at("home.example")), None);
    managed.managers.script(
        OP,
        json!({ "answers": [
            { "for": "--account=away.example", "stderr": "[ERROR] no account found", "code": 1 },
            { "for": "--account=home.example", "stdout": PASSWORD },
        ] }),
    );
    let ran = one_by_one(&managed).await;
    for id in ["Site/r1.yaml", "Site/r2.yaml"] {
        let told = ran.failure(id);
        assert!(told.contains("the profile away"), "{told}");
    }
    for id in ["Site/r3.yaml", "Site/r4.yaml"] {
        assert_eq!(ran.state(id), &HostState::Done, "{}", ran.result(id).output);
    }
    assert_eq!(managed.calls(), 2, "each account once");
    assert_eq!(server.logins(), 2);
}

/// An entry of `pass` encrypted to someone else's key says nothing of the
/// others.
#[tokio::test]
async fn an_entry_this_user_cannot_decrypt_fails_its_own_hosts_only() {
    let (server, mut hosts) = site(2).await;
    hosts[0].1 = host(&server, "frr", "credential_profile: theirs\n");
    let managed = Managed::new(&files(&hosts));
    let entry = |entry: &str| SecretReference::Pass {
        entry: entry.into(),
    };
    let password = || AuthDraft::Password { password: None };
    managed.save("theirs", password(), Some(entry("theirs/core")), None);
    managed.save("lab", password(), Some(entry("ours/core")), None);
    managed.managers.script(
        SecretManager::Pass,
        json!({ "answers": [
            { "for": "theirs/core", "stderr": "gpg: decryption failed: No secret key", "code": 2 },
            { "for": "ours/core", "stdout": PASSWORD },
        ] }),
    );
    let ran = one_by_one(&managed).await;
    let told = ran.failure("Site/r1.yaml");
    assert!(told.contains("theirs/core"), "{told}");
    let id = "Site/r2.yaml";
    assert_eq!(ran.state(id), &HostState::Done, "{}", ran.result(id).output);
}

/// A wrong passphrase is one of the key of the whole store: `gpg` asked for
/// it three times, and the job does not start that again for each entry.
#[tokio::test]
async fn a_wrong_passphrase_is_asked_for_by_one_entry_only() {
    let (server, mut hosts) = site(2).await;
    hosts[0].1 = host(&server, "frr", "credential_profile: core\n");
    let managed = Managed::new(&files(&hosts));
    for (profile, entry) in [("core", "network/core"), ("lab", "network/lab")] {
        let entry = SecretReference::Pass {
            entry: entry.into(),
        };
        managed.save(
            profile,
            AuthDraft::Password { password: None },
            Some(entry),
            None,
        );
    }
    managed.managers.fails(
        SecretManager::Pass,
        "gpg: public key decryption failed: Bad passphrase\ngpg: decryption failed: No secret key",
    );
    let ran = one_by_one(&managed).await;
    for id in ["Site/r1.yaml", "Site/r2.yaml"] {
        let told = ran.failure(id);
        assert!(told.contains("passphrase"), "{told}");
    }
    assert_eq!(managed.managers.calls(SecretManager::Pass).len(), 1);
}

#[tokio::test]
async fn a_job_uses_a_managed_enable_secret_and_misses_it_only_when_asked() {
    let guarded = TestSshServer::start_unprivileged_device("r1").await;
    let open = TestSshServer::start_device("r2").await;
    let managed = Managed::new(&[
        ("Site/r1.yaml", host(&guarded, "ios", "")),
        ("Site/r2.yaml", host(&open, "ios", "")),
    ]);
    managed.save(
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        Some(one_password(ENABLE)),
    );
    let answer = |enable: serde_json::Value| {
        let login = json!({ "for": LOGIN, "stdout": PASSWORD });
        managed
            .managers
            .script(OP, json!({ "answers": [login, enable] }));
    };
    let configs = managed.lab.folder("configs");
    let manager = manager();
    let back_up = || async {
        let plan = managed.plan(&folder("Site"), &JobStep::ConfigBackup);
        let mut options = approved(&plan);
        options.configs = Some(ConfigStore::new(configs.clone()));
        run(&manager, plan, options, WAIT * 2).await
    };

    answer(json!({ "for": ENABLE, "stdout": ENABLE_SECRET }));
    let ran = back_up().await;
    for id in ["Site/r1.yaml", "Site/r2.yaml"] {
        assert_eq!(ran.state(id), &HostState::Done, "{}", ran.result(id).output);
        assert!(!ran.result(id).output.contains(ENABLE_SECRET));
    }
    assert_eq!(managed.calls(), 2, "one for each secret");

    answer(json!({ "for": ENABLE, "stderr": "[ERROR] \"enable\" isn't a field", "code": 1 }));
    let ran = back_up().await;
    let told = ran.failure("Site/r1.yaml");
    assert!(
        told.contains("1Password did not give the enable secret of the profile lab"),
        "{told}"
    );
    assert_eq!(ran.state("Site/r2.yaml"), &HostState::Done);
}

/// A backup on login is a login of the session's, not a job: an enable
/// secret the device refuses is asked for again at the next one.
#[tokio::test]
async fn an_enable_secret_refused_to_a_backup_on_login_is_not_held() {
    let server = TestSshServer::start_unprivileged_device("r1").await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "ios", "backup_on_login: true\n"))]);
    managed.save(
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        Some(one_password(ENABLE)),
    );
    let gate = LoginBackupGate::new(Approvals::in_memory());
    let configs = ConfigStore::new(managed.lab.folder("configs"));
    let manager = manager();
    let asked = || {
        let calls = managed.managers.arguments(OP);
        calls.iter().filter(|a| a.contains(&ENABLE.into())).count()
    };
    let back_up = |enable: &str| {
        managed.managers.script(
            OP,
            json!({ "answers": [
                { "for": LOGIN, "stdout": PASSWORD },
                { "for": ENABLE, "stdout": enable },
            ] }),
        );
        let backup = LoginBackup::plan(
            &managed.lab.workspace,
            &managed.profiles(),
            &HostId::new("r1.yaml"),
            SessionLogin::Profile,
            configs.clone(),
            &gate,
        )
        .expect("it applies");
        let approvals = gate.approvals();
        approvals
            .approve_login_backup(backup.key().clone())
            .unwrap();
        let session = managed
            .profiles()
            .host_session(&HostId::new("r1.yaml"), SSH)
            .unwrap();
        let options = OpenOptions {
            when_connected: Some(Arc::new(backup)),
            ..OpenOptions::default()
        };
        manager.open_host(session, SIZE, options)
    };

    let (_id, mut events) = back_up("the-old-one");
    match backed_up(&mut events).await {
        LoginBackupOutcome::Failed { reason } => {
            assert!(reason.contains("refused the enable secret"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(asked(), 1);
    // Corrected in the manager; then held, as the device took it.
    for _ in 0..2 {
        let (_id, mut events) = back_up(ENABLE_SECRET);
        let outcome = backed_up(&mut events).await;
        let kept = matches!(
            outcome,
            LoginBackupOutcome::Saved { .. } | LoginBackupOutcome::Unchanged { .. }
        );
        assert!(kept, "{outcome:?}");
        assert_eq!(asked(), 2);
    }
}

/// How the backup on login of a session ended.
async fn backed_up(events: &mut SessionEvents) -> LoginBackupOutcome {
    tokio::time::timeout(WAIT * 2, async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                SessionEvent::Backup(LoginBackupOutcome::Started) => {}
                SessionEvent::Backup(outcome) => return outcome,
                _ => {}
            }
        }
    })
    .await
    .expect("the backup ends")
}

/// With nobody there a client that waits for a person ends, and the run
/// says what happened.
#[tokio::test]
async fn an_unattended_job_says_that_nobody_was_there() {
    let (server, hosts) = site(3).await;
    let mut managed = Managed::new(&files(&hosts));
    managed.lookups = managed
        .managers
        .lookups()
        .unattended()
        .with_time_limit(Duration::from_millis(500));
    managed.managers.script(OP, json!({ "until": "never" }));
    let plan = managed.plan(&folder("Site"), &snippet("Show"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, WAIT).await;
    for host in &ran.report.hosts {
        let told = ran.failure(host.id.as_str());
        assert!(told.contains("nobody is there"), "{told}");
    }
    assert_eq!(managed.calls(), 1);
    assert_eq!(server.logins(), 0);
}

#[tokio::test]
async fn cancelling_a_job_ends_the_client_it_waits_for() {
    let (server, hosts) = site(4).await;
    let managed = Managed::new(&files(&hosts));
    managed.managers.script(OP, json!({ "until": "never" }));
    let plan = managed.plan(&folder("Site"), &snippet("Show"));
    let options = approved(&plan);
    let job = job::start(&manager(), plan, options).unwrap();
    let cancel = job.canceller();
    let cancelling = async {
        managed.managers.called(OP, 1).await;
        cancel.cancel();
    };
    let (ran, ()) = tokio::join!(follow(job, WAIT, |_, _: &JobEvent| {}), cancelling);
    for host in &ran.report.hosts {
        assert_eq!(host.state, HostState::Cancelled, "{}", host.id);
    }
    assert!(managed.lookups.waiting().is_empty());
    let pid = managed.managers.calls(OP)[0]["pid"].as_u64().unwrap() as u32;
    let left = tokio::task::spawn_blocking(move || support::processes::wait_gone(&[pid], WAIT))
        .await
        .unwrap();
    assert!(left.is_empty(), "the client still runs");
    assert_eq!(server.logins(), 0);
}

/// The app closes while a job and a session wait for the manager: the kept
/// run says the app was closed, not that a vault was locked, and no client
/// is left.
#[tokio::test]
async fn closing_the_app_cancels_a_job_that_waits_for_the_manager() {
    let (server, hosts) = site(3).await;
    let managed = Managed::new(&files(&hosts));
    managed.managers.script(OP, json!({ "until": "never" }));
    let manager = manager();
    let plan = managed.plan(&folder("Site"), &snippet("Show"));
    let runs = RunStore::new(managed.lab.folder("data/jobs"));
    let recorder = runs
        .begin(&managed.lab.id(), &folder("Site"), &plan)
        .unwrap();
    let run = recorder.id().to_string();
    let jobs = RunningJobs::new();
    let options = approved(&plan);
    let job = job::start(&manager, plan, options).unwrap();
    let mut followed = jobs.follow(job.canceller(), recorder);
    let following = async {
        follow(job, WAIT, |_, event| followed.record(event).unwrap()).await;
        drop(followed);
    };
    let (_id, mut events) = managed.open(&manager, "Site/r1.yaml", SSH);
    let closing = async {
        managed.managers.called(OP, 1).await;
        let (jobs, lookups) = (jobs.clone(), managed.lookups.clone());
        tokio::task::spawn_blocking(move || jobs.end_with_the_app(&lookups))
            .await
            .unwrap()
    };
    let ((), left) = tokio::join!(following, closing);
    assert_eq!(left, 0);
    let pid = managed.managers.calls(OP)[0]["pid"].as_u64().unwrap() as u32;
    let left = tokio::task::spawn_blocking(move || support::processes::wait_gone(&[pid], WAIT))
        .await
        .unwrap();
    assert!(left.is_empty(), "the client still runs");
    let kept = runs.run(&managed.lab.id(), &run).unwrap();
    assert_eq!(kept.cancel_reason.as_deref(), Some(APP_CLOSED));
    assert_eq!(kept.hosts.len(), 3);
    for host in &kept.hosts {
        assert_eq!(host.state, HostState::Cancelled, "{}", host.id);
    }
    closed(&mut events).await;
    assert!(managed.lookups.waiting().is_empty());
    assert_eq!(server.logins(), 0);
}

#[tokio::test]
async fn locking_the_vault_drops_what_was_read_and_stops_what_is_asked() {
    const MASTER: &str = "correct horse battery staple";
    let server = TestSshServer::start().await;
    let managed = Managed::new(&[("r1.yaml", host(&server, "frr", ""))]);
    let data = managed.lab.folder("data");
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&data),
    ));
    store.turn_on(MASTER, MASTER).unwrap();
    let manager = manager();
    let locker = VaultLocker::new(store.clone(), manager.clone());
    locker.watch_secret_lookups(&managed.lookups);
    let profiles =
        || Profiles::new(&*store, &managed.lab.workspace).with_secret_lookups(&managed.lookups);
    save(
        &profiles(),
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        None,
    );
    let open = || {
        let session = profiles()
            .host_session(&HostId::new("r1.yaml"), SSH)
            .unwrap();
        manager.open_host(session, SIZE, OpenOptions::default())
    };

    let (_id, mut connected) = open();
    shown_until(&mut connected, PROMPT).await;
    assert!(locker.lock().unwrap());
    store.unlock(MASTER).unwrap();
    let (_id, mut events) = open();
    shown_until(&mut events, PROMPT).await;
    assert_eq!(managed.calls(), 2, "the lock dropped the first answer");

    // One that is being asked for when the vault locks.
    managed.lookups.forget_recent();
    managed.managers.script(OP, json!({ "until": "never" }));
    let (_id, mut waiting) = open();
    managed.managers.called(OP, 3).await;
    assert!(locker.lock().unwrap());
    let reason = closed(&mut waiting).await;
    assert!(
        matches!(
            reason,
            CloseReason::Failed(OpenError::VaultLocked | OpenError::SecretManager(_))
        ),
        "{reason:?}"
    );
    assert_eq!(server.logins(), 2);
}

/// The rules of a stored password (#93) hold before any client is run.
#[tokio::test]
async fn a_moved_host_is_refused_before_the_manager_is_asked() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut managed = Managed::new(&[("r1.yaml", host(&old, "frr", ""))]);
    let manager = manager();
    let (id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut events, PROMPT).await;
    manager.close(id).unwrap();
    managed.lookups.forget_recent();

    let file = managed.lab.root().join("r1.yaml");
    std::fs::write(file, host(&new, "frr", "")).unwrap();
    managed.lab.reload();
    let id = HostId::new("r1.yaml");
    let refused = managed.profiles().host_session(&id, SSH).unwrap_err();
    assert!(refused.to_string().contains("and is now"), "{refused}");
    assert!(managed.profiles().profile_target(&id).is_err());
    assert!(managed.profiles().host_profile(&id).is_err());
    assert_eq!(managed.calls(), 1);
    assert_eq!(new.connections(), 0);

    // The user's yes, as for any other profile.
    let shown = managed.profiles().address_changes(&id).unwrap();
    managed.profiles().accept_address(&id, &shown).unwrap();
    let (_id, mut events) = managed.open(&manager, "r1.yaml", SSH);
    shown_until(&mut events, PROMPT).await;
    assert_eq!(managed.calls(), 2);
}

#[tokio::test]
async fn a_tunnel_logs_in_to_its_jump_host_with_a_managed_password() {
    let jump = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let managed = Managed::new(&[
        ("bastion.yaml", host(&jump, "frr", "")),
        ("r1.yaml", host(&device, "frr", "jump_host: bastion.yaml\n")),
        ("r2.yaml", host(&device, "frr", "jump_host: bastion.yaml\n")),
    ]);
    let known = known_hosts();
    let trusted = managed
        .profiles()
        .profile_target(&HostId::new("bastion.yaml"))
        .unwrap();
    FileConnection::open_unattended(trusted, known.clone())
        .await
        .unwrap();
    managed.lookups.forget_recent();
    let ids = [HostId::new("r1.yaml"), HostId::new("r2.yaml")];
    let plan = tunnel::plan(
        &managed.lab.workspace,
        &managed.profiles(),
        &known,
        &ids,
        &[],
    );
    let tunnels = Tunnels::open(plan, known, TunnelOptions::default(), |_| {})
        .await
        .unwrap();
    for status in tunnels.status() {
        let TunnelState::Listening { port, .. } = &status.state else {
            panic!("{:?}", status.state);
        };
        use tokio::io::AsyncReadExt;
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", *port))
            .await
            .unwrap();
        let mut banner = [0; 4];
        tokio::time::timeout(WAIT, socket.read_exact(&mut banner))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&banner, b"SSH-");
    }
    assert_eq!(managed.calls(), 2);
}

/// A program the user runs beside the app (`enodix-cli`) gets the secret
/// through it: the app asks the manager itself, with the reference of its
/// own store, for whoever may read the profile. The jobs' side is in
/// `credential_agent_jobs.rs`.
#[tokio::test(flavor = "multi_thread")]
async fn the_credential_agent_asks_the_manager_for_the_headless_binary() {
    let managed = Managed::new(&[("r1.yaml", host_at(22, "frr", ""))]);
    let store = Arc::new(MemoryStore::new());
    save(
        &Profiles::new(&*store, &managed.lab.workspace),
        "lab",
        AuthDraft::Password { password: None },
        Some(one_password(LOGIN)),
        None,
    );
    let access = AgentAccess::new();
    access.set_open_workspaces([&managed.lab.workspace]);
    access.set_secret_lookups(&managed.lookups);
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    let endpoint = AgentEndpoint::for_data_folder(&managed.lab.folder("data"));
    let _agent = AgentServer::start(endpoint.clone(), store, access.clone()).unwrap();
    let read = |agent: &AgentStore| -> Result<String, String> {
        let lookups = agent.secret_lookups();
        tokio::task::block_in_place(|| {
            let profile = Profiles::new(agent, &managed.lab.workspace)
                .with_secret_lookups(&lookups)
                .host_profile(&HostId::new("r1.yaml"))
                .map_err(|error| error.to_string())?;
            match &profile.auth {
                ProfileAuth::Password { password } => Ok(password.clone()),
                other => panic!("{other:?}"),
            }
        })
    };
    let connect = || AgentStore::connect(&endpoint).unwrap().unwrap();

    assert_eq!(read(&connect()).unwrap(), PASSWORD);
    assert_eq!(managed.calls(), 1);

    managed.lookups.forget_recent();
    managed
        .managers
        .fails(OP, &format!("{NOT_SIGNED_IN} {PASSWORD}"));
    let told = read(&connect()).unwrap_err();
    assert!(
        told.starts_with("1Password did not give the password of the profile lab: "),
        "{told}"
    );
    assert!(told.contains("not signed in"), "{told}");
    assert!(!told.contains(PASSWORD), "{told}");

    // Which folders the workspace controls is not known: nobody is asked.
    access.set_open_scopes([managed.lab.workspace.credential_scope()]);
    let told = read(&connect()).unwrap_err();
    assert!(told.contains("cannot be asked here"), "{told}");

    // A client in the workspace's folder, which the app found on its PATH.
    let tools = managed.lab.root().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::copy(
        STAND_IN,
        tools.join(format!("op{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    access.set_secret_lookups(&SecretLookups::new(SecretPrograms::in_path(&tools)));
    access.set_open_workspaces([&managed.lab.workspace]);
    let told = read(&connect()).unwrap_err();
    assert!(
        told.contains("inside a folder the workspace holds"),
        "{told}"
    );
    assert!(!tools.join("op.calls").exists(), "the client ran");

    // The workspace is not open any more: the app refuses, and no client
    // runs for one that asks.
    access.set_secret_lookups(&managed.lookups);
    access.set_open_workspaces([]);
    assert!(read(&connect()).is_err());
    assert_eq!(managed.calls(), 2);
}
