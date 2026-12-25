//! The rules of a file transfer in a terminal session, each case run over
//! every kind of session that carries one (#508): they share one driver
//! (`session/modem/driver.rs`), and what differs is only how a session reads
//! and writes its line. What the protocols do is in `serial_transfer.rs` and
//! `zmodem_transfer.rs`, what a console server does to them in
//! `console_server_transfer.rs`.
//!
//! The device is the same everywhere, a program of
//! `support::transfer_programs`: behind the shell of the SSH and telnet test
//! servers, or straight on the line of a virtual serial port and of a raw TCP
//! port.

mod support;

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::session::{
    ModemProtocol, OutputOptions, ReceiveLimits, SerialParameters, SerialTarget, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
    TransferAction, TransferDirection, TransferError, TransferRequest, TransferState,
    TransferStatus, TransferTimeouts,
};
use support::line::read_within;
use support::modem::{Ended, Seen};
use support::raw::RawDevice;
use support::serial::{VirtualDevice, VirtualSerialPorts};
use support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use support::transfer_programs::{awkward, Program, Record};
use support::zmodem::{hex_header, ZSeen, ZACK, ZRINIT, ZRPOS};
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// The prompt of a device straight on the line.
const LINE_PROMPT: &[u8] = b"\r\nrommon 1 > ";

/// The kinds of session that carry a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Serial,
    Ssh,
    Telnet,
    Raw,
}

const KINDS: [Kind; 4] = [Kind::Serial, Kind::Ssh, Kind::Telnet, Kind::Raw];

/// The device's end of a session.
enum Device {
    Serial(VirtualDevice),
    Ssh(Box<TestSshServer>),
    Telnet(TestTelnetServer),
    Raw(TcpStream),
}

/// A session of one kind at its device's prompt.
struct Lab {
    kind: Kind,
    device: Device,
    /// What the programs straight on the line saw.
    record: Arc<Record>,
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
    prompt: &'static [u8],
    folder: TempDir,
}

impl Lab {
    async fn open(kind: Kind) -> Self {
        let connected = |manager: SessionManager, target: SessionTarget| async move {
            let (id, mut events) = manager.open(target, SIZE);
            assert_eq!(next_state(&mut events).await, SessionState::Connecting);
            assert_eq!(next_state(&mut events).await, SessionState::Connected);
            (manager, id, events)
        };
        let (device, (manager, id, mut events), prompt) = match kind {
            Kind::Serial => {
                let ports = VirtualSerialPorts::new();
                let device = ports.add("COM3", "USB Serial Port");
                let manager = SessionManager::with_serial_ports(
                    support::known_hosts(),
                    OutputOptions::default(),
                    Arc::new(ports),
                );
                let target = SessionTarget::Serial(SerialTarget {
                    port: "COM3".into(),
                    parameters: SerialParameters::default(),
                });
                let session = connected(manager, target).await;
                device.send(LINE_PROMPT).unwrap();
                (Device::Serial(device), session, LINE_PROMPT)
            }
            Kind::Ssh => {
                let server = TestSshServer::start().await;
                let target = SessionTarget::Ssh(server.target());
                let session = connected(support::manager(), target).await;
                (Device::Ssh(Box::new(server)), session, PROMPT)
            }
            Kind::Telnet => {
                let server = TestTelnetServer::start().await;
                let target = SessionTarget::Telnet(server.target());
                let (manager, id, mut events) = connected(support::manager(), target).await;
                output_ending_with(&mut events, USERNAME_PROMPT).await;
                manager
                    .write(id, format!("{USERNAME}\r").into_bytes())
                    .unwrap();
                output_ending_with(&mut events, PASSWORD_PROMPT).await;
                manager
                    .write(id, format!("{PASSWORD}\r").into_bytes())
                    .unwrap();
                (Device::Telnet(server), (manager, id, events), TELNET_PROMPT)
            }
            Kind::Raw => {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let mut target = RawDevice::sending(Vec::new()).await.telnet_target();
                target.port = listener.local_addr().unwrap().port();
                let session = connected(support::manager(), SessionTarget::Raw(target)).await;
                let (line, _) = tokio::task::spawn_blocking(move || listener.accept().unwrap())
                    .await
                    .unwrap();
                std::io::Write::write_all(&mut &line, LINE_PROMPT).unwrap();
                (Device::Raw(line), session, LINE_PROMPT)
            }
        };
        output_ending_with(&mut events, prompt).await;
        Self {
            kind,
            device,
            record: Arc::default(),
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

    /// The device's end of the line itself, where the test holds it.
    fn line(&self) -> Option<TcpStream> {
        match &self.device {
            Device::Serial(device) => Some(device.line().unwrap()),
            Device::Raw(line) => Some(line.try_clone().unwrap()),
            Device::Ssh(_) | Device::Telnet(_) => None,
        }
    }

    /// Runs the device's program `line`; once it ended, the prompt is back.
    async fn run(&mut self, line: &str) {
        let Some(direct) = self.line() else {
            self.type_in(format!("{line}\r"));
            // Its echo shows once it runs.
            output_containing(&mut self.events, &format!("{line}\r\n")).await;
            return;
        };
        let program = Program::parse(line).expect("a program");
        let record = self.record.clone();
        std::thread::spawn(move || {
            program.play(direct.try_clone().unwrap(), &record);
            let _ = std::io::Write::write_all(&mut &direct, LINE_PROMPT);
        });
    }

    fn file(&self, data: &[u8]) -> PathBuf {
        let path = self.folder.path().join("image.bin");
        fs::write(&path, data).unwrap();
        path
    }

    async fn start(&self, action: TransferAction) -> Result<(), TransferError> {
        self.start_as(ModemProtocol::Xmodem1k, action, TransferTimeouts::default())
            .await
    }

    async fn start_as(
        &self,
        protocol: ModemProtocol,
        action: TransferAction,
        timeouts: TransferTimeouts,
    ) -> Result<(), TransferError> {
        let request = TransferRequest {
            protocol,
            action,
            timeouts,
            resume: false,
            limits: ReceiveLimits::default(),
        };
        self.manager.start_transfer(self.id, request).await
    }

    /// The next status of the transfer that `wanted` takes, and what the
    /// terminal showed until it.
    async fn status(
        &mut self,
        wanted: impl Fn(&TransferStatus) -> bool,
    ) -> (TransferStatus, Vec<u8>) {
        let mut shown = Vec::new();
        let kind = self.kind;
        let status = tokio::time::timeout(WAIT * 2, async {
            loop {
                match self.events.next().await {
                    Some(SessionEvent::Transfer(status)) if wanted(&status) => return status,
                    Some(SessionEvent::Output(bytes)) => {
                        self.events.acknowledge(bytes.len());
                        shown.extend(bytes);
                    }
                    Some(SessionEvent::State(state)) => {
                        panic!("{kind:?}: the session became {state:?}")
                    }
                    Some(_) => {}
                    None => panic!("{kind:?}: the session ended"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{kind:?}: the transfer did not get there in time"));
        (status, shown)
    }

    /// How the transfer ended, and what the terminal showed until then.
    async fn ended(&mut self) -> (TransferStatus, Vec<u8>) {
        self.status(|status| status.state.ended()).await
    }

    /// The program is over, and its device's prompt reaches the terminal.
    async fn terminal_is_back(&mut self) {
        output_ending_with(&mut self.events, self.prompt).await;
    }

    /// What the XMODEM programs that ended saw, `count` of them.
    async fn seen(&self, count: usize) -> Vec<Seen> {
        let until = Instant::now() + WAIT;
        loop {
            let seen = match &self.device {
                Device::Serial(_) | Device::Raw(_) => self.record.modem(),
                Device::Ssh(server) => server.quirks().modem_seen(),
                Device::Telnet(server) => server.modem_seen(),
            };
            if seen.len() >= count {
                return seen;
            }
            assert!(Instant::now() < until, "{:?}: no program ended", self.kind);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// `expected`, typed during the transfer, reaches the device at its
    /// prompt, and nothing of it the program before (`rz` and `rx` lose what
    /// comes while they end).
    async fn gets_at_its_prompt(&mut self, expected: &'static str) {
        self.terminal_is_back().await;
        if let Some(program) = self.seen(1).await.first() {
            let got = text(&program.after);
            assert!(!got.contains("held"), "{:?}: {got:?}", self.kind);
        }
        let Some(line) = self.line() else {
            output_containing(&mut self.events, expected).await;
            return;
        };
        let enough = move |got: &[u8]| text(got).ends_with(expected);
        let got = read_until(line, enough, WAIT).await;
        // After what a cancelled program left unread.
        assert!(text(&got).ends_with(expected), "{:?}: {got:?}", self.kind);
    }

    fn zmodem_seen(&self) -> Vec<ZSeen> {
        match &self.device {
            Device::Serial(_) | Device::Raw(_) => self.record.zmodem(),
            Device::Ssh(server) => server.quirks().zmodem_seen(),
            Device::Telnet(server) => server.zmodem_seen(),
        }
    }
}

async fn output_containing(events: &mut SessionEvents, expected: &str) {
    let mut shown = Vec::new();
    tokio::time::timeout(WAIT, async {
        while !String::from_utf8_lossy(&shown).contains(expected) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    shown.extend(bytes);
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{expected:?} never came: {:?}", text(&shown)));
}

/// Reads the device's `line` until `enough` of what came, or until nothing
/// came for `quiet`.
async fn read_until(
    line: TcpStream,
    enough: impl Fn(&[u8]) -> bool + Send + 'static,
    quiet: Duration,
) -> Vec<u8> {
    tokio::task::spawn_blocking(move || {
        let mut received = Vec::new();
        let mut buffer = vec![0; 64 * 1024];
        while !enough(&received) {
            match read_within(&line, &mut buffer, quiet).unwrap() {
                None | Some(0) => break,
                Some(count) => received.extend_from_slice(&buffer[..count]),
            }
        }
        received
    })
    .await
    .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Both ways, with many turns of the line: no block waits for its timeout
/// (a missed wakeup shows as a retry, #382), and the terminal sees nothing of
/// the file.
#[tokio::test]
async fn a_clean_transfer_needs_no_retry_and_shows_nothing() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let data = awkward(200_000);
        let file = lab.file(&data);
        lab.run("rx").await;
        lab.start(TransferAction::Send(vec![file])).await.unwrap();
        let (status, shown) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        assert_eq!(status.retries, 0, "{kind:?}: {status:?}");
        // Only the device asking for the file, before the transfer ran.
        assert!(
            shown.iter().all(|byte| *byte == b'C'),
            "{kind:?}: {shown:?}"
        );
        lab.terminal_is_back().await;
        let Ended::Done(files) = &lab.seen(1).await[0].ended else {
            panic!("{kind:?}: the device did not get the file");
        };
        assert!(files[0].1.starts_with(&data), "{kind:?}: the file changed");

        let to = lab.folder.path().join("back.bin");
        lab.run("sx 200000").await;
        lab.start(TransferAction::Receive(to.clone()))
            .await
            .unwrap();
        let (status, shown) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        assert_eq!(status.retries, 0, "{kind:?}: {status:?}");
        assert_eq!(text(&shown), "", "{kind:?}");
        assert!(
            fs::read(&to).unwrap() == data,
            "{kind:?}: the file came changed"
        );
        lab.terminal_is_back().await;
    }
}

/// The user cancels a transfer that runs: the device is told, and what was
/// typed meanwhile goes out after that.
#[tokio::test]
async fn a_cancel_by_the_user_tells_the_device_and_lets_go_of_what_was_typed() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&awkward(2_000_000));
        lab.run("rx").await;
        lab.start(TransferAction::Send(vec![file])).await.unwrap();
        lab.status(|status| status.blocks > 3).await;
        lab.type_in("held ");
        lab.type_in("line");
        lab.manager.cancel_transfer(lab.id).unwrap();
        let (status, _) = lab.ended().await;
        assert_eq!(
            status.state,
            TransferState::Cancelled { by_device: false },
            "{kind:?}"
        );
        lab.gets_at_its_prompt("held line").await;
        let seen = &lab.seen(1).await[0];
        assert_eq!(seen.ended, Ended::CancelledBySession, "{kind:?}");
    }
}

/// The device cancels: the terminal is back, and what was typed goes out.
#[tokio::test]
async fn a_cancel_by_the_device_gives_the_terminal_back() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&awkward(100_000));
        lab.run("rx-cancel").await;
        lab.start(TransferAction::Send(vec![file])).await.unwrap();
        lab.type_in("held line");
        let (status, _) = lab.ended().await;
        assert_eq!(
            status.state,
            TransferState::Cancelled { by_device: true },
            "{kind:?}"
        );
        lab.gets_at_its_prompt("held line").await;
        let seen = &lab.seen(1).await[0];
        assert_eq!(seen.ended, Ended::Cancelled, "{kind:?}");
    }
}

/// `rz` (#508's lab run): a line typed during a send went out with the
/// closing `OO`, and `rz` took it with that.
#[tokio::test]
async fn what_is_typed_during_a_zmodem_send_goes_to_the_shell() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&awkward(40_000));
        lab.run("rz").await;
        let action = TransferAction::Send(vec![file]);
        lab.start_as(ModemProtocol::Zmodem, action, TransferTimeouts::default())
            .await
            .unwrap();
        lab.type_in("held line");
        let (status, _) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        lab.terminal_is_back().await;
        let got = text(&lab.zmodem_seen()[0].after);
        assert_eq!(got, "", "{kind:?}: rz got it");
        match lab.line() {
            Some(line) => {
                let enough = |got: &[u8]| text(got).ends_with("held line");
                assert_eq!(text(&read_until(line, enough, WAIT).await), "held line");
            }
            None => output_containing(&mut lab.events, "held line").await,
        }
    }
}

/// A device that shows nothing after a transfer gets what was typed all the
/// same, a little later, and a transfer asked for meanwhile starts after it.
#[tokio::test]
async fn a_device_that_shows_no_prompt_gets_what_was_typed() {
    for kind in HELD_LINES {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&awkward(5000));
        let line = lab.line().unwrap();
        let record = lab.record.clone();
        let program = Program::parse("rx").unwrap();
        let device = line.try_clone().unwrap();
        std::thread::spawn(move || program.play(device, &record));
        let send = || TransferAction::Send(vec![file.clone()]);
        lab.start(send()).await.unwrap();
        lab.type_in("held line");
        let (status, _) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        // Taken only once the line went, so it is asked for beside the read.
        let enough = |got: &[u8]| text(got).ends_with("held line");
        let (started, got) = tokio::join!(lab.start(send()), async {
            lab.seen(1).await;
            read_until(line, enough, WAIT).await
        });
        started.unwrap();
        assert_eq!(text(&got), "held line", "{kind:?}");
        lab.manager.cancel_transfer(lab.id).unwrap();
        let (status, _) = lab.ended().await;
        assert_eq!(
            status.state,
            TransferState::Cancelled { by_device: false },
            "{kind:?}"
        );
    }
}

/// Typed keys and a break wait for the end, in order. (A break of SSH and
/// raw TCP is typed text of the host's: `break_sequence.rs`.)
#[tokio::test]
async fn what_is_typed_during_a_transfer_waits_for_its_end_in_order() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let data = awkward(100_000);
        let file = lab.file(&data);
        lab.run("rx").await;
        lab.start(TransferAction::Send(vec![file])).await.unwrap();
        lab.type_in("held ");
        if matches!(kind, Kind::Serial | Kind::Telnet) {
            lab.manager.send_break(lab.id).unwrap();
        }
        lab.type_in("li");
        lab.status(|status| status.blocks > 3).await;
        lab.type_in("ne");
        let (status, _) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        assert_eq!(status.retries, 0, "{kind:?}: {status:?}");
        // At once, while what was held still waits.
        lab.type_in(" and more");
        lab.gets_at_its_prompt("held line and more").await;
        let seen = &lab.seen(1).await[0];
        let Ended::Done(files) = &seen.ended else {
            panic!("{kind:?}: {seen:?}");
        };
        assert!(files[0].1.starts_with(&data), "{kind:?}: the file changed");
        match &lab.device {
            Device::Serial(device) => {
                let breaks = device.breaks();
                assert_eq!(breaks.len(), 1);
                assert!(breaks[0].after_bytes > data.len());
            }
            Device::Telnet(server) => {
                let breaks = server.before_breaks();
                assert_eq!(breaks.len(), 1);
                assert!(breaks[0].ends_with("held "), "{breaks:?}");
            }
            Device::Ssh(_) | Device::Raw(_) => {}
        }
    }
}

/// A transfer asked for while much of what was typed is still to go out
/// starts after all of it: the device gets it first, and none of it in the
/// file.
#[tokio::test]
async fn a_transfer_waits_for_the_input_typed_before_it() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let data = awkward(5000);
        let file = lab.file(&data);
        // It listens for a second before it asks for the file.
        lab.run("rx-slow").await;
        let typed: Vec<String> = (0..64)
            .map(|piece| format!("{piece:02}{}", "x".repeat(510)))
            .collect();
        for piece in &typed {
            lab.type_in(piece.as_str());
        }
        lab.start(TransferAction::Send(vec![file.clone()]))
            .await
            .unwrap();
        let second = lab.start(TransferAction::Send(vec![file])).await;
        assert_eq!(second, Err(TransferError::Running), "{kind:?}");
        lab.type_in("held line");
        let (status, _) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        lab.gets_at_its_prompt("held line").await;
        let seen = &lab.seen(1).await[0];
        assert!(
            text(&seen.before) == typed.concat(),
            "{kind:?}: {} of {} bytes came before the transfer",
            seen.before.len(),
            typed.concat().len()
        );
        let Ended::Done(files) = &seen.ended else {
            panic!("{kind:?}: {seen:?}");
        };
        assert!(files[0].1.starts_with(&data), "{kind:?}: the file changed");
    }
}

/// Cancelled right after it was asked for, before or as it starts: the
/// device is told, and the next transfer goes through.
#[tokio::test]
async fn a_transfer_cancelled_before_it_starts_leaves_the_session_as_it_was() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&awkward(5000));
        lab.run("rx").await;
        lab.type_in("x".repeat(20_000));
        lab.start(TransferAction::Send(vec![file.clone()]))
            .await
            .unwrap();
        lab.manager.cancel_transfer(lab.id).unwrap();
        let (status, _) = lab.ended().await;
        assert_eq!(
            status.state,
            TransferState::Cancelled { by_device: false },
            "{kind:?}"
        );
        lab.terminal_is_back().await;
        assert_eq!(
            lab.seen(1).await[0].ended,
            Ended::CancelledBySession,
            "{kind:?}"
        );

        lab.run("rx").await;
        lab.start(TransferAction::Send(vec![file])).await.unwrap();
        let (status, _) = lab.ended().await;
        assert_eq!(status.state, TransferState::Done, "{kind:?}: {status:?}");
        lab.terminal_is_back().await;
    }
}

/// A device that asks for the same data again and again: the session sends
/// it a few windows and gives up.
#[tokio::test]
async fn a_device_that_asks_for_the_same_data_forever_fails_the_transfer() {
    for kind in KINDS {
        let mut lab = Lab::open(kind).await;
        let file = lab.file(&vec![0x55; 70_000]);
        lab.run("rzflood 20000").await;
        let offered = tokio::time::timeout(WAIT, async {
            loop {
                match lab.events.next().await {
                    Some(SessionEvent::ZmodemOffer(direction)) => return direction,
                    Some(SessionEvent::Output(bytes)) => lab.events.acknowledge(bytes.len()),
                    Some(_) => {}
                    None => panic!("{kind:?}: the session ended"),
                }
            }
        });
        assert_eq!(offered.await.unwrap(), TransferDirection::Send, "{kind:?}");
        let quick = TransferTimeouts {
            start: Duration::from_secs(5),
            reply: Duration::from_millis(500),
            retries: 3,
        };
        lab.start_as(
            ModemProtocol::Zmodem,
            TransferAction::Send(vec![file]),
            quick,
        )
        .await
        .unwrap();
        let (status, _) = lab.ended().await;
        assert!(
            matches!(status.state, TransferState::Failed { .. }),
            "{kind:?}: {status:?}"
        );
        // The rest of the flood is the terminal's, then the prompt.
        lab.terminal_is_back().await;
        let sent = lab.zmodem_seen()[0].received;
        assert!(sent < 256 * 1024, "{kind:?}: the session sent {sent} bytes");
    }
}

/// Closing the session during a transfer tells the device, and what was held
/// for the end is never typed: nobody sees what it would do.
#[tokio::test]
async fn closing_the_session_tells_the_device_and_types_nothing_held() {
    for kind in KINDS {
        // The device listens as the session closes, before the transfer and
        // in the middle of it: what it says to a closed connection may cost
        // it what it has not read yet (Windows drops that).
        for program in ["rx-pause", "rx-slow"] {
            let mut lab = Lab::open(kind).await;
            let file = lab.file(&awkward(2_000_000));
            lab.run(program).await;
            lab.start(TransferAction::Send(vec![file])).await.unwrap();
            if program == "rx-pause" {
                lab.status(|status| status.blocks == 3).await;
            }
            lab.type_in("held line\r");
            lab.manager.close(lab.id).unwrap();
            let seen = &lab.seen(1).await[0];
            assert_eq!(seen.ended, Ended::CancelledBySession, "{kind:?}, {program}");
            let got = text(&[seen.before.as_slice(), &seen.after].concat());
            assert!(!got.contains("held"), "{kind:?}, {program}: {got:?}");
        }
    }
}

/// The kinds whose line the test holds itself, so that the device can leave
/// what it is sent unread.
const HELD_LINES: [Kind; 2] = [Kind::Serial, Kind::Raw];

/// More than the sockets between the session and a device that reads nothing
/// hold.
const MORE_THAN_THE_LINE_HOLDS: usize = 14 * 1024 * 1024;

/// While the device has not taken all that was typed before it, a transfer
/// waits: its time does not run, and what the device shows is the terminal's.
#[tokio::test]
async fn a_transfer_waits_as_long_as_the_device_takes_no_input() {
    for kind in HELD_LINES {
        let mut lab = Lab::open(kind).await;
        let line = lab.line().unwrap();
        // In pieces: Windows may take one write whole, however large, while
        // its buffer has any room.
        const PIECE: usize = 1024 * 1024;
        for _ in 0..MORE_THAN_THE_LINE_HOLDS / PIECE {
            lab.type_in(vec![b'x'; PIECE]);
        }
        let to = lab.folder.path().join("late.bin");
        let start = Duration::from_millis(500);
        let short = TransferTimeouts {
            start,
            reply: start,
            retries: 3,
        };
        lab.start_as(ModemProtocol::Xmodem1k, TransferAction::Receive(to), short)
            .await
            .unwrap();
        lab.status(|status| status.state == TransferState::Waiting)
            .await;
        tokio::time::sleep(start * 3).await;
        std::io::Write::write_all(&mut &line, b"\r\n% Busy").unwrap();
        tokio::time::timeout(WAIT, async {
            let mut shown = Vec::new();
            while !shown.ends_with(b"% Busy") {
                match lab.events.next().await {
                    Some(SessionEvent::Output(bytes)) => {
                        lab.events.acknowledge(bytes.len());
                        shown.extend(bytes);
                    }
                    other => panic!("{kind:?}: the transfer did not wait: {other:?}"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{kind:?}: the terminal shows nothing"));

        // The device reads: the transfer starts, and asks for the file only
        // after the last typed byte.
        let asked = read_until(
            line,
            |received| received.last().is_some_and(|byte| *byte != b'x'),
            WAIT,
        )
        .await;
        let typed = asked.iter().take_while(|byte| **byte == b'x').count();
        match kind {
            // The virtual port's writes time out, and Windows does not say how
            // much of such a write went.
            Kind::Serial => assert!(typed > PIECE, "{typed}"),
            _ => assert_eq!(typed, MORE_THAN_THE_LINE_HOLDS, "{kind:?}"),
        }
        let (status, _) = lab.ended().await;
        assert!(
            matches!(status.state, TransferState::Failed { .. }),
            "{kind:?}: nobody sends the file: {status:?}"
        );
    }
}

/// A device that says it took all of a file while it reads nothing, and goes
/// on talking: the session leaves it unread once it cannot write, so it holds
/// no more and more, and the bar does not run ahead of the line.
#[tokio::test]
async fn a_device_that_reads_nothing_is_not_read_without_end() {
    const SIZE: u32 = 48 * 1024 * 1024;
    const WINDOW: usize = 8192;
    for kind in HELD_LINES {
        let mut lab = Lab::open(kind).await;
        let line = lab.line().unwrap();
        let file = lab.folder.path().join("image.bin");
        fs::File::create(&file)
            .unwrap()
            .set_len(SIZE.into())
            .unwrap();
        lab.start_as(
            ModemProtocol::Zmodem,
            TransferAction::Send(vec![file]),
            TransferTimeouts::default(),
        )
        .await
        .unwrap();
        // The device's `rz` is ready, is given the file's name and asks for
        // its start. From then on it only writes.
        let device = tokio::task::spawn_blocking(move || {
            let say = |bytes: &[u8]| std::io::Write::write_all(&mut &line, bytes).unwrap();
            let mut buffer = [0; 4096];
            read_within(&line, &mut buffer, WAIT).unwrap();
            say(&hex_header(ZRINIT, [0, 0, 0, 0x23]));
            let mut named = Vec::new();
            while !named.windows(9).any(|bytes| bytes == b"image.bin") {
                let count = read_within(&line, &mut buffer, WAIT).unwrap();
                named.extend_from_slice(&buffer[..count.expect("no file was offered")]);
            }
            // The rest of the header.
            while let Ok(Some(1..)) = read_within(&line, &mut buffer, Duration::from_millis(200)) {}
            say(&hex_header(ZRPOS, [0; 4]));
            // From here on the session may stop reading at any time.
            line.set_write_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let all_taken: Vec<u8> = (0..=SIZE)
                .step_by(WINDOW)
                .skip(1)
                .flat_map(|position| hex_header(ZACK, position.to_le_bytes()))
                .collect();
            if std::io::Write::write_all(&mut &line, &all_taken).is_err() {
                return (line, 0);
            }
            // Until the session takes no more of it, or far more than the
            // sockets hold.
            let more = hex_header(ZACK, [0; 4]).repeat(1000);
            let mut taken = 0;
            while taken < SIZE as usize {
                match std::io::Write::write(&mut &line, &more) {
                    Ok(count) => taken += count,
                    Err(_) => break,
                }
            }
            (line, taken)
        });
        // Until the transfer stands still.
        let mut last = 0;
        while let Ok(event) = tokio::time::timeout(Duration::from_secs(2), lab.events.next()).await
        {
            match event.expect("the session goes on") {
                SessionEvent::Transfer(status) => {
                    assert!(!status.state.ended(), "{kind:?}: {status:?}");
                    last = status.bytes;
                }
                SessionEvent::Output(bytes) => lab.events.acknowledge(bytes.len()),
                _ => {}
            }
        }
        assert!(last > 0, "{kind:?}: the transfer never ran");
        assert!(
            last < u64::from(SIZE) / 2,
            "{kind:?}: {last} bytes counted as sent to a device that read none"
        );
        let (_line, taken) = tokio::time::timeout(WAIT, device).await.unwrap().unwrap();
        assert!(
            taken < SIZE as usize,
            "{kind:?}: the session read {taken} bytes while it could write none"
        );
        lab.manager.close(lab.id).unwrap();
    }
}
