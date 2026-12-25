//! Raw TCP sessions (#133) against an in-process device that records the
//! bytes it receives: nothing is negotiated, bytes go both ways as they
//! are, what Enter sends and local echo follow the host's settings (for
//! telnet too), the session is unencrypted, and jobs and the Files tab
//! leave raw hosts alone.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, HostLogin, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    CloseReason, HostWay, LineOptions, ModemProtocol, OpenOptions, SessionEvent, SessionEvents,
    SessionId, SessionManager, SessionRecord, SessionState, SessionTarget, TerminalSize,
    TransferAction, TransferError, TransferRequest, TransferTimeouts, Transport,
};
use enodix_core::workspace::{Encoding, EnterSends, HostId, LocalEcho, Workspace};
use support::modem::{Ended, Faults, ModemDevice, Role, ACK, EOT, NAK, SUB};
use support::raw::{RawDevice, DO, ECHO, IAC, WILL};
use support::transfer_programs::awkward;
use support::{next_state, output_ending_with, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn line(enter_sends: EnterSends, local_echo: LocalEcho) -> LineOptions {
    LineOptions {
        enter_sends,
        local_echo,
    }
}

async fn open(manager: &SessionManager, target: SessionTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (id, events)
}

/// Waits until the device has received `bytes` in all.
async fn received(device: &RawDevice, bytes: &[u8]) {
    let wait = async {
        while device.received() != bytes {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(WAIT, wait).await.is_err() {
        panic!(
            "the device received {:?}, not {:?}",
            device.received(),
            bytes
        );
    }
}

/// A raw session to a device that sends `greeting`, with the line options
/// `options`; returns once the greeting has arrived.
async fn raw_session(
    greeting: &[u8],
    options: LineOptions,
) -> (RawDevice, SessionManager, SessionId, SessionEvents) {
    let device = RawDevice::sending(vec![(Duration::ZERO, greeting.to_vec())]).await;
    let mut target = device.telnet_target();
    target.line = options;
    let manager = support::manager();
    let (id, mut events) = open(&manager, SessionTarget::Raw(target)).await;
    output_ending_with(&mut events, greeting).await;
    (device, manager, id, events)
}

#[tokio::test]
async fn a_raw_session_carries_the_bytes_as_they_are_without_negotiating() {
    // What would be telnet commands and an escaped 0xFF reach the terminal
    // untouched, and the session answers none of it.
    let greeting = [IAC, WILL, ECHO, IAC, DO, 24, b'o', b'k', IAC, IAC, b'!'];
    let (device, manager, id, mut events) = raw_session(&greeting, LineOptions::default()).await;

    // A typed 0xFF is not doubled; nothing else goes out first.
    manager.write(id, vec![b'a', IAC, b'b']).unwrap();
    received(&device, &[b'a', IAC, b'b']).await;
    assert_eq!(
        manager.encrypted(id),
        Ok(false),
        "raw TCP sends everything in the clear"
    );

    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
}

/// A raw TCP port of a console server passes every byte (#136): nothing is
/// agreed and nothing doubled, so the modem peer reads the socket itself.
#[tokio::test]
async fn a_raw_session_carries_a_file_transfer_as_it_is() {
    let data = awkward(5000);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut target = RawDevice::sending(Vec::new()).await.telnet_target();
    target.port = listener.local_addr().unwrap().port();
    let back = Role::SendXmodem {
        data: data.clone(),
        large: true,
    };
    // The device answers only once a second transfer was refused: so small a
    // file can be over before that is asked for.
    let (refused, go) = std::sync::mpsc::channel();
    let peer = tokio::task::spawn_blocking(move || {
        let (socket, _) = listener.accept().unwrap();
        let again = socket.try_clone().unwrap();
        go.recv().unwrap();
        let took = ModemDevice::play(socket, Role::ReceiveXmodem, Faults::default());
        ModemDevice::play(again, back, Faults::default());
        took
    });

    let manager = support::manager();
    let (id, mut events) = open(&manager, SessionTarget::Raw(target)).await;
    let folder = tempfile::tempdir().unwrap();
    let (from, to) = (folder.path().join("a.bin"), folder.path().join("b.bin"));
    fs::write(&from, &data).unwrap();
    for action in [
        TransferAction::Send(vec![from]),
        TransferAction::Receive(to.clone()),
    ] {
        let request = TransferRequest {
            protocol: ModemProtocol::Xmodem1k,
            action,
            timeouts: TransferTimeouts::default(),
            resume: false,
            limits: enodix_core::session::ReceiveLimits::default(),
        };
        manager.start_transfer(id, request.clone()).await.unwrap();
        if let TransferAction::Send(_) = request.action {
            let second = manager.start_transfer(id, request).await;
            assert_eq!(second, Err(TransferError::Running));
            refused.send(()).unwrap();
        }
        let ended = tokio::time::timeout(WAIT * 2, async {
            loop {
                match events.next().await {
                    Some(enodix_core::session::SessionEvent::Transfer(status))
                        if status.state != enodix_core::session::TransferState::Waiting
                            && status.state != enodix_core::session::TransferState::Running =>
                    {
                        return status.state;
                    }
                    Some(enodix_core::session::SessionEvent::Output(bytes)) => {
                        events.acknowledge(bytes.len());
                    }
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        });
        assert_eq!(
            ended.await.unwrap(),
            enodix_core::session::TransferState::Done
        );
    }
    assert!(fs::read(&to).unwrap() == data, "the file changed");
    let took = tokio::time::timeout(WAIT, peer).await.unwrap().unwrap();
    let mut padded = data;
    padded.resize(5120, SUB);
    match took.ended {
        Ended::Done(files) => assert!(files[0].1 == padded, "the device's file changed"),
        other => panic!("the device's receive ended {other:?}"),
    }
}

/// Closed while the device is answering a block, the session reads on until
/// the device closes too: dropped at once, the connection would be reset, and
/// a device that throws away what it has not read would lose the cancel (#659).
#[tokio::test]
async fn closing_during_a_transfer_takes_what_the_device_still_says() {
    use std::io::{Read, Write};
    const ACK: u8 = 6;
    const CAN: u8 = 0x18;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut target = RawDevice::sending(Vec::new()).await.telnet_target();
    target.port = listener.local_addr().unwrap().port();
    let (started, block) = tokio::sync::oneshot::channel();
    let device = tokio::task::spawn_blocking(move || {
        let (mut line, _) = listener.accept().unwrap();
        line.set_nodelay(true).unwrap();
        // Asks for the file until the first block comes.
        line.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut buffer = [0; 4096];
        loop {
            line.write_all(b"C").unwrap();
            if line.read(&mut buffer).is_ok_and(|count| count > 0) {
                break;
            }
        }
        line.set_read_timeout(Some(WAIT)).unwrap();
        started.send(()).unwrap();
        // The cancel ends what the session sends.
        let mut last = Vec::new();
        loop {
            let count = line.read(&mut buffer).expect("the line is up");
            last.extend(&buffer[..count]);
            if count == 0 || last.windows(2).any(|pair| pair == [CAN, CAN]) {
                break;
            }
        }
        assert!(last.contains(&CAN), "no cancel");
        for _ in 0..4 {
            line.write_all(&[ACK])
                .expect("the connection was reset before the device was done");
            std::thread::sleep(Duration::from_millis(100));
        }
    });

    let manager = support::manager();
    let (id, _events) = open(&manager, SessionTarget::Raw(target)).await;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.bin");
    fs::write(&file, awkward(100_000)).unwrap();
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem1k,
        action: TransferAction::Send(vec![file]),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: enodix_core::session::ReceiveLimits::default(),
    };
    manager.start_transfer(id, request).await.unwrap();
    tokio::time::timeout(WAIT, block).await.unwrap().unwrap();
    manager.close(id).unwrap();
    tokio::time::timeout(WAIT, device).await.unwrap().unwrap();
}

#[tokio::test]
async fn nothing_is_sent_on_a_raw_connection_before_the_user_types() {
    let (device, _manager, _id, _events) =
        raw_session(b"console\r\n", LineOptions::default()).await;
    // Long enough for an opening negotiation to have gone, had there been one.
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert_eq!(device.received(), Vec::<u8>::new());
}

#[tokio::test]
async fn enter_sends_crlf_by_default_and_a_bare_cr_when_the_host_says_so() {
    let (device, manager, id, _events) = raw_session(b"> ", LineOptions::default()).await;
    manager.write(id, b"ls\r".to_vec()).unwrap();
    received(&device, b"ls\r\n").await;

    let (device, manager, id, _events) =
        raw_session(b"> ", line(EnterSends::Cr, LocalEcho::Auto)).await;
    manager.write(id, b"ls\r".to_vec()).unwrap();
    received(&device, b"ls\r").await;
    // Raw passes every byte but what Enter sends: a LF after a CR stays.
    manager.write(id, b"a\r\nb".to_vec()).unwrap();
    received(&device, b"ls\ra\r\nb").await;
}

#[tokio::test]
async fn a_raw_session_echoes_nothing_by_itself_and_everything_when_local_echo_is_on() {
    // The device echoes (a console does): the session adds nothing.
    let (device, manager, id, mut events) = raw_session(b"> ", LineOptions::default()).await;
    manager.write(id, b"ab".to_vec()).unwrap();
    received(&device, b"ab").await;
    manager.write(id, b"\r".to_vec()).unwrap();
    received(&device, b"ab\r\n").await;
    let silent = tokio::time::timeout(Duration::from_millis(300), events.next()).await;
    assert!(
        silent.is_err(),
        "the session echoed typed input: {silent:?}"
    );

    // A device that does not echo: local echo on shows what is typed, once.
    let (_device, manager, id, mut events) =
        raw_session(b"> ", line(EnterSends::Cr, LocalEcho::On)).await;
    manager.write(id, b"ab\r".to_vec()).unwrap();
    assert_eq!(output_ending_with(&mut events, b"ab\r\n").await, b"ab\r\n");
}

/// With local echo on (#357), what is typed while the device's last line
/// is a password question is not echoed, so it is neither on screen nor in
/// the log; once the device says more, typing shows again.
#[tokio::test]
async fn local_echo_shows_and_logs_nothing_typed_at_a_password_question() {
    for raw in [true, false] {
        let device = RawDevice::sending(vec![
            (Duration::ZERO, b"Username: admin\r\nPassword: ".to_vec()),
            (Duration::from_secs(2), b"\r\nr1> ".to_vec()),
        ])
        .await;
        let manager = support::manager();
        let logs = TempDir::new().unwrap();
        let mut target = device.telnet_target();
        target.line = line(EnterSends::Cr, LocalEcho::On);
        let target = if raw {
            SessionTarget::Raw(target)
        } else {
            SessionTarget::Telnet(target)
        };
        let (id, mut events) = manager.open_logged(
            target,
            SIZE,
            Some(LogFolder::new(logs.path()).quick_log("device")),
        );
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, b"Password: ").await;

        manager.write(id, b"hunter2\r".to_vec()).unwrap();
        let shown = output_ending_with(&mut events, b"r1> ").await;
        assert!(
            !shown.windows(7).any(|seen| seen == b"hunter2"),
            "the password was echoed: {:?}",
            String::from_utf8_lossy(&shown)
        );
        // Typed to the device all the same (telnet sends CR NUL for Enter).
        assert!(
            device
                .received()
                .windows(8)
                .any(|sent| sent == b"hunter2\r"),
            "raw: {raw}"
        );
        manager.write(id, b"show\r".to_vec()).unwrap();
        output_ending_with(&mut events, b"show\r\n").await;

        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
        let folder = LogFolder::new(logs.path()).quick_log("device").folder();
        let mut logged = String::new();
        for entry in fs::read_dir(folder).unwrap() {
            logged.push_str(&fs::read_to_string(entry.unwrap().path()).unwrap());
        }
        assert!(logged.contains("show"), "{logged}");
        assert!(
            !logged.contains("hunter2"),
            "the password was logged: {logged}"
        );
    }
}

// The passwords typed in these tests start with a letter: a log names the
// device's port, and one like 50815 would hold a password of digits.

/// The definition of [`own_questions`]: its password and privilege
/// questions hold none of the default words.
const OWN_QUESTIONS: &str = "mine:
  prompt: 'r1[>#]'
  password_prompt: 'PIN:'
  privilege_command: enable
  privilege_prompt: 'Token:'
";

/// Whether the user approved the definition of [`own_questions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Definition {
    Approved,
    NotApproved,
    /// Approved as the tab is made, and taken back before it connects.
    TakenBack,
    /// Approved, but the approvals cannot be read.
    Unreadable,
}

/// What a telnet session showed and logged, and what its device received.
struct Told {
    shown: String,
    logged: String,
    received: String,
}

impl Told {
    /// `secret` went to the device, and nowhere else.
    fn kept_out(&self, secret: &str, case: &str) {
        let Self {
            shown,
            logged,
            received,
        } = self;
        assert!(received.contains(secret), "{case}: not sent: {received:?}");
        assert!(!shown.contains(secret), "{case}: on screen: {shown:?}");
        assert!(!logged.contains(secret), "{case}: in the log: {logged:?}");
    }

    /// The `show` typed last, at no question, is seen and logged.
    fn shows_the_command(&self, case: &str) {
        let Self { shown, logged, .. } = self;
        assert!(shown.contains("show"), "{case}: on screen: {shown:?}");
        assert!(logged.contains("show"), "{case}: in the log: {logged:?}");
    }
}

/// A telnet session to `device` with local echo on and its login answered
/// from a profile that holds `password`, on a platform defined by
/// `definition` (`mine`). Each of `steps` is typed (nothing, if empty) and
/// the output then read up to what is given; `show` is typed at the end.
async fn own_questions(
    device: &RawDevice,
    definition: (&str, Definition),
    password: Option<&str>,
    steps: &[(&str, &str)],
) -> Told {
    own_questions_in(Encoding::Utf8, device, definition, password, steps).await
}

/// [`own_questions`] on a host whose device writes in `encoding`.
async fn own_questions_in(
    encoding: Encoding,
    device: &RawDevice,
    definition: (&str, Definition),
    password: Option<&str>,
    steps: &[(&str, &str)],
) -> Told {
    let tab = OwnTab::open(encoding, device.port(), definition, password).await;
    let (shown, logged) = tab.typing(steps).await;
    Told {
        shown,
        logged,
        received: String::from_utf8_lossy(&device.received()).into_owned(),
    }
}

/// The open session of [`own_questions`].
struct OwnTab {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
    shown: Vec<u8>,
    logs: std::path::PathBuf,
    _temp: TempDir,
}

impl OwnTab {
    async fn open(
        encoding: Encoding,
        port: u16,
        definition: (&str, Definition),
        password: Option<&str>,
    ) -> Self {
        let (definition, approved) = definition;
        let (temp, mut workspace) = workspace(&[
            ("_platforms.yaml", definition.into()),
            (
                "r1.yaml",
                format!(
                    "address: 127.0.0.1\nport: {}\nprotocol: telnet\nlocal_echo: on\n\
                 platform: mine\ncredential_profile: lab\nanswer_login: true\n",
                    port
                ),
            ),
        ]);
        workspace.ensure_id().unwrap();
        let store = MemoryStore::new();
        let profile = CredentialProfile {
            name: "lab".into(),
            username: "admin".into(),
            auth: match password {
                Some(password) => ProfileAuth::Password {
                    password: password.into(),
                },
                None => ProfileAuth::Agent {
                    key: None,
                    only_this_key: false,
                },
            },
            enable_secret: None,
        };
        store.put(&workspace.credential_scope(), &profile).unwrap();
        let data = temp.path().join("data");
        let approvals = Approvals::in_data_folder(&data);
        if approved != Definition::NotApproved {
            approvals
                .approve_platform(workspace.platform("mine").unwrap())
                .unwrap();
        }
        if approved == Definition::Unreadable {
            fs::write(data.join("approvals.json"), "{").unwrap();
        }
        let r1 = HostId::new("r1.yaml");
        let session = Profiles::new(&store, &workspace)
            .with_approvals(approvals)
            .host_session(&r1, HostWay::Telnet)
            .unwrap();
        if approved == Definition::TakenBack {
            let taken = KeptApprovals::in_data_folder(&data).take_back_all();
            assert_eq!(taken.taken, 1);
        }
        let logs = LogFolder::new(temp.path().join("logs"));
        let log = logs.host_log(&workspace, &r1).unwrap();
        let folder = log.folder();
        let options = OpenOptions {
            log: Some(log),
            encoding,
            ..OpenOptions::default()
        };
        let manager = support::manager();
        let (id, mut events) = manager.open_host(session, SIZE, options);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        Self {
            manager,
            id,
            events,
            shown: Vec::new(),
            logs: folder,
            _temp: temp,
        }
    }

    /// Types each of `steps`, then `show`, and closes: what was shown and
    /// logged.
    async fn typing(self, steps: &[(&str, &str)]) -> (String, String) {
        let Self {
            manager,
            id,
            mut events,
            mut shown,
            logs: folder,
            _temp,
        } = self;
        for (typed, until) in steps.iter().chain(&[("show\r", "\r\n")]) {
            if !typed.is_empty() {
                manager.write(id, typed.as_bytes().to_vec()).unwrap();
            }
            let from = shown.len();
            let read = async {
                while !shown[from..].ends_with(until.as_bytes()) {
                    match events.next().await {
                        Some(SessionEvent::Output(bytes)) => {
                            events.acknowledge(bytes.len());
                            shown.extend_from_slice(&bytes);
                        }
                        Some(SessionEvent::LoginAnswered(_)) => {}
                        other => panic!("expected output, got {other:?}"),
                    }
                }
            };
            let read = tokio::time::timeout(WAIT, read).await;
            assert!(read.is_ok(), "no {until:?} after typing {typed:?}");
        }
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}

        let mut logged = String::new();
        for entry in fs::read_dir(folder).unwrap() {
            logged.push_str(&fs::read_to_string(entry.unwrap().path()).unwrap());
        }
        (String::from_utf8_lossy(&shown).into_owned(), logged)
    }
}

/// The same at the password and privilege questions of the host's own
/// platform (#456), which hold none of the default words: what the user
/// types at them after the login was answered is not shown nor logged.
#[tokio::test]
async fn local_echo_hides_what_is_typed_at_the_platforms_own_questions() {
    // Logged in already: the login watch ends at the prompt.
    let device = RawDevice::answering(
        b"\r\nr1> ",
        &[b"\r\nPIN: ", b"\r\nr1> \r\nToken: ", b"\r\nr1# "],
    )
    .await;
    let steps = [
        ("", "r1> "),
        ("\r", "PIN: "),
        ("k4711\r", "Token: "),
        ("k0815\r", "r1# "),
    ];
    let approved = (OWN_QUESTIONS, Definition::Approved);
    let told = own_questions(&device, approved, Some("stored"), &steps).await;
    told.kept_out("k4711", "password");
    told.kept_out("k0815", "privilege");
    told.shows_the_command("privilege");
}

/// The same when the device ends no line of its own after Enter, as one
/// that leaves the echo to the client may do: its question then stands on
/// the line of what it wrote before.
#[tokio::test]
async fn local_echo_hides_what_is_typed_at_a_question_after_an_enter_the_device_does_not_show() {
    struct Case {
        name: &'static str,
        password: Option<&'static str>,
        greeting: &'static [u8],
        answers: &'static [&'static [u8]],
        steps: &'static [(&'static str, &'static str)],
    }
    let cases = [
        Case {
            name: "the user's command",
            password: Some("stored"),
            greeting: b"r1> ",
            answers: &[b"Token: ", b"\r\nr1# "],
            steps: &[("", "r1> "), ("enable\r", "Token: "), ("k0815\r", "r1# ")],
        },
        Case {
            // The profile has no password: the PIN is the user's to type.
            name: "the login watch's username",
            password: None,
            greeting: b"Username: ",
            answers: &[b"PIN: ", b"\r\nr1> "],
            steps: &[("", "PIN: "), ("k0815\r", "r1> ")],
        },
        Case {
            name: "an empty Enter at the question",
            password: Some("stored"),
            greeting: b"r1> ",
            answers: &[b"Token: ", b"", b"\r\nr1# "],
            steps: &[
                ("", "r1> "),
                ("enable\r", "Token: "),
                ("\r", "\r\n"),
                ("k0815\r", "r1# "),
            ],
        },
        Case {
            name: "asked again on the same line",
            password: Some("stored"),
            greeting: b"r1> ",
            answers: &[b"Token: ", b"Token: ", b"r1# "],
            steps: &[
                ("", "r1> "),
                ("enable\r", "Token: "),
                ("k0815\r", "Token: "),
                ("k0815\r", "r1# "),
            ],
        },
        Case {
            // Both Enters went before the device had answered the first.
            name: "typed ahead",
            password: Some("stored"),
            greeting: b"r1> ",
            answers: &[b"\r\nflash:\r\nr1> ", b"Token: ", b"\r\nr1# "],
            steps: &[
                ("", "r1> "),
                ("dir\renable\r", "Token: "),
                ("k0815\r", "r1# "),
            ],
        },
        Case {
            name: "asked again after a refusal on the same line",
            password: Some("stored"),
            greeting: b"r1> ",
            answers: &[b"Token: ", b"Bad token. Token: ", b"\r\nr1# "],
            steps: &[
                ("", "r1> "),
                ("enable\r", "Token: "),
                ("k0815\r", "Bad token. Token: "),
                ("k0815\r", "r1# "),
            ],
        },
    ];
    for case in cases {
        let device = RawDevice::answering(case.greeting, case.answers).await;
        let approved = (OWN_QUESTIONS, Definition::Approved);
        let told = own_questions(&device, approved, case.password, case.steps).await;
        told.kept_out("k0815", case.name);
        told.shows_the_command(case.name);
    }

    // The same with a pattern that asks for the start of the line, or for
    // the blank after the question, or that has a part that may be left out.
    for question in [
        r"(?i)^token:\s*$",
        "^PIN:|^Token:",
        "Token: $",
        r"^(?:[\w-]+)? ?Token:",
    ] {
        let definition = OWN_QUESTIONS.replace("'Token:'", &format!("'{question}'"));
        for approved in [Definition::Approved, Definition::NotApproved] {
            let device =
                RawDevice::answering(b"r1> ", &[b"Token: ", b"Bad token. Token: ", b"\r\nr1# "])
                    .await;
            let steps = [
                ("", "r1> "),
                ("enable\r", "Token: "),
                ("k0815\r", "Bad token. Token: "),
                ("k0815\r", "r1# "),
            ];
            let definition = (definition.as_str(), approved);
            let told = own_questions(&device, definition, Some("stored"), &steps).await;
            told.kept_out("k0815", question);
            told.shows_the_command(question);
        }
    }
}

/// The same at a question with a letter outside ASCII, on a host that
/// writes another encoding than UTF-8, approved or not.
#[tokio::test]
async fn local_echo_hides_what_is_typed_at_a_question_in_the_hosts_encoding() {
    let definition = OWN_QUESTIONS.replace("PIN:", "Contraseña:");
    for (encoding, asks) in [
        (Encoding::Iso8859_1, b"\r\nContrase\xf1a: "),
        (Encoding::Windows1252, b"\r\nContrase\xf1a: "),
        (Encoding::Cp437, b"\r\nContrase\xa4a: "),
    ] {
        for approved in [Definition::Approved, Definition::NotApproved] {
            let device = RawDevice::answering(b"r1> ", &[asks, b"\r\nr1> "]).await;
            let steps = [("", "r1> "), ("\r", "Contraseña: "), ("k0815\r", "r1> ")];
            let definition = (definition.as_str(), approved);
            let told =
                own_questions_in(encoding, &device, definition, Some("stored"), &steps).await;
            let case = format!("{encoding:?}, {approved:?}");
            told.kept_out("k0815", &case);
            told.shows_the_command(&case);
        }
    }
}

/// The same at a question that comes with the last byte of a file transfer
/// (#136): what the device says after it is read in the host's encoding too.
#[tokio::test]
async fn local_echo_hides_what_is_typed_at_a_question_right_after_a_file_transfer() {
    use std::io::{Read, Write};
    const DONE: &str = "Contraseña: ";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let device = tokio::task::spawn_blocking(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut all = Vec::new();
        let mut until = |socket: &mut std::net::TcpStream, end: &[u8]| {
            let mut heard = Vec::new();
            while !heard.windows(end.len()).any(|bytes| bytes == end) {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                heard.push(byte[0]);
            }
            all.extend_from_slice(&heard);
        };
        const BINARY: u8 = 0;
        const SUPPRESS_GO_AHEAD: u8 = 3;
        socket.write_all(&[IAC, WILL, SUPPRESS_GO_AHEAD]).unwrap();
        socket.write_all(b"\r\nr1> ").unwrap();
        until(&mut socket, &[IAC, WILL, BINARY]);
        socket
            .write_all(&[IAC, WILL, BINARY, IAC, DO, BINARY])
            .unwrap();
        // Its first word is the transfer's only once that runs.
        std::thread::sleep(Duration::from_millis(300));
        socket.write_all(&[NAK]).unwrap();
        // One block of XMODEM with a checksum, and the end.
        until(&mut socket, &[SUB; 100]);
        std::thread::sleep(Duration::from_millis(100));
        socket.write_all(&[ACK]).unwrap();
        until(&mut socket, &[EOT]);
        socket
            .write_all(&[&[ACK][..], b"\r\nContrase\xf1a: "].concat())
            .unwrap();
        until(&mut socket, b"k0815\r\n");
        socket.write_all(b"\r\nr1> ").unwrap();
        until(&mut socket, b"show\r\n");
        // Open until the session closes it.
        let _ = socket.read_to_end(&mut all);
        String::from_utf8_lossy(&all).into_owned()
    });
    let definition = OWN_QUESTIONS.replace("PIN:", "Contraseña:");
    let definition = (definition.as_str(), Definition::Approved);
    let mut tab = OwnTab::open(Encoding::Iso8859_1, port, definition, Some("stored")).await;
    let greeting = output_ending_with(&mut tab.events, b"r1> ").await;
    tab.shown.extend(greeting);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    fs::write(&file, "aaaaaaaaaa").unwrap();
    let request = TransferRequest {
        protocol: ModemProtocol::Xmodem,
        action: TransferAction::Send(vec![file]),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits: enodix_core::session::ReceiveLimits::default(),
    };
    tab.manager.start_transfer(tab.id, request).await.unwrap();
    tokio::time::timeout(WAIT, async {
        while !tab.shown.ends_with(DONE.as_bytes()) {
            let event = tab.events.next().await.expect("the session goes on");
            if let SessionEvent::Output(bytes) = event {
                tab.events.acknowledge(bytes.len());
                tab.shown.extend(bytes);
            }
        }
    })
    .await
    .expect("the question after the transfer");
    let (shown, logged) = tab.typing(&[("k0815\r", "r1> ")]).await;
    let received = tokio::time::timeout(WAIT, device).await.unwrap().unwrap();
    let told = Told {
        shown,
        logged,
        received,
    };
    told.kept_out("k0815", "after a transfer");
    told.shows_the_command("after a transfer");
}

/// A definition from the workspace that nobody approved on this computer
/// only hides what is typed at its questions: it answers and sends nothing,
/// and one that hides everything still leaves the typing to reach the
/// device.
#[tokio::test]
async fn an_unapproved_definition_hides_what_is_typed_and_sends_nothing() {
    // The usual username question is answered, as for any definition; the
    // definition's own two are left to the user. The same once its approval
    // was taken back (#211).
    for unapproved in [Definition::NotApproved, Definition::TakenBack] {
        let device = RawDevice::answering(
            b"Username: ",
            &[b"\r\nPIN: ", b"\r\nr1> ", b"Token: ", b"\r\nr1# "],
        )
        .await;
        let steps = [
            ("", "PIN: "),
            ("k4711\r", "r1> "),
            ("enable\r", "Token: "),
            ("k0815\r", "r1# "),
        ];
        let definition = (OWN_QUESTIONS, unapproved);
        let told = own_questions(&device, definition, Some("stored"), &steps).await;
        told.kept_out("k4711", "password");
        told.kept_out("k0815", "privilege");
        told.shows_the_command("privilege");
        assert!(told.received.contains("admin"), "{:?}", told.received);
        assert!(!told.received.contains("stored"), "{:?}", told.received);
    }

    // And while it cannot be told whether it is approved.
    let device = RawDevice::answering(
        b"\r\nr1> ",
        &[b"\r\nPIN: ", b"\r\nr1> \r\nToken: ", b"\r\nr1# "],
    )
    .await;
    let steps = [
        ("", "r1> "),
        ("\r", "PIN: "),
        ("k4711\r", "Token: "),
        ("k0815\r", "r1# "),
    ];
    let unreadable = (OWN_QUESTIONS, Definition::Unreadable);
    let told = own_questions(&device, unreadable, Some("stored"), &steps).await;
    told.kept_out("k4711", "unreadable, password");
    told.kept_out("k0815", "unreadable, privilege");
    told.shows_the_command("unreadable");
    assert!(!told.received.contains("stored"), "{:?}", told.received);

    let hiding_all = OWN_QUESTIONS.replace("PIN:", ".*");
    let device = RawDevice::answering(b"r1> ", &[b"\r\nr1# "]).await;
    let steps = [("", "r1> "), ("k0815\r", "r1# ")];
    let unapproved = (hiding_all.as_str(), Definition::NotApproved);
    let told = own_questions(&device, unapproved, Some("stored"), &steps).await;
    told.kept_out("k0815", "everything");
    assert!(!told.received.contains("stored"), "{:?}", told.received);
}

#[tokio::test]
async fn local_echo_applies_to_telnet_too() {
    // Telnet echoes typed input while the device has not offered to echo;
    // `off` stops it, for a device that echoes without saying so.
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let manager = support::manager();
    let mut target = device.telnet_target();
    target.line = line(EnterSends::Crlf, LocalEcho::Off);
    let (id, mut events) = open(&manager, SessionTarget::Telnet(target)).await;
    output_ending_with(&mut events, b"> ").await;
    manager.write(id, b"ab".to_vec()).unwrap();
    let silent = tokio::time::timeout(Duration::from_millis(300), events.next()).await;
    assert!(silent.is_err(), "echoed with local echo off: {silent:?}");

    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let target = device.telnet_target();
    let (id, mut events) = open(&manager, SessionTarget::Telnet(target)).await;
    output_ending_with(&mut events, b"> ").await;
    manager.write(id, b"ab".to_vec()).unwrap();
    assert_eq!(output_ending_with(&mut events, b"ab").await, b"ab");
}

#[tokio::test]
async fn enter_sends_applies_to_telnet_too() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]).await;
    let manager = support::manager();
    let mut target = device.telnet_target();
    target.line = line(EnterSends::Cr, LocalEcho::Auto);
    let (id, mut events) = open(&manager, SessionTarget::Telnet(target)).await;
    output_ending_with(&mut events, b"> ").await;

    manager.write(id, b"x\r".to_vec()).unwrap();
    let wait = async {
        while !device.received().ends_with(b"x\r\0") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(WAIT, wait).await.unwrap();
    assert!(!device.received().windows(2).any(|pair| pair == b"\r\n"));
}

#[tokio::test]
async fn a_raw_session_closes_when_the_device_does() {
    let device = RawDevice::sending_then_closing(vec![(Duration::ZERO, b"bye\r\n".to_vec())]).await;
    let manager = support::manager();
    let (_id, mut events) = open(&manager, SessionTarget::Raw(device.telnet_target())).await;

    output_ending_with(&mut events, b"bye\r\n").await;
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::RemoteExited { exit_status: None })
    );
}

#[tokio::test]
async fn a_raw_session_has_no_break() {
    let (_device, manager, id, _events) = raw_session(b"> ", LineOptions::default()).await;

    assert!(manager.send_break(id).is_err());
}

/// A workspace made of `files` (relative path, text).
fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("raw");
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

#[test]
fn a_raw_host_connects_by_its_port_with_the_line_options_it_inherits() {
    let (_temp, workspace) = workspace(&[
        (
            "Consoles/_folder.yaml",
            "protocol: raw\nenter_sends: cr\nlocal_echo: on\n".into(),
        ),
        (
            "Consoles/port1.yaml",
            "address: 10.0.0.2\nport: 7001\n".into(),
        ),
        (
            "Consoles/port2.yaml",
            "address: 10.0.0.2\nport: 7002\nlocal_echo: off\n".into(),
        ),
        ("Consoles/noport.yaml", "address: 10.0.0.2\n".into()),
        ("router.yaml", "address: 10.0.0.1\n".into()),
        (
            "plain.yaml",
            "address: 10.0.0.3\nport: 7003\nprotocol: raw\n".into(),
        ),
    ]);
    let store = MemoryStore::new();
    let profiles = Profiles::new(&store, &workspace);
    // With nothing set, raw sends a bare CR and telnet CR LF.
    let plain = HostId::new("plain.yaml");
    assert_eq!(
        profiles.raw_target(&plain).unwrap().line.enter_sends,
        EnterSends::Cr
    );
    assert_eq!(
        profiles.telnet_target(&plain).unwrap().line.enter_sends,
        EnterSends::Crlf
    );
    let port1 = HostId::new("Consoles/port1.yaml");

    assert_eq!(profiles.login(&port1).unwrap(), HostLogin::Raw);
    let session = profiles.host_session(&port1, HostWay::Raw).unwrap();
    let SessionTarget::Raw(target) = &session.target else {
        panic!("not a raw target: {:?}", session.target);
    };
    assert_eq!((target.host.as_str(), target.port), ("10.0.0.2", 7001));
    assert_eq!(target.line, line(EnterSends::Cr, LocalEcho::On));
    assert_eq!(session.target.transport(), Transport::Raw);
    assert!(!session.target.encrypted());

    // Its own setting overrides the folder's.
    let port2 = profiles
        .raw_target(&HostId::new("Consoles/port2.yaml"))
        .unwrap();
    assert_eq!(port2.line, line(EnterSends::Cr, LocalEcho::Off));

    // There is no default port.
    assert!(profiles
        .raw_target(&HostId::new("Consoles/noport.yaml"))
        .is_err());
    // A host of another protocol has the defaults.
    let router = HostId::new("router.yaml");
    assert_eq!(
        profiles.telnet_target(&router).unwrap().line,
        LineOptions::default()
    );
    assert_eq!(profiles.login(&router).unwrap(), HostLogin::Prompt);
}

#[tokio::test]
async fn a_raw_host_opens_a_raw_session_without_answering_anything() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"Username: ".to_vec())]).await;
    let (_temp, workspace) = workspace(&[(
        "port.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: raw\nanswer_login: true\ncredential_profile: noc\n",
            device.port()
        ),
    )]);
    let store = MemoryStore::new();
    let profiles = Profiles::new(&store, &workspace);
    let session = profiles
        .host_session(&HostId::new("port.yaml"), HostWay::Raw)
        .unwrap();
    let manager = support::manager();

    let (_id, mut events) = manager.open_host(session, SIZE, Default::default());
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, b"Username: ").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;

    assert_eq!(device.received(), Vec::<u8>::new());
}

#[test]
fn files_and_forwards_refuse_a_raw_host() {
    let (_temp, workspace) = workspace(&[
        (
            "port.yaml",
            "address: 10.0.0.2\nport: 7001\nprotocol: raw\n".into(),
        ),
        ("router.yaml", "address: 10.0.0.1\n".into()),
        (
            "switch.yaml",
            "address: 10.0.0.3\nprotocol: telnet\n".into(),
        ),
    ]);
    let store = MemoryStore::new();
    let profiles = Profiles::new(&store, &workspace);

    let refused = profiles
        .files_refusal(&HostId::new("port.yaml"))
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "port.yaml is reached over raw TCP, and files go over SSH: a raw port does not speak SFTP or SCP"
    );
    assert!(profiles.files_refusal(&HostId::new("router.yaml")).is_ok());
    // Neither does it carry port forwards (#126), nor does telnet.
    for (host, way) in [("port.yaml", "raw TCP"), ("switch.yaml", "telnet")] {
        let refused = profiles.forwards_refusal(&HostId::new(host)).unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!("{host} is reached over {way}, and port forwards go over SSH")
        );
    }
    assert!(profiles
        .forwards_refusal(&HostId::new("router.yaml"))
        .is_ok());
}

#[tokio::test]
async fn a_raw_session_to_a_telnet_device_logs_in_with_enter_as_the_interface_sends_it() {
    // The smoke's host: a workspace file with the raw protocol and
    // `enter_sends: crlf`, to the in-process telnet device.
    let device = support::telnet::TestTelnetServer::start().await;
    let (_temp, workspace) = workspace(&[(
        "console-sw.yaml",
        format!(
            "name: console-sw\naddress: 127.0.0.1\nport: {}\nprotocol: raw\nenter_sends: crlf\n",
            device.port()
        ),
    )]);
    let store = MemoryStore::new();
    let profiles = Profiles::new(&store, &workspace);
    let session = profiles
        .host_session(&HostId::new("console-sw.yaml"), HostWay::Raw)
        .unwrap();
    let manager = support::manager();
    let (id, mut events) = manager.open_host(session, SIZE, Default::default());
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, support::telnet::USERNAME_PROMPT).await;

    // xterm sends a lone CR for Enter.
    // Typed a key at a time, as the terminal does.
    for byte in support::USERNAME.bytes() {
        manager.write(id, vec![byte]).unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    manager.write(id, b"\r".to_vec()).unwrap();
    output_ending_with(&mut events, support::telnet::PASSWORD_PROMPT).await;
}

/// The header says when the session itself echoes what is typed (#357):
/// a telnet or raw host with `local_echo: on`, never SSH or `auto`.
#[test]
fn a_session_record_says_when_local_echo_is_on() {
    let (_temp, workspace) = workspace(&[
        (
            "echo.yaml",
            "address: 10.0.0.1\nprotocol: telnet\nlocal_echo: on\n".into(),
        ),
        ("auto.yaml", "address: 10.0.0.2\nprotocol: telnet\n".into()),
    ]);
    let record = |id: &str, transport| {
        SessionRecord::for_host(&workspace, &HostId::new(id), transport, "x", "x").unwrap()
    };
    assert!(record("echo.yaml", Transport::Telnet).local_echo);
    assert!(record("echo.yaml", Transport::Raw).local_echo);
    assert!(!record("echo.yaml", Transport::Ssh).local_echo);
    assert!(!record("auto.yaml", Transport::Telnet).local_echo);
    let json = serde_json::to_value(record("echo.yaml", Transport::Telnet)).unwrap();
    assert_eq!(json["localEcho"], true);
    let json = serde_json::to_value(record("auto.yaml", Transport::Telnet)).unwrap();
    assert!(json.get("localEcho").is_none());
}
