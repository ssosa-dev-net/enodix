//! File transfers over the sessions that reach a device's console through a
//! console server (#136): XMODEM, YMODEM and ZMODEM over telnet and SSH
//! (raw TCP is in `raw_session.rs`), with the modem peers of `support::modem` and `support::zmodem`
//! behind the telnet and SSH test servers. The telnet server is strict: a
//! direction BINARY is not agreed for carries seven bits and folds CR LF,
//! so a transfer that arrives whole was carried unchanged.

mod support;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use enodix_core::approvals::Approvals;
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    AntiIdle, AntiIdleText, CloseReason, LocalTarget, ModemProtocol, ReceiveLimits, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
    TransferAction, TransferDirection, TransferError, TransferRequest, TransferState,
    TransferStatus, TransferTimeouts,
};
use support::modem::{Ended, SUB};
use support::raw::RawDevice;
use support::telnet::{
    BinaryMode, TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT,
};
use support::transfer_programs::awkward;
use support::zmodem::ZEnded;
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Short waits, so that a device that says nothing fails a test quickly.
const QUICK: TransferTimeouts = TransferTimeouts {
    start: Duration::from_secs(5),
    reply: Duration::from_millis(500),
    retries: 3,
};

/// A session at a shell's prompt.
struct Shell {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
    prompt: &'static [u8],
    folder: TempDir,
}

impl Shell {
    async fn over_telnet(server: &TestTelnetServer) -> Self {
        Self::log_in(SessionTarget::Telnet(server.target())).await
    }

    async fn log_in(target: SessionTarget) -> Self {
        Self::log_in_with(support::manager(), target).await
    }

    async fn log_in_with(manager: SessionManager, target: SessionTarget) -> Self {
        let mut shell = Self::open_with(manager, target, TELNET_PROMPT).await;
        output_ending_with(&mut shell.events, USERNAME_PROMPT).await;
        shell.type_in(format!("{USERNAME}\r"));
        output_ending_with(&mut shell.events, PASSWORD_PROMPT).await;
        shell.type_in(format!("{PASSWORD}\r"));
        output_ending_with(&mut shell.events, TELNET_PROMPT).await;
        shell
    }

    async fn over_ssh(server: &TestSshServer) -> Self {
        let mut shell = Self::open(SessionTarget::Ssh(server.target()), PROMPT).await;
        output_ending_with(&mut shell.events, PROMPT).await;
        shell
    }

    async fn open(target: SessionTarget, prompt: &'static [u8]) -> Self {
        Self::open_with(support::manager(), target, prompt).await
    }

    async fn open_with(
        manager: SessionManager,
        target: SessionTarget,
        prompt: &'static [u8],
    ) -> Self {
        let (id, mut events) = manager.open(target, SIZE);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        Self {
            manager,
            id,
            events,
            prompt,
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn type_in(&self, text: impl Into<Vec<u8>>) {
        self.manager.write(self.id, text.into()).unwrap();
    }

    /// Runs the device's program `line`: its echo shows once it runs.
    async fn run(&mut self, line: &str) {
        self.type_in(format!("{line}\r"));
        let echo = format!("{line}\r\n");
        let mut shown = Vec::new();
        tokio::time::timeout(WAIT, async {
            while !String::from_utf8_lossy(&shown).contains(&echo) {
                match self.events.next().await {
                    Some(SessionEvent::Output(bytes)) => {
                        self.events.acknowledge(bytes.len());
                        shown.extend(bytes);
                    }
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        })
        .await
        .expect("the program did not run");
    }

    async fn start(&self, protocol: ModemProtocol, action: TransferAction) {
        self.start_with(protocol, action, TransferTimeouts::default())
            .await;
    }

    async fn start_with(
        &self,
        protocol: ModemProtocol,
        action: TransferAction,
        timeouts: TransferTimeouts,
    ) {
        self.manager
            .start_transfer(self.id, request(protocol, action, timeouts))
            .await
            .unwrap();
    }

    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::write(&path, data).unwrap();
        path
    }

    /// The next status of the transfer that `wanted` takes, passing over
    /// what the terminal shows meanwhile.
    async fn status(&mut self, wanted: impl Fn(&TransferStatus) -> bool) -> TransferStatus {
        tokio::time::timeout(WAIT * 2, async {
            loop {
                match self.events.next().await {
                    Some(SessionEvent::Transfer(status)) if wanted(&status) => return status,
                    Some(SessionEvent::Output(bytes)) => self.events.acknowledge(bytes.len()),
                    Some(SessionEvent::State(state)) => panic!("the session became {state:?}"),
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        })
        .await
        .expect("the transfer did not get there in time")
    }

    async fn ended(&mut self) -> TransferStatus {
        self.status(|status| status.state.ended()).await
    }

    async fn done(&mut self) -> TransferStatus {
        let status = self.ended().await;
        assert_eq!(status.state, TransferState::Done, "{status:?}");
        status
    }

    async fn failed(&mut self) -> String {
        match self.ended().await.state {
            TransferState::Failed { reason } => reason,
            other => panic!("the transfer should have failed, but is {other:?}"),
        }
    }

    /// The program is over and the shell takes lines again, Enter included.
    async fn terminal_is_back(&mut self) {
        output_ending_with(&mut self.events, self.prompt).await;
        self.type_in("size\r");
        let shown = output_ending_with(&mut self.events, self.prompt).await;
        assert!(
            String::from_utf8_lossy(&shown).contains("80x24"),
            "the shell answered {:?}",
            String::from_utf8_lossy(&shown)
        );
    }

    async fn offered(&mut self) -> TransferDirection {
        tokio::time::timeout(WAIT, async {
            loop {
                match self.events.next().await {
                    Some(SessionEvent::ZmodemOffer(direction)) => return direction,
                    Some(SessionEvent::Output(bytes)) => self.events.acknowledge(bytes.len()),
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        })
        .await
        .expect("no offer")
    }

    /// Each protocol both ways, with bytes a line that is not clean
    /// changes, the terminal back after each.
    async fn carries_files_both_ways(&mut self) {
        let data = awkward(5000);
        let mut padded = data.clone();
        padded.resize(5120, SUB);
        let file = self.file("image.bin", &data);

        for (protocol, crc_or_not) in [
            (ModemProtocol::Xmodem, "XMODEM"),
            (ModemProtocol::Xmodem1k, "XMODEM-1K"),
        ] {
            self.run("rx").await;
            self.start(protocol, TransferAction::Send(vec![file.clone()]))
                .await;
            let status = self.done().await;
            assert_eq!(status.bytes, 5000, "{crc_or_not}");
            assert_eq!(status.retries, 0, "{crc_or_not}");
            self.terminal_is_back().await;
        }

        self.run("rb").await;
        self.start(ModemProtocol::Ymodem, TransferAction::Send(vec![file]))
            .await;
        self.done().await;
        self.terminal_is_back().await;

        self.run("sx 5000").await;
        let to = self.folder.path().join("from-xmodem.bin");
        self.start(ModemProtocol::Xmodem1k, TransferAction::Receive(to.clone()))
            .await;
        self.done().await;
        assert!(fs::read(&to).unwrap() == data, "XMODEM changed the file");
        self.terminal_is_back().await;

        self.run("sb 5000").await;
        self.start(
            ModemProtocol::Ymodem,
            TransferAction::Receive(self.folder.path().into()),
        )
        .await;
        let status = self.done().await;
        assert_eq!(status.files_done, 2);
        assert!(fs::read(self.folder.path().join("first.bin")).unwrap() == data);
        assert!(fs::read(self.folder.path().join("second.bin")).unwrap() == awkward(200));
        self.terminal_is_back().await;
    }

    /// `rz` and `sz` of the device, each offered first.
    async fn carries_zmodem_both_ways(&mut self) {
        let data = awkward(70_000);
        let file = self.file("zmodem.bin", &data);
        self.type_in("rz\r");
        assert_eq!(self.offered().await, TransferDirection::Send);
        self.start(ModemProtocol::Zmodem, TransferAction::Send(vec![file]))
            .await;
        self.done().await;
        self.terminal_is_back().await;

        self.type_in("sz config.txt 50000\r");
        assert_eq!(self.offered().await, TransferDirection::Receive);
        self.start(
            ModemProtocol::Zmodem,
            TransferAction::Receive(self.folder.path().into()),
        )
        .await;
        self.done().await;
        let expected: Vec<u8> = (0..50_000).map(|index| (index * 13 % 256) as u8).collect();
        assert!(fs::read(self.folder.path().join("config.txt")).unwrap() == expected);
        self.terminal_is_back().await;
    }
}

fn request(
    protocol: ModemProtocol,
    action: TransferAction,
    timeouts: TransferTimeouts,
) -> TransferRequest {
    TransferRequest {
        protocol,
        action,
        timeouts,
        resume: false,
        limits: ReceiveLimits::default(),
    }
}

/// The files the device's receiving programs took, in order.
fn taken(seen: &[support::modem::Seen]) -> Vec<Vec<u8>> {
    seen.iter()
        .filter_map(|seen| match &seen.ended {
            Ended::Done(files) => files.first().map(|(_, data)| data.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn telnet_carries_xmodem_and_ymodem_unchanged_both_ways() {
    let server = TestTelnetServer::start().await;
    let mut shell = Shell::over_telnet(&server).await;
    shell.carries_files_both_ways().await;

    let data = awkward(5000);
    let mut padded = data.clone();
    padded.resize(5120, SUB);
    let taken = taken(&server.modem_seen());
    assert_eq!(taken.len(), 3);
    assert!(taken[0] == padded, "XMODEM changed the file");
    assert!(taken[1] == padded, "XMODEM-1K changed the file");
    assert!(taken[2] == data, "YMODEM changed the file");
    // BINARY is for the transfer only: Enter is CR LF again.
    assert_eq!(server.binary(), (false, false));
}

#[tokio::test]
async fn telnet_carries_zmodem_unchanged_both_ways_once_offered() {
    let server = TestTelnetServer::start().await;
    let mut shell = Shell::over_telnet(&server).await;
    shell.carries_zmodem_both_ways().await;
    assert_eq!(
        server.zmodem_seen()[0].ended,
        ZEnded::Done(vec![("zmodem.bin".into(), awkward(70_000))])
    );
}

#[tokio::test]
async fn ssh_carries_xmodem_and_ymodem_unchanged_both_ways() {
    let server = TestSshServer::start().await;
    let mut shell = Shell::over_ssh(&server).await;
    shell.carries_files_both_ways().await;
    let taken = taken(&server.quirks().modem_seen());
    assert_eq!(taken.len(), 3);
    assert!(taken[2] == awkward(5000), "YMODEM changed the file");
}

#[tokio::test]
async fn a_telnet_server_that_refuses_binary_is_said_and_nothing_of_the_file_goes() {
    for mode in [BinaryMode::Refuses, BinaryMode::TakesOnly] {
        let server = TestTelnetServer::start().await;
        server.set_binary(mode);
        let mut shell = Shell::over_telnet(&server).await;
        let file = shell.file("image.bin", &awkward(1000));
        shell.run("rx").await;
        shell
            .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
            .await;
        let reason = shell.failed().await;
        assert!(reason.contains("BINARY"), "{mode:?}: {reason}");
        assert!(reason.contains("raw TCP"), "{mode:?}: {reason}");
        // The device's receive is told to stop, and the shell is back.
        shell.terminal_is_back().await;
        let seen = server.modem_seen();
        assert_eq!(seen[0].ended, Ended::CancelledBySession, "{mode:?}");
        assert_eq!(seen[0].blocks, 0, "{mode:?}");
        assert_eq!(server.binary(), (false, false), "{mode:?}");
    }
}

#[tokio::test]
async fn a_telnet_server_that_never_answers_about_binary_fails_the_transfer_in_time() {
    let server = TestTelnetServer::start().await;
    server.set_binary(BinaryMode::Silent);
    let mut shell = Shell::over_telnet(&server).await;
    let file = shell.file("image.bin", &awkward(1000));
    shell.run("rx").await;
    shell
        .start_with(
            ModemProtocol::Xmodem1k,
            TransferAction::Send(vec![file]),
            QUICK,
        )
        .await;
    let reason = shell.failed().await;
    assert!(
        reason.contains("BINARY") && reason.contains("did not answer"),
        "{reason}"
    );
    shell.terminal_is_back().await;
}

#[tokio::test]
async fn a_port_that_speaks_no_telnet_is_named_and_asked_nothing() {
    let device = RawDevice::sending(vec![(Duration::ZERO, b"rommon 1 > ".to_vec())]).await;
    let mut shell = Shell::open(SessionTarget::Telnet(device.telnet_target()), b"> ").await;
    output_ending_with(&mut shell.events, b"> ").await;
    let opened = device.received();
    let file = shell.file("image.bin", &awkward(1000));
    shell
        .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
        .await;
    let reason = shell.failed().await;
    assert!(
        reason.contains("does not speak telnet") && reason.contains("raw TCP"),
        "{reason}"
    );
    shell.type_in("x");
    tokio::time::timeout(WAIT, async {
        while !device.received().ends_with(b"x") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the typed key never came");
    let after = device.received()[opened.len()..].to_vec();
    assert!(!after.contains(&0xFF), "asked {after:?}");
}

/// A server may end BINARY at any time (RFC 856): the rest of the file
/// would not pass unchanged, so the transfer ends there, saying so.
#[tokio::test]
async fn a_telnet_server_that_turns_binary_off_ends_the_transfer() {
    let server = TestTelnetServer::start().await;
    server.set_binary(BinaryMode::WithdrawsAfter(3000));
    let mut shell = Shell::over_telnet(&server).await;
    let file = shell.file("image.bin", &awkward(60_000));
    shell.run("rx-refuse").await;
    shell
        .start_with(
            ModemProtocol::Xmodem1k,
            TransferAction::Send(vec![file]),
            QUICK,
        )
        .await;
    let reason = shell.failed().await;
    assert!(
        reason.contains("BINARY") && reason.contains("turned"),
        "{reason}"
    );
    shell.terminal_is_back().await;
}

/// The wait for the answer is each transfer's own: one asked for right after
/// the device refused another has all of it, though nothing came between.
#[tokio::test]
async fn a_transfer_after_a_refused_one_waits_its_whole_time_for_the_answer() {
    use std::io::{Read, Write};
    const IAC: u8 = 255;
    const DONT: u8 = 254;
    const DO: u8 = 253;
    const WONT: u8 = 252;
    const WILL: u8 = 251;
    const BINARY: u8 = 0;
    const SUPPRESS_GO_AHEAD: u8 = 3;
    let reply = Duration::from_secs(2);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let device = tokio::task::spawn_blocking(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let asked = |socket: &mut std::net::TcpStream| {
            let mut last = [0; 3];
            while last != [IAC, WILL, BINARY] {
                last.rotate_left(1);
                socket.read_exact(&mut last[2..]).unwrap();
            }
        };
        socket.write_all(&[IAC, WILL, SUPPRESS_GO_AHEAD]).unwrap();
        socket.write_all(b"r1> ").unwrap();
        asked(&mut socket);
        socket
            .write_all(&[IAC, DONT, BINARY, IAC, WONT, BINARY])
            .unwrap();
        // The second time it agrees, late but in time.
        asked(&mut socket);
        std::thread::sleep(reply * 2 / 5);
        socket
            .write_all(&[IAC, WILL, BINARY, IAC, DO, BINARY])
            .unwrap();
        // Then it cancels, as soon as the transfer runs to hear it.
        while socket.write_all(&[0x18; 2]).is_ok() {
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let mut target = RawDevice::sending(Vec::new()).await.telnet_target();
    target.port = port;
    let mut shell = Shell::open(SessionTarget::Telnet(target), b"r1> ").await;
    output_ending_with(&mut shell.events, b"r1> ").await;
    let file = shell.file("image.bin", &awkward(1000));
    let timeouts = TransferTimeouts { reply, ..QUICK };
    let send = TransferAction::Send(vec![file]);
    shell
        .start_with(ModemProtocol::Xmodem1k, send.clone(), timeouts)
        .await;
    let reason = shell.failed().await;
    assert!(reason.contains("refused"), "{reason}");
    // Most of the first one's wait passes.
    tokio::time::sleep(reply * 4 / 5).await;
    shell
        .start_with(ModemProtocol::Xmodem1k, send, timeouts)
        .await;
    assert_eq!(
        shell.ended().await.state,
        TransferState::Cancelled { by_device: true }
    );
    shell.manager.close(shell.id).unwrap();
    tokio::time::timeout(WAIT, device).await.unwrap().unwrap();
}

/// Cancelled while the server has not answered yet: its answer, once it
/// comes, is undone, and the next transfer asks anew.
#[tokio::test]
async fn cancelling_before_binary_is_agreed_leaves_a_plain_session() {
    let server = TestTelnetServer::start().await;
    let mut shell = Shell::over_telnet(&server).await;
    let file = shell.file("image.bin", &awkward(1000));
    shell.run("rx").await;
    shell
        .start(
            ModemProtocol::Xmodem1k,
            TransferAction::Send(vec![file.clone()]),
        )
        .await;
    shell.manager.cancel_transfer(shell.id).unwrap();
    assert_eq!(
        shell.ended().await.state,
        TransferState::Cancelled { by_device: false }
    );
    shell.terminal_is_back().await;
    assert_eq!(server.binary(), (false, false));

    shell.run("rx").await;
    shell
        .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
        .await;
    shell.done().await;
    shell.terminal_is_back().await;
}

/// What is typed (in the tab or in the multi-send group) and a break wait
/// for the transfer's end, in order; the terminal and its log see none of
/// the file.
#[tokio::test]
async fn typing_and_a_break_wait_for_the_end_and_the_log_holds_none_of_the_file() {
    let server = TestTelnetServer::start().await;
    let logs = tempfile::tempdir().unwrap();
    let mut shell = Shell::log_in(SessionTarget::Telnet(server.target())).await;
    shell.manager.close(shell.id).unwrap();
    let log = LogFolder::new(logs.path()).quick_log("127.0.0.1");
    let (id, events) =
        shell
            .manager
            .open_logged(SessionTarget::Telnet(server.target()), SIZE, Some(log));
    (shell.id, shell.events) = (id, events);
    next_state(&mut shell.events).await;
    next_state(&mut shell.events).await;
    output_ending_with(&mut shell.events, USERNAME_PROMPT).await;
    shell.type_in(format!("{USERNAME}\r"));
    output_ending_with(&mut shell.events, PASSWORD_PROMPT).await;
    shell.type_in(format!("{PASSWORD}\r"));
    output_ending_with(&mut shell.events, TELNET_PROMPT).await;

    // Another member of the multi-send group.
    let (other, mut others) = shell
        .manager
        .open(SessionTarget::Telnet(server.target()), SIZE);
    next_state(&mut others).await;
    next_state(&mut others).await;
    output_ending_with(&mut others, USERNAME_PROMPT).await;

    let file = shell.file("image.bin", &[b"SECRETDATA".as_slice(); 3000].concat());
    shell.run("rx").await;
    shell
        .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
        .await;
    shell.type_in("held ");
    shell.manager.send_break(shell.id).unwrap();
    shell.type_in("line\r");
    let group = shell.manager.write_to_each(&[shell.id, other], b"group\r");
    assert_eq!(group.written, [shell.id, other]);
    let mut shown = Vec::new();
    loop {
        match shell.events.next().await {
            Some(SessionEvent::Transfer(status)) if status.state.ended() => {
                assert_eq!(status.state, TransferState::Done, "{status:?}");
                break;
            }
            Some(SessionEvent::Output(bytes)) => {
                shell.events.acknowledge(bytes.len());
                shown.extend(bytes);
            }
            Some(_) => {}
            None => panic!("the session ended"),
        }
    }
    // Only what the device sent before the transfer was in place.
    assert!(shown.iter().all(|byte| *byte == b'C'), "{shown:?}");
    output_ending_with(&mut shell.events, TELNET_PROMPT).await;
    // At the prompt, once the program was over.
    let typed = ["held line", "group"].map(String::from);
    tokio::time::timeout(WAIT, async {
        while !server.lines().ends_with(&typed) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the device got {:?}", server.lines()));
    assert_eq!(server.modem_seen()[0].after, b"");
    // The break came where it was sent: after `held `, before `line`.
    let breaks = server.before_breaks();
    assert_eq!(breaks.len(), 1);
    assert!(breaks[0].ends_with("held "), "{breaks:?}");
    shell.type_in("breaks\r");
    output_ending_with(&mut shell.events, b"breaks\r\n1\r\ntest-telnet> ").await;

    shell.manager.close(shell.id).unwrap();
    while !matches!(next_state(&mut shell.events).await, SessionState::Closed(_)) {}
    let mut logged = Vec::new();
    for entry in walk(logs.path()) {
        logged.extend(fs::read(entry).unwrap());
    }
    let logged = String::from_utf8_lossy(&logged).into_owned();
    assert!(logged.contains("breaks"), "{logged}");
    assert!(!logged.contains("SECRETDATA"), "{logged}");
}

fn walk(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
            // The record of the logs, not one of them (#154).
            continue;
        }
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// While a transfer waits on a quiet device the link is still probed, and
/// the anti-idle text is never typed into it.
#[tokio::test]
async fn a_waiting_transfer_is_probed_but_never_typed_into() {
    let server = TestTelnetServer::start().await;
    let mut target = server.target();
    target.connect_timeout = Duration::from_millis(200);
    let approvals = Approvals::in_memory();
    approvals.approve_anti_idle_text("idle").unwrap();
    target.anti_idle = Some(AntiIdle {
        every: Duration::from_millis(400),
        send: Some(AntiIdleText::new("idle")),
    });
    let manager = support::manager().with_approvals(approvals);
    let mut shell = Shell::log_in_with(manager, SessionTarget::Telnet(target)).await;
    let file = shell.file("image.bin", &awkward(1000));
    let before = server.probes();
    // The device listens for a second before it asks for the file.
    shell.run("rx-slow").await;
    shell
        .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
        .await;
    shell.done().await;
    assert!(server.probes() > before, "the quiet link was not probed");
    output_ending_with(&mut shell.events, TELNET_PROMPT).await;
    let seen = server.modem_seen();
    assert_eq!(taken(&seen).len(), 1, "{seen:?}");
    assert_eq!(
        String::from_utf8_lossy(&seen[0].before),
        "",
        "typed into the transfer"
    );
    // The text was only held back: at the prompt it is typed again.
    output_ending_with(&mut shell.events, b"idle").await;
}

/// A connection that goes ends the transfer, saying why, and a file half
/// received is removed; then the session is closed as it always is.
#[tokio::test]
async fn a_connection_that_drops_ends_the_transfer_with_a_message() {
    let telnet = TestTelnetServer::start().await;
    let ssh = TestSshServer::start().await;
    for over_ssh in [false, true] {
        for receiving in [false, true] {
            let mut shell = if over_ssh {
                Shell::over_ssh(&ssh).await
            } else {
                Shell::over_telnet(&telnet).await
            };
            let to = shell.folder.path().join("half.bin");
            let action = if receiving {
                shell.run("sx-cut 9000").await;
                TransferAction::Receive(to.clone())
            } else {
                shell.run("rx-cut").await;
                TransferAction::Send(vec![shell.file("image.bin", &awkward(9000))])
            };
            shell.start(ModemProtocol::Xmodem1k, action).await;
            let reason = shell.failed().await;
            assert!(
                reason.contains("connection"),
                "over SSH {over_ssh}, receiving {receiving}: {reason}"
            );
            assert!(!to.exists());
            let left: Vec<_> = fs::read_dir(shell.folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name.to_string_lossy().ends_with(".part"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
            let state = next_state(&mut shell.events).await;
            assert!(
                matches!(
                    state,
                    SessionState::Closed(
                        CloseReason::ConnectionLost | CloseReason::RemoteExited { .. }
                    )
                ),
                "{state:?}"
            );
        }
    }
}

/// Behind a login shell's PTY the console server changes bytes (CR into LF
/// here): no block passes, and the message says where to look.
#[tokio::test]
async fn a_pty_that_changes_bytes_fails_an_ssh_transfer_saying_so() {
    let server = TestSshServer::start().await;
    let mut shell = Shell::over_ssh(&server).await;
    let file = shell.file("image.bin", &awkward(1000));
    shell.run("cooked rx-refuse").await;
    shell
        .start_with(
            ModemProtocol::Xmodem1k,
            TransferAction::Send(vec![file]),
            TransferTimeouts {
                reply: Duration::from_secs(5),
                ..QUICK
            },
        )
        .await;
    let reason = shell.failed().await;
    assert!(
        reason.contains("no block got through") && reason.contains("terminal (PTY)"),
        "{reason}"
    );
    shell.terminal_is_back().await;
}

/// The same receiving: the blocks arrive, each of them damaged.
#[tokio::test]
async fn a_pty_that_changes_bytes_fails_an_ssh_receive_saying_so() {
    let server = TestSshServer::start().await;
    let mut shell = Shell::over_ssh(&server).await;
    for (program, protocol) in [
        ("cooked sx", ModemProtocol::Xmodem1k),
        ("cooked sb", ModemProtocol::Ymodem),
        ("cooked sz", ModemProtocol::Zmodem),
    ] {
        let to = match protocol {
            ModemProtocol::Xmodem1k => shell.folder.path().join("image.bin"),
            _ => shell.folder.path().to_path_buf(),
        };
        shell.run(program).await;
        shell
            .start_with(protocol, TransferAction::Receive(to), QUICK)
            .await;
        let reason = shell.failed().await;
        assert!(
            reason.contains("no block got through") && reason.contains("terminal (PTY)"),
            "{program}: {reason}"
        );
        shell.terminal_is_back().await;
    }
    assert_eq!(fs::read_dir(shell.folder.path()).unwrap().count(), 0);
}

/// ZMODEM escapes flow control and its own escape byte alone: a CR of the
/// file is changed there too.
#[tokio::test]
async fn a_pty_that_changes_bytes_fails_a_zmodem_send_saying_so() {
    let server = TestSshServer::start().await;
    let mut shell = Shell::over_ssh(&server).await;
    let file = shell.file("image.bin", &awkward(1000));
    shell.run("cooked rz").await;
    shell
        .start_with(
            ModemProtocol::Zmodem,
            TransferAction::Send(vec![file]),
            QUICK,
        )
        .await;
    let reason = shell.failed().await;
    assert!(
        reason.contains("no block got through") && reason.contains("terminal (PTY)"),
        "{reason}"
    );
    shell.terminal_is_back().await;
}

/// Nothing arrived at all: the device was not started, which says nothing
/// of a PTY.
#[tokio::test]
async fn an_ssh_receive_nobody_starts_does_not_blame_the_pty() {
    let server = TestSshServer::start().await;
    for protocol in [ModemProtocol::Xmodem1k, ModemProtocol::Zmodem] {
        let mut shell = Shell::over_ssh(&server).await;
        let to = match protocol {
            ModemProtocol::Xmodem1k => shell.folder.path().join("image.bin"),
            _ => shell.folder.path().to_path_buf(),
        };
        shell
            .start_with(
                protocol,
                TransferAction::Receive(to),
                TransferTimeouts {
                    start: Duration::from_millis(600),
                    ..QUICK
                },
            )
            .await;
        let reason = shell.failed().await;
        assert!(
            reason.contains("did not start sending") && !reason.contains("PTY"),
            "{protocol:?}: {reason}"
        );
    }
}

/// Closing the tab stops the device's program too, as on telnet: behind a
/// console server the line outlives the session.
#[tokio::test]
async fn closing_a_session_during_a_transfer_tells_the_device() {
    let telnet = TestTelnetServer::start().await;
    let ssh = TestSshServer::start().await;
    for over_ssh in [false, true] {
        for running in [false, true] {
            let mut shell = if over_ssh {
                Shell::over_ssh(&ssh).await
            } else {
                Shell::over_telnet(&telnet).await
            };
            let file = shell.file("image.bin", &awkward(2_000_000));
            shell.run(if running { "rx" } else { "rx-slow" }).await;
            shell
                .start(ModemProtocol::Xmodem1k, TransferAction::Send(vec![file]))
                .await;
            if running {
                shell.status(|status| status.blocks > 3).await;
            }
            shell.type_in("held\r");
            shell.manager.close(shell.id).unwrap();
            let at = usize::from(running);
            let seen = tokio::time::timeout(WAIT, async {
                loop {
                    let seen = if over_ssh {
                        ssh.quirks().modem_seen()
                    } else {
                        telnet.modem_seen()
                    };
                    if let Some(seen) = seen.get(at) {
                        return seen.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("over SSH {over_ssh}, running {running}: not told"));
            assert_eq!(
                seen.ended,
                Ended::CancelledBySession,
                "over SSH {over_ssh}, running {running}"
            );
            // What was held for the transfer's end is not typed.
            assert!(
                !String::from_utf8_lossy(&seen.after).contains("held"),
                "{seen:?}"
            );
        }
    }
}

/// A device that states no size and never ends writes no more than the
/// receive's total (#351): the transfer ends there and the file goes; a
/// file of the batch that came whole before it stays.
#[tokio::test]
async fn a_file_that_never_ends_stops_at_the_total() {
    let telnet = TestTelnetServer::start().await;
    let ssh = TestSshServer::start().await;
    for over_ssh in [false, true] {
        for protocol in [ModemProtocol::Xmodem1k, ModemProtocol::Ymodem] {
            let mut shell = if over_ssh {
                Shell::over_ssh(&ssh).await
            } else {
                Shell::over_telnet(&telnet).await
            };
            let folder = shell.folder.path().to_path_buf();
            let (program, to) = match protocol {
                ModemProtocol::Ymodem => ("sb-endless", folder.clone()),
                _ => ("sx-endless", folder.join("config.txt")),
            };
            shell.run(program).await;
            let mut asked = request(
                protocol,
                TransferAction::Receive(to),
                TransferTimeouts::default(),
            );
            asked.limits.bytes = 50_000;
            shell.manager.start_transfer(shell.id, asked).await.unwrap();
            let status = shell.ended().await;
            let TransferState::Failed { reason } = &status.state else {
                panic!("{status:?}");
            };
            assert!(
                reason.contains("more than the 50000 bytes") && !reason.contains("PTY"),
                "{reason}"
            );
            assert!(status.bytes <= 50_000, "{status:?}");
            let left: Vec<_> = fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            let whole: &[&str] = match protocol {
                ModemProtocol::Ymodem => &["first.bin"],
                _ => &[],
            };
            assert_eq!(left, whole, "{protocol:?} over SSH {over_ssh}");
            shell.terminal_is_back().await;
        }
    }
}

/// A hostile `rz` over telnet: the session reads it only as fast as it
/// sends, so what it sent in all is a few windows, and the transfer fails.
#[tokio::test]
async fn a_flooding_rz_over_telnet_cannot_make_the_session_queue_without_end() {
    let server = TestTelnetServer::start().await;
    let mut shell = Shell::over_telnet(&server).await;
    let file = shell.file("image.bin", &vec![0x55; 70_000]);
    shell.type_in("rzflood 20000\r");
    assert_eq!(shell.offered().await, TransferDirection::Send);
    shell
        .start(ModemProtocol::Zmodem, TransferAction::Send(vec![file]))
        .await;
    shell.failed().await;
    output_ending_with(&mut shell.events, TELNET_PROMPT).await;
    let sent = server.zmodem_seen()[0].received;
    assert!(sent < 256 * 1024, "the session sent {sent} bytes");
}

/// A local shell is a program on this computer: it has no line to a device.
#[tokio::test]
async fn a_local_shell_takes_no_file_transfer() {
    let manager = support::manager();
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", vec!["/d".into(), "/c".into(), "pause".into()])
    } else {
        ("/bin/sh", Vec::new())
    };
    let (id, _events) = manager.open(
        SessionTarget::Local(LocalTarget {
            program: program.into(),
            args,
            folder: None,
            environment: Vec::new(),
        }),
        SIZE,
    );
    let folder = tempfile::tempdir().unwrap();
    let refused = manager
        .start_transfer(
            id,
            request(
                ModemProtocol::Zmodem,
                TransferAction::Receive(folder.path().into()),
                QUICK,
            ),
        )
        .await;
    assert_eq!(refused, Err(TransferError::Unsupported));
    manager.close(id).unwrap();
}
