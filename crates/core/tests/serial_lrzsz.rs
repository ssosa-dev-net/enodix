//! XMODEM and YMODEM against lrzsz (`sx`, `rx`, `sb`, `rb`), the
//! implementation most devices' boot loaders were tested with, through the
//! system's serial driver on a `socat` pseudo terminal pair (#47). Unix
//! only, and opt in, as it needs both programs installed:
//!
//! ```text
//! sudo apt install lrzsz socat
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
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use enodix_core::session::{
    ModemProtocol, SerialParameters, SerialTarget, SessionEvent, SessionManager, SessionState,
    SessionTarget, TerminalSize, TransferAction, TransferRequest, TransferState, TransferTimeouts,
};
use support::{known_hosts, next_state, WAIT};

/// A `socat` pseudo terminal pair: the app opens one end, lrzsz the other.
struct Pair {
    socat: Child,
    line: PathBuf,
    device: PathBuf,
}

impl Pair {
    fn new(folder: &Path) -> Self {
        let line = folder.join("line");
        let device = folder.join("device");
        let socat = Command::new("socat")
            .arg(format!("pty,raw,echo=0,link={}", line.display()))
            .arg(format!("pty,raw,echo=0,link={}", device.display()))
            .stderr(Stdio::null())
            .spawn()
            .expect("socat is not installed");
        for _ in 0..100 {
            if line.exists() && device.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // The app takes only a port's own name (a `/dev/pts/<n>` here, #90),
        // not a link to it in a temporary folder.
        let line = fs::canonicalize(&line).expect("socat made no pty");
        Self {
            socat,
            line,
            device,
        }
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = self.socat.kill();
        let _ = self.socat.wait();
    }
}

/// Who stops a transfer once blocks are moving.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    /// Nobody: it runs to its end.
    Nobody,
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
    transfer_stopped(folder, protocol, action, program, args, Stop::Nobody).await
}

/// [`transfer`], stopped by `stop` after a few blocks.
async fn transfer_stopped(
    folder: &Path,
    protocol: ModemProtocol,
    action: TransferAction,
    program: &str,
    args: &[&str],
    stop: Stop,
) -> TransferState {
    let pair = Pair::new(folder);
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
    let device = fs::File::options()
        .read(true)
        .write(true)
        .open(&pair.device)
        .unwrap();
    let mut canceller = device.try_clone().unwrap();
    let mut lrzsz = Command::new(program)
        .args(args)
        .current_dir(folder)
        .stdin(device.try_clone().unwrap())
        .stdout(device)
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| panic!("{program} (lrzsz) cannot start: {error}"));
    manager
        .start_transfer(
            id,
            TransferRequest {
                protocol,
                action,
                timeouts: TransferTimeouts::default(),
            },
        )
        .await
        .unwrap();
    let mut stopped = false;
    let state = tokio::time::timeout(WAIT * 6, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) if status.state.ended() => {
                    return status.state
                }
                Some(SessionEvent::Transfer(status))
                    if stop != Stop::Nobody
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
                        Stop::Nobody => {}
                    }
                }
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .expect("the transfer did not end in time");
    if stop == Stop::Nobody {
        assert!(lrzsz.wait().unwrap().success(), "{program} failed");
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
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
        )
        .await;
        assert_eq!(state, TransferState::Cancelled { by_device });
        assert!(!to.exists(), "a file cut short was kept");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
#[ignore = "needs lrzsz and socat"]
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
