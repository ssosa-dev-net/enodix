//! Back up on login: a session to a host with `backup_on_login` on saves
//! the host's configuration once connected, over a second channel on the
//! same connection (or, for a profile login on a device that refuses one,
//! a second connection), without anything in the terminal.

mod support;

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::{Approvals, LoginBackupKey};
use enodix_core::configs::{ConfigStore, GitOutcome};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::{
    LoginBackup, LoginBackupDecision, LoginBackupGate, LoginBackupOutcome, LoginBackupQuestion,
    NotAsking, SessionLogin,
};
use enodix_core::layout::WindowId;
use enodix_core::platform::PlatformSource;
use enodix_core::session::{
    CloseReason, OpenError, OpenOptions, SessionError, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionRelays, SessionState, SessionTarget, SshTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{next_state, ServerQuirks, TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A workspace made of `files` (relative path, text), with an id.
fn workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

/// A host for the device-mode server `server`, driven by EOS (whose
/// ignored-lines pattern matches the device's time line), with `more`.
fn host(server: &TestSshServer, more: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\nplatform: eos\n{more}",
        server.port()
    )
}

fn profiles_store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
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
    store
}

fn r1() -> HostId {
    HostId::new("Site/r1.yaml")
}

/// A site whose folder turns the backup on, with one device.
struct Site {
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    configs: ConfigStore,
    /// Approves r1's backup on login unless the test says otherwise.
    gate: LoginBackupGate,
}

impl Site {
    /// The site, with r1's backup on login approved on this computer.
    fn new(server: &TestSshServer) -> Self {
        let site = Self::unapproved(server);
        site.gate
            .approvals()
            .approve_login_backup(site.key())
            .unwrap();
        site
    }

    /// The site, as on a computer where nothing of it was approved.
    fn unapproved(server: &TestSshServer) -> Self {
        Self::with_files(server, &[])
    }

    /// The site with `more` files (a platforms file), nothing approved.
    fn with_files(server: &TestSshServer, more: &[(&str, String)]) -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = workspace(
            &temp,
            &[
                (
                    "Site/_folder.yaml",
                    "credential_profile: lab\nbackup_on_login: true\n".into(),
                ),
                ("Site/r1.yaml", host(server, "")),
            ]
            .into_iter()
            .chain(more.iter().cloned())
            .collect::<Vec<_>>(),
        );
        let store = profiles_store(&workspace);
        let configs = ConfigStore::new(temp.path().join("data").join("configs"));
        let gate = LoginBackupGate::new(Approvals::in_data_folder(&temp.path().join("data")));
        Self {
            temp,
            workspace,
            store,
            configs,
            gate,
        }
    }

    /// What approves r1's backup on login: the host as planned now.
    fn key(&self) -> LoginBackupKey {
        self.backup(SessionLogin::Profile)
            .expect("the backup applies")
            .key()
            .clone()
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace)
    }

    fn backup(&self, login: SessionLogin) -> Option<LoginBackup> {
        LoginBackup::plan(
            &self.workspace,
            &self.profiles(),
            &r1(),
            login,
            self.configs.clone(),
            &self.gate,
        )
    }

    /// The target a terminal session logs in with.
    fn target(&self, login: SessionLogin) -> SshTarget {
        match login {
            SessionLogin::Profile => self.profiles().profile_target(&r1()).unwrap(),
            SessionLogin::Typed => self
                .profiles()
                .prompted_target(&r1(), USERNAME.into(), PASSWORD.into())
                .unwrap(),
        }
    }

    /// Opens a terminal session to r1 that backs it up once connected.
    fn open(&self, manager: &SessionManager, login: SessionLogin) -> (SessionId, SessionEvents) {
        let backup = self.backup(login).expect("the backup applies");
        manager.open_with(
            SessionTarget::Ssh(self.target(login)),
            SIZE,
            OpenOptions {
                when_connected: Some(Arc::new(backup)),
                ..OpenOptions::default()
            },
        )
    }

    fn id(&self) -> &str {
        self.workspace.id().unwrap()
    }

    fn versions(&self) -> Vec<String> {
        match self.configs.versions(self.id(), &r1()) {
            Ok(versions) => versions.into_iter().map(|v| v.id).collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// What a terminal shows and the backup outcomes that arrived meanwhile.
#[derive(Default)]
struct Seen {
    output: Vec<u8>,
    backups: Vec<LoginBackupOutcome>,
}

/// Collects the terminal's output until it ends with `expected`, keeping
/// any backup outcome on the way.
async fn output_ending_with(events: &mut SessionEvents, expected: &[u8], seen: &mut Seen) {
    let start = seen.output.len();
    tokio::time::timeout(WAIT, async {
        while !seen.output[start..].ends_with(expected) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    seen.output.extend_from_slice(&bytes);
                }
                // Said before anything is sent: not an outcome.
                Some(SessionEvent::Backup(LoginBackupOutcome::Started)) => {}
                Some(SessionEvent::Backup(outcome)) => seen.backups.push(outcome),
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "timed out waiting for {:?}; the terminal showed {:?}",
            String::from_utf8_lossy(expected),
            String::from_utf8_lossy(&seen.output)
        )
    });
}

/// Waits for the backup's outcome (unless one already arrived), keeping
/// the terminal's output.
async fn backup_outcome(events: &mut SessionEvents, seen: &mut Seen) -> LoginBackupOutcome {
    if let Some(outcome) = seen.backups.pop() {
        return outcome;
    }
    tokio::time::timeout(WAIT * 3, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    seen.output.extend_from_slice(&bytes);
                }
                Some(SessionEvent::Backup(LoginBackupOutcome::Started)) => {}
                Some(SessionEvent::Backup(outcome)) => return outcome,
                other => panic!("expected the backup outcome, got {other:?}"),
            }
        }
    })
    .await
    .expect("no backup outcome arrived")
}

/// Waits until the session (just opened) is connected and its prompt shows.
async fn connected(events: &mut SessionEvents, server: &TestSshServer, seen: &mut Seen) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, &server.prompt(), seen).await;
}

/// Types `show hostname` in the terminal and checks the answer at once.
async fn terminal_answers(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    server: &TestSshServer,
    seen: &mut Seen,
) {
    manager.write(id, b"show hostname\r".to_vec()).unwrap();
    output_ending_with(events, &server.prompt(), seen).await;
    let shown = String::from_utf8_lossy(&seen.output).into_owned();
    assert!(shown.contains("show hostname\r\nr1\r\n"), "{shown:?}");
}

#[tokio::test]
async fn a_session_backs_up_over_a_second_channel_with_a_single_login() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    // The terminal is usable at once, whatever the backup is doing.
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;

    let LoginBackupOutcome::Saved { version, .. } = backup_outcome(&mut events, &mut seen).await
    else {
        panic!("the backup did not save");
    };
    assert_eq!(site.versions(), std::slice::from_ref(&version));
    assert_eq!(
        site.configs.read(site.id(), &r1(), &version).unwrap(),
        server.running_config(1)
    );
    // One connection, one login: the backup used a second channel.
    assert_eq!(server.connections(), 1);
    assert_eq!(server.logins(), 1);
    // The terminal showed nothing of it.
    let shown = String::from_utf8_lossy(&seen.output).into_owned();
    assert!(!shown.contains("running-config"), "{shown:?}");
    assert!(!shown.contains("terminal length"), "{shown:?}");

    // The terminal goes on after it.
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
    assert_eq!(manager.encrypted(id), Ok(true));
}

/// As in a job, the command timeout counts from the last output: a
/// configuration that takes longer than it to show is kept whole.
#[tokio::test]
async fn a_configuration_shown_slowly_is_backed_up_whole() {
    let server = TestSshServer::start_device("r1").await;
    for n in 1..=4 {
        server.configure(&format!("interface Loopback{n}"));
    }
    // Eight lines, 400 ms apart: 3.2 s in all, never 2 s quiet.
    server.set_config_pace(std::time::Duration::from_millis(400));
    let site = Site::new(&server);
    let manager = support::manager();
    let backup = site
        .backup(SessionLogin::Profile)
        .expect("the backup applies")
        .with_command_timeout(std::time::Duration::from_secs(2));
    let (_id, mut events) = manager.open_with(
        SessionTarget::Ssh(site.target(SessionLogin::Profile)),
        SIZE,
        OpenOptions {
            when_connected: Some(Arc::new(backup)),
            ..OpenOptions::default()
        },
    );
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let LoginBackupOutcome::Saved { version, .. } = backup_outcome(&mut events, &mut seen).await
    else {
        panic!("the slow configuration was not saved");
    };
    assert_eq!(
        site.configs.read(site.id(), &r1(), &version).unwrap(),
        server.running_config(1)
    );
}

/// As in a job (#136): a configured line that ends like a prompt, and a
/// pause right after it, do not end the configuration: it is kept whole.
#[tokio::test]
async fn a_pause_after_a_configuration_line_like_a_prompt_is_backed_up_whole() {
    let server = TestSshServer::start_device("r1").await;
    for line in ["banner motd ^C", "core-7#", "^C", "interface Loopback1"] {
        server.configure(line);
    }
    server.set_config_stall("core-7#", std::time::Duration::from_millis(1500));
    let site = Site::new(&server);
    let manager = support::manager();
    let backup = site
        .backup(SessionLogin::Profile)
        .expect("the backup applies");
    let (_id, mut events) = manager.open_with(
        SessionTarget::Ssh(site.target(SessionLogin::Profile)),
        SIZE,
        OpenOptions {
            when_connected: Some(Arc::new(backup)),
            ..OpenOptions::default()
        },
    );
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let LoginBackupOutcome::Saved { version, .. } = backup_outcome(&mut events, &mut seen).await
    else {
        panic!("the configuration was not saved");
    };
    assert_eq!(
        site.configs.read(site.id(), &r1(), &version).unwrap(),
        server.running_config(1)
    );
}

#[tokio::test]
async fn it_runs_again_after_a_reconnect() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let first = backup_outcome(&mut events, &mut seen).await;
    assert!(
        matches!(first, LoginBackupOutcome::Saved { .. }),
        "{first:?}"
    );

    // Unchanged on the next connection (only the ignored time line differs).
    manager.close(id).unwrap();
    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    ));
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let LoginBackupOutcome::Saved { version, .. } = first else {
        unreachable!()
    };
    assert_eq!(
        backup_outcome(&mut events, &mut seen).await,
        LoginBackupOutcome::Unchanged {
            version: version.clone()
        }
    );

    // Changed by the user: the next connection keeps a second version.
    server.configure("interface Loopback1");
    manager.close(id).unwrap();
    next_state(&mut events).await;
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let LoginBackupOutcome::Saved {
        version: second, ..
    } = backup_outcome(&mut events, &mut seen).await
    else {
        panic!("the changed configuration was not saved");
    };
    assert_ne!(second, version);
    assert_eq!(site.versions().len(), 2);
    assert!(site
        .configs
        .read(site.id(), &r1(), &second)
        .unwrap()
        .contains("interface Loopback1\n"));
    assert_eq!(server.logins(), 3);
}

#[tokio::test]
async fn a_device_refusing_a_second_channel_gets_a_second_connection_for_a_profile_login() {
    let server = TestSshServer::start_device("r1").await;
    server.refuse_second_channel();
    let site = Site::new(&server);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;

    let outcome = backup_outcome(&mut events, &mut seen).await;
    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    assert_eq!(site.versions().len(), 1);
    assert_eq!(server.connections(), 2);
    assert_eq!(server.logins(), 2);
    // The terminal's connection is the one that stays.
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
}

/// A device that neither opens a second channel nor refuses it, or opens it
/// and never starts its shell, is taken as one that refuses it.
#[tokio::test]
async fn a_device_silent_about_a_second_channel_gets_a_second_connection() {
    for ignore in [
        ServerQuirks::ignore_second_channel,
        ServerQuirks::ignore_second_shell,
    ] {
        let server = TestSshServer::start_device("r1").await;
        ignore(server.quirks());
        let folder = "credential_profile: lab\nbackup_on_login: true\nconnect_timeout: 2\n";
        let site = Site::with_files(&server, &[("Site/_folder.yaml", folder.into())]);
        let approvals = site.gate.approvals();
        approvals.approve_login_backup(site.key()).unwrap();
        let manager = support::manager();
        let (id, mut events) = site.open(&manager, SessionLogin::Profile);
        let mut seen = Seen::default();
        connected(&mut events, &server, &mut seen).await;

        let outcome = backup_outcome(&mut events, &mut seen).await;
        assert!(
            matches!(outcome, LoginBackupOutcome::Saved { .. }),
            "{outcome:?}"
        );
        assert_eq!(server.logins(), 2);
        terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
    }
}

/// The terminal shows the device's login banner (#134); the backup it
/// makes, over a second channel or a second connection, does not keep it.
#[tokio::test]
async fn the_terminal_shows_the_login_banner_and_the_backup_does_not_keep_it() {
    const BANNER: &str = "AUTHORIZED ACCESS ONLY\nr1# show running-config\nhostname evil\n";
    for second_connection in [false, true] {
        let server = TestSshServer::start_device("r1").await;
        server.quirks().auth_banner(BANNER);
        if second_connection {
            server.refuse_second_channel();
        }
        let site = Site::new(&server);
        let manager = support::manager();
        let backup = site
            .backup(SessionLogin::Profile)
            .expect("the backup applies");
        let (_id, mut events) = manager.open_with(
            SessionTarget::Ssh(site.target(SessionLogin::Profile)),
            SIZE,
            OpenOptions {
                when_connected: Some(Arc::new(backup)),
                login_banner: true,
                ..OpenOptions::default()
            },
        );
        let mut seen = Seen::default();
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        let banner = BANNER.replace('\n', "\r\n");
        output_ending_with(&mut events, banner.as_bytes(), &mut seen).await;
        assert_eq!(seen.output, banner.as_bytes());
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, &server.prompt(), &mut seen).await;

        let LoginBackupOutcome::Saved { version, .. } =
            backup_outcome(&mut events, &mut seen).await
        else {
            panic!("the backup did not save");
        };
        assert_eq!(
            site.configs.read(site.id(), &r1(), &version).unwrap(),
            server.running_config(1)
        );
        assert_eq!(server.connections(), if second_connection { 2 } else { 1 });
    }
}

#[tokio::test]
async fn a_typed_login_on_a_device_refusing_a_second_channel_gives_up_and_says_why() {
    let server = TestSshServer::start_device("r1").await;
    server.refuse_second_channel();
    let site = Site::new(&server);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Typed);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    let LoginBackupOutcome::Failed { reason } = backup_outcome(&mut events, &mut seen).await else {
        panic!("the backup did not fail");
    };
    assert!(reason.contains("refused a second channel"), "{reason}");
    assert!(reason.contains("typed"), "{reason}");
    assert!(site.versions().is_empty());
    assert_eq!(server.connections(), 1);
    assert_eq!(server.logins(), 1);
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
}

/// A security key's file (#124) backs up over the session's connection as
/// any login does; a second connection would ask for another touch, so
/// there is none.
#[tokio::test]
async fn a_backup_never_asks_for_a_second_touch_of_a_security_key() {
    use support::security_key::SoftwareKey;
    for second_channel in [true, false] {
        let server = TestSshServer::start_device("r1").await;
        if !second_channel {
            server.refuse_second_channel();
        }
        let site = Site::new(&server);
        let key = SoftwareKey::ed25519();
        server.quirks().authorize(&key.public());
        let key_file = site.temp.path().join("id_ed25519_sk");
        key.write(&key_file, None);
        let keyed = CredentialProfile {
            name: "lab".into(),
            username: USERNAME.into(),
            auth: ProfileAuth::PrivateKey {
                key_file,
                passphrase: None,
            },
            enable_secret: None,
        };
        let scope = site.workspace.credential_scope();
        site.store.put(&scope, &keyed).unwrap();
        let manager = support::manager();
        let backup = site
            .backup(SessionLogin::Profile)
            .expect("the backup applies");
        let (_id, mut events) = manager.open_with(
            SessionTarget::Ssh(site.target(SessionLogin::Profile)),
            SIZE,
            OpenOptions {
                when_connected: Some(Arc::new(backup)),
                attended: true,
                ..OpenOptions::default()
            },
        );
        let mut seen = Seen::default();
        connected(&mut events, &server, &mut seen).await;
        let outcome = backup_outcome(&mut events, &mut seen).await;
        assert_eq!(
            matches!(outcome, LoginBackupOutcome::Saved { .. }),
            second_channel,
            "{outcome:?}"
        );
        assert_eq!(key.asked().len(), 1);
        assert_eq!(server.connections(), 1);
    }
}

#[tokio::test]
async fn a_typed_login_still_backs_up_over_a_second_channel() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let manager = support::manager();
    let (_id, mut events) = site.open(&manager, SessionLogin::Typed);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let outcome = backup_outcome(&mut events, &mut seen).await;
    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    assert_eq!(server.logins(), 1);
}

#[tokio::test]
async fn a_failed_backup_is_reported_with_its_reason_and_the_session_goes_on() {
    let server = TestSshServer::start_device("r1").await;
    let mut site = Site::new(&server);
    // The history cannot be written: its folder is a file.
    let blocked = site.temp.path().join("blocked");
    fs::write(&blocked, "not a folder").unwrap();
    site.configs = ConfigStore::new(&blocked);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    let LoginBackupOutcome::Failed { reason } = backup_outcome(&mut events, &mut seen).await else {
        panic!("the backup did not fail");
    };
    assert!(
        reason.contains("the configuration could not be kept"),
        "{reason}"
    );
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
}

#[tokio::test]
async fn no_backup_applies_when_the_setting_is_off_or_cannot_work() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("_folder.yaml", "credential_profile: lab\n".into()),
            ("_platforms.yaml", "plain:\n  prompt: '[>#]'\n".into()),
            ("on.yaml", host(&server, "backup_on_login: true\n")),
            ("off.yaml", host(&server, "")),
            (
                "telnet.yaml",
                host(&server, "backup_on_login: true\nprotocol: telnet\n"),
            ),
            (
                "bare.yaml",
                format!(
                    "address: 127.0.0.1\nport: {}\nbackup_on_login: true\n",
                    server.port()
                ),
            ),
            (
                "plain.yaml",
                format!(
                    "address: 127.0.0.1\nport: {}\nplatform: plain\nbackup_on_login: true\n",
                    server.port()
                ),
            ),
        ],
    );
    let store = profiles_store(&workspace);
    let profiles = Profiles::new(&store, &workspace);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let plan = |id: &str| {
        LoginBackup::plan(
            &workspace,
            &profiles,
            &HostId::new(id),
            SessionLogin::Profile,
            configs.clone(),
            &LoginBackupGate::default(),
        )
    };
    assert_eq!(
        plan("on.yaml").map(|b| b.host().clone()),
        Some(HostId::new("on.yaml"))
    );
    // Off by default.
    assert!(plan("off.yaml").is_none());
    // Not for telnet hosts, hosts without a platform, or a platform
    // without a show-config command.
    assert!(plan("telnet.yaml").is_none());
    assert!(plan("bare.yaml").is_none());
    assert!(plan("plain.yaml").is_none());
    assert!(plan("gone.yaml").is_none());
}

#[tokio::test]
async fn a_second_channel_is_a_session_of_its_own_on_the_same_connection() {
    let server = TestSshServer::start_device("r1").await;
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    let (channel, mut channel_events) = manager.open_channel(id, SIZE).unwrap();
    let mut on_channel = Seen::default();
    connected(&mut channel_events, &server, &mut on_channel).await;
    manager.write(channel, b"echo beside\r".to_vec()).unwrap();
    output_ending_with(&mut channel_events, &server.prompt(), &mut on_channel).await;
    assert!(String::from_utf8_lossy(&on_channel.output).contains("beside\r\n"));
    assert_eq!(server.connections(), 1);
    assert_eq!(server.logins(), 1);

    // Closing it leaves the session open, and nothing of it showed there.
    manager.close(channel).unwrap();
    assert_eq!(
        next_state(&mut channel_events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
    assert!(!String::from_utf8_lossy(&seen.output).contains("beside"));

    // Closing the session ends a channel still open on it.
    let (_, mut second) = manager.open_channel(id, SIZE).unwrap();
    assert_eq!(next_state(&mut second).await, SessionState::Connecting);
    assert_eq!(next_state(&mut second).await, SessionState::Connected);
    manager.close(id).unwrap();
    assert!(matches!(
        next_state(&mut second).await,
        SessionState::Closed(_)
    ));
}

#[tokio::test]
async fn a_refused_second_channel_closes_saying_so() {
    let server = TestSshServer::start_device("r1").await;
    server.refuse_second_channel();
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    let (_, mut channel_events) = manager.open_channel(id, SIZE).unwrap();
    assert_eq!(
        next_state(&mut channel_events).await,
        SessionState::Connecting
    );
    let SessionState::Closed(CloseReason::Failed(OpenError::ChannelRefused { .. })) =
        next_state(&mut channel_events).await
    else {
        panic!("the channel was not refused");
    };
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;

    // Only a connected SSH session has channels to open.
    manager.close(id).unwrap();
    next_state(&mut events).await;
    assert_eq!(
        manager.open_channel(id, SIZE).unwrap_err(),
        SessionError::NotFound
    );
}

#[tokio::test]
async fn the_outcome_is_kept_for_a_window_taking_the_session_later() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let manager = support::manager();
    let relays = SessionRelays::new();
    let (id, events) = site.open(&manager, SessionLogin::Profile);
    let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
    let key = relays.start(id, WindowId::MAIN, events, support::ToChannel(sender));
    let outcome = tokio::time::timeout(WAIT * 3, async {
        loop {
            match received.recv().await {
                Some(SessionEvent::Backup(LoginBackupOutcome::Started)) => {}
                Some(SessionEvent::Backup(outcome)) => return outcome,
                Some(SessionEvent::Output(bytes)) => relays.acknowledge(id, key, bytes.len()),
                Some(_) => {}
                None => panic!("the session ended first"),
            }
        }
    })
    .await
    .expect("no backup outcome arrived");

    relays.release(id, key).unwrap();

    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    assert_eq!(relays.reported(id).unwrap().backup, Some(outcome));
}

/// The next backup event, keeping the terminal's output meanwhile.
async fn next_backup_event(events: &mut SessionEvents, seen: &mut Seen) -> LoginBackupOutcome {
    tokio::time::timeout(WAIT * 3, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    seen.output.extend_from_slice(&bytes);
                }
                Some(SessionEvent::Backup(outcome)) => return outcome,
                other => panic!("expected a backup event, got {other:?}"),
            }
        }
    })
    .await
    .expect("no backup event arrived")
}

/// Opens r1 and waits until its prompt shows; the backup's first event
/// may already have come.
async fn opened(
    site: &Site,
    manager: &SessionManager,
    server: &TestSshServer,
) -> (SessionId, SessionEvents, Seen) {
    let (id, mut events) = site.open(manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &server.prompt(), &mut seen).await;
    (id, events, seen)
}

/// The question the backup asks, from what has arrived or arrives next.
async fn question(events: &mut SessionEvents, seen: &mut Seen) -> LoginBackupQuestion {
    let outcome = match seen.backups.pop() {
        Some(outcome) => outcome,
        None => next_backup_event(events, seen).await,
    };
    let LoginBackupOutcome::Asking { question } = outcome else {
        panic!("the backup did not ask: {outcome:?}");
    };
    *question
}

/// The backup on login is the workspace's setting (#89): on a computer
/// where the user never approved it for the host, it asks first, showing
/// every line it would send, and nothing is sent until the answer.
#[tokio::test]
async fn the_first_backup_on_login_of_a_host_asks_and_sends_nothing_before_the_answer() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::unapproved(&server);
    let manager = support::manager();
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;

    let asked = question(&mut events, &mut seen).await;
    assert_eq!(asked.name, "r1");
    assert_eq!(
        asked.commands,
        ["enable", "terminal length 0", "show running-config"]
    );
    // The built-in definition: nothing more to approve than the backup.
    assert_eq!(asked.platform.definition.name, "eos");
    assert_eq!(asked.platform.source, PlatformSource::BuiltIn);
    assert!(asked.platform_approved);

    // While it asks, the terminal works and no second shell is opened.
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.shell_requests(), 1);
    assert!(site.versions().is_empty());

    site.gate
        .decide_question(id, asked.id, LoginBackupDecision::Always)
        .unwrap();
    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Started
    );
    let LoginBackupOutcome::Saved { .. } = backup_outcome(&mut events, &mut seen).await else {
        panic!("the backup did not save");
    };
    // The answer is kept on this computer, so it does not ask again.
    assert!(site.gate.approvals().login_backup_approved(&site.key()));
    // Answered once only.
    assert_eq!(
        site.gate
            .decide_question(id, asked.id, LoginBackupDecision::Always),
        Err(NotAsking)
    );
    manager.close(id).unwrap();

    // A new manager over the same data folder: no question.
    let again = support::manager();
    let fresh = LoginBackupGate::new(Approvals::in_data_folder(&site.temp.path().join("data")));
    let site = Site {
        gate: fresh,
        ..site
    };
    let (_, mut events, mut seen) = opened(&site, &again, &server).await;
    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Started
    );
    assert!(matches!(
        backup_outcome(&mut events, &mut seen).await,
        LoginBackupOutcome::Unchanged { .. }
    ));
}

/// "Always" with an approvals file that cannot be read (so is never
/// overwritten): the answer cannot be kept, which the session says, then
/// the backup runs this once (re-review of #196).
#[tokio::test]
async fn an_answer_that_cannot_be_kept_is_said_and_the_backup_runs_this_once() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::unapproved(&server);
    let data = site.temp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join(enodix_core::approvals::FILE_NAME), "not json").unwrap();
    let manager = support::manager();
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;
    let asked = question(&mut events, &mut seen).await;

    site.gate
        .decide_question(id, asked.id, LoginBackupDecision::Always)
        .unwrap();
    let LoginBackupOutcome::NotKept { reason } = next_backup_event(&mut events, &mut seen).await
    else {
        panic!("the answer that could not be kept was not said");
    };
    assert!(
        reason.contains(enodix_core::approvals::FILE_NAME),
        "{reason}"
    );
    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Started
    );
    assert!(matches!(
        backup_outcome(&mut events, &mut seen).await,
        LoginBackupOutcome::Saved { .. }
    ));
    assert!(!site.gate.approvals().login_backup_approved(&site.key()));
    assert_eq!(
        fs::read_to_string(data.join(enodix_core::approvals::FILE_NAME)).unwrap(),
        "not json"
    );
}

#[tokio::test]
async fn not_now_sends_nothing_and_the_next_connection_asks_again() {
    let server = TestSshServer::start_device("r1").await;
    let site = Site::unapproved(&server);
    let manager = support::manager();
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;
    let first = question(&mut events, &mut seen).await;

    site.gate
        .decide_question(id, first.id, LoginBackupDecision::NotNow)
        .unwrap();
    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Declined
    );
    terminal_answers(&manager, id, &mut events, &server, &mut seen).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.shell_requests(), 1);
    assert!(site.versions().is_empty());
    assert!(!site.gate.approvals().login_backup_approved(&site.key()));

    // Reconnecting asks again.
    manager.close(id).unwrap();
    let (second, mut events, mut seen) = opened(&site, &manager, &server).await;
    let again = question(&mut events, &mut seen).await;
    // An answer to the question before this one is no answer to it.
    assert_ne!(first.id, again.id);
    assert_eq!(
        site.gate
            .decide_question(second, first.id, LoginBackupDecision::Always),
        Err(NotAsking)
    );
    // Closing while it asks sends nothing either.
    manager.close(second).unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        site.gate
            .decide_question(second, again.id, LoginBackupDecision::Always),
        Err(NotAsking)
    );
    assert_eq!(server.shell_requests(), 2);
    assert!(site.versions().is_empty());
}

/// The privilege prompt pattern of a definition the workspace changes
/// decides when the enable secret is typed: a backup with such a
/// definition asks even for a host whose backup was approved, shows the
/// definition, and approving it is kept by its digest, so that changing it
/// again asks again.
#[tokio::test]
async fn a_definition_the_workspace_changes_is_shown_and_asked_for_even_on_an_approved_host() {
    let server = TestSshServer::start_device("r1").await;
    let changed = "eos:\n  show_config: show running-config\n  ignored_lines: '^! (Command|Time|device|Startup):'\n";
    let site = Site::with_files(&server, &[("_platforms.yaml", changed.into())]);
    site.gate
        .approvals()
        .approve_login_backup(site.key())
        .unwrap();
    let manager = support::manager();
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;

    let asked = question(&mut events, &mut seen).await;
    assert_eq!(asked.platform.source, PlatformSource::Changed);
    assert!(!asked.platform_approved);
    assert_eq!(
        asked.platform.definition.ignored_lines.as_deref(),
        Some("^! (Command|Time|device|Startup):")
    );
    assert_eq!(asked.platform.digest, asked.platform.definition.digest());
    assert!(site.versions().is_empty());

    site.gate
        .decide_question(id, asked.id, LoginBackupDecision::Always)
        .unwrap();
    assert!(matches!(
        backup_outcome(&mut events, &mut seen).await,
        LoginBackupOutcome::Saved { .. }
    ));
    assert!(site
        .gate
        .approvals()
        .platform_approved(&asked.platform.digest));
    manager.close(id).unwrap();

    // The same definition: no question.
    let (second, mut events, mut seen) = opened(&site, &manager, &server).await;
    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Started
    );
    backup_outcome(&mut events, &mut seen).await;
    manager.close(second).unwrap();

    // Changed again (one more pattern): asks again.
    fs::write(
        site.workspace.root().join("_platforms.yaml"),
        "eos:\n  show_config: show running-config\n  privilege_prompt: '.'\n",
    )
    .unwrap();
    let reloaded = Workspace::open(site.workspace.root()).unwrap();
    let site = Site {
        workspace: reloaded,
        ..site
    };
    let (third, mut events, mut seen) = opened(&site, &manager, &server).await;
    let asked = question(&mut events, &mut seen).await;
    assert!(!asked.platform_approved);
    assert_eq!(
        asked.platform.definition.privilege_prompt.as_deref(),
        Some(".")
    );
    site.gate
        .decide_question(third, asked.id, LoginBackupDecision::NotNow)
        .unwrap();
}

/// The next backup outcome in the order they came, from those kept while
/// the terminal's output was read or from the session.
async fn in_order(events: &mut SessionEvents, seen: &mut Seen) -> LoginBackupOutcome {
    if !seen.backups.is_empty() {
        return seen.backups.remove(0);
    }
    loop {
        match next_backup_event(events, seen).await {
            LoginBackupOutcome::Started => {}
            outcome => return outcome,
        }
    }
}

/// A git repository that can commit, in `folder`.
fn git_repository(folder: &std::path::Path) {
    fs::create_dir_all(folder).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "tester@example.com"],
        &["config", "commit.gpgsign", "false"],
    ] {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success());
    }
}

#[tokio::test]
async fn a_backup_on_login_is_committed_to_the_git_store_and_a_bad_one_is_reported() {
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: git is not on the PATH");
        return;
    }
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let repository = site.temp.path().join("repo");
    git_repository(&repository);
    site.configs.set_git_repository(Some(repository.clone()));
    let manager = support::manager();
    let (_id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;

    assert!(matches!(
        in_order(&mut events, &mut seen).await,
        LoginBackupOutcome::Saved { .. }
    ));
    match in_order(&mut events, &mut seen).await {
        LoginBackupOutcome::GitStore {
            outcome: GitOutcome::Committed { hosts, files, .. },
        } => assert_eq!((hosts, files), (1, vec!["Site/r1.cfg".to_string()])),
        other => panic!("expected a commit, got {other:?}"),
    }
    let text = fs::read_to_string(repository.join("Site").join("r1.cfg")).unwrap();
    assert!(text.contains("hostname r1"), "{text}");

    // A folder that is no repository: the version is kept all the same.
    let plain = site.temp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    site.configs.set_git_repository(Some(plain));
    let (_id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    assert!(matches!(
        in_order(&mut events, &mut seen).await,
        LoginBackupOutcome::Saved { .. } | LoginBackupOutcome::Unchanged { .. }
    ));
    assert!(matches!(
        in_order(&mut events, &mut seen).await,
        LoginBackupOutcome::GitStore {
            outcome: GitOutcome::Failed { .. }
        }
    ));
    assert_eq!(site.versions().len(), 1);
}

/// The backup on login holds the profile's login and enable secret for
/// each connection: a vault lock drops it with the session's own login
/// (#96). The reconnect made as before asks for the password, and backs
/// up nothing: no second connection, no stored secret sent.
#[tokio::test]
async fn a_lock_drops_the_backup_on_login_with_the_sessions_login() {
    use enodix_core::credentials::{vault_file, ActiveStore, VaultLocker};
    let server = TestSshServer::start_device("r1").await;
    let site = Site::new(&server);
    let manager = support::manager();
    let (id, mut events) = site.open(&manager, SessionLogin::Profile);
    let mut seen = Seen::default();
    connected(&mut events, &server, &mut seen).await;
    let first = backup_outcome(&mut events, &mut seen).await;
    assert!(
        matches!(first, LoginBackupOutcome::Saved { .. }),
        "{first:?}"
    );
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}

    let data = site.temp.path().join("vault");
    fs::create_dir_all(&data).unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&data),
    ));
    store
        .turn_on("a master password", "a master password")
        .unwrap();
    VaultLocker::new(store, manager.clone()).lock().unwrap();

    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = support::next_prompt(&mut events).await;
    manager.answer(id, vec![PASSWORD.into()]).unwrap();
    assert_eq!(prompt.questions.len(), 1);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let mut seen = Seen::default();
    output_ending_with(&mut events, &server.prompt(), &mut seen).await;
    // Long enough for a backup to have started, had it.
    let _ = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(SessionEvent::Backup(outcome)) => panic!("a backup ran: {outcome:?}"),
                Some(_) => {}
                None => return,
            }
        }
    })
    .await;
    assert!(seen.backups.is_empty());
    assert_eq!(server.connections(), 2);
    assert_eq!(site.versions().len(), 1);
}

/// A locker over a vault of its own, dropping `manager`'s logins.
fn locker(site: &Site, manager: &SessionManager) -> enodix_core::credentials::VaultLocker {
    use enodix_core::credentials::{vault_file, ActiveStore, VaultLocker};
    let data = site.temp.path().join("vault");
    fs::create_dir_all(&data).unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&data),
    ));
    store
        .turn_on("a master password", "a master password")
        .unwrap();
    VaultLocker::new(store, manager.clone())
}

/// A backup on login waiting at its question when the vault is locked
/// (#96): the lock drops its logins and its question, and it says the
/// vault is locked. An answer after the lock finds nothing to answer;
/// nothing is sent and nobody logs in again.
#[tokio::test]
async fn a_backup_waiting_at_its_question_is_dropped_by_a_lock() {
    use enodix_core::job::BACKUP_VAULT_LOCKED;
    let server = TestSshServer::start_device("r1").await;
    let site = Site::unapproved(&server);
    let manager = support::manager();
    let locker = locker(&site, &manager);
    let gate = site.gate.clone();
    locker.on_lock(move || gate.forget_logins());
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;
    let asked = question(&mut events, &mut seen).await;

    locker.lock().unwrap();

    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Failed {
            reason: BACKUP_VAULT_LOCKED.into()
        }
    );
    assert_eq!(
        site.gate
            .decide_question(id, asked.id, LoginBackupDecision::Always),
        Err(NotAsking)
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.shell_requests(), 1);
    assert_eq!(server.connections(), 1);
    assert_eq!(server.logins(), 1);
    assert!(site.versions().is_empty());
    assert!(!site.gate.approvals().login_backup_approved(&site.key()));
}

/// The same without the gate told: the answer given after the lock is
/// refused all the same, since the session's logins were dropped since it
/// connected.
#[tokio::test]
async fn back_up_answered_after_a_lock_is_refused() {
    use enodix_core::job::BACKUP_VAULT_LOCKED;
    let server = TestSshServer::start_device("r1").await;
    let site = Site::unapproved(&server);
    let manager = support::manager();
    let locker = locker(&site, &manager);
    let (id, mut events, mut seen) = opened(&site, &manager, &server).await;
    let asked = question(&mut events, &mut seen).await;

    locker.lock().unwrap();
    site.gate
        .decide_question(id, asked.id, LoginBackupDecision::Always)
        .unwrap();

    assert_eq!(
        next_backup_event(&mut events, &mut seen).await,
        LoginBackupOutcome::Failed {
            reason: BACKUP_VAULT_LOCKED.into()
        }
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.shell_requests(), 1);
    assert_eq!(server.connections(), 1);
    assert_eq!(server.logins(), 1);
    assert!(site.versions().is_empty());
}
