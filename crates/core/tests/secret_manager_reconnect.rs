//! The automatic reconnect of a session whose login a secret manager keeps
//! (#468): nobody is asked while the device is down, one question comes
//! once it answers, and a first login or a reconnect by hand asks at once,
//! as before. The manager's client is a stand-in of the test's own.
//!
//! A device that "comes back" is a server started on the port the first
//! tries found closed. The 30 seconds an answer is held are skipped by
//! dropping it ([`SecretLookups::forget_recent`]).

mod support;

use std::time::Duration;

use enodix_core::credentials::{
    AuthDraft, LoginPlaces, ManagedDraft, ProfileDraft, Profiles, SecretLookups, SecretManager,
};
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostWay, OpenError, OpenOptions, Reconnection, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, TerminalSize,
};
use enodix_core::workspace::HostId;
use serde_json::json;
use support::jobs::{host_at, Lab};
use support::proxies::TestProxy;
use support::proxy::{ConsoleLine, LinkProxy};
use support::secret_managers::{one_password, SecretManagers};
use support::telnet::{EchoMode, TestTelnetServer, TELNET_PROMPT};
use support::{
    closed_port, manager, HangUpServer, SilentServer, TestSshServer, PASSWORD, PROMPT, USERNAME,
    WAIT,
};

const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-test-secret-manager");
const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const SSH: HostWay = HostWay::Ssh { typed: None };
const OP: SecretManager = SecretManager::OnePassword;
const LOGIN: &str = "op://lab/core/password";
const JUMP_LOGIN: &str = "op://lab/jump/password";
/// The profile a jump host logs in with; [`Tab::new`] stores its password
/// on this computer.
const JUMP: &str = "credential_profile: jump\n";
const TELNET: &str = "protocol: telnet\nanswer_login: true\n";

/// A workspace whose profile `lab` names what 1Password keeps, and a tab
/// opened on one of its hosts.
struct Tab {
    lab: Lab,
    managers: SecretManagers,
    lookups: SecretLookups,
    places: LoginPlaces,
    manager: SessionManager,
    /// The session, once opened, and what it reported since it last
    /// started.
    open: Option<(SessionId, SessionEvents)>,
}

/// How a try to connect went.
#[derive(Debug)]
struct Try {
    /// `None`: it got to the prompt.
    closed: Option<CloseReason>,
    shown: String,
}

impl Try {
    /// It failed, and the app tries again by itself.
    fn tried_again(&self) -> &OpenError {
        let reason = self.closed.as_ref().expect("it did not connect");
        assert!(reason.allows_auto_reconnect(), "{reason:?}");
        self.failure()
    }

    /// It failed, and the app leaves it to the user.
    fn left_alone(&self) -> &OpenError {
        let reason = self.closed.as_ref().expect("it did not connect");
        assert!(!reason.allows_auto_reconnect(), "{reason:?}");
        self.failure()
    }

    fn failure(&self) -> &OpenError {
        match &self.closed {
            Some(CloseReason::Failed(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    fn connected(&self) {
        assert!(self.closed.is_none(), "{:?}", self.closed);
    }

    fn asked(&self) -> bool {
        self.shown.contains("asking 1Password")
    }
}

impl Tab {
    fn new(files: &[(&str, String)]) -> Self {
        let managers = SecretManagers::new(STAND_IN);
        managers.gives(OP, PASSWORD);
        let tab = Self {
            lab: Lab::new(files),
            lookups: managers.lookups(),
            managers,
            places: LoginPlaces::in_memory(),
            manager: manager(),
            open: None,
        };
        tab.save("lab", Some(LOGIN));
        tab.save("jump", None);
        tab
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
            .with_places(self.places.clone())
            .with_secret_lookups(&self.lookups)
    }

    /// Saves the profile `name`, its password at `reference`, or else on
    /// this computer.
    fn save(&self, name: &str, reference: Option<&str>) {
        let profiles = self.profiles();
        let previous = profiles.profile(name).unwrap().map(|_| name);
        let draft = ProfileDraft {
            name: name.into(),
            username: USERNAME.into(),
            auth: AuthDraft::Password {
                password: reference.is_none().then(|| PASSWORD.into()),
            },
            enable_secret: None,
        };
        let managed = ManagedDraft {
            secret: reference.map(one_password),
            enable_secret: None,
        };
        profiles.save_managed(previous, &draft, &managed).unwrap();
    }

    /// Opens the host `id`, as from the tree.
    async fn open(&mut self, id: &str, way: HostWay) -> Try {
        let session = self.profiles().host_session(&HostId::new(id), way).unwrap();
        self.open = Some(
            self.manager
                .open_host(session, SIZE, OpenOptions::default()),
        );
        self.outcome().await
    }

    /// Starts the automatic reconnect's next try, more than 30 seconds
    /// after the last answer.
    fn start_by_itself(&mut self) {
        self.lookups.forget_recent();
        self.start_at_once_by_itself();
    }

    /// The same while the last answer is still held.
    fn start_at_once_by_itself(&mut self) {
        let id = self.id();
        let as_of = self.manager.logins_generation();
        let origin = self.manager.origin(id).unwrap().unwrap();
        let worked_out = Reconnection::work_out_automatically(&origin, Some(&self.profiles()));
        let Reconnection::Again(session) = worked_out.unwrap() else {
            panic!("its workspace is open");
        };
        let options = OpenOptions::default();
        let events = self
            .manager
            .reconnect_host_automatically_as_of(id, session, SIZE, options, as_of)
            .unwrap();
        self.open = Some((id, events));
    }

    async fn by_itself(&mut self) -> Try {
        self.start_by_itself();
        self.outcome().await
    }

    /// The user presses Enter in the closed session, more than 30 seconds
    /// after the last answer.
    async fn by_hand(&mut self) -> Try {
        self.lookups.forget_recent();
        let id = self.id();
        let origin = self.manager.origin(id).unwrap().unwrap();
        let worked_out = Reconnection::work_out(&origin, Some(&self.profiles()));
        let Reconnection::Again(session) = worked_out.unwrap() else {
            panic!("its workspace is open");
        };
        let events = self
            .manager
            .reconnect_host(id, session, SIZE, OpenOptions::default())
            .unwrap();
        self.open = Some((id, events));
        self.outcome().await
    }

    fn id(&self) -> SessionId {
        self.open.as_ref().expect("opened").0
    }

    /// Follows the session until it shows the device's prompt or closes.
    async fn outcome(&mut self) -> Try {
        let (id, events) = self.open.as_mut().expect("opened");
        let mut shown = Vec::new();
        let closed = tokio::time::timeout(WAIT, async {
            loop {
                match events.next().await.expect("the session goes on") {
                    SessionEvent::Output(bytes) => {
                        events.acknowledge(bytes.len());
                        shown.extend_from_slice(&bytes);
                        if shown.ends_with(PROMPT) || shown.ends_with(TELNET_PROMPT) {
                            return None;
                        }
                    }
                    SessionEvent::State(SessionState::Closed(reason)) => return Some(reason),
                    // "Run once": for this tab, its reconnects too.
                    SessionEvent::HostKey(question) if question.proxy_command.is_some() => {
                        let once = HostKeyDecision::TrustOnce;
                        self.manager.decide_host_key(*id, once).unwrap();
                    }
                    _ => {}
                }
            }
        })
        .await;
        let shown = String::from_utf8_lossy(&shown).into_owned();
        let closed = closed.unwrap_or_else(|_| panic!("only {shown:?} came"));
        Try { closed, shown }
    }

    /// The connection drops, as when the device reloads.
    async fn drops(&mut self, link: &LinkProxy) {
        link.cut();
        let reason = self.outcome().await.closed;
        assert_eq!(reason, Some(CloseReason::ConnectionLost));
    }

    /// How often 1Password was asked for `reference`.
    fn asked_for(&self, reference: &str) -> usize {
        let runs = self.managers.arguments(OP);
        let of_it = runs.iter().filter(|run| run.iter().any(|a| a == reference));
        of_it.count()
    }
}

#[tokio::test]
async fn nobody_is_asked_while_the_device_is_down_and_once_when_it_is_back() {
    let port = closed_port().await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(port, "frr", ""))]);
    // The first login asks at once, as ever.
    assert!(tab.open("r1.yaml", SSH).await.asked());
    assert_eq!(tab.asked_for(LOGIN), 1);

    for _ in 0..3 {
        let attempt = tab.by_itself().await;
        assert!(
            matches!(attempt.tried_again(), OpenError::ConnectionRefused { .. }),
            "{attempt:?}"
        );
        assert!(!attempt.asked(), "{attempt:?}");
    }
    assert_eq!(tab.asked_for(LOGIN), 1);

    let device = TestSshServer::start_on(port).await;
    let attempt = tab.by_itself().await;
    attempt.connected();
    assert!(attempt.asked(), "{attempt:?}");
    assert_eq!(tab.asked_for(LOGIN), 2);
    assert_eq!(device.logins(), 1);
    // Nothing of a login went over the connection that only looked.
    assert_eq!(device.connections(), 2);
    assert_eq!(device.quirks().password_attempts(), 1);
}

/// The connection that looked is over before the person is asked: the
/// device's login time does not run, and none of its lines is held.
#[tokio::test]
async fn no_connection_waits_for_the_person_who_is_asked() {
    let device = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&device).await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(link.port(), "frr", ""))]);
    tab.open("r1.yaml", SSH).await.connected();
    tab.drops(&link).await;

    tab.managers
        .script(OP, json!({ "stdout": PASSWORD, "until": "go" }));
    tab.start_by_itself();
    tab.managers.called(OP, 2).await;
    tokio::time::timeout(WAIT, async {
        while link.open() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("nothing stays open");
    tab.managers.go("go");
    tab.outcome().await.connected();
    assert_eq!(tab.asked_for(LOGIN), 2);
}

/// Up as far as TCP goes, but no SSH server that would take a login: all
/// lines in use, or still starting.
#[tokio::test]
async fn nobody_is_asked_for_a_device_that_does_not_get_to_a_login() {
    let full = HangUpServer::start().await;
    let starting = SilentServer::start().await;
    let quick = "connect_timeout: 1\n";
    let mut tab = Tab::new(&[
        ("full.yaml", host_at(full.port(), "frr", "")),
        ("starting.yaml", host_at(starting.port(), "frr", quick)),
    ]);
    tab.open("full.yaml", SSH).await;
    let attempt = tab.by_itself().await;
    assert!(
        matches!(attempt.tried_again(), OpenError::ClosedBeforeLogin),
        "{attempt:?}"
    );
    assert!(!attempt.asked(), "{attempt:?}");

    tab.lookups.forget_recent();
    tab.open("starting.yaml", SSH).await;
    let attempt = tab.by_itself().await;
    assert!(
        matches!(attempt.tried_again(), OpenError::TimedOut { .. }),
        "{attempt:?}"
    );
    assert!(!attempt.asked(), "{attempt:?}");
    // The two first logins.
    assert_eq!(tab.asked_for(LOGIN), 2);
}

#[tokio::test]
async fn a_reconnect_by_hand_asks_at_once() {
    let port = closed_port().await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(port, "frr", ""))]);
    tab.open("r1.yaml", SSH).await;
    tab.by_itself().await;
    assert_eq!(tab.asked_for(LOGIN), 1);

    assert!(tab.by_hand().await.asked());
    assert_eq!(tab.asked_for(LOGIN), 2);

    // The one after it, by itself again, does not.
    tab.by_itself().await;
    assert_eq!(tab.asked_for(LOGIN), 2);
}

/// What was read within the last 30 seconds is used as it is: nobody
/// would be asked, so nothing is looked at first.
#[tokio::test]
async fn an_answer_still_held_is_used_without_asking_or_looking_first() {
    let device = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&device).await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(link.port(), "frr", ""))]);
    tab.open("r1.yaml", SSH).await.connected();
    tab.drops(&link).await;

    tab.start_at_once_by_itself();
    tab.outcome().await.connected();
    assert_eq!(tab.asked_for(LOGIN), 1);
    assert_eq!(device.connections(), 2);
}

#[tokio::test]
async fn a_changed_password_is_read_and_a_wrong_one_is_sent_once() {
    let device = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&device).await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(link.port(), "frr", ""))]);
    tab.managers.gives(OP, "the-old-one");
    tab.open("r1.yaml", SSH).await;
    let tried = device.quirks().password_attempts();

    // Corrected in the manager since.
    tab.managers.gives(OP, PASSWORD);
    tab.by_itself().await.connected();
    assert_eq!(device.quirks().password_attempts(), tried + 1);
    tab.drops(&link).await;

    // Wrong now: refused once, and never tried again by itself.
    tab.managers.gives(OP, "another-one");
    let attempt = tab.by_itself().await;
    assert!(
        matches!(attempt.left_alone(), OpenError::AuthenticationFailed),
        "{attempt:?}"
    );
    assert_eq!(device.quirks().password_attempts(), tried + 2);
    assert_eq!(tab.asked_for(LOGIN), 3);
}

/// A person who does not answer for a device that is there is not asked
/// again by itself, as before.
#[tokio::test]
async fn a_manager_that_gives_nothing_for_a_device_that_answers_ends_the_tries() {
    let device = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&device).await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(link.port(), "frr", ""))]);
    tab.open("r1.yaml", SSH).await.connected();
    tab.drops(&link).await;

    tab.managers.script(OP, json!({ "until": "never" }));
    tab.lookups = tab.lookups.with_time_limit(Duration::from_millis(300));
    let attempt = tab.by_itself().await;
    assert!(
        matches!(attempt.left_alone(), OpenError::SecretManager(_)),
        "{attempt:?}"
    );
    assert_eq!(device.logins(), 1);
}

#[tokio::test]
async fn nobody_is_asked_while_the_device_behind_a_jump_host_is_down() {
    let jump = TestSshServer::start().await;
    let port = closed_port().await;
    let mut tab = Tab::new(&[
        ("bastion.yaml", host_at(jump.port(), "frr", JUMP)),
        ("r1.yaml", host_at(port, "frr", "jump_host: bastion.yaml\n")),
    ]);
    tab.open("r1.yaml", SSH).await;
    let asked = tab.asked_for(LOGIN);
    for _ in 0..2 {
        let attempt = tab.by_itself().await;
        assert!(
            matches!(attempt.tried_again(), OpenError::Connect(_)),
            "{attempt:?}"
        );
        assert!(!attempt.asked(), "{attempt:?}");
    }
    assert_eq!(tab.asked_for(LOGIN), asked);

    let device = TestSshServer::start_on(port).await;
    tab.by_itself().await.connected();
    assert_eq!(tab.asked_for(LOGIN), asked + 1);
    assert_eq!(device.logins(), 1);
}

/// Through a proxy or a proxy command, what answers there is no sign of
/// the device.
#[tokio::test]
async fn nobody_is_asked_while_the_device_behind_a_proxy_is_down() {
    let proxy = TestProxy::http().await;
    let relay = env!("CARGO_BIN_EXE_enodix-test-relay");
    let ways = [
        format!("proxy: {}\n", proxy.url()),
        format!("proxy_command: '\"{relay}\" 127.0.0.1 %p'\n"),
    ];
    for way in ways {
        let port = closed_port().await;
        let mut tab = Tab::new(&[("r1.yaml", host_at(port, "frr", &way))]);
        tab.open("r1.yaml", SSH).await;
        let attempt = tab.by_itself().await;
        assert!(
            matches!(attempt.tried_again(), OpenError::Proxy { .. }),
            "{attempt:?}"
        );
        assert!(!attempt.asked(), "{attempt:?}");
        assert_eq!(tab.asked_for(LOGIN), 1);

        let device = TestSshServer::start_on(port).await;
        tab.by_itself().await.connected();
        assert_eq!(tab.asked_for(LOGIN), 2);
        assert_eq!(device.logins(), 1);
    }
}

/// The jump host's own login is in the manager too: the device behind it
/// can only be tried once that one is logged in to.
#[tokio::test]
async fn a_jump_hosts_own_secret_is_asked_for_once_the_jump_host_answers() {
    let jump_port = closed_port().await;
    let port = closed_port().await;
    let mut tab = Tab::new(&[
        ("bastion.yaml", host_at(jump_port, "frr", JUMP)),
        ("r1.yaml", host_at(port, "frr", "jump_host: bastion.yaml\n")),
    ]);
    tab.save("jump", Some(JUMP_LOGIN));
    tab.open("r1.yaml", SSH).await;
    assert_eq!((tab.asked_for(JUMP_LOGIN), tab.asked_for(LOGIN)), (1, 0));
    let attempt = tab.by_itself().await;
    attempt.tried_again();
    assert_eq!(tab.asked_for(JUMP_LOGIN), 1);

    let jump = TestSshServer::start_on(jump_port).await;
    // Nobody answers for the jump host. Whether the device is up is not
    // known, so the tries go on.
    tab.managers.script(OP, json!({ "until": "never" }));
    let limited = |tab: &mut Tab, limit| {
        tab.lookups = tab.lookups.clone().with_time_limit(limit);
    };
    limited(&mut tab, Duration::from_millis(300));
    let attempt = tab.by_itself().await;
    let OpenError::JumpHost { error, .. } = attempt.tried_again() else {
        panic!("{attempt:?}");
    };
    assert!(
        matches!(**error, OpenError::SecretManagerUnanswered(_)),
        "{error:?}"
    );
    assert!(error.to_string().contains("did not answer"), "{error}");
    // By hand it ends there, as before.
    tab.by_hand().await.left_alone();
    // So does a "no", or Stop on the card.
    limited(&mut tab, WAIT);
    tab.start_by_itself();
    tab.managers.called(OP, 4).await;
    let waiting = tab.lookups.waiting();
    assert!(tab.lookups.stop(waiting[0].id));
    tab.outcome().await.left_alone();
    assert_eq!(jump.logins(), 0);

    // The jump host's is given, and the device's own is not asked for
    // while it is down.
    tab.managers.gives(OP, PASSWORD);
    tab.by_itself().await.tried_again();
    assert_eq!((tab.asked_for(JUMP_LOGIN), tab.asked_for(LOGIN)), (5, 0));
    assert_eq!(jump.logins(), 1);
    let _device = TestSshServer::start_on(port).await;
    tab.by_itself().await.connected();
    assert_eq!((tab.asked_for(JUMP_LOGIN), tab.asked_for(LOGIN)), (6, 1));
}

/// A manager may give up on the person before the app gives up on it
/// (1Password's own time limit): nobody answered then either.
#[tokio::test]
async fn a_jump_host_question_the_manager_itself_ends_unanswered_does_not_end_the_tries() {
    let jump = TestSshServer::start().await;
    let port = closed_port().await;
    let mut tab = Tab::new(&[
        ("bastion.yaml", host_at(jump.port(), "frr", JUMP)),
        ("r1.yaml", host_at(port, "frr", "jump_host: bastion.yaml\n")),
    ]);
    tab.save("jump", Some(JUMP_LOGIN));
    let unanswered = "[ERROR] error initializing client: authorization timeout";
    tab.managers.fails(OP, unanswered);
    // The user is there for the first login.
    tab.open("r1.yaml", SSH).await.left_alone();
    for _ in 0..2 {
        let attempt = tab.by_itself().await;
        let OpenError::JumpHost { error, .. } = attempt.tried_again() else {
            panic!("{attempt:?}");
        };
        assert!(
            matches!(**error, OpenError::SecretManagerUnanswered(_)),
            "{error:?}"
        );
    }

    // A "no" ends them.
    let refused = "[ERROR] error initializing client: authorization prompt dismissed";
    tab.managers.fails(OP, refused);
    tab.by_itself().await.left_alone();
    assert_eq!(jump.logins(), 0);
}

#[tokio::test]
async fn a_telnet_login_is_asked_for_once_the_device_accepts_connections() {
    let port = closed_port().await;
    let mut tab = Tab::new(&[("t1.yaml", host_at(port, "ios", TELNET))]);
    tab.open("t1.yaml", HostWay::Telnet).await;
    assert_eq!(tab.asked_for(LOGIN), 1);
    for _ in 0..2 {
        let attempt = tab.by_itself().await;
        assert!(
            matches!(attempt.tried_again(), OpenError::ConnectionRefused { .. }),
            "{attempt:?}"
        );
        assert!(!attempt.asked(), "{attempt:?}");
    }
    assert_eq!(tab.asked_for(LOGIN), 1);

    let device = TestTelnetServer::start_on(port, EchoMode::Remote).await;
    let attempt = tab.by_itself().await;
    attempt.connected();
    assert!(attempt.asked(), "{attempt:?}");
    assert_eq!(tab.asked_for(LOGIN), 2);
    assert_eq!(device.logins(), [(USERNAME.into(), PASSWORD.into())]);
}

/// The jump host is logged in to once: the connection that found the
/// device goes on being used.
#[tokio::test]
async fn a_telnet_device_behind_a_jump_host_is_found_before_the_manager_is_asked() {
    let jump = TestSshServer::start().await;
    let port = closed_port().await;
    let through = format!("{TELNET}jump_host: bastion.yaml\n");
    let mut tab = Tab::new(&[
        ("bastion.yaml", host_at(jump.port(), "frr", JUMP)),
        ("t1.yaml", host_at(port, "ios", &through)),
    ]);
    tab.open("t1.yaml", HostWay::Telnet).await;
    let attempt = tab.by_itself().await;
    attempt.tried_again();
    assert!(!attempt.asked(), "{attempt:?}");
    assert_eq!(tab.asked_for(LOGIN), 1);

    let device = TestTelnetServer::start_on(port, EchoMode::Remote).await;
    let logins = jump.logins();
    tab.by_itself().await.connected();
    assert_eq!(tab.asked_for(LOGIN), 2);
    assert_eq!(jump.logins(), logins + 1);
    assert_eq!(device.logins(), [(USERNAME.into(), PASSWORD.into())]);
}

/// A console server's line takes one connection at a time and is not free
/// at once after it: when the manager answers by itself, the login goes over
/// the connection that found the line.
#[tokio::test]
async fn a_console_line_is_not_lost_to_the_connection_that_looked() {
    let device = TestTelnetServer::start().await;
    let mut line = ConsoleLine::start(device.port()).await;
    let mut tab = Tab::new(&[("t1.yaml", host_at(line.port(), "ios", TELNET))]);
    // Closed before it reaches the line, which is free for the next try.
    tab.managers.fails(OP, "[ERROR] not signed in");
    tab.open("t1.yaml", HostWay::Telnet).await.left_alone();
    line.freed().await;

    tab.managers.gives(OP, PASSWORD);
    let attempt = tab.by_itself().await;
    attempt.connected();
    assert!(attempt.asked(), "{attempt:?}");
    assert!(!attempt.shown.contains("in use"), "{attempt:?}");
    assert_eq!(device.logins(), [(USERNAME.into(), PASSWORD.into())]);
}

/// A person takes longer: the device's line is not held for them, and they
/// are logged in over a new connection.
#[tokio::test]
async fn a_telnet_connection_does_not_wait_long_for_the_person_who_is_asked() {
    let device = TestTelnetServer::start().await;
    let link = LinkProxy::start(device.port()).await;
    let mut tab = Tab::new(&[("t1.yaml", host_at(link.port(), "ios", TELNET))]);
    tab.managers.fails(OP, "[ERROR] not signed in");
    tab.open("t1.yaml", HostWay::Telnet).await.left_alone();

    tab.managers
        .script(OP, json!({ "stdout": PASSWORD, "until": "go" }));
    tab.start_by_itself();
    tab.managers.called(OP, 2).await;
    tokio::time::timeout(WAIT, async {
        while link.open() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("nothing stays open");
    tab.managers.go("go");
    tab.outcome().await.connected();
    assert_eq!(tab.asked_for(LOGIN), 2);
    assert_eq!(device.logins(), [(USERNAME.into(), PASSWORD.into())]);
}

/// Closing the tab ends the wait for the device, and for the manager.
#[tokio::test]
async fn closing_a_telnet_session_ends_the_wait_for_the_manager() {
    let device = TestTelnetServer::start().await;
    let mut tab = Tab::new(&[("t1.yaml", host_at(device.port(), "ios", TELNET))]);
    tab.managers.fails(OP, "[ERROR] not signed in");
    tab.open("t1.yaml", HostWay::Telnet).await.left_alone();

    tab.managers.script(OP, json!({ "until": "never" }));
    tab.start_by_itself();
    tab.managers.called(OP, 2).await;
    tab.manager.close(tab.id()).unwrap();
    let attempt = tab.outcome().await;
    assert_eq!(attempt.closed, Some(CloseReason::ClosedLocally));
    assert!(device.logins().is_empty());
}

/// A session whose workspace is not open any more reconnects as it was
/// made, and looks first all the same.
#[tokio::test]
async fn a_session_of_a_workspace_no_longer_open_looks_first_too() {
    let port = closed_port().await;
    let mut tab = Tab::new(&[("r1.yaml", host_at(port, "frr", ""))]);
    tab.open("r1.yaml", SSH).await;
    let id = tab.id();
    let origin = tab.manager.origin(id).unwrap().unwrap();
    let worked_out = Reconnection::work_out_automatically(&origin, None).unwrap();
    assert!(matches!(worked_out, Reconnection::AsMade { .. }));

    tab.lookups.forget_recent();
    let events = tab.manager.reconnect_automatically(id, SIZE).unwrap();
    tab.open = Some((id, events));
    let attempt = tab.outcome().await;
    attempt.tried_again();
    assert!(!attempt.asked(), "{attempt:?}");

    let events = tab.manager.reconnect(id, SIZE).unwrap();
    tab.open = Some((id, events));
    assert!(tab.outcome().await.asked());
    assert_eq!(tab.asked_for(LOGIN), 2);
}
