//! A login typed in the Files tab (#453), kept by `FileBrowsers` to connect
//! again: it goes to another address only once the user says yes, as a
//! terminal's does, and is dropped, to be typed again, once a device
//! refused it, at a lock of the vault and with the browser. Over SCP, where
//! each transfer logs in, a login refused to one transfer is not sent by the
//! next, and those waiting go on through the browser opened next.

mod support;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use enodix_core::credentials::{AddressChange, Profiles};
use enodix_core::files::{
    BrowseError, BrowseSettings, BrowserEvent, BrowserId, FileBrowsers, TransferState,
    TransferWatch, VAULT_LOCKED_LOGIN,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{HostKeyDecision, HostSession, HostWay, ReconnectRefused, TypedLogin};
use enodix_core::workspace::HostId;
use support::jobs::Lab;
use support::{
    Misbehaviour, Stage, TestSshServer, ASKED_USERNAME, CODE_QUESTION, EXPIRED_USERNAME,
    NEW_PASSWORD, NEW_PASSWORD_QUESTION, ONE_TIME_CODE, OTP_USERNAME, PASSWORD, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

type Events = UnboundedReceiver<BrowserEvent>;

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

/// The host file of a device on `port`, which has no credential profile.
fn host(port: u16) -> String {
    format!("address: 127.0.0.1\nport: {port}\n")
}

/// The tab's side of a browser: what the shell gives the core.
struct Tab {
    lab: Lab,
    browsers: FileBrowsers,
    known_hosts: KnownHosts,
    local: TempDir,
}

impl Tab {
    /// A tab for the host `r1.yaml` at `port`.
    fn new(port: u16) -> Self {
        Self {
            lab: Lab::new(&[("r1.yaml", host(port))]),
            browsers: FileBrowsers::new(),
            known_hosts: KnownHosts::in_memory(),
            local: TempDir::new().unwrap(),
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
    }

    /// The host file of `r1.yaml` changed by someone else.
    fn rewrite(&mut self, text: &str) {
        fs::write(self.lab.root().join("r1.yaml"), text).unwrap();
        self.lab.reload();
    }

    fn session(&self, username: &str, password: &str) -> HostSession {
        let typed = Some(TypedLogin {
            username: username.into(),
            password: password.into(),
        });
        self.profiles()
            .host_session(&r1(), HostWay::Ssh { typed })
            .unwrap()
    }

    fn open(&self, session: HostSession, before: Option<BrowserId>) -> (BrowserId, Events) {
        self.browsers
            .open_session(
                session,
                self.known_hosts.clone(),
                BrowseSettings::default(),
                self.browsers.locks(),
                before,
            )
            .unwrap()
    }

    /// Opens with a login typed in the tab.
    fn typed(&self, username: &str, password: &str) -> (BrowserId, Events) {
        self.open(self.session(username, password), None)
    }

    /// What connecting again as `id` does: `None` when no login is kept.
    fn again(
        &self,
        id: BrowserId,
        confirmed: &[AddressChange],
    ) -> Option<Result<HostSession, ReconnectRefused>> {
        self.browsers.again(id, &self.profiles(), confirmed)
    }

    fn keeps(&self, id: BrowserId) -> bool {
        self.again(id, &[]).is_some()
    }

    /// Follows a login to its end, trusting its host key and answering each
    /// question of the device with the next of `answers` (the question it
    /// must be, the answer): the event that ends it.
    async fn logged_in(
        &self,
        id: BrowserId,
        events: &mut Events,
        answers: &[(&str, &str)],
    ) -> BrowserEvent {
        let mut answers = answers.iter();
        loop {
            match next(events).await {
                BrowserEvent::HostKey { question } => self.browsers.decide_host_key_question(
                    id,
                    question.id,
                    HostKeyDecision::TrustAndRemember,
                ),
                BrowserEvent::Prompt { prompt } => {
                    let (asked, answer) = answers.next().expect("a question nobody expects");
                    assert_eq!(prompt.questions[0].text, *asked);
                    self.browsers
                        .answer_prompt(id, prompt.id, vec![(*answer).into()]);
                }
                BrowserEvent::Notice { .. } => {}
                ended => return ended,
            }
        }
    }

    /// Sends the file `name`, holding its own name, to the device.
    fn send(&self, id: BrowserId, name: &str) -> TransferWatch {
        let path: PathBuf = self.local.path().join(name);
        fs::write(&path, name).unwrap();
        let (_, watch) = self.browsers.send(id, path, &format!("/{name}")).unwrap();
        watch
    }
}

async fn next(events: &mut Events) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// Whether the login is kept, as the event that ended it says.
fn kept(event: &BrowserEvent) -> bool {
    match event {
        BrowserEvent::Connected { kept, .. }
        | BrowserEvent::TransferOnly { kept, .. }
        | BrowserEvent::Failed { kept, .. }
        | BrowserEvent::Lost { kept, .. } => *kept,
        other => panic!("expected the login to end, got {other:?}"),
    }
}

fn is_listing(event: &BrowserEvent) -> bool {
    matches!(event, BrowserEvent::Connected { .. })
}

/// The question the login asks now.
async fn asked(events: &mut Events) -> String {
    match next(events).await {
        BrowserEvent::Prompt { prompt } => prompt.questions[0].text.clone(),
        other => panic!("expected a question, got {other:?}"),
    }
}

/// How the transfer ends.
async fn ended(mut watch: TransferWatch) -> TransferState {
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

/// A device with SFTP, serving a folder that holds `a.cfg`.
async fn sftp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), "a").unwrap();
    server.serve_sftp(remote.path());
    (server, remote)
}

/// A device with SCP only, serving an empty folder.
async fn scp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    (server, remote)
}

#[tokio::test]
async fn a_typed_login_connects_again_without_being_typed_until_it_is_refused() {
    let (server, _remote) = sftp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    let first = tab.logged_in(id, &mut events, &[]).await;
    assert!(is_listing(&first) && kept(&first), "{first:?}");

    server.cut_connections().await;
    let lost = next(&mut events).await;
    assert!(kept(&lost), "{lost:?}");
    let session = tab.again(id, &[]).expect("it is kept").unwrap();
    let (id, mut events) = tab.open(session, Some(id));
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
    assert_eq!(server.logins(), 2);

    // The password was changed meanwhile: one try, and it is gone.
    server.quirks().refuse_password_method();
    server.cut_connections().await;
    assert!(kept(&next(&mut events).await));
    let tried = server.quirks().password_attempts();
    let session = tab.again(id, &[]).expect("it is kept").unwrap();
    let (id, mut events) = tab.open(session, Some(id));
    let refused = tab.logged_in(id, &mut events, &[]).await;
    assert!(matches!(refused, BrowserEvent::Failed { kept: false, .. }));
    assert!(!tab.keeps(id));
    assert_eq!(server.quirks().password_attempts(), tried + 1);
}

#[tokio::test]
async fn a_typed_login_is_kept_only_if_nothing_of_it_was_refused() {
    let (server, _remote) = sftp_server().await;
    let tab = Tab::new(server.port());
    // Refused.
    let (id, mut events) = tab.typed(USERNAME, "wrong");
    assert!(!kept(&tab.logged_in(id, &mut events, &[]).await));
    assert!(!tab.keeps(id));
    // Given up.
    let (id, mut events) = tab.typed(OTP_USERNAME, PASSWORD);
    assert_eq!(asked(&mut events).await, CODE_QUESTION);
    tab.browsers.cancel(id);
    assert!(!kept(&next(&mut events).await));
    // Begun, and cut short: the device may have counted it.
    server
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(!kept(&tab.logged_in(id, &mut events, &[]).await));
    assert!(!tab.keeps(id));

    // A device not reached was sent nothing.
    let tab = Tab::new(support::closed_port().await);
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    let failed = tab.logged_in(id, &mut events, &[]).await;
    assert!(matches!(failed, BrowserEvent::Failed { kept: true, .. }));
    assert!(tab.keeps(id));
}

#[tokio::test]
async fn a_typed_password_the_device_refused_is_dropped_though_another_answer_got_in() {
    let (server, _remote) = sftp_server().await;
    server.quirks().ask_first("Passcode: ", false);
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(ASKED_USERNAME, "refused");
    let asks = [("Passcode: ", PASSWORD)];
    let open = tab.logged_in(id, &mut events, &asks).await;
    assert!(is_listing(&open) && !kept(&open), "{open:?}");
    assert!(!tab.keeps(id));

    // Expired: the new one is the password now.
    let (id, mut events) = tab.typed(EXPIRED_USERNAME, PASSWORD);
    let asks = [(NEW_PASSWORD_QUESTION, NEW_PASSWORD)];
    let open = tab.logged_in(id, &mut events, &asks).await;
    assert!(is_listing(&open) && !kept(&open), "{open:?}");
    assert!(!tab.keeps(id));

    // Accepted, then a code: it is good for the next login.
    let (id, mut events) = tab.typed(OTP_USERNAME, PASSWORD);
    let asks = [(CODE_QUESTION, ONE_TIME_CODE)];
    let open = tab.logged_in(id, &mut events, &asks).await;
    assert!(is_listing(&open) && kept(&open), "{open:?}");
    assert!(tab.keeps(id));
}

#[tokio::test]
async fn a_typed_login_goes_to_a_new_address_only_once_confirmed() {
    let (server, _remote) = sftp_server().await;
    let (other, _other_remote) = sftp_server().await;
    let mut tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
    tab.rewrite(&host(other.port()));

    let Some(Err(ReconnectRefused::AddressToConfirm(moved))) = tab.again(id, &[]) else {
        panic!("the new address must be confirmed");
    };
    let change = &moved.changes[0];
    assert_eq!(change.was.as_ref().unwrap().port, server.port());
    assert_eq!(change.now.port, other.port());
    // Asked, and nothing else: the browser is as it was, the device alone.
    let there = tab.browsers.list(id, "/", "").await.unwrap();
    assert_eq!(there.entries[0].name, "a.cfg");
    assert_eq!(other.connections(), 0);
    assert!(tab.again(id, &[]).unwrap().is_err(), "asked again");

    let session = tab.again(id, &moved.changes).unwrap().unwrap();
    let (id, mut events) = tab.open(session, Some(id));
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
    assert_eq!(other.logins(), 1);
}

#[tokio::test]
async fn a_host_renamed_meanwhile_is_still_the_one_the_login_was_typed_for() {
    let (server, _remote) = sftp_server().await;
    let mut tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));

    let moved = tab.lab.workspace.rename_host(&r1(), "core1").unwrap();
    let root = tab.lab.root().to_path_buf();
    tab.browsers.move_hosts(&root, &moved.hosts);
    let session = tab.again(id, &[]).expect("it is kept").unwrap();
    assert_eq!(session.origin.host().as_str(), "core1.yaml");
    // And another address of it is still asked about.
    fs::write(root.join("core1.yaml"), host(1)).unwrap();
    tab.lab.reload();
    assert!(matches!(
        tab.again(id, &[]),
        Some(Err(ReconnectRefused::AddressToConfirm(_)))
    ));
}

#[tokio::test]
async fn a_lock_and_closing_drop_a_typed_login() {
    let (server, _remote) = sftp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));

    // The connection stays open; connecting again asks.
    tab.browsers.forget_logins();
    assert!(!tab.keeps(id));
    assert!(tab.browsers.list(id, "/", "").await.is_ok());
    server.cut_connections().await;
    assert!(!kept(&next(&mut events).await));

    // The lock came between reading the login and opening.
    let as_of = tab.browsers.locks();
    let session = tab.session(USERNAME, PASSWORD);
    tab.browsers.forget_logins();
    let settings = BrowseSettings::default();
    let known_hosts = tab.known_hosts.clone();
    let (id, mut events) = tab
        .browsers
        .open_session(session, known_hosts, settings, as_of, None)
        .unwrap();
    assert!(!tab.keeps(id));
    let failed = tab.logged_in(id, &mut events, &[]).await;
    assert!(matches!(failed, BrowserEvent::Failed { kept: false, .. }));

    type Close = fn(&FileBrowsers, BrowserId);
    let ways: [Close; 4] = [
        |browsers, id| browsers.close(id),
        |browsers, _| browsers.close_host("r1.yaml"),
        |browsers, _| browsers.close_owner(1),
        |browsers, _| browsers.close_all(),
    ];
    for close in ways {
        let (id, mut events) = tab.typed(USERNAME, PASSWORD);
        tab.browsers.set_owner(id, 1);
        assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
        close(&tab.browsers, id);
        assert!(!tab.keeps(id));
    }
}

#[tokio::test]
async fn transfers_waiting_for_the_host_go_on_through_the_connection_made_again() {
    let (server, remote) = sftp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
    tab.browsers.set_parallel(id, 1);
    fs::write(tab.local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    server.sftp_quirks().hold_from(512 * 1024);
    let big = tab.local.path().join("big.bin");
    let (_, running) = tab.browsers.send(id, big, "/big.bin").unwrap();
    let waiting = tab.send(id, "next.cfg");
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.sever_connections();
    assert!(kept(&next(&mut events).await));
    assert!(!is_done(&ended(running).await));
    server.sftp_quirks().release();

    let session = tab.again(id, &[]).expect("it is kept").unwrap();
    let (id, mut events) = tab.open(session, Some(id));
    assert!(is_listing(&tab.logged_in(id, &mut events, &[]).await));
    assert!(is_done(&ended(waiting).await));
    assert!(remote.path().join("next.cfg").exists());
}

#[tokio::test]
async fn over_scp_each_transfer_logs_in_with_the_typed_login() {
    let (server, _remote) = scp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    let open = tab.logged_in(id, &mut events, &[]).await;
    assert!(matches!(
        open,
        BrowserEvent::TransferOnly { kept: true, .. }
    ));
    for name in ["a.cfg", "b.cfg"] {
        assert!(is_done(&ended(tab.send(id, name)).await));
    }
    assert!(events.try_recv().is_err(), "nothing is asked");
    assert_eq!(server.logins(), 3);
    assert!(tab.keeps(id));
}

#[tokio::test]
async fn over_scp_a_login_refused_to_one_transfer_is_not_sent_by_the_others() {
    let (server, remote) = scp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(kept(&tab.logged_in(id, &mut events, &[]).await));
    let limit = 3;
    tab.browsers.set_parallel(id, limit);

    // The password was changed: three connect together, a fourth waits.
    server.quirks().refuse_password_method();
    let tried = server.quirks().password_attempts();
    let mut sent: Vec<(&str, TransferWatch)> = ["a.cfg", "b.cfg", "c.cfg", "d.cfg"]
        .map(|name| (name, tab.send(id, name)))
        .into();
    match next(&mut events).await {
        BrowserEvent::Lost { reason, kept } => {
            assert!(!kept);
            assert!(reason.contains("type it again"), "{reason}");
            assert!(reason.contains("authentication failed"), "{reason}");
        }
        other => panic!("expected the login to be lost, got {other:?}"),
    }
    // Whichever connected first failed; the others wait.
    let refused = tokio::time::timeout(WAIT, async {
        loop {
            let states: Vec<_> = sent
                .iter()
                .map(|(_, watch)| TransferState::from(&watch.status()))
                .collect();
            let waiting = |state: &TransferState| *state == TransferState::Waiting;
            let refused = states.iter().position(|state| !waiting(state));
            match refused {
                Some(at) if states.iter().filter(|state| waiting(state)).count() == 3 => {
                    if let TransferState::Failed { reason, .. } = &states[at] {
                        assert!(reason.contains("authentication failed"), "{reason}");
                        return at;
                    }
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("one fails and three wait");
    sent.remove(refused);
    // Another one asked for now waits too, with no connection made for it.
    sent.push(("e.cfg", tab.send(id, "e.cfg")));
    tokio::time::sleep(Duration::from_millis(200)).await;
    for (name, watch) in &sent {
        let state = TransferState::from(&watch.status());
        assert_eq!(state, TransferState::Waiting, "{name}");
    }
    assert_eq!(server.quirks().password_attempts(), tried + 1);
    assert!(!tab.keeps(id));
    assert_eq!(tab.browsers.parallel(id), limit, "it is no session limit");

    // A login typed again: those waiting go on.
    let (id, mut events) = tab.open(tab.session(OTP_USERNAME, PASSWORD), Some(id));
    tab.browsers.set_parallel(id, 1);
    let code = (CODE_QUESTION, ONE_TIME_CODE);
    let open = tab.logged_in(id, &mut events, &[code]).await;
    assert!(
        matches!(open, BrowserEvent::TransferOnly { .. }),
        "{open:?}"
    );
    for (name, watch) in sent {
        // The device refuses the password method: each asks for it, then
        // the code.
        for (question, answer) in [("Password", PASSWORD), code] {
            let said = asked(&mut events).await;
            assert!(said.starts_with(question), "{said}");
            tab.browsers.answer(id, vec![answer.into()]);
        }
        assert!(is_done(&ended(watch).await), "{name}");
        assert_eq!(fs::read_to_string(remote.path().join(name)).unwrap(), name);
    }
}

#[tokio::test]
async fn over_scp_a_password_refused_beside_another_answer_is_asked_for_each_time() {
    let (server, _remote) = scp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(OTP_USERNAME, PASSWORD);
    let code = [(CODE_QUESTION, ONE_TIME_CODE)];
    let open = tab.logged_in(id, &mut events, &code).await;
    assert!(matches!(
        open,
        BrowserEvent::TransferOnly { kept: true, .. }
    ));

    // From now on the device takes it over keyboard-interactive only: the
    // password method refuses it, then the code is asked for.
    server.quirks().refuse_password_method();
    let first = tab.send(id, "a.cfg");
    assert_eq!(asked(&mut events).await, CODE_QUESTION);
    // Dropped by now, whatever becomes of the question.
    assert!(!tab.keeps(id));
    tab.browsers.cancel(id);
    assert!(!is_done(&ended(first).await));

    // The next transfer asks for the password instead of sending it.
    let tried = server.quirks().password_attempts();
    let _second = tab.send(id, "b.cfg");
    let said = asked(&mut events).await;
    assert!(said.starts_with("Password"), "{said}");
    assert_eq!(server.quirks().password_attempts(), tried);
}

#[tokio::test]
async fn over_scp_a_lock_drops_the_typed_login_and_refuses_the_transfers() {
    let (server, _remote) = scp_server().await;
    let tab = Tab::new(server.port());
    let (id, mut events) = tab.typed(USERNAME, PASSWORD);
    assert!(kept(&tab.logged_in(id, &mut events, &[]).await));
    tab.browsers.forget_logins();
    match next(&mut events).await {
        BrowserEvent::Lost { reason, kept } => {
            assert_eq!((reason.as_str(), kept), (VAULT_LOCKED_LOGIN, false))
        }
        other => panic!("expected the login to be lost, got {other:?}"),
    }
    assert!(!tab.keeps(id));
    assert!(!is_done(&ended(tab.send(id, "a.cfg")).await));
    assert_eq!(server.logins(), 1);
}

#[tokio::test]
async fn a_session_that_is_not_ssh_has_no_files() {
    let mut tab = Tab::new(1);
    tab.rewrite("address: 127.0.0.1\nprotocol: telnet\n");
    let session = tab.profiles().host_session(&r1(), HostWay::Telnet).unwrap();
    let opened = tab.browsers.open_session(
        session,
        tab.known_hosts.clone(),
        BrowseSettings::default(),
        tab.browsers.locks(),
        None,
    );
    assert!(matches!(opened, Err(BrowseError::NotSsh)));
}
