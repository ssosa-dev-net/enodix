//! XMODEM, YMODEM and ZMODEM against lrzsz (`sx`, `rx`, `sb`, `rb`, `sz`,
//! `rz`), the
//! implementation most devices' boot loaders were tested with, through the
//! system's serial driver (the app opens a pseudo terminal, a relay carries
//! its bytes to lrzsz's standard input and output; see `Pair`, #47, #75).
//! Unix only, and opt in, as it needs the programs installed:
//!
//! ```text
//! sudo apt install lrzsz
//! cargo test -p enodix-core --test serial_lrzsz -- --ignored
//! ```
//!
//! `serial_transfer.rs` covers the same ground (and the faults) against the
//! test device of `support::modem`, everywhere; this checks that both sides
//! agree with the reference.
#![cfg(unix)]

mod support;

use std::fs;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::session::{
    ModemProtocol, ReceiveLimits, SerialParameters, SerialTarget, SessionEvent, SessionManager,
    SessionState, SessionTarget, TerminalSize, TransferAction, TransferRequest, TransferState,
    TransferTimeouts,
};
use support::{known_hosts, next_state, output_ending_with, WAIT};

/// The app's serial port and lrzsz's standard input and output, joined by a
/// relay: the app opens a pseudo terminal (`/dev/pts/<n>`: it takes only a
/// port's own name, #90), lrzsz gets one end of a socket pair.
///
/// lrzsz must not be given the other end of a pseudo terminal pair (what
/// `socat` makes). Its receiver ends with `tcflush(TCIOFLUSH)` on its
/// terminal: on a pseudo terminal that throws away the ACK of the last EOT
/// when the reader has not taken it yet, which on a loaded machine happened
/// in about 1 transfer in 25 under heavy load (the test then waited for an
/// answer that was already gone, #75). A real serial line drains first (`TCSBRK`); a socket
/// has nothing to flush, and `lrz` is built to run over one (`ssh host rz`).
struct Pair {
    line: PathBuf,
    /// lrzsz's end.
    device: OwnedFd,
    /// Keeps the app's end open until the app has opened it.
    _line_end: OwnedFd,
    stop: Arc<AtomicBool>,
    relays: Vec<std::thread::JoinHandle<()>>,
}

/// A pseudo terminal in raw mode: the master, the slave and the slave's name.
fn pty() -> (OwnedFd, OwnedFd, PathBuf) {
    let (mut master, mut slave) = (0, 0);
    let mut name = [0 as libc::c_char; 128];
    // SAFETY: the buffers are valid for the call; the descriptors it returns
    // are ours, and are owned from here on.
    unsafe {
        let mut attributes: libc::termios = std::mem::zeroed();
        libc::cfmakeraw(&mut attributes);
        let made = libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr(),
            std::ptr::from_ref(&attributes).cast_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(made, 0, "no pseudo terminal");
        let name = std::ffi::CStr::from_ptr(name.as_ptr()).to_str().unwrap();
        (
            OwnedFd::from_raw_fd(master),
            OwnedFd::from_raw_fd(slave),
            PathBuf::from(name),
        )
    }
}

/// Carries bytes from `from` to `to` until `stop`.
fn relay(from: OwnedFd, to: OwnedFd, stop: Arc<AtomicBool>) {
    let mut buffer = [0u8; 4096];
    while !stop.load(Ordering::Relaxed) {
        let mut poll = libc::pollfd {
            fd: from.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut poll, 1, 50) } <= 0 {
            continue;
        }
        // SAFETY: the buffer is valid for its length.
        let count = unsafe { libc::read(from.as_raw_fd(), buffer.as_mut_ptr().cast(), 4096) };
        if count <= 0 {
            // Nothing open at the other end (yet, or any more).
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut sent = 0;
        while sent < count as usize {
            // SAFETY: the buffer holds `count` bytes.
            let written = unsafe {
                libc::write(
                    to.as_raw_fd(),
                    buffer[sent..].as_ptr().cast(),
                    count as usize - sent,
                )
            };
            if written <= 0 {
                break;
            }
            sent += written as usize;
        }
    }
}

impl Pair {
    fn new() -> Self {
        let (line_master, line_end, line) = pty();
        let (relay_end, device) = UnixStream::pair().unwrap();
        let (relay_end, device) = (OwnedFd::from(relay_end), OwnedFd::from(device));
        let stop = Arc::new(AtomicBool::new(false));
        let both = |from: &OwnedFd, to: &OwnedFd| {
            let (from, to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
            let stop = stop.clone();
            std::thread::spawn(move || relay(from, to, stop))
        };
        let relays = vec![
            both(&line_master, &relay_end),
            both(&relay_end, &line_master),
        ];
        Self {
            line,
            device,
            _line_end: line_end,
            stop,
            relays,
        }
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for relay in self.relays.drain(..) {
            let _ = relay.join();
        }
    }
}

/// Who stops a transfer once blocks are moving.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    /// Nobody: it runs to its end.
    Nobody,
    /// Nobody, but the receive takes one file before it asks for more
    /// (#351): the user says yes after this long, `sz` kept waiting.
    YesAfter(Duration),
    /// The user, with the Cancel button.
    Here,
    /// The device: it sends the cancel bytes, as a real one does. (lrzsz
    /// interrupted with SIGINT does not say so every time, so it cannot be
    /// the one to cancel; it is the peer up to that point.)
    There,
}

/// Runs `program args` in `folder` on the device end while the session
/// transfers as `protocol` and `action` say; returns how it ended.
async fn transfer(
    folder: &Path,
    protocol: ModemProtocol,
    action: TransferAction,
    program: &str,
    args: &[&str],
) -> TransferState {
    transfer_stopped(folder, protocol, action, program, args, Stop::Nobody, false).await
}

/// [`transfer`], a ZMODEM receive that goes on with a file cut short.
async fn transfer_resuming(
    folder: &Path,
    action: TransferAction,
    program: &str,
    args: &[&str],
) -> TransferState {
    transfer_stopped(
        folder,
        ModemProtocol::Zmodem,
        action,
        program,
        args,
        Stop::Nobody,
        true,
    )
    .await
}

/// [`transfer`], stopped by `stop` after a few blocks.
async fn transfer_stopped(
    folder: &Path,
    protocol: ModemProtocol,
    action: TransferAction,
    program: &str,
    args: &[&str],
    stop: Stop,
    resume: bool,
) -> TransferState {
    let pair = Pair::new();
    let manager = SessionManager::new(known_hosts());
    let target = SerialTarget {
        port: pair.line.display().to_string(),
        parameters: SerialParameters::default(),
    };
    let (id, mut events) = manager.open(
        SessionTarget::Serial(target),
        TerminalSize { cols: 80, rows: 24 },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let device = fs::File::from(pair.device.try_clone().unwrap());
    let mut canceller = device.try_clone().unwrap();
    // What lrzsz says (`-vv`: its retries and errors), shown if it fails.
    let said = tempfile::NamedTempFile::new().unwrap();
    let mut lrzsz = Command::new(program)
        .arg("-vv")
        .args(args)
        .current_dir(folder)
        .stdin(device.try_clone().unwrap())
        .stdout(device)
        .stderr(said.reopen().unwrap())
        .spawn()
        .unwrap_or_else(|error| panic!("{program} (lrzsz) cannot start: {error}"));
    manager
        .start_transfer(
            id,
            TransferRequest {
                protocol,
                action,
                timeouts: TransferTimeouts::default(),
                resume,
                limits: match stop {
                    Stop::YesAfter(_) => ReceiveLimits {
                        files: 1,
                        ..ReceiveLimits::default()
                    },
                    _ => ReceiveLimits::default(),
                },
            },
        )
        .await
        .unwrap();
    let mut stopped = false;
    let mut last = None;
    let state = tokio::time::timeout(WAIT * 6, async {
        loop {
            let event = events.next().await;
            if let Some(SessionEvent::Transfer(status)) = &event {
                last = Some(status.clone());
            }
            match event {
                Some(SessionEvent::Transfer(status)) if status.state.ended() => {
                    return status.state
                }
                Some(SessionEvent::Transfer(status)) if status.question.is_some() => {
                    let Stop::YesAfter(wait) = stop else {
                        panic!("asked unexpectedly: {status:?}");
                    };
                    tokio::time::sleep(wait).await;
                    let question = status.question.as_ref().unwrap().id();
                    manager.answer_transfer(id, question, true).unwrap();
                }
                Some(SessionEvent::Transfer(status))
                    if !matches!(stop, Stop::Nobody | Stop::YesAfter(_))
                        && !stopped
                        && status.state == TransferState::Running
                        && status.blocks >= 5 =>
                {
                    stopped = true;
                    match stop {
                        Stop::Here => manager.cancel_transfer(id).unwrap(),
                        Stop::There => {
                            canceller.write_all(&[0x18; 8]).unwrap();
                        }
                        Stop::Nobody | Stop::YesAfter(_) => {}
                    }
                }
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the transfer did not end in time: {program} {args:?} as {protocol:?},              last seen {last:?}"
        )
    });
    if matches!(stop, Stop::Nobody | Stop::YesAfter(_)) {
        let status = lrzsz.wait().unwrap();
        let said = fs::read_to_string(said.path()).unwrap_or_default();
        let said: Vec<&str> = said
            .split(['\r', '\n'])
            .filter(|line| {
                // Not the progress lines.
                !line.trim().is_empty()
                    && !line.contains("sectors/kbytes")
                    && !line.contains("Blocks received")
            })
            .collect();
        assert!(
            status.success(),
            "{program} failed ({status}); the session saw {last:?}; {program} said {said:?}"
        );
        // A clean line needs no retry: one means the session sat on what
        // the device sent until its timeout (#382).
        let retries = last.as_ref().map_or(0, |last| last.retries);
        assert_eq!(
            retries, 0,
            "{program} {args:?}: {last:?}; {program} said {said:?}"
        );
        if program == "sz" {
            // Its goodbye is part of the transfer: none of it is shown.
            canceller.write_all(b"after").unwrap();
            let shown = output_ending_with(&mut events, b"after").await;
            assert!(
                !shown.contains(&b'O'),
                "{args:?}: the terminal shows {:?}",
                String::from_utf8_lossy(&shown)
            );
        }
    } else {
        assert!(stopped, "the transfer ended before {program} was stopped");
        // The cancel bytes of the app can arrive while lrzsz reads the rest
        // of a block, and then it goes on to wait for its own timeouts (seen
        // on a slow runner): what the test asserts is how the session ended,
        // so lrzsz is given a moment and then stopped.
        for _ in 0..40 {
            if lrzsz.try_wait().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = lrzsz.kill();
        let _ = lrzsz.wait();
    }
    state
}

fn image() -> Vec<u8> {
    (0..70_000u32)
        .map(|index| (index * 31 % 256) as u8)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn receives_what_lrzsz_sends() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    fs::write(folder.join("image.bin"), &data).unwrap();
    fs::write(folder.join("notes.txt"), b"hello\n").unwrap();

    for (protocol, args, name) in [
        (ModemProtocol::Xmodem1k, &["-k", "image.bin"][..], "1k.bin"),
        (ModemProtocol::XmodemCrc, &["image.bin"][..], "crc.bin"),
        (ModemProtocol::Xmodem, &["image.bin"][..], "sum.bin"),
    ] {
        let to = folder.join(name);
        let state = transfer(
            folder,
            protocol,
            TransferAction::Receive(to.clone()),
            "sx",
            args,
        )
        .await;
        assert_eq!(state, TransferState::Done, "{protocol:?}");
        assert_eq!(fs::read(&to).unwrap(), data, "{protocol:?}");
    }

    let inbox = folder.join("inbox");
    fs::create_dir(&inbox).unwrap();
    let state = transfer(
        folder,
        ModemProtocol::Ymodem,
        TransferAction::Receive(inbox.clone()),
        "sb",
        &["image.bin", "notes.txt"],
    )
    .await;
    assert_eq!(state, TransferState::Done);
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data);
    assert_eq!(fs::read(inbox.join("notes.txt")).unwrap(), b"hello\n");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn sends_what_lrzsz_receives() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    let image = folder.join("image.bin");
    let notes = folder.join("notes.txt");
    fs::write(&image, &data).unwrap();
    fs::write(&notes, b"hello\n").unwrap();

    for (protocol, args) in [
        (ModemProtocol::Xmodem1k, &["-c", "1k.bin"][..]),
        (ModemProtocol::Xmodem, &["-c", "crc.bin"][..]),
        (ModemProtocol::Xmodem, &["sum.bin"][..]),
    ] {
        let state = transfer(
            folder,
            protocol,
            TransferAction::Send(vec![image.clone()]),
            "rx",
            args,
        )
        .await;
        assert_eq!(state, TransferState::Done, "{protocol:?} {args:?}");
        // XMODEM pads the last block; the receiver keeps the padding.
        let received = fs::read(folder.join(args.last().unwrap())).unwrap();
        assert_eq!(&received[..data.len()], data.as_slice(), "{args:?}");
    }

    let outbox = folder.join("outbox");
    fs::create_dir(&outbox).unwrap();
    let state = transfer(
        &outbox,
        ModemProtocol::Ymodem,
        TransferAction::Send(vec![image, notes]),
        "rb",
        &[],
    )
    .await;
    assert_eq!(state, TransferState::Done);
    assert_eq!(fs::read(outbox.join("image.bin")).unwrap(), data);
    assert_eq!(fs::read(outbox.join("notes.txt")).unwrap(), b"hello\n");
}

/// A file too long to end before the test stops it.
fn long_image() -> Vec<u8> {
    (0..4_000_000u32)
        .map(|index| (index * 31 % 256) as u8)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn a_cancel_from_either_side_ends_a_receive_and_leaves_no_file() {
    for (stop, by_device) in [(Stop::Here, false), (Stop::There, true)] {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(folder.join("long.bin"), long_image()).unwrap();
        let to = folder.join("received.bin");
        let state = transfer_stopped(
            folder,
            ModemProtocol::Xmodem1k,
            TransferAction::Receive(to.clone()),
            "sx",
            &["-k", "long.bin"],
            stop,
            false,
        )
        .await;
        assert_eq!(state, TransferState::Cancelled { by_device });
        assert!(!to.exists(), "a file cut short was kept");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn a_cancel_from_either_side_ends_a_send() {
    for (stop, by_device) in [(Stop::Here, false), (Stop::There, true)] {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let long = folder.join("long.bin");
        fs::write(&long, long_image()).unwrap();
        let state = transfer_stopped(
            folder,
            ModemProtocol::Xmodem1k,
            TransferAction::Send(vec![long]),
            "rx",
            &["-c", "received.bin"],
            stop,
            false,
        )
        .await;
        assert_eq!(state, TransferState::Cancelled { by_device });
    }
}

/// Bytes that never end in the padding byte (a file that does cannot be
/// received by XMODEM without a size; that is the protocol's).
fn bytes(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| match (index * 7 + 1) % 251 {
            0x1A => 0x1B,
            other => other as u8,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn a_file_whose_last_block_is_padded_loses_nothing_and_gains_nothing() {
    // One byte, a block less one, a block and one, two blocks and one.
    for length in [1usize, 127, 129, 1025] {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let data = bytes(length);
        let source = folder.join("file.bin");
        fs::write(&source, &data).unwrap();

        // Receiving: lrzsz pads with the end-of-file byte, the app cuts it.
        for (protocol, args) in [
            (ModemProtocol::XmodemCrc, &["file.bin"][..]),
            (ModemProtocol::Xmodem1k, &["-k", "file.bin"][..]),
        ] {
            let to = folder.join("got.bin");
            let state = transfer(
                folder,
                protocol,
                TransferAction::Receive(to.clone()),
                "sx",
                args,
            )
            .await;
            assert_eq!(state, TransferState::Done, "{length} {protocol:?}");
            assert_eq!(fs::read(&to).unwrap(), data, "{length} {protocol:?}");
        }

        // Sending: what lrzsz keeps beyond the file is the end-of-file byte.
        let outbox = folder.join("outbox");
        fs::create_dir(&outbox).unwrap();
        for (protocol, args) in [
            (ModemProtocol::Xmodem, &["-c", "sent.bin"][..]),
            (ModemProtocol::Xmodem1k, &["-c", "sent.bin"][..]),
        ] {
            let state = transfer(
                &outbox,
                protocol,
                TransferAction::Send(vec![source.clone()]),
                "rx",
                args,
            )
            .await;
            assert_eq!(state, TransferState::Done, "{length} {protocol:?}");
            let received = fs::read(outbox.join("sent.bin")).unwrap();
            assert_eq!(&received[..length], data.as_slice(), "{length}");
            assert!(
                received[length..].iter().all(|byte| *byte == 0x1A),
                "{length}: the padding is not the end-of-file byte"
            );
            assert!(received.len() - length < 1024, "{length}: too much padding");
        }
    }
}

/// Files YMODEM must keep exactly: it sends the size, so nothing is padding.
fn exact_files() -> Vec<(&'static str, Vec<u8>)> {
    let mut ends_in_sub = bytes(100);
    ends_in_sub.extend(std::iter::repeat_n(0x1A, 30));
    vec![
        ("empty.bin", Vec::new()),
        ("one128.bin", bytes(128)),
        ("one1024.bin", bytes(1024)),
        ("allsub.bin", vec![0x1A; 2000]),
        ("endsub.bin", ends_in_sub),
    ]
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn ymodem_keeps_exact_sizes_and_padding_bytes_both_ways() {
    for (name, data) in exact_files() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(folder.join(name), &data).unwrap();

        let inbox = folder.join("inbox");
        fs::create_dir(&inbox).unwrap();
        let state = transfer(
            folder,
            ModemProtocol::Ymodem,
            TransferAction::Receive(inbox.clone()),
            "sb",
            &[name],
        )
        .await;
        assert_eq!(state, TransferState::Done, "receive {name}");
        assert_eq!(fs::read(inbox.join(name)).unwrap(), data, "receive {name}");

        let outbox = folder.join("outbox");
        fs::create_dir(&outbox).unwrap();
        let state = transfer(
            &outbox,
            ModemProtocol::Ymodem,
            TransferAction::Send(vec![folder.join(name)]),
            "rb",
            &[],
        )
        .await;
        assert_eq!(state, TransferState::Done, "send {name}");
        assert_eq!(fs::read(outbox.join(name)).unwrap(), data, "send {name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn xmodem_moves_a_file_of_exactly_one_block_without_padding() {
    for (length, protocol, receive, send) in [
        (
            128usize,
            ModemProtocol::XmodemCrc,
            &["file.bin"][..],
            &["-c", "sent.bin"][..],
        ),
        (
            1024,
            ModemProtocol::Xmodem1k,
            &["-k", "file.bin"][..],
            &["-c", "sent.bin"][..],
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let data = bytes(length);
        let source = folder.join("file.bin");
        fs::write(&source, &data).unwrap();

        let to = folder.join("got.bin");
        let state = transfer(
            folder,
            protocol,
            TransferAction::Receive(to.clone()),
            "sx",
            receive,
        )
        .await;
        assert_eq!(state, TransferState::Done, "receive {length}");
        assert_eq!(fs::read(&to).unwrap(), data, "receive {length}");

        let outbox = folder.join("outbox");
        fs::create_dir(&outbox).unwrap();
        let state = transfer(
            &outbox,
            protocol,
            TransferAction::Send(vec![source]),
            "rx",
            send,
        )
        .await;
        assert_eq!(state, TransferState::Done, "send {length}");
        // A whole block: no padding block follows, nothing is added.
        assert_eq!(
            fs::read(outbox.join("sent.bin")).unwrap(),
            data,
            "send {length}"
        );
    }
}

/// XMODEM sends no size, so a receiver cannot tell the padding from data:
/// the app takes the end-of-file bytes at the end of the last block as
/// padding and cuts them (a limit of the protocol, and why binary files go
/// by YMODEM). Only the last block's: when such bytes reach back over a
/// block boundary, the ones in the earlier block stay.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn xmodem_cuts_the_end_of_file_bytes_of_the_last_block_only() {
    // 110 bytes ending in 10 of them: one block, all of them cut.
    // 130 bytes ending in 30: the second block is only those, and goes; the
    // 28 at the end of the first block stay.
    for (tail, expected) in [(10usize, 100usize), (30, 128)] {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let mut data = bytes(100);
        let head = data.clone();
        data.extend(std::iter::repeat_n(0x1A, tail));
        fs::write(folder.join("file.bin"), &data).unwrap();
        let to = folder.join("got.bin");
        let state = transfer(
            folder,
            ModemProtocol::XmodemCrc,
            TransferAction::Receive(to.clone()),
            "sx",
            &["file.bin"],
        )
        .await;
        assert_eq!(state, TransferState::Done, "{tail}");
        let got = fs::read(&to).unwrap();
        assert_eq!(got.len(), expected, "{tail}");
        assert_eq!(&got[..100], head.as_slice(), "{tail}");
        assert!(got[100..].iter().all(|byte| *byte == 0x1A), "{tail}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn zmodem_receives_what_lrzsz_sz_sends() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    fs::write(folder.join("image.bin"), &data).unwrap();
    fs::write(folder.join("notes.txt"), b"hello\n").unwrap();
    fs::write(folder.join("empty.bin"), b"").unwrap();

    // CRC-32 and the subpackets `sz` chooses, then its 8 KiB ones.
    for (index, args) in [
        &["image.bin", "notes.txt", "empty.bin"][..],
        &["-8", "image.bin"][..],
    ]
    .into_iter()
    .enumerate()
    {
        let inbox = folder.join(format!("inbox{index}"));
        fs::create_dir(&inbox).unwrap();
        let state = transfer(
            folder,
            ModemProtocol::Zmodem,
            TransferAction::Receive(inbox.clone()),
            "sz",
            args,
        )
        .await;
        assert_eq!(state, TransferState::Done, "{args:?}");
        assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data, "{args:?}");
        if index == 0 {
            assert_eq!(fs::read(inbox.join("notes.txt")).unwrap(), b"hello\n");
            assert_eq!(fs::read(inbox.join("empty.bin")).unwrap(), b"");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn zmodem_sends_what_lrzsz_rz_receives() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    let image = folder.join("image.bin");
    let notes = folder.join("notes.txt");
    let empty = folder.join("empty.bin");
    fs::write(&image, &data).unwrap();
    fs::write(&notes, b"hello\n").unwrap();
    fs::write(&empty, b"").unwrap();
    let outbox = folder.join("outbox");
    fs::create_dir(&outbox).unwrap();
    let state = transfer(
        &outbox,
        ModemProtocol::Zmodem,
        TransferAction::Send(vec![image, notes, empty]),
        "rz",
        &[],
    )
    .await;
    assert_eq!(state, TransferState::Done);
    assert_eq!(fs::read(outbox.join("image.bin")).unwrap(), data);
    assert_eq!(fs::read(outbox.join("notes.txt")).unwrap(), b"hello\n");
    assert_eq!(fs::read(outbox.join("empty.bin")).unwrap(), b"");
}

/// A receive cut short goes on from its part file: the app asks `sz` for
/// the rest with ZRPOS, and `sz` seeks there.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn zmodem_resumes_a_receive_from_lrzsz_sz() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    fs::write(folder.join("image.bin"), &data).unwrap();
    let inbox = folder.join("inbox");
    fs::create_dir(&inbox).unwrap();
    // Named for the file `sz` states (its size and time), as the session
    // names a part file it keeps.
    let modified = fs::metadata(folder.join("image.bin"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let part = inbox.join(support::zmodem::part_file(
        "image.bin",
        data.len() as u64,
        modified,
    ));
    fs::write(&part, &data[..30_000]).unwrap();
    let state = transfer_resuming(
        folder,
        TransferAction::Receive(inbox.clone()),
        "sz",
        &["image.bin"],
    )
    .await;
    assert_eq!(state, TransferState::Done);
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data);
    assert!(!part.exists());
}

/// A receive that asks the user before the next file (#351) keeps `sz`
/// offering it for longer than its ten seconds of patience, and takes the
/// file once the user says yes.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn zmodem_keeps_lrzsz_sz_waiting_while_the_user_is_asked() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let data = image();
    fs::write(folder.join("image.bin"), &data).unwrap();
    fs::write(folder.join("notes.txt"), b"hello\n").unwrap();
    let inbox = folder.join("inbox");
    fs::create_dir(&inbox).unwrap();
    let state = transfer_stopped(
        folder,
        ModemProtocol::Zmodem,
        TransferAction::Receive(inbox.clone()),
        "sz",
        &["notes.txt", "image.bin"],
        Stop::YesAfter(Duration::from_secs(15)),
        false,
    )
    .await;
    assert_eq!(state, TransferState::Done);
    assert_eq!(fs::read(inbox.join("notes.txt")).unwrap(), b"hello\n");
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data);
}

/// `rz` started from a shell on a terminal of its own, as on a device: a
/// line typed during the send, by the user or a paste, is the shell's. `rz`
/// takes what comes with the closing `OO`, and throws away what comes until
/// it has given the terminal back (seen on cEOS, #508).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz"]
async fn a_line_typed_during_a_send_reaches_the_shell() {
    let folder = tempfile::tempdir().unwrap();
    let sent = tempfile::tempdir().unwrap();
    let image_file = sent.path().join("image.bin");
    fs::write(&image_file, image()).unwrap();
    let (line_master, _line_end, line) = pty();
    let (shell_master, shell_end, _) = pty();
    let stop = Arc::new(AtomicBool::new(false));
    let relays = [
        (line_master.try_clone(), shell_master.try_clone()),
        (shell_master.try_clone(), line_master.try_clone()),
    ]
    .map(|(from, to)| {
        let stop = stop.clone();
        std::thread::spawn(move || relay(from.unwrap(), to.unwrap(), stop))
    });
    let manager = SessionManager::new(known_hosts());
    let target = SerialTarget {
        port: line.display().to_string(),
        parameters: SerialParameters::default(),
    };
    let (id, mut events) = manager.open(
        SessionTarget::Serial(target),
        TerminalSize { cols: 80, rows: 24 },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let shell_end = fs::File::from(shell_end);
    let mut shell = Command::new("setsid")
        .args(["--ctty", "bash", "--norc", "--noprofile", "-i"])
        .env("PS1", "r1$ ")
        .current_dir(folder.path())
        .stdin(shell_end.try_clone().unwrap())
        .stdout(shell_end.try_clone().unwrap())
        .stderr(shell_end)
        .spawn()
        .unwrap();
    let mut shown = String::new();
    for round in 0..5 {
        manager.write(id, b"rz -y\r".to_vec()).unwrap();
        let mut state = None;
        let wanted = format!("typed-{round}-42");
        let done = tokio::time::timeout(WAIT, async {
            let mut started = false;
            while !shown.contains(&wanted) {
                match events.next().await {
                    Some(SessionEvent::ZmodemOffer(_)) if !started => {
                        started = true;
                        let request = TransferRequest {
                            protocol: ModemProtocol::Zmodem,
                            action: TransferAction::Send(vec![image_file.clone()]),
                            timeouts: TransferTimeouts::default(),
                            resume: false,
                            limits: ReceiveLimits::default(),
                        };
                        manager.start_transfer(id, request).await.unwrap();
                        let typed = format!("echo typed-{round}-$((40+2))\r");
                        manager.write(id, typed.into_bytes()).unwrap();
                    }
                    Some(SessionEvent::Transfer(status)) => state = Some(status.state),
                    Some(SessionEvent::Output(bytes)) => {
                        events.acknowledge(bytes.len());
                        shown.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        })
        .await;
        assert!(done.is_ok(), "round {round}, {state:?}: {shown:?}");
        assert_eq!(state, Some(TransferState::Done));
        let got = fs::read(folder.path().join("image.bin")).unwrap();
        assert!(got == image(), "round {round}: the file changed");
    }
    let _ = shell.kill();
    let _ = shell.wait();
    stop.store(true, Ordering::Relaxed);
    for relay in relays {
        let _ = relay.join();
    }
}
