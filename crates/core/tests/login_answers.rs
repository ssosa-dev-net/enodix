//! Telnet and serial logins answered from the credential profile (#131):
//! with a host's `answer_login` on, the session answers the device's own
//! username and password questions once each, from its first output only.
//! A banner sentence holding `Password:` is no question, a question asked
//! again is the user's, a stored password never goes to a moved host or
//! serial port before the user's yes (#93), and the password reaches
//! neither the terminal nor the session log.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, HostLogin, LoginPlaces, LoginWay, MemoryStore, ProfileAuth,
    ProfileError, Profiles,
};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    AgentApprovals, CloseReason, HostWay, LoginAnswered, OpenOptions, OutputOptions,
    ReconnectRefused, Reconnection, RemoteForwardApprovals, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, TerminalSize, X11Approvals, LOGIN_ANSWER_SETTLE,
};
use enodix_core::workspace::{HostId, Workspace};
use support::raw::RawDevice;
use support::serial::{VirtualDevice, VirtualSerialPorts};
use support::telnet::{
    EchoMode, TestTelnetServer, ENABLE_DENIED, ENABLE_SECRET, LOGIN_INCORRECT,
    TELNET_PRIVILEGED_PROMPT, TELNET_PROMPT, USERNAME_PROMPT,
};
use support::{known_hosts, next_state, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Long enough for a question to have been answered, had it been.
const UNANSWERED: Duration = Duration::from_millis(800);

/// A workspace made of `files`, a store for its profiles and the places
/// logins went to, both in memory, and a folder for session logs.
struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    places: LoginPlaces,
}

impl Lab {
    fn new(files: &[(&str, String)]) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("lab");
        for (path, text) in files {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        let lab = Self {
            temp,
            workspace,
            store: MemoryStore::new(),
            places: LoginPlaces::in_memory(),
        };
        lab.profile("lab", PASSWORD);
        lab
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace).with_places(self.places.clone())
    }

    fn profile(&self, name: &str, password: &str) {
        self.profile_with(
            name,
            ProfileAuth::Password {
                password: password.into(),
            },
            None,
        );
    }

    fn profile_with(&self, name: &str, auth: ProfileAuth, enable_secret: Option<&str>) {
        self.store
            .put(
                &self.workspace.credential_scope(),
                &CredentialProfile {
                    name: name.into(),
                    username: USERNAME.into(),
                    auth,
                    enable_secret: enable_secret.map(str::to_owned),
                },
            )
            .unwrap();
    }

    /// The profile `lab`: the device's login, and `enable_secret`.
    fn enabling_profile(&self, enable_secret: &str) {
        self.profile_with(
            "lab",
            ProfileAuth::Password {
                password: PASSWORD.into(),
            },
            Some(enable_secret),
        );
    }

    /// Changes a file outside the app, and reloads (as live reload does).
    fn rewrite(&mut self, path: &str, text: &str) {
        fs::write(self.workspace.root().join(path), text).unwrap();
        assert!(self.workspace.refresh().unwrap());
    }

    fn logs(&self) -> LogFolder {
        LogFolder::new(self.temp.path().join("logs"))
    }

    /// Opens the host `id` reached `way`, logged.
    fn open(&self, manager: &SessionManager, id: &str, way: HostWay) -> (SessionId, SessionEvents) {
        let id = HostId::new(id);
        let session = self.profiles().host_session(&id, way).unwrap();
        let options = OpenOptions {
            log: self.logs().host_log(&self.workspace, &id),
            ..OpenOptions::default()
        };
        manager.open_host(session, SIZE, options)
    }

    /// Every log written, as text.
    fn logged(&self) -> String {
        files_below(&self.temp.path().join("logs"))
            .iter()
            .map(|file| String::from_utf8_lossy(&fs::read(file).unwrap()).into_owned())
            .collect()
    }

    /// The raw logs written (#152).
    fn raw_logs(&self) -> Vec<PathBuf> {
        files_below(&self.temp.path().join("logs"))
            .into_iter()
            .filter(|file| file.extension().is_some_and(|extension| extension == "raw"))
            .collect()
    }
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return found;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
            // The record of the logs, not one of them (#154).
            continue;
        }
        if path.is_dir() {
            found.extend(files_below(&path));
        } else {
            found.push(path);
        }
    }
    found
}

fn telnet_host(port: u16, extra: &str) -> String {
    format!("address: 127.0.0.1\nport: {port}\nprotocol: telnet\ncredential_profile: lab\n{extra}")
}

fn serial_host(port: &str, extra: &str) -> String {
    format!(
        "address: 192.0.2.10\nprotocol: serial\nserial:\n  port: {port}\ncredential_profile: lab\n{extra}"
    )
}

const ANSWER: &str = "answer_login: true\n";

/// What a session showed until its output ended with `expected`, and the
/// login answers it reported meanwhile. Output is acknowledged.
async fn shown_until(events: &mut SessionEvents, expected: &[u8]) -> (Vec<u8>, Vec<LoginAnswered>) {
    let mut shown = Vec::new();
    let mut answered = Vec::new();
    let waited = tokio::time::timeout(WAIT, async {
        while !shown.ends_with(expected) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                Some(SessionEvent::LoginAnswered(login)) => answered.push(login),
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "timed out waiting for {:?}; shown {:?}",
        String::from_utf8_lossy(expected),
        String::from_utf8_lossy(&shown)
    );
    (shown, answered)
}

/// What a session shows over `wait`, which must hold no login answer.
async fn shown_for(events: &mut SessionEvents, wait: Duration) -> Vec<u8> {
    let mut shown = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                other => panic!("expected nothing but output, got {other:?}"),
            }
        }
    })
    .await;
    shown
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
}

async fn close(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.close(id).unwrap();
    loop {
        match events.next().await {
            Some(SessionEvent::State(SessionState::Closed(reason))) => {
                assert_eq!(reason, CloseReason::ClosedLocally);
                return;
            }
            Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
            Some(_) => {}
            None => panic!("the session went away"),
        }
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

fn login() -> (String, String) {
    (USERNAME.to_owned(), PASSWORD.to_owned())
}

#[tokio::test]
async fn a_telnet_login_is_answered_once_from_the_profile_and_the_password_is_never_shown() {
    for mode in [EchoMode::Remote, EchoMode::Line] {
        let server = TestTelnetServer::start_with(mode).await;
        let raw = format!("{ANSWER}log_raw: true\n");
        let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), &raw))]);
        let manager = support::manager();
        let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
        connected(&mut events).await;

        let (shown, answered) = shown_until(&mut events, TELNET_PROMPT).await;
        assert_eq!(server.logins(), vec![login()], "{mode:?}");
        // The username shows as if typed (the device's echo, or the
        // session's own in line mode); the password never.
        assert!(contains(&shown, USERNAME), "{mode:?}");
        assert!(!contains(&shown, PASSWORD), "{mode:?}");
        let said = |username, password| LoginAnswered {
            profile: "lab".into(),
            username,
            password,
            enable: false,
        };
        assert_eq!(
            answered,
            vec![said(true, false), said(true, true)],
            "{mode:?}"
        );

        // The device's prompt was seen: what follows is the user's.
        manager.write(id, b"term\r".to_vec()).unwrap();
        shown_until(&mut events, TELNET_PROMPT).await;
        close(&manager, id, &mut events).await;
        // Neither the log nor the raw log beside it holds the password.
        assert_eq!(lab.raw_logs().len(), 1, "{mode:?}");
        let logged = lab.logged();
        assert!(logged.contains(USERNAME), "{logged}");
        assert!(!logged.contains(PASSWORD), "{logged}");
    }
}

#[tokio::test]
async fn without_the_setting_the_questions_are_the_user_s() {
    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ""))]);
    let manager = support::manager();
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, USERNAME_PROMPT).await;
    shown_for(&mut events, UNANSWERED).await;
    assert!(server.logins().is_empty());
}

#[tokio::test]
async fn a_banner_with_password_in_a_sentence_sets_nothing_off() {
    // The lab's cEOS and CSR 1000v banners, awkward on purpose: lines
    // ending in "#" and ">", the word "Password:" inside sentences; and
    // lines cut right after "Password:" as a slow device writes them.
    let banner: &[&[u8]] = &[
        b"=================================================================\r\n\
          \x20 ENODIX LAB - ceos1 (Arista EOS) - authorised users only\r\n\
          \x20 Report problems in the lab channel #\r\n\
          \x20 Contact: Network Operations <noc@example.net>\r\n\
          \x20 The word Password:",
        b" in this banner is not a question.\r\n\
          =================================================================\r\n\
          ******************************************************************\r\n\
          \x20 Never type your Password:",
        b" into a chat window or a ticket.\r\nPassword:",
        b" changes are made in the portal.\r\nYour Password: does not expire in this lab.\r\n\
          Password:\r\n\
          ******************************************************************\r\n\r\n",
    ];
    for mode in [EchoMode::Remote, EchoMode::Line] {
        let server = TestTelnetServer::start_with_banner(mode, banner).await;
        let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ANSWER))]);
        let manager = support::manager();
        let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
        connected(&mut events).await;
        let (shown, _) = shown_until(&mut events, TELNET_PROMPT).await;
        // Answered only the device's own questions, each once.
        assert_eq!(server.logins(), vec![login()], "{mode:?}");
        assert!(!contains(&shown, PASSWORD), "{mode:?}");
    }
}

#[tokio::test]
async fn a_wrong_password_is_not_sent_again_and_the_user_takes_over() {
    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ANSWER))]);
    lab.profile("lab", "not the password");
    let manager = support::manager();
    let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;

    let refused = [LOGIN_INCORRECT, USERNAME_PROMPT].concat();
    let (_, answered) = shown_until(&mut events, &refused).await;
    assert_eq!(answered.len(), 2);
    // Asked again: nothing more is answered.
    let shown = shown_for(&mut events, UNANSWERED).await;
    assert!(
        !contains(&shown, USERNAME),
        "{:?}",
        String::from_utf8_lossy(&shown)
    );
    assert_eq!(
        server.logins(),
        vec![(USERNAME.to_owned(), "not the password".to_owned())]
    );

    // The user logs in by hand, undisturbed.
    manager
        .write(id, format!("{USERNAME}\r").into_bytes())
        .unwrap();
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    shown_until(&mut events, TELNET_PROMPT).await;
    assert_eq!(server.logins().len(), 2);
    assert_eq!(server.logins()[1], login());
}

#[tokio::test]
async fn a_stored_password_does_not_follow_a_moved_telnet_host() {
    let old = TestTelnetServer::start().await;
    let new = TestTelnetServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", telnet_host(old.port(), ANSWER))]);
    let manager = support::manager();
    let r1 = HostId::new("r1.yaml");

    // The first login is kept, as a telnet login: SSH's place is its own.
    let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, TELNET_PROMPT).await;
    close(&manager, id, &mut events).await;
    let scope = lab.workspace.credential_scope();
    assert!(lab.places.last(&scope, &r1).is_none());
    assert_eq!(
        lab.places
            .last_by(&scope, &r1, LoginWay::Telnet)
            .map(|place| place.port),
        Some(old.port())
    );

    // A pulled change points r1 at another device.
    lab.rewrite("r1.yaml", &telnet_host(new.port(), ANSWER));
    let expected = format!(
        "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
        old.port(),
        new.port()
    );
    let changes = match lab.profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => changes,
        other => panic!("expected the move to be said, got {other:?}"),
    };
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.changes[0].to_string(), expected);
    assert_eq!(changes.changes[0].way, LoginWay::Telnet);
    match lab.profiles().host_session(&r1, HostWay::Telnet) {
        Err(ProfileError::AddressChanged(refused)) => {
            assert!(refused.to_string().starts_with(&expected), "{refused}");
        }
        other => panic!("expected the move to be refused, got {other:?}"),
    }
    assert!(new.logins().is_empty());

    // Without answering, telnet sends no stored secret: nothing waits.
    lab.rewrite("r1.yaml", &telnet_host(new.port(), ""));
    assert_eq!(lab.profiles().login(&r1).unwrap(), HostLogin::Telnet);

    // With it again, the user's yes sends it there.
    lab.rewrite("r1.yaml", &telnet_host(new.port(), ANSWER));
    lab.profiles()
        .accept_address(&r1, &changes.changes)
        .unwrap();
    assert_eq!(lab.profiles().login(&r1).unwrap(), HostLogin::Telnet);
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, TELNET_PROMPT).await;
    assert_eq!(new.logins(), vec![login()]);
}

/// #343, case 3: a host only ever logged in to over SSH has no telnet
/// place, yet a change to telnet with its login answered is no first
/// login: the password would go in clear, so it waits for the yes, at
/// the same address as at a new one.
#[tokio::test]
async fn a_host_logged_in_to_over_ssh_asks_before_its_password_is_answered_over_telnet() {
    let device = TestTelnetServer::start().await;
    let mut lab = Lab::new(&[(
        "r1.yaml",
        "address: 127.0.0.1\ncredential_profile: lab\n".to_owned(),
    )]);
    let manager = support::manager();
    let r1 = HostId::new("r1.yaml");
    // The SSH login is kept where it went.
    lab.profiles().profile_target(&r1).unwrap();
    let scope = lab.workspace.credential_scope();
    assert!(lab.places.last(&scope, &r1).is_some());

    // A pulled change: telnet, the login answered, same address.
    lab.rewrite("r1.yaml", &telnet_host(device.port(), ANSWER));
    let expected = format!(
        "r1 was over SSH at 127.0.0.1 port 22 and is now over telnet at 127.0.0.1 port {}",
        device.port()
    );
    let changes = match lab.profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => changes,
        other => panic!("expected the change of way to be said, got {other:?}"),
    };
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.changes[0].to_string(), expected);
    assert_eq!(changes.changes[0].way, LoginWay::Telnet);
    assert_eq!(changes.changes[0].was_way, Some(LoginWay::Ssh));
    match lab.profiles().host_session(&r1, HostWay::Telnet) {
        Err(ProfileError::AddressChanged(refused)) => {
            assert!(refused.to_string().starts_with(&expected), "{refused}");
        }
        other => panic!("expected the change of way to be refused, got {other:?}"),
    }
    assert!(device.logins().is_empty());

    // The yes: answered over telnet from now on, and asked no more.
    lab.profiles()
        .accept_address(&r1, &changes.changes)
        .unwrap();
    assert_eq!(lab.profiles().login(&r1).unwrap(), HostLogin::Telnet);
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, TELNET_PROMPT).await;
    assert_eq!(device.logins(), vec![login()]);
}

/// #343, case 3 with another address: no telnet place to compare with,
/// the SSH one says where the login went.
#[test]
fn a_host_moved_to_telnet_at_a_new_address_asks_with_both_places() {
    let mut lab = Lab::new(&[(
        "r1.yaml",
        "address: 192.0.2.1\ncredential_profile: lab\nplatform: ios\nenter_enable: true\n"
            .to_owned(),
    )]);
    let r1 = HostId::new("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite(
        "r1.yaml",
        "address: 198.51.100.7\nprotocol: telnet\nanswer_login: true\ncredential_profile: lab\nplatform: ios\nenter_enable: true\n",
    );
    match lab.profiles().host_session(&r1, HostWay::Telnet) {
        Err(ProfileError::AddressChanged(refused)) => assert_eq!(
            refused.changes[0].to_string(),
            "r1 was over SSH at 192.0.2.1 port 22 and is now over telnet at 198.51.100.7 port 23"
        ),
        other => panic!("expected the change to be refused, got {other:?}"),
    }
}

/// #343, case 4: telnet over TLS on an explicit port turned off keeps
/// address and port, and still asks; the automatic reconnect stops; TLS
/// turned back on asks nothing.
#[test]
fn turning_telnet_tls_off_asks_whatever_the_port() {
    let tls = |on: bool| {
        format!(
            "address: 127.0.0.1\nport: 2992\nprotocol: telnet\ntelnet_tls: {on}\ncredential_profile: lab\n{ANSWER}"
        )
    };
    let mut lab = Lab::new(&[("r1.yaml", tls(true))]);
    let r1 = HostId::new("r1.yaml");
    let session = lab.profiles().host_session(&r1, HostWay::Telnet).unwrap();
    let origin = session.origin;
    let scope = lab.workspace.credential_scope();
    assert!(lab
        .places
        .last_by(&scope, &r1, LoginWay::Telnet)
        .is_some_and(|place| place.tls && place.port == 2992));

    lab.rewrite("r1.yaml", &tls(false));
    let expected = "r1 was 127.0.0.1 port 2992 over TLS and is now 127.0.0.1 port 2992 in clear";
    match lab.profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => assert_eq!(changes.changes[0].to_string(), expected),
        other => panic!("expected TLS turned off to be said, got {other:?}"),
    }
    assert!(matches!(
        lab.profiles().host_session(&r1, HostWay::Telnet),
        Err(ProfileError::AddressChanged(_))
    ));
    // The automatic reconnect after a live reload never goes on in clear.
    let refused = Reconnection::work_out_automatically(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    assert!(
        matches!(refused, ReconnectRefused::AddressChanged { .. }),
        "{refused:?}"
    );

    // Back to TLS: nothing to ask.
    lab.rewrite("r1.yaml", &tls(true));
    assert_eq!(lab.profiles().login(&r1).unwrap(), HostLogin::Telnet);
}

/// A telnet login kept in clear (or before #343) that turns TLS on is no
/// reason to ask: it is kept over TLS from then on.
#[test]
fn turning_telnet_tls_on_asks_nothing() {
    let host = |extra: &str| {
        format!(
            "address: 127.0.0.1\nport: 2992\nprotocol: telnet\ncredential_profile: lab\n{ANSWER}{extra}"
        )
    };
    let mut lab = Lab::new(&[("r1.yaml", host(""))]);
    let r1 = HostId::new("r1.yaml");
    lab.profiles().host_session(&r1, HostWay::Telnet).unwrap();
    lab.rewrite("r1.yaml", &host("telnet_tls: true\n"));
    assert_eq!(lab.profiles().login(&r1).unwrap(), HostLogin::Telnet);
    lab.profiles().host_session(&r1, HostWay::Telnet).unwrap();
    let scope = lab.workspace.credential_scope();
    assert!(lab
        .places
        .last_by(&scope, &r1, LoginWay::Telnet)
        .is_some_and(|place| place.tls));
}

fn serial_manager(ports: &VirtualSerialPorts) -> SessionManager {
    SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    )
}

/// The console's text as the device sends it after an answer.
async fn answered(device: &VirtualDevice, answer: &str) {
    let received = device
        .received_ending_with(format!("{answer}\r").as_bytes())
        .await;
    assert_eq!(received, format!("{answer}\r").into_bytes());
}

#[tokio::test]
async fn a_serial_console_login_is_answered_and_a_moved_port_waits() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let moved = ports.add("COM4", "USB Serial Port");
    let mut lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = lab.open(&manager, "sw1.yaml", HostWay::Serial);
    connected(&mut events).await;

    // The user wakes the console with Enter: that is no answer of theirs.
    manager.write(id, b"\r".to_vec()).unwrap();
    device.received_ending_with(b"\r").await;
    device
        .send(b"\r\n\r\nUser Access Verification\r\n\r\nUsername: ")
        .unwrap();
    answered(&device, USERNAME).await;
    device
        .send(format!("{USERNAME}\r\nPassword: ").as_bytes())
        .unwrap();
    answered(&device, PASSWORD).await;
    device.send(b"\r\nSwitch>").unwrap();
    let (shown, said) = shown_until(&mut events, b"Switch>").await;
    assert!(!contains(&shown, PASSWORD));
    assert_eq!(said.last().map(|login| login.password), Some(true));
    // After the prompt, a password question is the user's.
    device.send(b"\r\nPassword: ").unwrap();
    shown_until(&mut events, b"Password: ").await;
    shown_for(&mut events, UNANSWERED).await;
    close(&manager, id, &mut events).await;
    device.wait_until_closed().await;
    assert!(!lab.logged().contains(PASSWORD));

    // The host file now names another port: the stored password waits.
    lab.rewrite("sw1.yaml", &serial_host("COM4", ANSWER));
    let sw1 = HostId::new("sw1.yaml");
    match lab.profiles().host_session(&sw1, HostWay::Serial) {
        Err(ProfileError::AddressChanged(refused)) => assert!(
            refused
                .to_string()
                .starts_with("sw1 was the serial port COM3 and is now the serial port COM4"),
            "{refused}"
        ),
        other => panic!("expected the move to be refused, got {other:?}"),
    }
    assert!(matches!(
        lab.profiles().login(&sw1).unwrap(),
        HostLogin::Moved(_)
    ));
    assert!(!moved.is_open());
}

#[tokio::test]
async fn typing_before_the_question_leaves_the_login_to_the_user() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = lab.open(&manager, "sw1.yaml", HostWay::Serial);
    connected(&mut events).await;

    // A paste, a snippet or the multi-send group's line is typing too.
    manager.write(id, b"admin\r".to_vec()).unwrap();
    device.received_ending_with(b"admin\r").await;
    device.send(b"admin\r\nPassword: ").unwrap();
    shown_until(&mut events, b"Password: ").await;
    shown_for(&mut events, unanswered()).await;
    // Nothing more reached the device.
    nothing_sent(&manager, id, &device).await;
}

/// A file transfer writes to the device, so one started at a login question
/// leaves that login to the user, during it and after (#136).
#[tokio::test]
async fn a_transfer_started_at_a_question_leaves_the_login_to_the_user() {
    use enodix_core::session::{
        ModemProtocol, ReceiveLimits, TransferAction, TransferRequest, TransferTimeouts,
    };

    let folder = TempDir::new().unwrap();
    let to_nowhere = |name: &str| TransferRequest {
        protocol: ModemProtocol::Xmodem,
        action: TransferAction::Receive(folder.path().join(name)),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: ReceiveLimits::default(),
    };
    // Started at once, cancelled once an answer would have gone.
    let transfer = |manager: SessionManager, id, mut events: SessionEvents, name| {
        let request = to_nowhere(name);
        async move {
            manager.start_transfer(id, request).await.unwrap();
            let mut cancel_in = Some(unanswered());
            loop {
                let wait = cancel_in.unwrap_or(unanswered());
                match tokio::time::timeout(wait, events.next()).await {
                    Ok(Some(SessionEvent::LoginAnswered(login))) => panic!("answered {login:?}"),
                    Ok(Some(SessionEvent::Output(bytes))) => events.acknowledge(bytes.len()),
                    Ok(Some(_)) => {}
                    Ok(None) => panic!("the session ended"),
                    Err(_) if cancel_in.take().is_some() => manager.cancel_transfer(id).unwrap(),
                    Err(_) => return events,
                }
            }
        }
    };

    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = console(&lab, &manager, &device).await;
    device.send(b"\r\nUsername: ").unwrap();
    shown_until(&mut events, b"Username: ").await;
    let _events = transfer(manager.clone(), id, events, "serial").await;
    manager.write(id, b"!".to_vec()).unwrap();
    let received = device.received_ending_with(b"!").await;
    assert!(!contains(&received, USERNAME), "{received:?}");

    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ANSWER))]);
    let manager = support::manager();
    let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, USERNAME_PROMPT).await;
    let _events = transfer(manager.clone(), id, events, "telnet").await;
    assert!(server.logins().is_empty());
}

/// Opens `sw1.yaml` on its console and wakes it with Enter.
async fn console(
    lab: &Lab,
    manager: &SessionManager,
    device: &VirtualDevice,
) -> (SessionId, SessionEvents) {
    let (id, mut events) = lab.open(manager, "sw1.yaml", HostWay::Serial);
    connected(&mut events).await;
    manager.write(id, b"\r".to_vec()).unwrap();
    device.received_ending_with(b"\r").await;
    (id, events)
}

/// Asserts that nothing reached `device` since it last read.
async fn nothing_sent(manager: &SessionManager, id: SessionId, device: &VirtualDevice) {
    manager.write(id, b"!".to_vec()).unwrap();
    let received = device.received_ending_with(b"!").await;
    assert_eq!(String::from_utf8_lossy(&received), "!");
}

/// Long enough for a settled question to have been answered, had it been.
fn unanswered() -> Duration {
    UNANSWERED.max(LOGIN_ANSWER_SETTLE * 3)
}

#[tokio::test]
async fn a_console_left_at_a_password_question_gets_nothing() {
    // A console keeps its state: someone left it at `enable`, or at an
    // `ssh` to a third host. The Enter that wakes it shows that question.
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = console(&lab, &manager, &device).await;
    device.send(b"\r\nPassword: ").unwrap();
    shown_until(&mut events, b"Password: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
    // Nor is a username question after it answered: the watch is over.
    device.send(b"\r\n% Bad secrets\r\n\r\nUsername: ").unwrap();
    shown_until(&mut events, b"Username: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn a_slow_banner_line_with_password_in_it_is_no_question() {
    // The device stops longer than the settle right after "Password:" in
    // a sentence: that line is no question, however long the wait.
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = console(&lab, &manager, &device).await;
    device.send(b"\r\nNever type your Password:").unwrap();
    shown_until(&mut events, b"Password:").await;
    shown_for(&mut events, LOGIN_ANSWER_SETTLE * 2).await;
    device
        .send(b" into a chat window.\r\n\r\nUsername: ")
        .unwrap();
    answered(&device, USERNAME).await;
    device
        .send(format!("{USERNAME}\r\nPassword: ").as_bytes())
        .unwrap();
    answered(&device, PASSWORD).await;
    device.send(b"\r\nSwitch>").unwrap();
    shown_until(&mut events, b"Switch>").await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn a_multi_send_line_or_a_paste_leaves_the_login_to_the_user() {
    let ports = VirtualSerialPorts::new();
    let devices = [
        ports.add("COM3", "USB Serial Port"),
        ports.add("COM4", "USB Serial Port"),
        ports.add("COM5", "USB Serial Port"),
    ];
    let lab = Lab::new(&[
        ("sw1.yaml", serial_host("COM3", ANSWER)),
        ("sw2.yaml", serial_host("COM4", ANSWER)),
        ("sw3.yaml", serial_host("COM5", ANSWER)),
    ]);
    let manager = serial_manager(&ports);
    let mut opened = Vec::new();
    for host in ["sw1.yaml", "sw2.yaml", "sw3.yaml"] {
        let (id, mut events) = lab.open(&manager, host, HostWay::Serial);
        connected(&mut events).await;
        opened.push((id, events));
    }
    let ids: Vec<SessionId> = opened.iter().map(|(id, _)| *id).collect();

    // The multi-send group types a line into the first two.
    let fanout = manager.write_to_each(&ids[..2], b"admin\r");
    assert_eq!(fanout.written, ids[..2].to_vec());
    // A paste goes to the third, line by line.
    for line in enodix_core::paste::paste_lines("admin\rshow clock\r") {
        manager.input_room(ids[2]).await.unwrap();
        manager.write_to_sessions(&ids[2..], line.as_bytes());
    }
    devices[0].received_ending_with(b"admin\r").await;
    devices[1].received_ending_with(b"admin\r").await;
    devices[2].received_ending_with(b"show clock\r").await;

    for ((id, events), device) in opened.iter_mut().zip(&devices) {
        device.send(b"\r\nUsername: ").unwrap();
        shown_until(events, b"Username: ").await;
        shown_for(events, unanswered()).await;
        nothing_sent(&manager, *id, device).await;
    }
}

// Enable mode entered after the login (#131, `enter_enable`): the built-in
// `ios` platform gives the privilege command (`enable`) and its question.

const ENABLE: &str = "platform: ios\nanswer_login: true\nenter_enable: true\n";

#[tokio::test]
async fn a_telnet_session_enters_enable_mode_with_the_profile_s_secret_never_shown() {
    for mode in [EchoMode::Remote, EchoMode::Line] {
        let server = TestTelnetServer::start_with(mode).await;
        let lab = Lab::new(&[(
            "r1.yaml",
            telnet_host(server.port(), &format!("{ENABLE}log_raw: true\n")),
        )]);
        lab.enabling_profile(ENABLE_SECRET);
        let manager = support::manager();
        let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
        connected(&mut events).await;

        // Nothing typed: logged in, then privileged.
        let (shown, answered) = shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
        assert_eq!(server.logins(), vec![login()], "{mode:?}");
        assert_eq!(server.enables(), vec![ENABLE_SECRET.to_owned()], "{mode:?}");
        assert!(contains(&shown, "enable"), "{mode:?}");
        assert!(!contains(&shown, ENABLE_SECRET), "{mode:?}");
        assert!(!contains(&shown, PASSWORD), "{mode:?}");
        let last = answered.last().unwrap();
        assert!(last.password && last.enable, "{answered:?}");

        // Privileged mode reached: what follows is the user's.
        manager.write(id, b"term\r".to_vec()).unwrap();
        shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
        close(&manager, id, &mut events).await;
        assert_eq!(server.enables().len(), 1, "{mode:?}");
        // Neither the log nor the raw log beside it holds a secret.
        assert_eq!(lab.raw_logs().len(), 1, "{mode:?}");
        let logged = lab.logged();
        assert!(logged.contains("enable"), "{logged}");
        assert!(!logged.contains(ENABLE_SECRET), "{logged}");
        assert!(!logged.contains(PASSWORD), "{logged}");
    }
}

#[tokio::test]
async fn without_enter_enable_the_session_stays_at_the_user_mode_prompt() {
    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[(
        "r1.yaml",
        telnet_host(server.port(), "platform: ios\nanswer_login: true\n"),
    )]);
    lab.enabling_profile(ENABLE_SECRET);
    let manager = support::manager();
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    let (_, answered) = shown_until(&mut events, TELNET_PROMPT).await;
    assert!(answered.iter().all(|said| !said.enable));
    let shown = shown_for(&mut events, unanswered()).await;
    assert!(!contains(&shown, "enable"), "{shown:?}");
    assert!(server.enables().is_empty());
}

#[tokio::test]
async fn a_wrong_enable_secret_is_not_sent_again() {
    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ENABLE))]);
    lab.enabling_profile("not the enable secret");
    let manager = support::manager();
    let (id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;

    let refused = [ENABLE_DENIED, TELNET_PROMPT].concat();
    let (_, answered) = shown_until(&mut events, &refused).await;
    assert!(answered.last().unwrap().enable);
    // Back at the user-mode prompt: the command is not sent again.
    let shown = shown_for(&mut events, unanswered()).await;
    assert!(shown.is_empty(), "{:?}", String::from_utf8_lossy(&shown));
    assert_eq!(server.enables(), vec!["not the enable secret".to_owned()]);

    // The user enters it by hand, undisturbed.
    manager.write(id, b"enable\r".to_vec()).unwrap();
    shown_until(&mut events, b"Password: ").await;
    manager
        .write(id, format!("{ENABLE_SECRET}\r").into_bytes())
        .unwrap();
    shown_until(&mut events, TELNET_PRIVILEGED_PROMPT).await;
    assert_eq!(server.enables().len(), 2);
}

/// Opens `sw1.yaml` (enable mode entered) on its console, wakes it with
/// Enter and has the session answer the login: the console is at its
/// prompt's turn.
async fn console_logged_in(
    lab: &Lab,
    manager: &SessionManager,
    device: &VirtualDevice,
) -> (SessionId, SessionEvents) {
    let (id, events) = console(lab, manager, device).await;
    device.send(b"\r\nUsername: ").unwrap();
    answered(device, USERNAME).await;
    device
        .send(format!("{USERNAME}\r\nPassword: ").as_bytes())
        .unwrap();
    answered(device, PASSWORD).await;
    (id, events)
}

fn enabling_console(ports: &VirtualSerialPorts) -> (Lab, VirtualDevice) {
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ENABLE))]);
    lab.enabling_profile(ENABLE_SECRET);
    (lab, device)
}

#[tokio::test]
async fn a_serial_console_enters_enable_mode_after_the_login() {
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    device.send(b"\r\nSwitch>").unwrap();
    answered(&device, "enable").await;
    device.send(b"enable\r\nPassword: ").unwrap();
    answered(&device, ENABLE_SECRET).await;
    device.send(b"\r\nSwitch#").unwrap();
    let (shown, said) = shown_until(&mut events, b"Switch#").await;
    assert!(!contains(&shown, ENABLE_SECRET));
    assert_eq!(said.last().map(|login| login.enable), Some(true));
    // At the privileged prompt the watch is over: a question is the user's.
    device.send(b"\r\nSwitch#enable\r\nPassword: ").unwrap();
    shown_until(&mut events, b"Password: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
    close(&manager, id, &mut events).await;
    device.wait_until_closed().await;
    assert!(!lab.logged().contains(ENABLE_SECRET));
}

#[tokio::test]
async fn an_enable_question_not_right_after_the_command_gets_nothing() {
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    device.send(b"\r\nSwitch>").unwrap();
    answered(&device, "enable").await;
    // The device said something else first: the question is not the
    // command's.
    device
        .send(b"enable\r\n% Unknown command\r\nSwitch>ssh 10.9.9.9\r\nPassword: ")
        .unwrap();
    shown_until(&mut events, b"10.9.9.9\r\nPassword: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn a_password_question_before_the_enable_command_gets_nothing() {
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    // No prompt: a question again after the login.
    device.send(b"\r\n% Bad secrets\r\nPassword: ").unwrap();
    shown_until(&mut events, b"% Bad secrets\r\nPassword: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn no_enable_question_leaves_the_session_where_the_device_put_it() {
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    device.send(b"\r\nSwitch>").unwrap();
    answered(&device, "enable").await;
    // Privileged without a password: nothing more goes.
    device.send(b"enable\r\nSwitch#").unwrap();
    shown_until(&mut events, b"Switch#").await;
    device.send(b"\r\nPassword: ").unwrap();
    shown_until(&mut events, b"Password: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;

    // A login that lands privileged gets no command at all.
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    device.send(b"\r\nSwitch#").unwrap();
    shown_until(&mut events, b"Switch#").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn typing_after_the_login_leaves_enable_mode_to_the_user() {
    let ports = VirtualSerialPorts::new();
    let (lab, device) = enabling_console(&ports);
    let manager = serial_manager(&ports);
    let (id, mut events) = console_logged_in(&lab, &manager, &device).await;
    // Even Enter, once the password went.
    manager.write(id, b"\r".to_vec()).unwrap();
    device.received_ending_with(b"\r").await;
    device.send(b"\r\nSwitch>").unwrap();
    shown_until(&mut events, b"Switch>").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

#[tokio::test]
async fn a_stored_enable_secret_does_not_follow_a_moved_telnet_host() {
    // A profile that logs in with the agent stores no password: only its
    // enable secret makes the move matter, when the host enters enable mode.
    let old = TestTelnetServer::start().await;
    let new = TestTelnetServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", telnet_host(old.port(), ENABLE))]);
    lab.profile_with(
        "lab",
        ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        Some(ENABLE_SECRET),
    );
    let r1 = HostId::new("r1.yaml");
    // The first login is kept.
    lab.profiles().host_session(&r1, HostWay::Telnet).unwrap();

    lab.rewrite("r1.yaml", &telnet_host(new.port(), ENABLE));
    match lab.profiles().host_session(&r1, HostWay::Telnet) {
        Err(ProfileError::AddressChanged(_)) => {}
        other => panic!("expected the move to be refused, got {other:?}"),
    }
    // Without enable mode, the agent's login sends no stored secret.
    let answering = "platform: ios\nanswer_login: true\n";
    lab.rewrite("r1.yaml", &telnet_host(new.port(), answering));
    assert!(lab.profiles().host_session(&r1, HostWay::Telnet).is_ok());
}

/// What waits before the telnet session to `r1.yaml` is opened.
fn telnet_waits(lab: &Lab) -> Option<String> {
    match lab
        .profiles()
        .host_session(&HostId::new("r1.yaml"), HostWay::Telnet)
    {
        Ok(_) => None,
        Err(ProfileError::AddressChanged(changes)) => {
            // The yes to what was shown lets it go on.
            lab.profiles()
                .accept_address(&changes.host, &changes.changes)
                .unwrap();
            assert!(lab
                .profiles()
                .host_session(&changes.host, HostWay::Telnet)
                .is_ok());
            Some(changes.changes[0].to_string())
        }
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn enter_enable_turned_on_after_a_move_nobody_was_asked_about_waits() {
    let answering = "platform: ios\nanswer_login: true\n";
    let mut lab = Lab::new(&[("r1.yaml", telnet_host(2301, answering))]);
    lab.profile_with(
        "lab",
        ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        Some(ENABLE_SECRET),
    );
    assert_eq!(telnet_waits(&lab), None);
    // Where it was first: turning enable mode on asks nothing.
    lab.rewrite("r1.yaml", &telnet_host(2301, ENABLE));
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &telnet_host(2302, answering));
    assert_eq!(telnet_waits(&lab), None);
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &telnet_host(2302, ENABLE));
    assert_eq!(
        telnet_waits(&lab).as_deref(),
        Some("r1 at 127.0.0.1 port 2302 was not confirmed when it changed, as its login sent no secret then, and would now be sent one of the profile lab")
    );
}

/// A key's or an agent's login in between, at the same place, is no move:
/// the password chosen again in the app goes there without a question.
#[test]
fn another_profile_at_the_same_place_is_no_move() {
    let with = |profile: &str| {
        telnet_host(2301, ANSWER).replace("profile: lab", &format!("profile: {profile}"))
    };
    let mut lab = Lab::new(&[("r1.yaml", with("lab"))]);
    let agent = ProfileAuth::Agent {
        key: None,
        only_this_key: false,
    };
    lab.profile_with("agent", agent, None);
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &with("agent"));
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &with("lab"));
    let id = HostId::new("r1.yaml");
    lab.places
        .profile_chosen(&lab.workspace, &id, Some("agent"), "lab")
        .unwrap();
    assert_eq!(telnet_waits(&lab), None);
}

/// Another profile named outside the app, while its login sends nothing
/// secret, asks nothing then; the first secret of it does.
#[test]
fn a_profile_named_with_nobody_asked_waits_before_its_first_secret() {
    let with = |profile: &str, answering: &str| {
        telnet_host(2301, answering).replace("profile: lab", &format!("profile: {profile}"))
    };
    let answering = "platform: ios\nanswer_login: true\n";
    let mut lab = Lab::new(&[("r1.yaml", with("lab", answering))]);
    let agent = ProfileAuth::Agent {
        key: None,
        only_this_key: false,
    };
    lab.profile_with("core", agent, Some(ENABLE_SECRET));
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &with("core", answering));
    assert_eq!(telnet_waits(&lab), None);
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &with("core", ENABLE));
    assert_eq!(
        telnet_waits(&lab).as_deref(),
        Some("r1 at 127.0.0.1 port 2301 was not confirmed when it changed, as its login sent no secret then, and would now be sent one of the profile core")
    );
}

#[test]
fn a_telnet_login_waits_when_its_jump_hosts_change() {
    let jump = |address: &str| format!("address: {address}\ncredential_profile: key\n");
    let mut lab = Lab::new(&[
        ("r1.yaml", telnet_host(23, ANSWER)),
        ("j1.yaml", jump("10.0.0.1")),
        ("j2.yaml", jump("10.0.0.2")),
    ]);
    lab.profile_with(
        "key",
        ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        None,
    );
    let through = |jump: &str| telnet_host(23, &format!("{ANSWER}jump_host: {jump}\n"));
    assert_eq!(telnet_waits(&lab), None);
    lab.rewrite("r1.yaml", &through("j1.yaml"));
    assert_eq!(
        telnet_waits(&lab).as_deref(),
        Some("r1 was 127.0.0.1 port 23 directly and is now 127.0.0.1 port 23 through the jump host 10.0.0.1")
    );
    lab.rewrite("r1.yaml", &through("j2.yaml"));
    assert!(telnet_waits(&lab)
        .unwrap()
        .ends_with("the jump host 10.0.0.2"));
    // The jump host itself moves; its own login, by a key, does not wait.
    lab.rewrite("j2.yaml", &jump("10.0.0.3"));
    assert!(telnet_waits(&lab).unwrap().contains("10.0.0.3"));
    lab.rewrite("r1.yaml", &telnet_host(23, ANSWER));
    assert!(telnet_waits(&lab).unwrap().ends_with("port 23 directly"));
}

#[test]
fn a_new_telnet_host_says_how_its_login_would_go() {
    let mut lab = Lab::new(&[("r1.yaml", "address: 10.0.0.1\n".to_owned())]);
    assert!(lab.profiles().logins_waiting().unwrap().is_empty());
    lab.rewrite(
        "new.yaml",
        &telnet_host(23, &format!("{ANSWER}proxy: socks5://198.51.100.7:1080\n")),
    );
    let waiting = lab.profiles().logins_waiting().unwrap();
    let said: Vec<String> = waiting.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains(
            " port 23 over telnet in clear through the proxy socks5://198.51.100.7:1080 is new on this computer"
        ),
        "{said:?}"
    );
}

#[test]
fn a_telnet_place_kept_before_jump_hosts_were_recorded_asks_nothing_once() {
    let jump = |address: &str| format!("address: {address}\n");
    let mut lab = Lab::new(&[
        (
            "r1.yaml",
            telnet_host(23, &format!("{ANSWER}jump_host: j1.yaml\n")),
        ),
        ("j1.yaml", jump("10.0.0.1")),
    ]);
    let data = TempDir::new().unwrap();
    lab.places = LoginPlaces::in_data_folder(data.path());
    let file = data.path().join("login-places.json");
    let scope = lab.workspace.credential_scope();
    fs::write(
        &file,
        format!(
            r#"{{"noted": ["{scope}"], "hosts": [{{"workspace": "{scope}", "host": "r1.yaml",
            "way": "telnet", "address": "127.0.0.1", "port": 23, "profile": "lab"}}]}}"#
        ),
    )
    .unwrap();
    assert_eq!(telnet_waits(&lab), None);
    assert!(fs::read_to_string(&file).unwrap().contains("10.0.0.1"));
    lab.rewrite("j1.yaml", &jump("10.0.0.2"));
    assert!(telnet_waits(&lab).is_some());
}

#[tokio::test]
async fn without_an_enable_secret_no_enable_is_sent() {
    let server = TestTelnetServer::start().await;
    let lab = Lab::new(&[("r1.yaml", telnet_host(server.port(), ENABLE))]);
    // The profile `lab` has the login only.
    let manager = support::manager();
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    shown_until(&mut events, TELNET_PROMPT).await;
    let shown = shown_for(&mut events, unanswered()).await;
    assert!(!contains(&shown, "enable"), "{shown:?}");
    assert!(server.enables().is_empty());
}

#[tokio::test]
async fn an_anti_idle_tick_while_a_question_waits_sends_no_secret() {
    // A banner long enough that the password question waits to be
    // answered when the first anti-idle text (a space, after 1 s) goes.
    let piece: &[u8] = b"Authorised users only.\r\n";
    let banner = vec![piece; 13];
    let server = TestTelnetServer::start_with_banner(EchoMode::Remote, &banner).await;
    let lab = Lab::new(&[(
        "r1.yaml",
        telnet_host(
            server.port(),
            &format!("{ANSWER}anti_idle: 1\nanti_idle_send: \" \"\n"),
        ),
    )]);
    // The space is approved on this computer (#340).
    let approvals = enodix_core::approvals::Approvals::in_memory();
    approvals.approve_anti_idle_text(" ").unwrap();
    let manager = support::manager().with_approvals(approvals);
    let (_id, mut events) = lab.open(&manager, "r1.yaml", HostWay::Telnet);
    connected(&mut events).await;
    let mut shown = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(2500), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                Some(_) => {}
                None => return,
            }
        }
    })
    .await;
    // Whatever the device made of the space, the password never went.
    assert!(
        server
            .logins()
            .iter()
            .all(|(_, password)| password != PASSWORD),
        "{:?}",
        server.logins()
    );
    assert!(!contains(&shown, PASSWORD));
}

#[tokio::test]
async fn enter_at_the_password_question_cancels_its_answer() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[("sw1.yaml", serial_host("COM3", ANSWER))]);
    let manager = serial_manager(&ports);
    let (id, mut events) = console(&lab, &manager, &device).await;
    device.send(b"\r\nUsername: ").unwrap();
    answered(&device, USERNAME).await;
    device
        .send(format!("{USERNAME}\r\nPassword: ").as_bytes())
        .unwrap();
    shown_until(&mut events, format!("{USERNAME}\r\nPassword: ").as_bytes()).await;
    // The user presses Enter at the question before it is answered.
    manager.write(id, b"\r".to_vec()).unwrap();
    let received = device.received_ending_with(b"\r").await;
    assert_eq!(received, b"\r");
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

/// The workspace's definition taken back (#211): the tab's next connection,
/// reconnected as it was made or duplicated, answers no question of its
/// patterns and sends no command of it; the default questions still count.
#[tokio::test]
async fn a_definition_taken_back_answers_nothing_at_the_tab_s_next_connection() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[
        (
            "_platforms.yaml",
            "mine:\n  prompt: 'Switch[>#]'\n  username_prompt: 'Operator:'\n  privilege_command: enable\n  privilege_prompt: 'Password:'\n"
                .into(),
        ),
        (
            "sw1.yaml",
            serial_host(
                "COM3",
                "platform: mine\nanswer_login: true\nenter_enable: true\n",
            ),
        ),
    ]);
    lab.enabling_profile(ENABLE_SECRET);
    let approvals = Approvals::in_memory();
    let mine = lab.workspace.platform("mine").unwrap();
    approvals.approve_platform(mine).unwrap();
    let manager = serial_manager(&ports);
    let session = lab
        .profiles()
        .with_approvals(approvals.clone())
        .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
        .unwrap();
    let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    connected(&mut events).await;
    device.send(b"\r\nOperator: ").unwrap();
    answered(&device, USERNAME).await;

    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept.take_back_all().taken, 1);
    close(&manager, id, &mut events).await;
    device.wait_until_closed().await;

    let mut events = manager.reconnect(id, SIZE).unwrap();
    connected(&mut events).await;
    device.send(b"\r\nOperator: ").unwrap();
    shown_until(&mut events, b"Operator: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
    close(&manager, id, &mut events).await;
    device.wait_until_closed().await;

    let (copy, mut events) = manager.duplicate(id, SIZE).unwrap();
    connected(&mut events).await;
    device.send(b"\r\nOperator: ").unwrap();
    shown_until(&mut events, b"Operator: ").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, copy, &device).await;
    close(&manager, copy, &mut events).await;
    device.wait_until_closed().await;

    // The questions every host is known by are answered, as in a new tab;
    // the definition's `enable` is not sent.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    connected(&mut events).await;
    device.send(b"\r\nUsername: ").unwrap();
    answered(&device, USERNAME).await;
    device
        .send(format!("{USERNAME}\r\nPassword: ").as_bytes())
        .unwrap();
    answered(&device, PASSWORD).await;
    device.send(b"\r\nSwitch>").unwrap();
    shown_until(&mut events, b"Switch>").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

/// The definition a session's answers go by, one question of each kind of
/// its own.
const OWN_QUESTIONS: &str = "mine:
  prompt: 'Switch[>#]'
  username_prompt: 'Operator:'
  password_prompt: 'Word:'
  privilege_command: enable
  privilege_prompt: 'Key:'
";

/// The approval of a definition taken back while a session is open and its
/// device silent (#211): nothing more is answered in that session, whichever
/// of its questions comes next and however late.
#[tokio::test]
async fn a_definition_taken_back_answers_nothing_more_in_an_open_session() {
    // What the device asks, and what the session answers it with.
    let steps = [
        ("\r\nOperator: ", USERNAME),
        ("\r\nWord: ", PASSWORD),
        ("\r\nSwitch>", "enable"),
        ("enable\r\nKey: ", ENABLE_SECRET),
    ];
    for answered_before in 0..steps.len() {
        let ports = VirtualSerialPorts::new();
        let device = ports.add("COM3", "USB Serial Port");
        let host = "platform: mine\nanswer_login: true\nenter_enable: true\n";
        let lab = Lab::new(&[
            ("_platforms.yaml", OWN_QUESTIONS.into()),
            ("sw1.yaml", serial_host("COM3", host)),
        ]);
        lab.enabling_profile(ENABLE_SECRET);
        let approvals = Approvals::in_data_folder(&lab.temp.path().join("data"));
        approvals
            .approve_platform(lab.workspace.platform("mine").unwrap())
            .unwrap();
        let manager = serial_manager(&ports);
        let session = lab
            .profiles()
            .with_approvals(approvals.clone())
            .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
            .unwrap();
        let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
        connected(&mut events).await;
        for (question, answer) in &steps[..answered_before] {
            device.send(question.as_bytes()).unwrap();
            answered(&device, answer).await;
            shown_until(&mut events, question.as_bytes()).await;
        }

        let taken = KeptApprovals::in_data_folder(&lab.temp.path().join("data")).take_back_all();
        assert_eq!(taken.taken, 1);
        let (question, _) = steps[answered_before];
        device.send(question.as_bytes()).unwrap();
        shown_until(&mut events, question.as_bytes()).await;
        shown_for(&mut events, unanswered()).await;
        nothing_sent(&manager, id, &device).await;
        // The watch is over: a question every host is known by is the
        // user's now too.
        device.send(b"\r\nUsername: ").unwrap();
        shown_until(&mut events, b"Username: ").await;
        shown_for(&mut events, unanswered()).await;
        nothing_sent(&manager, id, &device).await;
        close(&manager, id, &mut events).await;
    }
}

/// The same over telnet.
#[tokio::test]
async fn a_definition_taken_back_answers_nothing_more_in_an_open_telnet_session() {
    let device = RawDevice::sending(vec![(
        Duration::from_millis(1500),
        b"\r\nOperator: ".to_vec(),
    )])
    .await;
    let host = "platform: mine\nanswer_login: true\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", OWN_QUESTIONS.into()),
        ("r1.yaml", telnet_host(device.port(), host)),
    ]);
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    let manager = support::manager();
    // Answered while it is approved; then not.
    for taken_back in [false, true] {
        let session = lab
            .profiles()
            .with_approvals(approvals.clone())
            .host_session(&HostId::new("r1.yaml"), HostWay::Telnet)
            .unwrap();
        let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
        connected(&mut events).await;
        if taken_back {
            assert_eq!(kept.take_back_all().taken, 1);
        }
        let before = device.received().len();
        shown_until(&mut events, b"Operator: ").await;
        tokio::time::sleep(unanswered()).await;
        let received = device.received().split_off(before);
        assert_eq!(contains(&received, USERNAME), !taken_back, "{received:?}");
        close(&manager, id, &mut events).await;
    }
}

/// Another copy of the app hangs while it saves an approval: a session goes
/// on, and still answers by a definition that is approved.
#[tokio::test]
async fn a_hung_save_of_approvals_does_not_keep_a_question_from_its_answer() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let lab = Lab::new(&[
        ("_platforms.yaml", OWN_QUESTIONS.into()),
        (
            "sw1.yaml",
            serial_host("COM3", "platform: mine\nanswer_login: true\n"),
        ),
    ]);
    let data = lab.temp.path().join("data");
    let approvals = Approvals::in_data_folder(&data);
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let manager = serial_manager(&ports);
    let session = lab
        .profiles()
        .with_approvals(approvals.clone())
        .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
        .unwrap();
    let (_id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    connected(&mut events).await;

    let hung = fs::File::options()
        .write(true)
        .open(data.join("approvals.json.lock"))
        .unwrap();
    hung.lock().unwrap();
    // This copy waits for it with a save of its own meanwhile.
    let saving = std::thread::spawn(move || approvals.approve_anti_idle_text("show clock"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asked = std::time::Instant::now();
    device.send(b"\r\nOperator: ").unwrap();
    answered(&device, USERNAME).await;
    let waited = asked.elapsed();
    assert!(waited < Duration::from_secs(1), "answered after {waited:?}");
    shown_until(&mut events, b"Operator: ").await;
    hung.unlock().unwrap();
    saving.join().unwrap().unwrap();
}

/// What keeps `approvals.json` from being read, until dropped: it holds
/// something else, or (on Windows) another program has it open and shares
/// it with nobody, as a backup or a virus scanner does.
enum Unreadable {
    Damaged(PathBuf, Vec<u8>),
    #[cfg(windows)]
    Held(#[allow(dead_code)] fs::File),
}

impl Unreadable {
    /// One of each kind there is here.
    fn kinds() -> Vec<fn(&Path) -> Self> {
        vec![
            |file| {
                let kept = fs::read(file).unwrap();
                fs::write(file, "{").unwrap();
                Self::Damaged(file.into(), kept)
            },
            #[cfg(windows)]
            |file| {
                use std::os::windows::fs::OpenOptionsExt;
                let held = fs::File::options().read(true).share_mode(0).open(file);
                Self::Held(held.unwrap())
            },
        ]
    }
}

impl Drop for Unreadable {
    fn drop(&mut self) {
        match self {
            Self::Damaged(file, kept) => fs::write(file, kept).unwrap(),
            #[cfg(windows)]
            Self::Held(_) => {}
        }
    }
}

/// A console that answers by an approved definition of the workspace's, its
/// approvals kept in the file given back.
async fn console_by_definition(
    lab: &Lab,
    manager: &SessionManager,
) -> (SessionId, SessionEvents, PathBuf) {
    let data = lab.temp.path().join("data");
    let approvals = Approvals::in_data_folder(&data);
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let id = HostId::new("sw1.yaml");
    let session = lab
        .profiles()
        .with_approvals(approvals)
        .host_session(&id, HostWay::Serial)
        .unwrap();
    let options = OpenOptions {
        log: lab.logs().host_log(&lab.workspace, &id),
        ..OpenOptions::default()
    };
    let (id, mut events) = manager.open_host(session, SIZE, options);
    connected(&mut events).await;
    (id, events, data.join("approvals.json"))
}

fn lab_by_definition() -> (VirtualSerialPorts, VirtualDevice, Lab) {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let host = "platform: mine\nanswer_login: true\nlog_actions: true\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", OWN_QUESTIONS.into()),
        ("sw1.yaml", serial_host("COM3", host)),
    ]);
    (ports, device, lab)
}

/// The approvals cannot be read for a moment as the device asks: that is
/// not an approval taken back. The question is answered once they can be,
/// not before; the same at the tab's next connection, made while they
/// cannot be read.
#[tokio::test]
async fn approvals_that_cannot_be_read_for_a_moment_only_delay_the_answer() {
    for unreadable in Unreadable::kinds() {
        let (ports, device, lab) = lab_by_definition();
        let manager = serial_manager(&ports);
        let (id, mut events, file) = console_by_definition(&lab, &manager).await;
        let held = unreadable(&file);
        device.send(b"\r\nOperator: ").unwrap();
        let shown = shown_for(&mut events, unanswered()).await;
        assert_eq!(String::from_utf8_lossy(&shown), "\r\nOperator: ");
        drop(held);
        answered(&device, USERNAME).await;
        device.send(b"\r\nWord: ").unwrap();
        answered(&device, PASSWORD).await;
        close(&manager, id, &mut events).await;
        device.wait_until_closed().await;

        let held = unreadable(&file);
        let mut events = manager.reconnect(id, SIZE).unwrap();
        connected(&mut events).await;
        device.send(b"\r\nOperator: ").unwrap();
        let shown = shown_for(&mut events, unanswered()).await;
        assert_eq!(String::from_utf8_lossy(&shown), "\r\nOperator: ");
        drop(held);
        answered(&device, USERNAME).await;
        close(&manager, id, &mut events).await;
    }
}

/// The same when the session is worked out while they cannot be read, as a
/// new tab is and a reconnect to a host of the open workspace.
#[tokio::test]
async fn approvals_that_cannot_be_read_as_a_session_is_worked_out_only_delay_the_answer() {
    for unreadable in Unreadable::kinds() {
        let (ports, device, lab) = lab_by_definition();
        let manager = serial_manager(&ports);
        let (id, mut events, file) = console_by_definition(&lab, &manager).await;
        close(&manager, id, &mut events).await;
        device.wait_until_closed().await;
        for new_tab in [false, true] {
            let held = unreadable(&file);
            let session = lab
                .profiles()
                .with_approvals(Approvals::in_data_folder(file.parent().unwrap()))
                .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
                .unwrap();
            let options = OpenOptions::default();
            let (id, mut events) = if new_tab {
                manager.open_host(session, SIZE, options)
            } else {
                let events = manager.reconnect_host(id, session, SIZE, options);
                (id, events.unwrap())
            };
            connected(&mut events).await;
            device.send(b"\r\nOperator: ").unwrap();
            let shown = shown_for(&mut events, unanswered()).await;
            assert_eq!(String::from_utf8_lossy(&shown), "\r\nOperator: ");
            drop(held);
            answered(&device, USERNAME).await;
            device.send(b"\r\nWord: ").unwrap();
            answered(&device, PASSWORD).await;
            close(&manager, id, &mut events).await;
            device.wait_until_closed().await;
        }
    }
}

/// The same when the definition's username question is too large for one
/// nobody approved, so that nothing knows the device's line for a question
/// meanwhile: it is answered once the approvals can be read, and the
/// session says why it was not if that lasts.
#[tokio::test]
async fn a_large_question_is_answered_once_the_approvals_can_be_read() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let definition = OWN_QUESTIONS.replace("Operator:", r"[\w.-]{1,40} operator:");
    let host = "platform: mine\nanswer_login: true\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", definition),
        ("sw1.yaml", serial_host("COM3", host)),
    ]);
    let manager = serial_manager(&ports);
    let (id, mut events, file) = console_by_definition(&lab, &manager).await;
    close(&manager, id, &mut events).await;
    device.wait_until_closed().await;
    for lasts in [false, true] {
        let held = Unreadable::kinds()[0](&file);
        let session = lab
            .profiles()
            .with_approvals(Approvals::in_data_folder(file.parent().unwrap()))
            .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
            .unwrap();
        let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
        connected(&mut events).await;
        // Enter at a line that is no question leaves the login to it.
        device.send(b"\r\nPress RETURN to get started").unwrap();
        shown_for(&mut events, unanswered()).await;
        manager.write(id, b"\r".to_vec()).unwrap();
        device.received_ending_with(b"\r").await;
        device.send(b"\r\nr1 operator: ").unwrap();
        if lasts {
            let (shown, answers) = shown_until(&mut events, b" ---\x1b[0m\r\n").await;
            let shown = String::from_utf8_lossy(&shown).into_owned();
            assert!(shown.contains("not answered"), "{shown}");
            assert!(answers.is_empty(), "{answers:?}");
            nothing_sent(&manager, id, &device).await;
            drop(held);
        } else {
            shown_for(&mut events, unanswered()).await;
            drop(held);
            answered(&device, USERNAME).await;
            device.send(b"\r\nWord: ").unwrap();
            answered(&device, PASSWORD).await;
        }
        close(&manager, id, &mut events).await;
        device.wait_until_closed().await;
    }
}

/// A telnet session with local echo hides what is typed at the definition's
/// own questions. One whose pattern is too large for a definition nobody
/// approved is left out only while the approvals cannot be read: once they
/// can be, it hides too, long after the login.
#[tokio::test]
async fn a_large_question_hides_what_is_typed_once_the_approvals_can_be_read() {
    let answers: [&[u8]; 3] = [b"\r\nSwitch> ", b"\r\nr1 token: ", b"\r\nSwitch# "];
    let device = RawDevice::answering(b"\r\nSwitch> ", &answers).await;
    let definition = OWN_QUESTIONS.replace("Key:", r"[\w.-]{1,16} token:");
    let host = "platform: mine\nanswer_login: true\nlocal_echo: on\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", definition),
        ("r1.yaml", telnet_host(device.port(), host)),
    ]);
    let data = lab.temp.path().join("data");
    let approvals = Approvals::in_data_folder(&data);
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let held = Unreadable::kinds()[0](&data.join("approvals.json"));
    let id = HostId::new("r1.yaml");
    let session = lab
        .profiles()
        .with_approvals(approvals)
        .host_session(&id, HostWay::Telnet)
        .unwrap();
    let options = OpenOptions {
        log: lab.logs().host_log(&lab.workspace, &id),
        ..OpenOptions::default()
    };
    let manager = support::manager();
    let (id, mut events) = manager.open_host(session, SIZE, options);
    connected(&mut events).await;
    // Typed at, the login is the user's: no question asks about the
    // approval any more.
    shown_until(&mut events, b"Switch> ").await;
    manager.write(id, b"show\r".to_vec()).unwrap();
    shown_until(&mut events, b"Switch> ").await;
    drop(held);
    // They are looked at again every second at least.
    shown_for(&mut events, Duration::from_secs(2)).await;
    manager.write(id, b"enable\r".to_vec()).unwrap();
    shown_until(&mut events, b"token: ").await;
    manager.write(id, b"k0815\r".to_vec()).unwrap();
    let (shown, _) = shown_until(&mut events, b"Switch# ").await;
    let shown = String::from_utf8_lossy(&shown).into_owned();
    assert!(!shown.contains("k0815"), "on screen: {shown:?}");
    assert!(contains(&device.received(), "k0815"), "sent to the device");
    close(&manager, id, &mut events).await;
    let logged = lab.logged();
    assert!(logged.contains("enable"), "{logged:?}");
    assert!(!logged.contains("k0815"), "in the log: {logged:?}");
}

/// Of a definition nobody approved, such a pattern stays left out for the
/// whole connection, whether the approvals could be read as it started or
/// only later: the usual questions, answered meanwhile, are no approval.
#[tokio::test]
async fn a_large_question_of_a_definition_never_approved_stays_left_out() {
    for unreadable in [Duration::ZERO, Duration::from_millis(1600)] {
        let answers: [&[u8]; 4] = [
            b"\r\nPassword: ",
            b"\r\nSwitch> ",
            b"\r\nr1 token: ",
            b"\r\nSwitch# ",
        ];
        let device = RawDevice::answering(b"\r\nUsername: ", &answers).await;
        let definition = OWN_QUESTIONS.replace("Key:", r"[\w.-]{1,16} token:");
        let host = "platform: mine\nanswer_login: true\nlocal_echo: on\n";
        let lab = Lab::new(&[
            ("_platforms.yaml", definition),
            ("r1.yaml", telnet_host(device.port(), host)),
        ]);
        let data = lab.temp.path().join("data");
        let approvals = Approvals::in_data_folder(&data);
        // The file is there, with something else in it.
        approvals.approve_anti_idle_text("show clock").unwrap();
        let held =
            (!unreadable.is_zero()).then(|| Unreadable::kinds()[0](&data.join("approvals.json")));
        let session = lab
            .profiles()
            .with_approvals(approvals)
            .host_session(&HostId::new("r1.yaml"), HostWay::Telnet)
            .unwrap();
        let manager = support::manager();
        let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
        connected(&mut events).await;
        shown_for(&mut events, unreadable).await;
        drop(held);
        // Both usual questions are answered from the profile.
        shown_until(&mut events, b"Switch> ").await;
        manager.write(id, b"enable\r".to_vec()).unwrap();
        shown_until(&mut events, b"token: ").await;
        manager.write(id, b"k0815\r".to_vec()).unwrap();
        let (shown, _) = shown_until(&mut events, b"Switch# ").await;
        let shown = String::from_utf8_lossy(&shown).into_owned();
        assert!(shown.contains("k0815"), "{unreadable:?}: {shown:?}");
        close(&manager, id, &mut events).await;
    }
}

/// A definition nobody approved, with the approvals unreadable as the
/// session is worked out: once they can be read, it is known not to be
/// approved, and the usual questions are answered as for any other, but no
/// command of the definition's is sent.
#[tokio::test]
async fn a_definition_found_not_approved_late_leaves_the_usual_questions_answered() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let definition = "mine:\n  prompt: 'Switch[>#]'\n  privilege_command: enable\n  \
                      privilege_prompt: 'Password:'\n";
    let host = "platform: mine\nanswer_login: true\nenter_enable: true\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", definition.into()),
        ("sw1.yaml", serial_host("COM3", host)),
    ]);
    lab.enabling_profile(ENABLE_SECRET);
    let approvals = Approvals::in_data_folder(&lab.temp.path().join("data"));
    approvals.approve_anti_idle_text("show clock").unwrap();
    let held = Unreadable::kinds()[0](&lab.temp.path().join("data").join("approvals.json"));
    let session = lab
        .profiles()
        .with_approvals(approvals)
        .host_session(&HostId::new("sw1.yaml"), HostWay::Serial)
        .unwrap();
    let manager = serial_manager(&ports);
    let (id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    connected(&mut events).await;
    device.send(b"\r\nUsername: ").unwrap();
    shown_for(&mut events, unanswered()).await;
    drop(held);
    answered(&device, USERNAME).await;
    device.send(b"\r\nPassword: ").unwrap();
    answered(&device, PASSWORD).await;
    device.send(b"\r\nSwitch>").unwrap();
    shown_until(&mut events, b"Switch>").await;
    shown_for(&mut events, unanswered()).await;
    nothing_sent(&manager, id, &device).await;
}

/// They cannot be read for longer: nothing is answered, then or later, and
/// the terminal and the log say why.
#[tokio::test]
async fn approvals_that_stay_unreadable_answer_nothing_and_the_session_says_why() {
    for unreadable in Unreadable::kinds() {
        let (ports, device, lab) = lab_by_definition();
        let manager = serial_manager(&ports);
        let (id, mut events, file) = console_by_definition(&lab, &manager).await;
        let held = unreadable(&file);
        device.send(b"\r\nOperator: ").unwrap();
        let (shown, answers) = shown_until(&mut events, b" ---\x1b[0m\r\n").await;
        let shown = String::from_utf8_lossy(&shown).into_owned();
        let why = "the approvals kept on this computer cannot be read";
        assert!(
            shown.contains("not answered") && shown.contains(why),
            "{shown}"
        );
        assert!(answers.is_empty(), "{answers:?}");
        drop(held);

        // The watch is over, as after any question it leaves to the user.
        device.send(b"\r\nOperator: ").unwrap();
        let shown = shown_for(&mut events, unanswered()).await;
        assert_eq!(String::from_utf8_lossy(&shown), "\r\nOperator: ");
        nothing_sent(&manager, id, &device).await;
        close(&manager, id, &mut events).await;
        let logged = lab.logged();
        assert_eq!(logged.matches(why).count(), 1, "{logged}");
    }
}

/// Typed at while they cannot be read, the question is the user's: nothing
/// is answered, and nothing said, once they can be or the wait is over.
#[tokio::test]
async fn typing_while_approvals_cannot_be_read_takes_the_login_over() {
    let (ports, device, lab) = lab_by_definition();
    let manager = serial_manager(&ports);
    let (id, mut events, file) = console_by_definition(&lab, &manager).await;
    let held = Unreadable::kinds()[0](&file);
    device.send(b"\r\nOperator: ").unwrap();
    shown_for(&mut events, unanswered()).await;
    manager.write(id, b"me".to_vec()).unwrap();
    device.received_ending_with(b"me").await;
    drop(held);
    let shown = shown_for(&mut events, Duration::from_secs(4)).await;
    assert_eq!(String::from_utf8_lossy(&shown), "");
    nothing_sent(&manager, id, &device).await;
}
