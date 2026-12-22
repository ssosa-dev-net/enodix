//! The tabs that connect without a terminal, Port forwards (#126) and Files
//! (#103, #453), on a host whose login comes from a secret manager (#177):
//! connecting again asks the manager again, a secret the device may have
//! refused is not sent by the next login, no client in a folder of the
//! workspace runs, and a lock of the vault or closing the tab ends the
//! client it waits for. The clients are stand-ins of the test's own.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::{
    AuthDraft, ManagedDraft, ProfileDraft, Profiles, SecretLookups, SecretManager, SecretPrograms,
};
use enodix_core::files::{
    BrowseSettings, BrowserEvent, BrowserId, FileBrowsers, TransferState, TransferWatch,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    ForwardConnectionEvent, ForwardConnectionId, ForwardConnections, HostKeyDecision, HostSession,
    HostWay, SessionManager, TypedLogin,
};
use enodix_core::workspace::HostId;
use serde_json::json;
use support::jobs::{host, Lab};
use support::secret_managers::{one_password, SecretManagers};
use support::{
    known_hosts, manager, Misbehaviour, Stage, TestSshServer, ASKED_USERNAME, PASSWORD, USERNAME,
    WAIT,
};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-test-secret-manager");
const OP: SecretManager = SecretManager::OnePassword;
const NOT_SIGNED_IN: &str = "[ERROR] You are not currently signed in.";

/// Which of the two tabs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Forwards,
    Files,
}

const BOTH: [Kind; 2] = [Kind::Forwards, Kind::Files];

/// An open tab.
enum Tab {
    Forwards(
        ForwardConnectionId,
        UnboundedReceiver<ForwardConnectionEvent>,
    ),
    Files(BrowserId, UnboundedReceiver<BrowserEvent>),
}

/// How a tab's login ended, or its connection.
#[derive(Debug)]
enum Ended {
    In,
    /// In, with SCP only.
    TransferOnly,
    Failed {
        reason: String,
        kept: bool,
    },
    Lost,
}

/// What the shell holds for the two tabs of the host `r1.yaml`, whose
/// profile names what 1Password keeps.
struct Site {
    lab: Lab,
    managers: SecretManagers,
    lookups: SecretLookups,
    sessions: SessionManager,
    forwards: ForwardConnections,
    browsers: FileBrowsers,
    known_hosts: KnownHosts,
    local: TempDir,
}

impl Site {
    /// `r1.yaml` on `server`.
    fn new(server: &TestSshServer) -> Self {
        Self::with(&[("r1.yaml", r1_on(server, ""))])
    }

    fn with(files: &[(&str, String)]) -> Self {
        let managers = SecretManagers::new(STAND_IN);
        managers.gives(OP, PASSWORD);
        let sessions = manager();
        let site = Self {
            lab: Lab::new(files),
            lookups: managers.lookups(),
            managers,
            forwards: ForwardConnections::new(&sessions),
            sessions,
            browsers: FileBrowsers::new(),
            known_hosts: known_hosts(),
            local: TempDir::new().unwrap(),
        };
        site.log_in_as(USERNAME);
        site
    }

    /// The profile's username from now on.
    fn log_in_as(&self, username: &str) {
        let draft = ProfileDraft {
            name: "lab".into(),
            username: username.into(),
            auth: AuthDraft::Password { password: None },
            enable_secret: None,
        };
        let managed = ManagedDraft {
            secret: Some(one_password("op://lab/core/password")),
            enable_secret: None,
        };
        self.profiles()
            .save_managed(Some("lab"), &draft, &managed)
            .unwrap();
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace).with_secret_lookups(&self.lookups)
    }

    fn session(&self, typed: Option<TypedLogin>) -> HostSession {
        self.profiles()
            .host_session(&HostId::new("r1.yaml"), HostWay::Ssh { typed })
            .unwrap()
    }

    /// Opens the tab, in place of `before`.
    fn open_with(&self, kind: Kind, session: HostSession, before: Option<&Tab>) -> Tab {
        match kind {
            Kind::Forwards => {
                let host = self.lab.workspace.resolve_host(&HostId::new("r1.yaml"));
                let before = before.map(|tab| match tab {
                    Tab::Forwards(id, _) => *id,
                    Tab::Files(..) => unreachable!("the same tab"),
                });
                let forwards = host.unwrap().port_forwards();
                let as_of = self.forwards.locks();
                let (id, events) = self
                    .forwards
                    .open(session, forwards, as_of, before)
                    .unwrap();
                Tab::Forwards(id, events)
            }
            Kind::Files => {
                let before = before.map(|tab| match tab {
                    Tab::Files(id, _) => *id,
                    Tab::Forwards(..) => unreachable!("the same tab"),
                });
                let (id, events) = self
                    .browsers
                    .open_session(
                        session,
                        self.known_hosts.clone(),
                        BrowseSettings::default(),
                        self.browsers.locks(),
                        before,
                    )
                    .unwrap();
                Tab::Files(id, events)
            }
        }
    }

    /// Opens the tab with the host's profile, in place of `before`: what
    /// the page does first, and to connect again when no typed login is
    /// kept.
    fn open(&self, kind: Kind, before: Option<&Tab>) -> Tab {
        if let Some(before) = before {
            assert!(!self.keeps(before), "a profile's login is never kept");
        }
        self.open_with(kind, self.session(None), before)
    }

    fn keeps(&self, tab: &Tab) -> bool {
        match tab {
            Tab::Forwards(id, _) => self.forwards.again(*id, &self.profiles(), &[]).is_some(),
            Tab::Files(id, _) => self.browsers.again(*id, &self.profiles(), &[]).is_some(),
        }
    }

    /// Follows the tab to its login's end, answering the device's question
    /// with `answer`.
    async fn follow(&self, tab: &mut Tab, answer: Option<&str>) -> Ended {
        loop {
            match tab {
                Tab::Forwards(id, events) => match next(events).await {
                    ForwardConnectionEvent::Prompt { prompt } => {
                        let answer = answer.expect("a question nobody expects");
                        self.forwards
                            .answer_prompt(*id, prompt.id, vec![answer.into()]);
                    }
                    ForwardConnectionEvent::Connected { .. } => return Ended::In,
                    ForwardConnectionEvent::Failed { reason, kept } => {
                        return Ended::Failed { reason, kept }
                    }
                    ForwardConnectionEvent::Lost { .. } => return Ended::Lost,
                    ForwardConnectionEvent::Notice { .. }
                    | ForwardConnectionEvent::Forwards { .. } => {}
                    other => panic!("{other:?}"),
                },
                Tab::Files(id, events) => match next(events).await {
                    BrowserEvent::HostKey { question } => self.browsers.decide_host_key_question(
                        *id,
                        question.id,
                        HostKeyDecision::TrustAndRemember,
                    ),
                    BrowserEvent::Prompt { prompt } => {
                        let answer = answer.expect("a question nobody expects");
                        self.browsers
                            .answer_prompt(*id, prompt.id, vec![answer.into()]);
                    }
                    BrowserEvent::Connected { .. } => return Ended::In,
                    BrowserEvent::TransferOnly { .. } => return Ended::TransferOnly,
                    BrowserEvent::Failed { reason, kept } => return Ended::Failed { reason, kept },
                    BrowserEvent::Lost { .. } => return Ended::Lost,
                    BrowserEvent::Notice { .. } => {}
                    other => panic!("{other:?}"),
                },
            }
        }
    }

    async fn gets_in(&self, tab: &mut Tab) {
        let ended = self.follow(tab, None).await;
        assert!(
            matches!(ended, Ended::In | Ended::TransferOnly),
            "{ended:?}"
        );
    }

    async fn fails(&self, tab: &mut Tab) -> String {
        match self.follow(tab, None).await {
            Ended::Failed { reason, kept } => {
                assert!(!kept, "nothing was typed");
                reason
            }
            other => panic!("{other:?}"),
        }
    }

    /// Waits for the device's question, and leaves it open.
    async fn asked(&self, tab: &mut Tab) {
        loop {
            match tab {
                Tab::Forwards(_, events) => {
                    if let ForwardConnectionEvent::Prompt { .. } = next(events).await {
                        return;
                    }
                }
                Tab::Files(_, events) => {
                    if let BrowserEvent::Prompt { .. } = next(events).await {
                        return;
                    }
                }
            }
        }
    }

    fn give_up(&self, tab: &Tab) {
        match tab {
            Tab::Forwards(id, _) => self.forwards.cancel(*id),
            Tab::Files(id, _) => self.browsers.cancel(*id),
        }
    }

    async fn close(&self, tab: &Tab) {
        match tab {
            Tab::Forwards(id, _) => self.forwards.close(*id).await,
            Tab::Files(..) => self.browsers.close_host("r1.yaml"),
        }
    }

    /// The vault was locked: each part drops its logins, with nobody
    /// telling the lookups.
    fn lock(&self) {
        self.sessions.forget_logins();
        self.browsers.forget_logins();
    }

    /// Sends the file `name` to the device.
    fn send(&self, tab: &Tab, name: &str) -> TransferWatch {
        let Tab::Files(id, _) = tab else {
            panic!("the Files tab sends files")
        };
        let path = self.local.path().join(name);
        fs::write(&path, name).unwrap();
        self.browsers
            .send(*id, path, &format!("/{name}"))
            .unwrap()
            .1
    }

    fn calls(&self) -> usize {
        self.managers.calls(OP).len()
    }

    /// Waits until the last client that was run is gone, long before its
    /// time limit.
    async fn client_is_gone(&self) {
        let calls = self.managers.calls(OP);
        let pid = calls.last().unwrap()["pid"].as_u64().unwrap() as u32;
        let left = tokio::task::spawn_blocking(move || {
            support::processes::wait_gone(&[pid], Duration::from_secs(20))
        })
        .await
        .unwrap();
        assert!(left.is_empty(), "the client still runs");
    }
}

/// The host file of a device that is `server`, with a forward to open.
fn r1_on(server: &TestSshServer, extra: &str) -> String {
    let forwards = "forwards:\n  gui: L 0:192.0.2.1:80\n";
    host(server, "frr", &format!("{forwards}{extra}"))
}

async fn next<T>(events: &mut UnboundedReceiver<T>) -> T {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("the tab goes on")
}

/// Allows the one forward of `r1.yaml` on this computer, so that nobody is
/// asked about it.
async fn allowed(site: &Site) {
    let host = site.lab.workspace.resolve_host(&HostId::new("r1.yaml"));
    let session = site.session(None);
    let forwards = host.unwrap().port_forwards();
    let as_of = site.forwards.locks();
    let (id, mut events) = site.forwards.open(session, forwards, as_of, None).unwrap();
    match next(&mut events).await {
        ForwardConnectionEvent::Forward { question } => site.forwards.decide_forward(
            id,
            question.id,
            &question.spec,
            enodix_core::session::RemoteForwardDecision::AlwaysOpen,
        ),
        other => panic!("{other:?}"),
    }
    while !matches!(
        next(&mut events).await,
        ForwardConnectionEvent::Connected { .. } | ForwardConnectionEvent::Failed { .. }
    ) {}
    site.forwards.close(id).await;
    site.lookups.forget_recent();
}

async fn transferred(mut watch: TransferWatch) -> TransferState {
    tokio::time::timeout(WAIT, async {
        loop {
            let state = TransferState::from(&watch.status());
            if matches!(
                state,
                TransferState::Done { .. }
                    | TransferState::Failed { .. }
                    | TransferState::Cancelled { .. }
            ) {
                return state;
            }
            watch.changed().await;
        }
    })
    .await
    .expect("the transfer ends in time")
}

fn is_done(state: &TransferState) -> bool {
    matches!(state, TransferState::Done { .. })
}

fn why_failed(state: TransferState) -> String {
    match state {
        TransferState::Failed { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

/// A device whose files are served over SFTP, and a site for it.
async fn device() -> (TestSshServer, TempDir, Site) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_sftp(remote.path());
    let site = Site::new(&server);
    allowed(&site).await;
    (server, remote, site)
}

/// The same with SCP only.
async fn scp_device() -> (TestSshServer, TempDir, Site) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let site = Site::new(&server);
    (server, remote, site)
}

#[tokio::test]
async fn connecting_again_asks_the_manager_again() {
    for kind in BOTH {
        let (server, _remote, mut site) = device().await;
        site.lookups = site.managers.lookups().with_hold(Duration::ZERO);
        let before = site.calls();
        let mut tab = site.open(kind, None);
        site.gets_in(&mut tab).await;
        assert_eq!(site.calls(), before + 1, "{kind:?}");

        // Changed in the manager while the tab was open: nothing of the old
        // one is left to send.
        site.managers.gives(OP, "the-new-one");
        server.cut_connections().await;
        assert!(matches!(site.follow(&mut tab, None).await, Ended::Lost));
        let tried = server.quirks().password_attempts();
        let mut tab = site.open(kind, Some(&tab));
        let why = site.fails(&mut tab).await;
        assert!(why.contains("authentication failed"), "{kind:?}: {why}");
        assert_eq!(site.calls(), before + 2, "{kind:?}");
        assert_eq!(server.quirks().password_attempts(), tried + 1);
    }
}

/// Refused outright, refused though another answer got in, refused and the
/// question after it given up, or never answered as the device hung up: the
/// next login asks the manager, where the user may have corrected it.
#[tokio::test]
async fn a_secret_the_device_may_have_refused_is_not_held() {
    for kind in BOTH {
        let (server, _remote, site) = device().await;
        let asks_again = |before: usize, how: &str| {
            assert_eq!(site.calls(), before + 2, "{kind:?}, {how}");
            site.lookups.forget_recent();
            site.managers.gives(OP, PASSWORD);
            site.log_in_as(USERNAME);
        };

        let before = site.calls();
        site.managers.gives(OP, "the-old-one");
        site.fails(&mut site.open(kind, None)).await;
        site.managers.gives(OP, PASSWORD);
        site.gets_in(&mut site.open(kind, None)).await;
        asks_again(before, "refused");

        let before = site.calls();
        server.quirks().ask_first("Passcode: ", false);
        site.log_in_as(ASKED_USERNAME);
        site.managers.gives(OP, "the-old-one");
        for _ in 0..2 {
            let ended = site
                .follow(&mut site.open(kind, None), Some(PASSWORD))
                .await;
            assert!(matches!(ended, Ended::In), "{kind:?}: {ended:?}");
        }
        asks_again(before, "another answer got in");

        let before = site.calls();
        site.log_in_as(ASKED_USERNAME);
        site.managers.gives(OP, "the-old-one");
        for _ in 0..2 {
            let mut tab = site.open(kind, None);
            site.asked(&mut tab).await;
            site.give_up(&tab);
            site.fails(&mut tab).await;
        }
        asks_again(before, "given up");

        let before = site.calls();
        server
            .quirks()
            .misbehave_at(Stage::Login, Misbehaviour::Close);
        for _ in 0..2 {
            let why = site.fails(&mut site.open(kind, None)).await;
            assert!(why.contains("could not connect"), "{kind:?}: {why}");
        }
        asks_again(before, "hung up");
    }
}

/// One that got in is held for its 30 seconds, and so is one that was never
/// sent.
#[tokio::test]
async fn a_secret_that_was_not_refused_is_held() {
    let (server, _remote, site) = device().await;
    let before = site.calls();
    for kind in BOTH {
        site.gets_in(&mut site.open(kind, None)).await;
    }
    assert_eq!(site.calls(), before + 1);
    drop(server);
    for kind in BOTH {
        site.fails(&mut site.open(kind, None)).await;
    }
    assert_eq!(site.calls(), before + 1);
}

/// Over SCP each transfer logs in, and asks unless it is still held.
#[tokio::test]
async fn over_scp_each_transfer_asks_the_manager() {
    let (server, remote, mut site) = scp_device().await;
    site.lookups = site.managers.lookups().with_hold(Duration::ZERO);
    let mut tab = site.open(Kind::Files, None);
    site.gets_in(&mut tab).await;
    for (sent, name) in ["a.cfg", "b.cfg"].into_iter().enumerate() {
        assert!(is_done(&transferred(site.send(&tab, name)).await));
        assert!(remote.path().join(name).exists());
        assert_eq!(site.calls(), sent + 2);
    }
    assert_eq!(server.logins(), 3);

    // Refused to one transfer: it fails, and the next browser asks anew.
    site.managers.gives(OP, "the-old-one");
    let why = why_failed(transferred(site.send(&tab, "c.cfg")).await);
    assert!(why.contains("authentication failed"), "{why}");
    site.managers.gives(OP, PASSWORD);
    let mut tab = site.open(Kind::Files, Some(&tab));
    site.gets_in(&mut tab).await;
    assert!(is_done(&transferred(site.send(&tab, "d.cfg")).await));
}

#[tokio::test]
async fn over_scp_a_secret_refused_to_a_transfer_is_not_held() {
    let (_server, _remote, site) = scp_device().await;
    let mut tab = site.open(Kind::Files, None);
    site.gets_in(&mut tab).await;
    site.lookups.forget_recent();
    site.managers.gives(OP, "the-old-one");
    why_failed(transferred(site.send(&tab, "a.cfg")).await);

    site.managers.gives(OP, PASSWORD);
    let mut tab = site.open(Kind::Files, Some(&tab));
    site.gets_in(&mut tab).await;
    assert_eq!(site.calls(), 3);
    assert!(is_done(&transferred(site.send(&tab, "b.cfg")).await));
    assert_eq!(site.calls(), 3, "held, as the device took it");
}

#[tokio::test]
async fn no_client_in_the_workspace_runs_for_a_tab() {
    let (server, _remote, mut site) = device().await;
    let tools = site.lab.root().join("tools");
    plant(&tools);
    site.lookups = SecretLookups::new(SecretPrograms::in_path(&tools));
    let logins = server.logins();
    for kind in BOTH {
        let why = site.fails(&mut site.open(kind, None)).await;
        assert!(
            why.contains("inside a folder the workspace holds"),
            "{kind:?}: {why}"
        );
    }
    assert!(!tools.join("op.calls").exists(), "the client ran");
    assert_eq!(server.logins(), logins);
}

/// The stand-in as `op`, in `folder`.
fn plant(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    let program = format!("op{}", std::env::consts::EXE_SUFFIX);
    fs::copy(STAND_IN, folder.join(program)).unwrap();
}

#[tokio::test]
async fn a_lock_or_closing_the_tab_ends_the_client() {
    for kind in BOTH {
        let (server, _remote, site) = device().await;
        let logins = server.logins();
        site.managers.script(OP, json!({ "until": "never" }));
        let before = site.calls();

        let mut tab = site.open(kind, None);
        site.managers.called(OP, before + 1).await;
        site.lock();
        let why = site.fails(&mut tab).await;
        assert!(why.contains("locked"), "{kind:?}: {why}");
        site.client_is_gone().await;

        let tab = site.open(kind, None);
        site.managers.called(OP, before + 2).await;
        site.close(&tab).await;
        site.client_is_gone().await;
        assert!(site.lookups.waiting().is_empty(), "{kind:?}");

        let mut tab = site.open(kind, None);
        site.managers.called(OP, before + 3).await;
        site.give_up(&tab);
        site.fails(&mut tab).await;
        site.client_is_gone().await;
        assert_eq!(server.logins(), logins, "{kind:?}");
    }
}

#[tokio::test]
async fn over_scp_a_lock_or_closing_the_tab_ends_a_transfers_client() {
    type End = fn(&Site, &Tab);
    let ends: [End; 3] = [
        |site, _| site.lock(),
        |site, _| site.browsers.close_host("r1.yaml"),
        // The browser goes first, and its transfer goes on with nobody to
        // ask: a lock ends what the lookups run, whoever waits for it.
        |site, tab| {
            let Tab::Files(id, _) = tab else {
                unreachable!()
            };
            site.browsers.close(*id);
            assert_eq!(site.lookups.waiting().len(), 1);
            site.lookups.forget();
        },
    ];
    for end in ends {
        let (server, _remote, mut site) = scp_device().await;
        site.lookups = site.managers.lookups().with_hold(Duration::ZERO);
        let mut tab = site.open(Kind::Files, None);
        site.gets_in(&mut tab).await;
        site.managers.script(OP, json!({ "until": "never" }));
        let sent = site.send(&tab, "a.cfg");
        site.managers.called(OP, 2).await;
        end(&site, &tab);
        assert!(!is_done(&transferred(sent).await));
        site.client_is_gone().await;
        assert_eq!(server.logins(), 1);
    }
}

/// The device's password was typed, and its jump host's is in the manager,
/// which gives nothing: nothing typed was sent, so it is kept.
#[tokio::test]
async fn a_typed_login_is_kept_when_the_manager_gives_nothing_for_the_jump_host() {
    let jump = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    device.serve_scp(remote.path());
    let site = Site::with(&[
        ("bastion.yaml", host(&jump, "frr", "")),
        ("r1.yaml", r1_on(&device, "jump_host: bastion.yaml\n")),
    ]);
    allowed(&site).await;
    let typed = || {
        Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        })
    };
    let failed_and_kept = |ended: Ended| match ended {
        Ended::Failed { reason, kept: true } => {
            assert!(reason.contains("not signed in"), "{reason}");
        }
        other => panic!("{other:?}"),
    };
    for kind in BOTH {
        site.lookups.forget_recent();
        site.managers.fails(OP, NOT_SIGNED_IN);
        let mut tab = site.open_with(kind, site.session(typed()), None);
        failed_and_kept(site.follow(&mut tab, None).await);

        // Signed in since: connecting again needs nothing typed.
        site.managers.gives(OP, PASSWORD);
        let again = match &tab {
            Tab::Forwards(id, _) => site.forwards.again(*id, &site.profiles(), &[]),
            Tab::Files(id, _) => site.browsers.again(*id, &site.profiles(), &[]),
        };
        let mut tab = site.open_with(kind, again.expect("it is kept").unwrap(), Some(&tab));
        site.gets_in(&mut tab).await;

        // Nor is a transfer's: the tab is not told to type it again.
        if kind == Kind::Files {
            site.lookups.forget_recent();
            site.managers.fails(OP, NOT_SIGNED_IN);
            let why = why_failed(transferred(site.send(&tab, "a.cfg")).await);
            assert!(why.contains("not signed in"), "{why}");
            assert!(site.keeps(&tab));
        }
    }
}
