//! Raw TCP sessions (#133) against an in-process device that records the
//! bytes it receives: nothing is negotiated, bytes go both ways as they
//! are, what Enter sends and local echo follow the host's settings (for
//! telnet too), the session is unencrypted, and jobs and the Files tab
//! leave raw hosts alone.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::credentials::{HostLogin, MemoryStore, Profiles};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    CloseReason, HostWay, LineOptions, ModemProtocol, SessionEvents, SessionId, SessionManager,
    SessionRecord, SessionState, SessionTarget, TerminalSize, TransferAction, TransferError,
    TransferRequest, TransferTimeouts, Transport,
};
use enodix_core::workspace::{EnterSends, HostId, LocalEcho, Workspace};
use support::modem::{Ended, Faults, ModemDevice, Role, SUB};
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
    let peer = tokio::task::spawn_blocking(move || {
        let (socket, _) = listener.accept().unwrap();
        let again = socket.try_clone().unwrap();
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
fn files_refuse_a_raw_host() {
    let (_temp, workspace) = workspace(&[
        (
            "port.yaml",
            "address: 10.0.0.2\nport: 7001\nprotocol: raw\n".into(),
        ),
        ("router.yaml", "address: 10.0.0.1\n".into()),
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
