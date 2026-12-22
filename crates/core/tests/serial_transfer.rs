//! XMODEM and YMODEM file transfers on a serial session (#47), against a
//! device that speaks the protocols (`support::modem`) on a virtual serial
//! port pair (`support::serial`): clean transfers both ways in each
//! variant, a damaged block that is sent again, a cancel from either side,
//! a device that falls silent, and the terminal getting the line back,
//! all through the public API only.

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::session::{
    ModemProtocol, OutputOptions, ReceiveLimits, SerialParameters, SerialTarget, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
    TransferAction, TransferDirection, TransferError, TransferQuestion, TransferRequest,
    TransferState, TransferStatus, TransferTimeouts,
};
use support::modem::{DropByte, Ended, Faults, ModemDevice, Role, Seen, CAN, EOT, NAK, SUB};
use support::serial::{VirtualDevice, VirtualSerialPorts};
use support::{known_hosts, next_state, output_ending_with, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Short waits, so a device that falls silent fails a test quickly.
const QUICK: TransferTimeouts = TransferTimeouts {
    start: Duration::from_secs(5),
    reply: Duration::from_millis(300),
    retries: 3,
};

struct Console {
    _ports: VirtualSerialPorts,
    device: VirtualDevice,
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
    folder: TempDir,
}

/// A session on `COM3`, at the device's prompt.
async fn console() -> Console {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM3", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let target = SerialTarget {
        port: "COM3".into(),
        parameters: SerialParameters::default(),
    };
    let (id, mut events) = manager.open(SessionTarget::Serial(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    device.send(b"\r\nrommon 1 >").unwrap();
    output_ending_with(&mut events, b"rommon 1 >").await;
    Console {
        _ports: ports,
        device,
        manager,
        id,
        events,
        folder: tempfile::tempdir().unwrap(),
    }
}

/// Bytes that look like a file, never ending in the padding byte.
fn contents(length: usize, seed: u8) -> Vec<u8> {
    (0..length)
        .map(|index| ((index * 7 + usize::from(seed)) % 251) as u8)
        .map(|byte| if byte == SUB { 0x55 } else { byte })
        .collect()
}

/// What a transfer reported until it ended, and any terminal output
/// meanwhile.
struct Reported {
    statuses: Vec<TransferStatus>,
    /// Terminal output from before the transfer was in place (its first
    /// status): what the device sent before the user started it, which
    /// is the terminal's, as a device already asking to start does.
    before: Vec<u8>,
    /// Terminal output once the transfer was in place: none is promised.
    output: Vec<u8>,
}

impl Reported {
    fn last(&self) -> &TransferStatus {
        self.statuses.last().unwrap()
    }
}

async fn until_ended(events: &mut SessionEvents) -> Reported {
    let mut reported = Reported {
        statuses: Vec::new(),
        before: Vec::new(),
        output: Vec::new(),
    };
    tokio::time::timeout(WAIT * 2, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) => {
                    let ended = status.state.ended();
                    reported.statuses.push(status);
                    if ended {
                        return;
                    }
                }
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    if reported.statuses.is_empty() {
                        reported.before.extend_from_slice(&bytes);
                    } else {
                        reported.output.extend_from_slice(&bytes);
                    }
                }
                other => panic!("expected the transfer's progress, got {other:?}"),
            }
        }
    })
    .await
    .expect("the transfer did not end in time");
    reported
}

async fn start(console: &Console, protocol: ModemProtocol, action: TransferAction) {
    start_with(console, protocol, action, TransferTimeouts::default()).await;
}

async fn start_with(
    console: &Console,
    protocol: ModemProtocol,
    action: TransferAction,
    timeouts: TransferTimeouts,
) {
    console
        .manager
        .start_transfer(
            console.id,
            TransferRequest {
                protocol,
                action,
                timeouts,
                resume: false,
                limits: enodix_core::session::ReceiveLimits::default(),
            },
        )
        .await
        .unwrap();
}

fn write_file(console: &Console, name: &str, data: &[u8]) -> PathBuf {
    let path = console.folder.path().join(name);
    fs::write(&path, data).unwrap();
    path
}

/// The terminal has the line again: the device's output reaches it.
async fn terminal_is_back(console: &mut Console) {
    console.device.send(b"\r\nrommon 2 >").unwrap();
    output_ending_with(&mut console.events, b"rommon 2 >").await;
}

fn received(seen: &Seen) -> &[(String, Vec<u8>)] {
    match &seen.ended {
        Ended::Done(files) => files,
        other => panic!("the device's side did not finish: {other:?}"),
    }
}

#[tokio::test]
async fn xmodem_sends_a_file_with_the_checksum_a_device_asks_for() {
    let mut console = console().await;
    let data = contents(1000, 1);
    let file = write_file(&console, "config.txt", &data);
    let device = ModemDevice::spawn(
        &console.device,
        Role::ReceiveXmodem,
        Faults {
            checksum_only: true,
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::Xmodem,
        TransferAction::Send(vec![file]),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    let mut expected = data.clone();
    expected.resize(1024, SUB);
    assert_eq!(received(&seen), [(String::new(), expected)]);
    assert!(!seen.crc);
    assert_eq!(seen.block_sizes, vec![128; 8]);
    let last = reported.last();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.direction, TransferDirection::Send);
    assert_eq!((last.bytes, last.blocks, last.retries), (1000, 8, 0));
    assert_eq!(last.file.as_deref(), Some("config.txt"));
    assert_eq!(last.file_size, Some(1000));
    assert_eq!(last.files_done, 1);
    // Progress as it went: block by block.
    let blocks: Vec<u64> = reported
        .statuses
        .iter()
        .map(|status| status.blocks)
        .collect();
    assert!(blocks.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(blocks.contains(&4), "progress block by block: {blocks:?}");
    // The device asks from the moment it is spawned: a request that comes
    // before the transfer is in place is the terminal's, as on a real line
    // where the user starts the send once the device is asking. Nothing
    // else may reach the terminal, and nothing once the transfer runs.
    assert!(
        reported.before.iter().all(|&byte| byte == NAK),
        "the terminal saw {:?} before the transfer",
        reported.before
    );
    assert!(
        reported.output.is_empty(),
        "the terminal saw {:?}",
        reported.output
    );
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn xmodem_1k_sends_large_blocks_with_a_crc_and_a_short_last_one() {
    let mut console = console().await;
    let data = contents(2100, 2);
    let file = write_file(&console, "image.bin", &data);
    let device = ModemDevice::spawn(&console.device, Role::ReceiveXmodem, Faults::default());
    start(
        &console,
        ModemProtocol::Xmodem1k,
        TransferAction::Send(vec![file]),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert!(seen.crc);
    // 2100 = 1024 + 1024 + 52: the end fits a 128-byte block.
    assert_eq!(seen.block_sizes, vec![1024, 1024, 128]);
    let mut expected = data.clone();
    expected.resize(2176, SUB);
    assert_eq!(received(&seen)[0].1, expected);
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(reported.last().bytes, 2100);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn a_block_the_device_refuses_is_sent_again() {
    let mut console = console().await;
    let data = contents(600, 3);
    let file = write_file(&console, "config.txt", &data);
    let device = ModemDevice::spawn(
        &console.device,
        Role::ReceiveXmodem,
        Faults {
            damage_block: Some(2),
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::XmodemCrc,
        TransferAction::Send(vec![file]),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(&received(&seen)[0].1[..600], data.as_slice());
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(reported.last().retries, 1);
    assert_eq!(reported.last().blocks, 5);
}

#[tokio::test]
async fn xmodem_receives_a_file_and_a_damaged_block_is_asked_for_again() {
    let mut console = console().await;
    let data = contents(3000, 4);
    let to = console.folder.path().join("running-config");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: data.clone(),
            large: true,
        },
        Faults {
            damage_block: Some(2),
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::Xmodem1k,
        TransferAction::Receive(to.clone()),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    assert!(seen.crc);
    // The padding of the last block is gone.
    assert_eq!(fs::read(&to).unwrap(), data);
    let last = reported.last();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.direction, TransferDirection::Receive);
    assert_eq!(last.retries, 1);
    assert_eq!(last.blocks, 3);
    assert_eq!(last.saved, vec![to]);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn xmodem_crc_falls_back_to_the_checksum_for_an_old_sender() {
    let mut console = console().await;
    let data = contents(300, 5);
    let to = console.folder.path().join("old.txt");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: data.clone(),
            large: false,
        },
        Faults {
            ignore_crc_requests: true,
            ..Faults::default()
        },
    );
    start_with(
        &console,
        ModemProtocol::XmodemCrc,
        TransferAction::Receive(to.clone()),
        QUICK,
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert!(!seen.crc);
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(fs::read(&to).unwrap(), data);
}

#[tokio::test]
async fn xmodem_crc_keeps_the_crc_once_the_sender_answered_in_it() {
    // The first block, sent in CRC, is cut short three times: asking for
    // it again, the session stays with the CRC the sender chose.
    let mut console = console().await;
    let data = contents(300, 5);
    let to = console.folder.path().join("flaky.txt");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: data.clone(),
            large: false,
        },
        Faults {
            drop_byte: Some(DropByte {
                block: 1,
                index: 50,
                times: 3,
                resend_after: None,
            }),
            ..Faults::default()
        },
    );
    start_with(
        &console,
        ModemProtocol::XmodemCrc,
        TransferAction::Receive(to.clone()),
        QUICK,
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(reported.last().state, TransferState::Done);
    assert!(seen.crc);
    assert_eq!(fs::read(&to).unwrap(), data);
}

/// A binary file of four 128-byte blocks whose third one begins with
/// `start`: bytes that are control bytes where a block would start.
fn binary_with(start: &[u8]) -> Vec<u8> {
    let mut data = contents(4 * 128 - 20, 10);
    data[256..256 + start.len()].copy_from_slice(start);
    data
}

/// Receives `data` with XMODEM-CRC from a device that misbehaves as
/// `faults` says, with the usual timeouts; what was reported, and what the
/// device saw.
async fn receive_xmodem(console: &mut Console, data: &[u8], faults: Faults) -> (Reported, Seen) {
    let to = console.folder.path().join("image.bin");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: data.to_vec(),
            large: false,
        },
        faults,
    );
    start(
        console,
        ModemProtocol::XmodemCrc,
        TransferAction::Receive(to.clone()),
    )
    .await;
    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    (reported, seen)
}

#[tokio::test]
async fn a_block_whose_start_is_damaged_is_not_read_as_an_end_or_a_cancel() {
    // The SOH of block 3 arrives damaged, so its number, complement and
    // data come where a block would start: an EOT or two CANs in them are
    // the file's, not the end of the file or the device cancelling.
    for start in [&[EOT][..], &[CAN, CAN][..]] {
        let mut console = console().await;
        let data = binary_with(start);
        let (reported, seen) = receive_xmodem(
            &mut console,
            &data,
            Faults {
                damage_start: Some(3),
                ..Faults::default()
            },
        )
        .await;
        assert_eq!(reported.last().state, TransferState::Done, "{start:?}");
        assert_eq!(seen.ended, Ended::Done(Vec::new()));
        assert_eq!(
            fs::read(console.folder.path().join("image.bin")).unwrap(),
            data
        );
        assert_eq!((reported.last().blocks, reported.last().retries), (4, 1));
        terminal_is_back(&mut console).await;
    }
}

#[tokio::test]
async fn a_block_without_its_start_is_not_read_as_an_end() {
    // Block 4 loses its SOH: its number, 4, is an EOT where a block would
    // start, with the rest of the block right behind it.
    let mut console = console().await;
    let data = binary_with(&[]);
    let (reported, seen) = receive_xmodem(
        &mut console,
        &data,
        Faults {
            drop_byte: Some(DropByte {
                block: 4,
                index: 0,
                times: 1,
                resend_after: None,
            }),
            ..Faults::default()
        },
    )
    .await;
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    assert_eq!(
        fs::read(console.folder.path().join("image.bin")).unwrap(),
        data
    );
    assert_eq!(reported.last().retries, 1);
}

#[tokio::test]
async fn a_block_cut_short_and_sent_again_is_asked_for_once_the_line_is_quiet() {
    // Block 3 loses a byte and the device, not waiting for an answer,
    // sends it again: the first byte of the second copy completes the
    // first, and the rest of the copy must not be read as control bytes.
    for start in [&[EOT][..], &[CAN, CAN][..]] {
        let mut console = console().await;
        let data = binary_with(start);
        let (reported, seen) = receive_xmodem(
            &mut console,
            &data,
            Faults {
                drop_byte: Some(DropByte {
                    block: 3,
                    index: 60,
                    times: 1,
                    resend_after: Some(Duration::from_millis(200)),
                }),
                ..Faults::default()
            },
        )
        .await;
        assert_eq!(reported.last().state, TransferState::Done, "{start:?}");
        assert_eq!(seen.ended, Ended::Done(Vec::new()));
        assert_eq!(
            fs::read(console.folder.path().join("image.bin")).unwrap(),
            data
        );
        assert_eq!(reported.last().blocks, 4);
    }
}

#[tokio::test]
async fn a_ymodem_block_whose_start_is_damaged_is_not_read_as_a_cancel() {
    let mut console = console().await;
    let mut data = contents(4000, 11);
    data[2048..2050].copy_from_slice(&[CAN, CAN]);
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![("flash.bin".into(), data.clone())],
        },
        Faults {
            damage_start: Some(3),
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
    )
    .await;
    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    assert_eq!(
        fs::read(console.folder.path().join("flash.bin")).unwrap(),
        data
    );
}

#[tokio::test]
async fn a_ymodem_receive_refuses_a_device_sending_xmodem() {
    let mut console = console().await;
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: contents(1000, 12),
            large: true,
        },
        Faults::default(),
    );
    start_with(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
        QUICK,
    )
    .await;
    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert!(
        matches!(&reported.last().state, TransferState::Failed { reason } if reason.contains("XMODEM")),
        "{:?}",
        reported.last().state
    );
    // Told at its first block, not after the whole file.
    assert_eq!(seen.ended, Ended::CancelledBySession);
    assert_eq!(seen.blocks, 0);
    assert_eq!(fs::read_dir(console.folder.path()).unwrap().count(), 0);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn ymodem_sends_a_batch_with_each_name_and_size() {
    let mut console = console().await;
    let first = contents(5000, 6);
    let second = contents(10, 7);
    let files = vec![
        write_file(&console, "c2960-lanbase.bin", &first),
        write_file(&console, "vlan.dat", &second),
    ];
    let device = ModemDevice::spawn(&console.device, Role::ReceiveYmodem, Faults::default());
    start(&console, ModemProtocol::Ymodem, TransferAction::Send(files)).await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(
        received(&seen),
        [
            ("c2960-lanbase.bin".to_string(), first.clone()),
            ("vlan.dat".to_string(), second.clone()),
        ]
    );
    let sizes: Vec<_> = seen
        .headers
        .iter()
        .map(|(name, field)| (name.as_str(), field.split(' ').next().unwrap()))
        .collect();
    assert_eq!(sizes, [("c2960-lanbase.bin", "5000"), ("vlan.dat", "10")]);
    let last = reported.last();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!((last.files_done, last.files_total), (2, Some(2)));
    assert_eq!(last.bytes, 5010);
    // The progress named each file in turn.
    let names: Vec<_> = reported
        .statuses
        .iter()
        .filter_map(|status| status.file.as_deref())
        .collect();
    assert!(names.contains(&"c2960-lanbase.bin") && names.contains(&"vlan.dat"));
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn ymodem_receives_a_batch_into_a_folder_without_replacing_anything() {
    let mut console = console().await;
    let first = contents(1500, 8);
    // Ends in padding bytes that are part of the file: the size keeps them.
    let mut second = contents(200, 9);
    second.extend_from_slice(&[SUB, SUB]);
    fs::write(console.folder.path().join("startup-config"), b"mine").unwrap();
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![
                ("startup-config".into(), first.clone()),
                ("../../escape.bin".into(), second.clone()),
            ],
        },
        Faults::default(),
    );
    start(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    let folder = console.folder.path();
    assert_eq!(fs::read(folder.join("startup-config")).unwrap(), b"mine");
    assert_eq!(fs::read(folder.join("startup-config (2)")).unwrap(), first);
    // A path is not a plain file name: refused as ZMODEM refuses it
    // (#421), and written nowhere, in the folder or above it.
    assert_eq!(files_in(&console), ["startup-config", "startup-config (2)"]);
    assert!(!folder.parent().unwrap().join("escape.bin").exists());
    let last = reported.last();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.saved, vec![folder.join("startup-config (2)")]);
    assert_eq!(
        last.skipped,
        ["\"../../escape.bin\": a path, not a plain file name"]
    );
    assert_eq!(last.files_skipped, 1);
    assert_eq!(last.bytes, 1500);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn ymodem_skips_a_name_with_invisible_or_turning_characters_and_goes_on() {
    let mut console = console().await;
    let turned = contents(300, 10);
    let hidden = contents(200, 11);
    let plain = contents(100, 12);
    // U+202E turns the text around: `cfg<U+202E>nib.exe` reads as
    // `cfgexe.bin`. U+200B shows as nothing.
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![
                ("cfg\u{202e}nib.exe".into(), turned),
                ("run\u{200b}ning-config".into(), hidden),
                ("vlan.dat".into(), plain.clone()),
            ],
        },
        Faults::default(),
    );
    start(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    // The device sent the whole batch: nothing failed.
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    let folder = console.folder.path();
    // Only the plain name was written; no part file is left either.
    assert_eq!(files_in(&console), ["vlan.dat"]);
    assert_eq!(fs::read(folder.join("vlan.dat")).unwrap(), plain);
    let last = reported.last();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.saved, vec![folder.join("vlan.dat")]);
    // In ZMODEM's words, the name escaped so what hides in it shows.
    let why = "a character that shows as nothing or turns the text around";
    assert_eq!(
        last.skipped,
        [
            format!("\"cfg\\u{{202e}}nib.exe\": {why}"),
            format!("\"run\\u{{200b}}ning-config\": {why}"),
        ]
    );
    assert_eq!(last.files_skipped, 2);
    assert_eq!(last.bytes, 100);
    terminal_is_back(&mut console).await;
}

/// A YMODEM batch whose first file is refused for its name, run to its
/// end: the folder's files and the transfer's last status.
async fn ymodem_after_a_refused_first_file(
    console: &mut Console,
    refused: Vec<u8>,
    plain: &[u8],
    faults: Faults,
) -> TransferStatus {
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![
                ("flash:config.text".into(), refused),
                ("vlan.dat".into(), plain.to_vec()),
            ],
        },
        faults,
    );
    start(
        console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
    )
    .await;
    let reported = until_ended(&mut console.events).await;
    let seen = device.await.unwrap();
    assert_eq!(seen.ended, Ended::Done(Vec::new()));
    assert_eq!(files_in(console), ["vlan.dat"]);
    assert_eq!(
        fs::read(console.folder.path().join("vlan.dat")).unwrap(),
        plain
    );
    let last = reported.last().clone();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.saved, vec![console.folder.path().join("vlan.dat")]);
    assert_eq!(
        last.skipped,
        ["\"flash:config.text\": a drive or a stream, not a plain file name"]
    );
    assert_eq!(last.files_skipped, 1);
    last
}

#[tokio::test]
async fn ymodem_acknowledges_a_refused_files_end_again_when_its_ack_was_lost() {
    let mut console = console().await;
    let plain = contents(100, 14);
    // The batch's first file is refused, so nothing was saved yet and no
    // block of the next file has come: its EOT, sent again, is still
    // acknowledged, or the device would wait for ever.
    let last = ymodem_after_a_refused_first_file(
        &mut console,
        contents(300, 13),
        &plain,
        Faults {
            lose_eot_ack: Some(0),
            ..Faults::default()
        },
    )
    .await;
    assert_eq!(last.bytes, 100);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn ymodem_drops_a_refused_file_of_more_than_255_blocks() {
    let mut console = console().await;
    let plain = contents(100, 16);
    // 300 blocks of 1 KiB: the block number wraps past 255 while the
    // file is dropped.
    let last = ymodem_after_a_refused_first_file(
        &mut console,
        contents(300 * 1024, 15),
        &plain,
        Faults::default(),
    )
    .await;
    assert_eq!(last.bytes, 100);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn cancelling_tells_the_device_and_gives_the_terminal_back_with_what_was_typed() {
    let mut console = console().await;
    let to = console.folder.path().join("big.bin");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: contents(200_000, 10),
            large: true,
        },
        Faults::default(),
    );
    start(
        &console,
        ModemProtocol::Xmodem1k,
        TransferAction::Receive(to.clone()),
    )
    .await;

    // Typed while the transfer runs: held, not mixed into the protocol.
    console
        .manager
        .write(console.id, b"show version\r".to_vec())
        .unwrap();
    let blocks_moving = tokio::time::timeout(WAIT, async {
        loop {
            match console.events.next().await {
                Some(SessionEvent::Transfer(status)) if status.blocks >= 2 => return,
                Some(SessionEvent::Transfer(_)) => {}
                other => panic!("expected the transfer's progress, got {other:?}"),
            }
        }
    })
    .await;
    assert!(blocks_moving.is_ok(), "no blocks went through");
    console.manager.cancel_transfer(console.id).unwrap();

    let reported = until_ended(&mut console.events).await;
    assert_eq!(
        reported.last().state,
        TransferState::Cancelled { by_device: false }
    );
    let seen = device.await.unwrap();
    assert_eq!(seen.ended, Ended::CancelledBySession);
    assert!(
        seen.after.ends_with(b"show version\r"),
        "the device got {:?} after the cancel",
        String::from_utf8_lossy(&seen.after)
    );
    // The file cut short is not left behind.
    assert!(!to.exists());
    assert!(reported.last().saved.is_empty());
    terminal_is_back(&mut console).await;
}

/// The files in the test folder, sorted: nothing left over.
fn files_in(console: &Console) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(console.folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_xmodem_receive_replaces_a_file_only_once_it_completes() {
    let mut console = console().await;
    let to = console.folder.path().join("startup-config");
    fs::write(&to, b"the config of yesterday").unwrap();

    // Cancelled: the file there stays as it was.
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: contents(200_000, 13),
            large: true,
        },
        Faults::default(),
    );
    start(
        &console,
        ModemProtocol::Xmodem1k,
        TransferAction::Receive(to.clone()),
    )
    .await;
    tokio::time::timeout(WAIT, async {
        loop {
            match console.events.next().await {
                Some(SessionEvent::Transfer(status)) if status.blocks >= 2 => return,
                Some(SessionEvent::Transfer(_)) => {}
                other => panic!("expected the transfer's progress, got {other:?}"),
            }
        }
    })
    .await
    .expect("no blocks went through");
    console.manager.cancel_transfer(console.id).unwrap();
    let reported = until_ended(&mut console.events).await;
    assert_eq!(
        reported.last().state,
        TransferState::Cancelled { by_device: false }
    );
    assert_eq!(device.await.unwrap().ended, Ended::CancelledBySession);
    assert_eq!(fs::read(&to).unwrap(), b"the config of yesterday");
    assert_eq!(files_in(&console), ["startup-config"]);

    // Completed: it is replaced.
    let data = contents(700, 14);
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: data.clone(),
            large: false,
        },
        Faults::default(),
    );
    start(
        &console,
        ModemProtocol::XmodemCrc,
        TransferAction::Receive(to.clone()),
    )
    .await;
    let reported = until_ended(&mut console.events).await;
    assert_eq!(reported.last().state, TransferState::Done);
    assert_eq!(device.await.unwrap().ended, Ended::Done(Vec::new()));
    assert_eq!(fs::read(&to).unwrap(), data);
    assert_eq!(files_in(&console), ["startup-config"]);
    terminal_is_back(&mut console).await;
}

/// Starts a receive with `limits`.
async fn receive_limited(
    console: &Console,
    protocol: ModemProtocol,
    to: PathBuf,
    limits: ReceiveLimits,
) -> Result<(), TransferError> {
    let request = TransferRequest {
        protocol,
        action: TransferAction::Receive(to),
        timeouts: TransferTimeouts::default(),
        resume: false,
        limits,
    };
    console.manager.start_transfer(console.id, request).await
}

/// The next status that asks the user something.
async fn until_asked(events: &mut SessionEvents) -> TransferStatus {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) => {
                    assert!(!status.state.ended(), "ended unasked: {status:?}");
                    if status.question.is_some() {
                        return status;
                    }
                }
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                other => panic!("expected the transfer's progress, got {other:?}"),
            }
        }
    })
    .await
    .expect("nothing was asked")
}

/// An XMODEM sender says no size: past the total the transfer ends, and the
/// file already there stays as it was (#351, #136).
#[tokio::test]
async fn an_xmodem_receive_past_its_total_ends_and_keeps_nothing() {
    let mut console = console().await;
    let to = console.folder.path().join("startup-config");
    fs::write(&to, b"mine").unwrap();
    let limits = ReceiveLimits {
        bytes: 5 * 1024,
        ..ReceiveLimits::default()
    };
    for (length, whole) in [(5 * 1024, true), (5 * 1024 + 1, false)] {
        fs::write(&to, b"mine").unwrap();
        let data = contents(length, 21);
        let device = ModemDevice::spawn(
            &console.device,
            Role::SendXmodem {
                data: data.clone(),
                large: true,
            },
            Faults::default(),
        );
        receive_limited(&console, ModemProtocol::Xmodem1k, to.clone(), limits)
            .await
            .unwrap();
        let reported = until_ended(&mut console.events).await;
        let seen = device.await.unwrap();
        assert_eq!(files_in(&console), ["startup-config"]);
        if whole {
            assert_eq!(reported.last().state, TransferState::Done);
            assert_eq!(fs::read(&to).unwrap(), data);
        } else {
            let TransferState::Failed { reason } = &reported.last().state else {
                panic!("{:?}", reported.last());
            };
            assert!(reason.contains("more than the 5120 bytes"), "{reason}");
            assert_eq!(seen.ended, Ended::CancelledBySession);
            assert_eq!(fs::read(&to).unwrap(), b"mine");
        }
        terminal_is_back(&mut console).await;
    }
}

/// A YMODEM batch past its number of files is held and asked about, as
/// ZMODEM's (#351): the header the device says again meanwhile changes
/// nothing. Yes takes as many again, no ends the transfer there.
#[tokio::test]
async fn a_ymodem_receive_asks_before_taking_more_files() {
    let limits = ReceiveLimits {
        files: 2,
        ..ReceiveLimits::default()
    };
    for yes in [true, false] {
        let mut console = console().await;
        let device = ModemDevice::spawn(
            &console.device,
            Role::SendYmodem {
                files: vec![
                    ("a.txt".into(), b"a".to_vec()),
                    ("../b.txt".into(), b"b".to_vec()),
                    ("c.txt".into(), b"c".to_vec()),
                    ("d.txt".into(), b"d".to_vec()),
                ],
            },
            Faults {
                resend_header: Some((Duration::from_millis(200), 3)),
                ..Faults::default()
            },
        );
        let folder = console.folder.path().to_path_buf();
        receive_limited(&console, ModemProtocol::Ymodem, folder, limits)
            .await
            .unwrap();
        let asked = until_asked(&mut console.events).await;
        let Some(TransferQuestion::MoreFiles { id, files: 2 }) = asked.question else {
            panic!("{asked:?}");
        };
        assert_eq!((asked.files_done, asked.files_skipped), (1, 1));
        // The device says its header three times more meanwhile.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(files_in(&console), ["a.txt"]);
        console
            .manager
            .answer_transfer(console.id, id, yes)
            .unwrap();
        let reported = until_ended(&mut console.events).await;
        let last = reported.last();
        let seen = device.await.unwrap();
        assert_eq!(last.question, None);
        if yes {
            assert_eq!(last.state, TransferState::Done, "{last:?}");
            assert_eq!(files_in(&console), ["a.txt", "c.txt", "d.txt"]);
            assert_eq!(last.limits.map(|limits| limits.files), Some(4));
            assert_eq!(seen.ended, Ended::Done(Vec::new()));
        } else {
            assert_eq!(last.state, TransferState::Cancelled { by_device: false });
            assert_eq!(files_in(&console), ["a.txt"]);
            assert_eq!(seen.ended, Ended::CancelledBySession);
        }
        terminal_is_back(&mut console).await;
    }
}

/// A YMODEM file the device says is larger than what is left of the total
/// is asked about; YMODEM cannot skip one, so no ends the transfer.
#[tokio::test]
async fn a_ymodem_file_larger_than_the_total_left_is_asked_about() {
    let limits = ReceiveLimits {
        bytes: 5000,
        ..ReceiveLimits::default()
    };
    let (small, big) = (contents(3000, 22), contents(4000, 23));
    for yes in [true, false] {
        let mut console = console().await;
        let device = ModemDevice::spawn(
            &console.device,
            Role::SendYmodem {
                files: vec![
                    ("small.bin".into(), small.clone()),
                    ("big.bin".into(), big.clone()),
                ],
            },
            Faults::default(),
        );
        let folder = console.folder.path().to_path_buf();
        receive_limited(&console, ModemProtocol::Ymodem, folder.clone(), limits)
            .await
            .unwrap();
        let asked = until_asked(&mut console.events).await;
        let Some(TransferQuestion::Larger {
            id,
            file,
            size: Some(4000),
            left: 2000,
        }) = asked.question
        else {
            panic!("{asked:?}");
        };
        assert_eq!(file, "big.bin");
        console
            .manager
            .answer_transfer(console.id, id, yes)
            .unwrap();
        let reported = until_ended(&mut console.events).await;
        let last = reported.last();
        device.await.unwrap();
        if yes {
            assert_eq!(last.state, TransferState::Done, "{last:?}");
            assert_eq!(fs::read(folder.join("big.bin")).unwrap(), big);
            assert_eq!(last.limits.map(|limits| limits.bytes), Some(12_000));
        } else {
            assert_eq!(last.state, TransferState::Cancelled { by_device: false });
            assert_eq!(files_in(&console), ["small.bin"]);
        }
        terminal_is_back(&mut console).await;
    }
}

/// Without the room to keep free on the disk nothing is written: XMODEM
/// does not start, YMODEM ends at the file's header.
#[tokio::test]
async fn a_disk_without_the_room_takes_no_file() {
    let mut console = console().await;
    let limits = ReceiveLimits {
        keep_free: u64::MAX,
        ..ReceiveLimits::default()
    };
    let to = console.folder.path().join("image.bin");
    let refused = receive_limited(&console, ModemProtocol::Xmodem1k, to, limits).await;
    let Err(TransferError::File { reason, .. }) = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("not enough free space"), "{reason}");
    assert!(files_in(&console).is_empty());

    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![("vlan.dat".into(), contents(100, 24))],
        },
        Faults::default(),
    );
    let folder = console.folder.path().to_path_buf();
    receive_limited(&console, ModemProtocol::Ymodem, folder, limits)
        .await
        .unwrap();
    let reported = until_ended(&mut console.events).await;
    let TransferState::Failed { reason } = &reported.last().state else {
        panic!("{:?}", reported.last());
    };
    assert!(
        reason.starts_with("vlan.dat: not enough free space"),
        "{reason}"
    );
    assert_eq!(device.await.unwrap().ended, Ended::CancelledBySession);
    assert!(files_in(&console).is_empty());
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn a_ymodem_file_shorter_than_its_size_is_not_kept() {
    let mut console = console().await;
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendYmodem {
            files: vec![("short.bin".into(), contents(300, 16))],
        },
        Faults {
            overstate_size: 1000,
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    drop(device);
    assert!(
        matches!(&reported.last().state, TransferState::Failed { reason } if reason.contains("short.bin ended after 1024 of its 1300 bytes")),
        "{:?}",
        reported.last().state
    );
    assert!(reported.last().saved.is_empty());
    assert!(files_in(&console).is_empty(), "{:?}", files_in(&console));
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn a_device_that_cancels_ends_the_transfer() {
    let mut console = console().await;
    let to = console.folder.path().join("cut.bin");
    let device = ModemDevice::spawn(
        &console.device,
        Role::SendXmodem {
            data: contents(5000, 11),
            large: false,
        },
        Faults {
            cancel_after: Some(3),
            ..Faults::default()
        },
    );
    start(
        &console,
        ModemProtocol::Xmodem,
        TransferAction::Receive(to.clone()),
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    assert_eq!(device.await.unwrap().ended, Ended::Cancelled);
    assert_eq!(
        reported.last().state,
        TransferState::Cancelled { by_device: true }
    );
    assert_eq!(reported.last().blocks, 3);
    assert!(!to.exists());
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn sending_to_a_device_that_falls_silent_gives_up_after_the_retries() {
    let mut console = console().await;
    let file = write_file(&console, "image.bin", &contents(5000, 12));
    let device = ModemDevice::spawn(
        &console.device,
        Role::ReceiveXmodem,
        Faults {
            silent_after: Some(2),
            ..Faults::default()
        },
    );
    start_with(
        &console,
        ModemProtocol::Xmodem,
        TransferAction::Send(vec![file]),
        QUICK,
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    assert_eq!(device.await.unwrap().ended, Ended::Silent);
    let last = reported.last();
    assert!(
        matches!(&last.state, TransferState::Failed { reason } if reason.contains("stopped answering")),
        "{:?}",
        last.state
    );
    assert_eq!(last.blocks, 2);
    assert_eq!(last.retries, u64::from(QUICK.retries) + 1);
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn a_device_that_takes_every_block_but_not_the_end_is_said_to_maybe_have_the_file() {
    let mut console = console().await;
    // Three blocks of 128 bytes; the device acknowledges them all, then
    // never answers the EOT (as a receiver that ends at once and loses its
    // last ACK does).
    let file = write_file(&console, "image.bin", &contents(300, 13));
    let device = ModemDevice::spawn(
        &console.device,
        Role::ReceiveXmodem,
        Faults {
            silent_after: Some(3),
            ..Faults::default()
        },
    );
    start_with(
        &console,
        ModemProtocol::Xmodem,
        TransferAction::Send(vec![file]),
        QUICK,
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    assert_eq!(device.await.unwrap().ended, Ended::Silent);
    let last = reported.last();
    assert_eq!(last.blocks, 3);
    assert_eq!(last.retries, u64::from(QUICK.retries) + 1);
    let TransferState::Failed { reason } = &last.state else {
        panic!("expected a failure, got {:?}", last.state);
    };
    assert!(
        reason.contains("every block of image.bin was acknowledged"),
        "{reason}"
    );
    assert!(reason.contains("did not confirm the end"), "{reason}");
    assert!(reason.contains("may have the whole file"), "{reason}");
    assert!(!reason.contains("stopped answering"), "{reason}");
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn a_device_that_takes_every_block_but_refuses_the_end_is_said_to_maybe_have_the_file() {
    let mut console = console().await;
    // Three blocks of 128 bytes, all acknowledged; every EOT is answered
    // with a NAK.
    let file = write_file(&console, "image.bin", &contents(300, 14));
    let device = ModemDevice::spawn(
        &console.device,
        Role::ReceiveXmodem,
        Faults {
            refuse_eot: true,
            ..Faults::default()
        },
    );
    start_with(
        &console,
        ModemProtocol::Xmodem,
        TransferAction::Send(vec![file]),
        QUICK,
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    // The session's cancel ends the device's side.
    assert_eq!(device.await.unwrap().ended, Ended::CancelledBySession);
    let last = reported.last();
    assert_eq!(last.blocks, 3);
    assert_eq!(last.retries, u64::from(QUICK.retries) + 1);
    let TransferState::Failed { reason } = &last.state else {
        panic!("expected a failure, got {:?}", last.state);
    };
    assert!(
        reason.contains("every block of image.bin was acknowledged"),
        "{reason}"
    );
    assert!(reason.contains("kept refusing the end"), "{reason}");
    assert!(reason.contains("may have the whole file"), "{reason}");
    assert!(!reason.contains("the file's blocks"), "{reason}");
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn receiving_from_a_device_that_never_starts_gives_up() {
    let mut console = console().await;
    let to = console.folder.path().join("nothing.bin");
    start_with(
        &console,
        ModemProtocol::Ymodem,
        TransferAction::Receive(console.folder.path().to_path_buf()),
        TransferTimeouts {
            start: Duration::from_millis(800),
            ..QUICK
        },
    )
    .await;

    let reported = until_ended(&mut console.events).await;
    assert!(
        matches!(&reported.last().state, TransferState::Failed { reason } if reason.contains("did not start sending")),
        "{:?}",
        reported.last().state
    );
    // It asked with C (CRC) until it gave up, then cancelled.
    let asked = console.device.received_ending_with(&[0x08; 8]).await;
    assert!(asked.starts_with(b"CC"), "{asked:?}");
    assert!(!to.exists());
    terminal_is_back(&mut console).await;
}

#[tokio::test]
async fn transfers_that_cannot_start_say_why() {
    let console = console().await;
    let request = |protocol, action| TransferRequest {
        protocol,
        action,
        timeouts: QUICK,
        resume: false,
        limits: enodix_core::session::ReceiveLimits::default(),
    };
    let one = write_file(&console, "a.txt", b"a");
    let two = write_file(&console, "b.txt", b"b");
    assert_eq!(
        console
            .manager
            .start_transfer(
                console.id,
                request(
                    ModemProtocol::Xmodem,
                    TransferAction::Send(vec![one.clone(), two])
                ),
            )
            .await,
        Err(TransferError::OneFileOnly("XMODEM"))
    );
    assert!(matches!(
        console
            .manager
            .start_transfer(
                console.id,
                request(
                    ModemProtocol::Ymodem,
                    TransferAction::Send(vec![console.folder.path().join("missing.bin")]),
                ),
            )
            .await,
        Err(TransferError::File { .. })
    ));
    assert!(matches!(
        console
            .manager
            .start_transfer(
                console.id,
                request(ModemProtocol::Ymodem, TransferAction::Receive(one.clone())),
            )
            .await,
        Err(TransferError::File { .. })
    ));
    // One at a time.
    console
        .manager
        .start_transfer(
            console.id,
            request(
                ModemProtocol::Xmodem,
                TransferAction::Send(vec![one.clone()]),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        console
            .manager
            .start_transfer(
                console.id,
                request(ModemProtocol::Xmodem, TransferAction::Send(vec![one])),
            )
            .await,
        Err(TransferError::Running)
    );
}

#[tokio::test]
async fn a_receive_refused_while_another_runs_leaves_no_file_behind() {
    let console = console().await;
    let request = |to: PathBuf| TransferRequest {
        protocol: ModemProtocol::Xmodem,
        action: TransferAction::Receive(to),
        timeouts: QUICK,
        resume: false,
        limits: enodix_core::session::ReceiveLimits::default(),
    };
    let folder = console.folder.path();
    console
        .manager
        .start_transfer(console.id, request(folder.join("first.bin")))
        .await
        .unwrap();
    assert_eq!(
        console
            .manager
            .start_transfer(console.id, request(folder.join("second.bin")))
            .await,
        Err(TransferError::Running)
    );
    let names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [".first.bin.part"]);
}
