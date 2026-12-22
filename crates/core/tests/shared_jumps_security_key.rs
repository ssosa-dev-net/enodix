//! A jump host whose login is the key file of a security key (#124), over
//! connections that are shared (#125): one touch serves everything through
//! it, who waits while it is awaited, and what a job, a file connection or
//! another one nobody sits at may do without a touch. The security key is
//! the software one of `support::security_key`.

mod support;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use enodix_core::approvals::Approvals;
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::{ProfileAuth, Profiles};
use enodix_core::files::{ConnectError, FileConnection, OpeningEvent};
use enodix_core::job::{
    self, HostState, JobOptions, JobPlan, JobStep, LogInError, LoginBackup, LoginBackupGate,
    LoginBackupOutcome, SessionLogin, SkipReason,
};
use enodix_core::session::{
    CloseReason, JumpLogin, JumpLoginEvent, JumpSharing, JumpUse, OpenError, OpenOptions,
    SecurityKeyFailure, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, SshTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use russh::keys::ssh_key::certificate::CertType;
use support::jobs::{approved, folder, host, profile, run, snippet, Lab};
use support::security_key::{most_at_once, Does, SoftwareKey};
use support::{Stage, TestSshServer, CERT_USERNAME, USERNAME, WAIT};
use tempfile::TempDir;
use tokio::sync::{Mutex, OwnedMutexGuard};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WITHIN: Duration = Duration::from_secs(60);
/// What a login to the bastion waits for, and what the others do meanwhile.
const TOUCH: &str = "touch your security key (id_sk) for the jump host bastion.yaml";
const ANOTHER_TAB: &str = "the login to the jump host bastion.yaml in another tab";

/// One test at a time in this process, as the app has one turn at the
/// security key (nextest gives each test a process anyway).
async fn alone() -> OwnedMutexGuard<()> {
    static ONE: OnceLock<Arc<Mutex<()>>> = OnceLock::new();
    ONE.get_or_init(Arc::default).clone().lock_owned().await
}

/// `Site/r01.yaml` and on, behind `bastion.yaml`, whose profile logs in with
/// a security key.
struct Site {
    bastion: TestSshServer,
    device: TestSshServer,
    key: SoftwareKey,
    file: PathBuf,
    lab: Lab,
    manager: SessionManager,
    _alone: OwnedMutexGuard<()>,
}

impl Site {
    async fn new(hosts: usize) -> Self {
        Self::with(hosts, &[]).await
    }

    /// With `more` files in the workspace.
    async fn with(hosts: usize, more: &[(&str, String)]) -> Self {
        let alone = alone().await;
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start_device("r1").await;
        let key = SoftwareKey::ed25519();
        bastion.quirks().authorize(&key.public());
        let mut files: Vec<(String, String)> = (1..=hosts)
            .map(|n| {
                (
                    format!("Site/r{n:02}.yaml"),
                    host(&device, "ios", "jump_host: bastion.yaml\n"),
                )
            })
            .collect();
        files.push((
            "bastion.yaml".into(),
            host(
                &bastion,
                "ios",
                "credential_profile: bastion\nconnect_timeout: 1\n",
            ),
        ));
        files.push(("_snippets.yaml".into(), "Size: size\n".into()));
        let files: Vec<(&str, String)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.clone()))
            .chain(more.iter().cloned())
            .collect();
        let lab = Lab::new(&files);
        let file = lab.temp.path().join("id_sk");
        key.write(&file, None);
        let site = Self {
            bastion,
            device,
            key,
            file,
            lab,
            manager: support::manager(),
            _alone: alone,
        };
        site.put("bastion", USERNAME);
        site
    }

    /// The profile `name` logs in as `username` with the security key.
    fn put(&self, name: &str, username: &str) {
        let mut keyed = profile(name, username);
        keyed.auth = ProfileAuth::PrivateKey {
            key_file: self.file.clone(),
            passphrase: None,
        };
        self.lab.put(keyed);
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
            .with_shared_jumps(&self.manager.shared_jumps())
    }

    fn target(&self, id: &str) -> SshTarget {
        self.profiles().profile_target(&HostId::new(id)).unwrap()
    }

    /// A terminal on the first host that somebody sits at.
    fn tab(&self) -> Tab {
        self.open(OpenOptions {
            attended: true,
            ..OpenOptions::default()
        })
    }

    fn open(&self, options: OpenOptions) -> Tab {
        let target = SessionTarget::Ssh(self.target("Site/r01.yaml"));
        let (id, events) = self.manager.open_with(target, SIZE, options);
        Tab {
            manager: self.manager.clone(),
            id,
            events,
        }
    }

    /// The first tab waits for the touch, the second for the first.
    async fn two_waiting(&self) -> (Tab, Tab) {
        self.key.does(Does::WaitsForTouch);
        let mut first = self.tab();
        first.waits_for(TOUCH).await;
        self.key.wait_until_asked(1).await;
        let mut second = self.tab();
        second.waits_for(ANOTHER_TAB).await;
        (first, second)
    }

    fn plan(&self) -> JobPlan {
        self.plan_with(&self.manager)
    }

    fn plan_with(&self, manager: &SessionManager) -> JobPlan {
        let profiles = Profiles::new(&self.lab.store, &self.lab.workspace)
            .with_shared_jumps(&manager.shared_jumps());
        job::plan(
            &self.lab.workspace,
            &profiles,
            &folder("Site"),
            &snippet("Size"),
        )
        .unwrap()
    }

    /// "Log in now" on the plan's one way.
    fn log_in(&self, plan: &JobPlan) -> JumpLogin {
        plan.log_in(
            &self.manager,
            &self.profiles(),
            0,
            self.manager.logins_generation(),
        )
        .unwrap()
    }

    /// Why a host behind the bastion is left out while nobody is logged in.
    fn needs_touch(&self) -> SkipReason {
        SkipReason::KeyNeedsTouch {
            key_file: self.file.display().to_string(),
            jump_host: Some("bastion.yaml".into()),
        }
    }

    fn touches(&self) -> usize {
        self.key.asked().len()
    }
}

/// A terminal, as its user sees it.
struct Tab {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
}

impl Tab {
    async fn next(&mut self) -> SessionEvent {
        let event = tokio::time::timeout(WAIT, self.events.next())
            .await
            .expect("the session goes on in time")
            .expect("the session goes on");
        if let SessionEvent::Output(bytes) = &event {
            self.events.acknowledge(bytes.len());
        }
        event
    }

    async fn waits_for(&mut self, what: &str) {
        loop {
            match self.next().await {
                SessionEvent::Waiting(Some(told)) if told == what => return,
                SessionEvent::State(SessionState::Connected | SessionState::Closed(_)) => {
                    panic!("it never waited for {what}")
                }
                _ => {}
            }
        }
    }

    /// Connected; what it waited for on the way.
    async fn connected(&mut self) -> Vec<String> {
        let mut waits = Vec::new();
        loop {
            match self.next().await {
                SessionEvent::Waiting(Some(told)) => waits.push(told),
                SessionEvent::State(SessionState::Connected) => return waits,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason}"),
                SessionEvent::Prompt(prompt) => panic!("asked {prompt:?}"),
                _ => {}
            }
        }
    }

    async fn closed(&mut self) -> CloseReason {
        loop {
            match self.next().await {
                SessionEvent::State(SessionState::Closed(reason)) => return reason,
                SessionEvent::State(SessionState::Connected) => panic!("it connected"),
                _ => {}
            }
        }
    }

    /// The failure of the bastion's security key that closed it.
    async fn refused(&mut self) -> SecurityKeyFailure {
        match self.closed().await {
            CloseReason::Failed(error) => key_failure(&error),
            other => panic!("{other:?}"),
        }
    }

    fn close(self) {
        self.manager.close(self.id).unwrap();
    }
}

/// The failure of a security key at the bastion.
fn key_failure(error: &OpenError) -> SecurityKeyFailure {
    let OpenError::JumpHost { name, error } = error else {
        panic!("not a jump host's failure: {error:?}")
    };
    assert_eq!(name, "bastion.yaml");
    match error.as_ref() {
        OpenError::SecurityKey { failure, .. } => failure.clone(),
        other => panic!("not the security key's failure: {other:?}"),
    }
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let waiting = async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, waiting)
        .await
        .unwrap_or_else(|_| panic!("never: {what}"));
}

/// How a login ahead of a job ends, and what it waited for.
async fn ended(login: &mut JumpLogin) -> (JumpLoginEvent, Vec<Option<String>>) {
    let mut waits = Vec::new();
    loop {
        let event = tokio::time::timeout(WAIT, login.next())
            .await
            .expect("the login goes on")
            .expect("it ends with an outcome");
        match event {
            JumpLoginEvent::Waiting(what) => waits.push(what),
            JumpLoginEvent::Notice(_) => {}
            event => return (event, waits),
        }
    }
}

fn all_done(states: &[HostState]) {
    assert!(
        states.iter().all(|state| *state == HostState::Done),
        "{states:?}"
    );
}

async fn ran(site: &Site, plan: JobPlan, parallel: usize) -> Vec<HostState> {
    let options = JobOptions {
        parallel,
        ..approved(&plan)
    };
    let ran = run(&site.manager, plan, options, WITHIN).await;
    ran.report.hosts.into_iter().map(|h| h.state).collect()
}

// ---- Terminals ----

/// The first tab asks for the touch; one opened meanwhile waits for it, for
/// longer than the bastion's connect timeout, and later ones go over the
/// connection.
#[tokio::test]
async fn one_touch_serves_every_terminal_through_the_bastion() {
    let site = Site::new(1).await;
    let (mut first, mut second) = site.two_waiting().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    site.key.touch();
    assert!(first.connected().await.is_empty());
    assert!(second.connected().await.is_empty());
    assert!(site.tab().connected().await.is_empty());
    assert_eq!(site.touches(), 1);
    assert_eq!(site.bastion.logins(), 1);
    assert_eq!(site.bastion.connections(), 1);
}

/// The tab that asked is closed: the request is given up, and the next one
/// asks, with one at a time as ever.
#[tokio::test]
async fn a_touch_given_up_is_asked_for_by_the_next_that_waits() {
    let site = Site::new(1).await;
    let (first, mut second) = site.two_waiting().await;
    first.close();
    second.waits_for(TOUCH).await;
    site.key.wait_until_asked(2).await;
    assert_eq!(site.key.given_up(), 1);
    site.key.touch();
    second.connected().await;
    assert_eq!(site.bastion.logins(), 1);
    assert_eq!(most_at_once(), 1);
}

/// Turned down in the system's window: a tab opened by hand asks for itself,
/// one the app opened by itself ends saying so. It must not open that window
/// again for each tab of a layout.
#[tokio::test]
async fn a_touch_turned_down_is_asked_for_again_only_by_a_tab_opened_by_hand() {
    let site = Site::new(1).await;
    site.key.does(Does::WaitsForTouch);
    let mut first = site.tab();
    first.waits_for(TOUCH).await;
    let mut restored = site.open(OpenOptions {
        attended: true,
        jumps: JumpUse::restored(),
        ..OpenOptions::default()
    });
    restored.waits_for(ANOTHER_TAB).await;
    let mut by_hand = site.tab();
    by_hand.waits_for(ANOTHER_TAB).await;

    site.key.turn_down(SecurityKeyFailure::Cancelled);
    assert_eq!(first.refused().await, SecurityKeyFailure::Cancelled);
    assert_eq!(restored.refused().await, SecurityKeyFailure::Cancelled);
    by_hand.waits_for(TOUCH).await;
    site.key.wait_until_asked(2).await;
    site.key.touch();
    by_hand.connected().await;
    assert_eq!(site.touches(), 2);
}

/// The bastion's connection is lost: the tabs that reconnect by themselves
/// ask for one touch, and one that is not given ends them all.
#[tokio::test]
async fn reconnects_ask_for_one_touch() {
    let site = Site::new(1).await;
    let (mut first, mut second) = (site.tab(), site.tab());
    first.connected().await;
    second.connected().await;
    site.manager.shared_jumps().close_all();
    for tab in [&mut first, &mut second] {
        assert!(matches!(
            tab.closed().await,
            CloseReason::JumpHostClosed { .. }
        ));
    }
    site.key.does(Does::WaitsForTouch);
    // By hand once, as the user closed them.
    first.events = site.manager.reconnect(first.id, SIZE).unwrap();
    second.events = site.manager.reconnect(second.id, SIZE).unwrap();
    site.key.wait_until_asked(2).await;
    site.key.touch();
    first.connected().await;
    second.connected().await;
    assert_eq!(site.touches(), 2);

    for tab in [&first, &second] {
        site.manager.close(tab.id).unwrap();
    }
    site.manager
        .shared_jumps()
        .set_sharing(JumpSharing::for_minutes(0));
    eventually("it closes", || site.bastion.connections_alive() == 0).await;
    let again = |tab: &Tab| site.manager.reconnect_automatically(tab.id, SIZE).unwrap();
    first.events = again(&first);
    first.waits_for(TOUCH).await;
    second.events = again(&second);
    second.waits_for(ANOTHER_TAB).await;
    site.key.wait_until_asked(3).await;
    site.key.turn_down(SecurityKeyFailure::TimedOut);
    for tab in [&mut first, &mut second] {
        assert_eq!(tab.refused().await, SecurityKeyFailure::TimedOut);
    }
    assert_eq!(site.touches(), 3);
}

/// The vault locks while the touch is awaited: both end and nothing is
/// logged in to.
#[tokio::test]
async fn a_lock_of_the_vault_ends_the_wait_for_a_shared_touch() {
    let site = Site::new(1).await;
    let (mut first, mut second) = site.two_waiting().await;
    site.manager.forget_logins();
    for tab in [&mut first, &mut second] {
        let reason = tab.closed().await;
        assert_eq!(reason, CloseReason::Failed(OpenError::VaultLocked));
    }
    site.key.wait_until_given_up(1).await;
    assert_eq!(site.bastion.logins(), 0);
    eventually("nothing is left", || site.bastion.connections_alive() == 0).await;
}

/// The computer locks (the vault is off) while the touch is awaited: the
/// login it was for may go on, for that tab alone.
#[tokio::test]
async fn a_touch_given_after_a_lock_is_shared_with_nobody() {
    let site = Site::new(1).await;
    let (mut first, mut second) = site.two_waiting().await;
    site.manager.shared_jumps().lock();
    site.key.touch();
    first.connected().await;
    second.waits_for(TOUCH).await;
    site.key.touch();
    second.connected().await;
    assert_eq!(site.touches(), 2);
    assert_eq!(site.bastion.logins(), 2);
}

/// "Close shared connections" while the touch is awaited gives it up.
#[tokio::test]
async fn closing_the_connections_gives_the_touch_up() {
    let site = Site::new(1).await;
    let (mut first, mut second) = site.two_waiting().await;
    site.manager.shared_jumps().close_all();
    for tab in [&mut first, &mut second] {
        let closed = tab.closed().await;
        assert!(
            matches!(closed, CloseReason::JumpHostClosed { .. }),
            "{closed:?}"
        );
    }
    site.key.wait_until_given_up(1).await;
    assert_eq!(site.touches(), 1);
    assert_eq!(site.bastion.logins(), 0);
    // Its turn is free.
    site.key.does(Does::Signs);
    site.tab().connected().await;
}

// ---- Who may use it ----

/// The certificate beside the security key's file has run out: nobody new
/// goes over the connection it logged in.
#[tokio::test]
async fn a_security_keys_certificate_that_ran_out_lets_nobody_on() {
    let site = Site::new(1).await;
    let now = support::unix_now();
    support::write_certificate_beside(
        &site.file,
        &support::certificate(
            &site.key.public(),
            CertType::User,
            &[CERT_USERNAME],
            support::user_ca(),
            now - 60..now + 3,
        ),
    );
    site.put("bastion", CERT_USERNAME);
    site.tab().connected().await;
    site.tab().connected().await;
    assert_eq!((site.bastion.logins(), site.touches()), (1, 1));
    while support::unix_now() < now + 4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let reason = site.tab().closed().await;
    assert!(
        matches!(&reason, CloseReason::Failed(OpenError::JumpHost { .. })),
        "{reason:?}"
    );
    assert_eq!(site.bastion.logins(), 1);
}

/// Without the key file nobody could log in: nor go over its connection.
#[tokio::test]
async fn a_security_keys_file_gone_since_lets_nobody_on() {
    let site = Site::new(1).await;
    let mut first = site.tab();
    first.connected().await;
    std::fs::remove_file(&site.file).unwrap();
    let reason = site.tab().closed().await;
    assert!(
        matches!(&reason, CloseReason::Failed(OpenError::JumpHost { error, .. })
            if matches!(**error, OpenError::PrivateKey { .. })),
        "{reason:?}"
    );
}

/// The same security key in another file is another login.
#[tokio::test]
async fn another_key_file_asks_for_its_own_touch() {
    let mut site = Site::new(1).await;
    let mut first = site.tab();
    first.connected().await;
    site.file = site.lab.temp.path().join("other_sk");
    site.key.write(&site.file, None);
    site.put("bastion", USERNAME);
    site.tab().connected().await;
    assert_eq!((site.bastion.logins(), site.touches()), (2, 2));
}

// ---- Where nobody can touch ----

/// A connection nobody sits at asks for nothing, and does not spoil it for a
/// tab; once the tab is in, it goes over that login.
#[tokio::test]
async fn an_unattended_connection_goes_over_a_touched_login_and_never_asks() {
    let site = Site::new(1).await;
    let served = TempDir::new().unwrap();
    site.device.serve_sftp(served.path());
    let unattended = || {
        FileConnection::open_unattended(
            site.target("Site/r01.yaml"),
            site.manager.known_hosts().clone(),
        )
    };
    let error = match unattended().await {
        Err(ConnectError::Failed(error)) => error,
        other => panic!("{other:?}"),
    };
    assert_eq!(key_failure(&error), SecurityKeyFailure::NobodyToTouch);
    assert_eq!(site.bastion.connections(), 0);

    let mut tab = site.tab();
    assert_eq!(tab.connected().await, [TOUCH]);
    let connection = unattended().await.unwrap();
    assert_eq!(connection.shared_jumps().len(), 1);
    assert_eq!(site.touches(), 1);
}

/// While somebody is asked for the touch, a connection nobody sits at waits
/// for no longer than it would for the bastion.
#[tokio::test]
async fn an_unattended_connection_does_not_wait_for_ever_for_a_touch() {
    let site = Site::new(1).await;
    site.key.does(Does::WaitsForTouch);
    let mut tab = site.tab();
    tab.waits_for(TOUCH).await;
    let opened = FileConnection::open_unattended(
        site.target("Site/r01.yaml"),
        site.manager.known_hosts().clone(),
    )
    .await;
    let error = opened.err().unwrap().to_string();
    assert!(error.contains("being answered in another tab"), "{error}");
    site.key.touch();
    tab.connected().await;
    assert_eq!(site.touches(), 1);
}

/// A Files tab has somebody at it: it says what it waits for.
#[tokio::test]
async fn a_files_tab_asks_for_the_touch_once() {
    let site = Site::new(1).await;
    for expected in [vec![Some(TOUCH.to_owned()), None], vec![]] {
        let mut opening = FileConnection::open(
            site.target("Site/r01.yaml"),
            site.manager.known_hosts().clone(),
        );
        let mut waits = Vec::new();
        loop {
            match opening.next().await.unwrap() {
                OpeningEvent::Waiting(what) => waits.push(what),
                OpeningEvent::Opened(_) => break,
                OpeningEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert_eq!(waits, expected);
    }
    assert_eq!(site.touches(), 1);
}

// ---- Jobs ----

/// Hosts behind the bastion are left out, naming it, until somebody touches
/// the key for "Log in now"; then they run with no other touch. One whose
/// own login needs a touch stays out, and does not count as one that logging
/// in would bring back.
#[tokio::test]
async fn logging_in_now_with_a_touch_makes_the_hosts_behind_runnable() {
    let site = Site::with(
        3,
        &[(
            "Site/own.yaml",
            "address: 127.0.0.1\nplatform: ios\njump_host: bastion.yaml\ncredential_profile: own\n"
                .to_owned(),
        )],
    )
    .await;
    site.put("own", USERNAME);
    let own = SkipReason::KeyNeedsTouch {
        key_file: site.file.display().to_string(),
        jump_host: None,
    };
    let reason = |plan: &JobPlan, id: &str| {
        let host = plan.skipped.iter().find(|host| host.id.as_str() == id);
        host.unwrap_or_else(|| panic!("{id} runs")).reason.clone()
    };

    let before = site.plan();
    assert!(before.hosts.is_empty());
    assert_eq!(before.skipped.len(), 4);
    assert_eq!(reason(&before, "Site/r01.yaml"), site.needs_touch());
    assert_eq!(reason(&before, "Site/own.yaml"), own);
    let message = &before.skipped[1].message;
    assert!(
        message.contains("its jump host bastion.yaml") && message.contains("needs a touch"),
        "{message}"
    );
    let [route] = before.routes.as_slice() else {
        panic!("one way, not {:?}", before.routes)
    };
    assert_eq!((route.hosts, route.skipped), (0, 3));
    assert!(route.open.is_none() && route.can_log_in);

    let mut login = site.log_in(&before);
    let (end, waits) = ended(&mut login).await;
    assert!(matches!(end, JumpLoginEvent::LoggedIn), "{end:?}");
    assert_eq!(waits, [Some(TOUCH.to_owned()), None]);

    let after = site.plan();
    assert_eq!(after.hosts.len(), 3, "{:?}", after.skipped);
    assert_eq!(reason(&after, "Site/own.yaml"), own);
    let route = &after.routes[0];
    assert_eq!((route.hosts, route.skipped), (3, 0));
    assert!(route.open.is_some() && !route.can_log_in);
    // Nobody else has that connection: another app, a schedule, a run of
    // `enodix-cli`.
    let elsewhere = site.plan_with(&support::manager());
    assert_eq!(reason(&elsewhere, "Site/r01.yaml"), site.needs_touch());

    all_done(&ran(&site, after, 3).await);
    assert_eq!((site.bastion.logins(), site.touches()), (1, 1));
}

/// With sharing off a login now would not help: the hosts stay left out, and
/// none is offered.
#[tokio::test]
async fn with_sharing_off_the_hosts_behind_stay_out() {
    let site = Site::new(1).await;
    site.manager
        .shared_jumps()
        .set_sharing(JumpSharing::never());
    let mut tab = site.tab();
    tab.connected().await;
    let plan = site.plan();
    assert_eq!(plan.skipped[0].reason, site.needs_touch());
    assert!(!plan.routes[0].can_log_in);
    let refused = plan.log_in(&site.manager, &site.profiles(), 0, 0);
    assert!(matches!(refused, Err(LogInError::NotSharing)));
}

/// "Log in now" given up, or not touched: nothing is logged in to, and the
/// user is told why.
#[tokio::test]
async fn logging_in_now_without_the_touch_says_why() {
    let site = Site::new(1).await;
    site.key.does(Does::WaitsForTouch);
    let plan = site.plan();
    let login = site.log_in(&plan);
    site.key.wait_until_asked(1).await;
    drop(login);
    site.key.wait_until_given_up(1).await;

    let mut login = site.log_in(&plan);
    site.key.wait_until_asked(2).await;
    site.key.turn_down(SecurityKeyFailure::TimedOut);
    let (end, _) = ended(&mut login).await;
    let JumpLoginEvent::Failed(error) = end else {
        panic!("{end:?}")
    };
    assert!(
        error.to_string().contains("was not touched in time"),
        "{error}"
    );
    assert!(site.plan().hosts.is_empty());
}

/// Files are sent and fetched over it too, and scripts reach their hosts.
#[tokio::test]
async fn file_and_script_jobs_count_on_the_touched_login() {
    let site = Site::with(1, &[("scripts/show.py", "print('hello')\n".to_owned())]).await;
    let file = site.lab.temp.path().join("image.bin");
    std::fs::write(&file, b"an image").unwrap();
    let steps = [
        JobStep::SendFile {
            file: file.display().to_string(),
            destination: "/".into(),
            overwrite: true,
        },
        JobStep::FetchFile {
            path: "/image.bin".into(),
            folder: site.lab.folder("fetched").display().to_string(),
            overwrite: true,
        },
        JobStep::Script {
            path: "scripts/show.py".into(),
        },
    ];
    let plans = || {
        steps.each_ref().map(|step| {
            job::plan(&site.lab.workspace, &site.profiles(), &folder("Site"), step).unwrap()
        })
    };
    for plan in plans() {
        assert_eq!(plan.skipped[0].reason, site.needs_touch());
        assert!(plan.routes[0].can_log_in);
    }
    let mut tab = site.tab();
    tab.connected().await;
    for plan in plans() {
        assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
        assert!(plan.routes[0].open.is_some());
    }
    assert_eq!(site.touches(), 1);
}

/// The connection takes one session only: the job does not log in again, as
/// that would take a touch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_does_not_log_in_again_where_that_takes_a_touch() {
    let site = Site::new(3).await;
    let shown = site.plan();
    let (end, _) = ended(&mut site.log_in(&shown)).await;
    assert!(matches!(end, JumpLoginEvent::LoggedIn), "{end:?}");
    site.bastion.quirks().most_forwards(1);
    site.device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let ends = ran(&site, site.plan(), 3).await;
    let done = ends.iter().filter(|end| **end == HostState::Done).count();
    assert_eq!(done, 1, "{ends:?}");
    for end in ends.iter().filter(|end| **end != HostState::Done) {
        assert!(
            matches!(end, HostState::Failed { reason } if reason.contains("ResourceShortage")),
            "{end:?}"
        );
    }
    assert_eq!((site.bastion.connections(), site.touches()), (1, 1));
}

/// The profile is changed while a job runs: its next hosts cannot log in for
/// themselves, and say why; a tab can.
#[tokio::test]
async fn a_running_job_that_loses_the_login_fails_and_asks_for_nothing() {
    let site = Site::new(3).await;
    let mut tab = site.tab();
    tab.connected().await;
    site.device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let plan = site.plan();
    let options = JobOptions {
        parallel: 1,
        ..approved(&plan)
    };
    let before = site.device.connections();
    let job = job::start(&site.manager, plan, options).unwrap();
    eventually("the first host", || site.device.connections() > before).await;
    site.manager
        .shared_jumps()
        .profile_changed(&site.lab.workspace.credential_scope(), "bastion");
    let ran = support::jobs::follow(job, WITHIN, |_, _| {}).await;
    let ends: Vec<_> = ran.report.hosts.into_iter().map(|h| h.state).collect();
    assert_eq!(ends[0], HostState::Done);
    for end in &ends[1..] {
        assert!(
            matches!(end, HostState::Failed { reason } if reason.contains("nobody can be asked")),
            "{end:?}"
        );
    }
    assert_eq!((site.bastion.connections(), site.touches()), (1, 1));
    assert_eq!(site.tab().connected().await, [TOUCH]);
}

/// The backup on login of the session that was touched for, to a device with
/// one channel for each connection, goes over the bastion's connection.
#[tokio::test]
async fn a_backup_on_login_asks_for_no_second_touch_of_the_jump_hosts_key() {
    let site = Site::new(1).await;
    site.device.refuse_second_channel();
    let id = HostId::new("Site/r01.yaml");
    let path = site.lab.root().join(id.as_str());
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}backup_on_login: true\n")).unwrap();
    let mut site = site;
    site.lab.reload();
    let gate = LoginBackupGate::new(Approvals::in_memory());
    let backup = LoginBackup::plan(
        &site.lab.workspace,
        &site.profiles(),
        &id,
        SessionLogin::Profile,
        ConfigStore::new(site.lab.temp.path().join("configs")),
        &gate,
    )
    .unwrap();
    gate.approvals()
        .approve_login_backup(backup.key().clone())
        .unwrap();
    let mut tab = site.open(OpenOptions {
        when_connected: Some(Arc::new(backup)),
        attended: true,
        ..OpenOptions::default()
    });
    tab.connected().await;
    let outcome = loop {
        match tab.next().await {
            SessionEvent::Backup(LoginBackupOutcome::Started) => {}
            SessionEvent::Backup(outcome) => break outcome,
            _ => {}
        }
    };
    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    assert_eq!((site.bastion.logins(), site.touches()), (1, 1));
    assert_eq!(site.device.connections(), 2);
}
