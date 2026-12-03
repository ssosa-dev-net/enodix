//! ZMODEM on a serial session (#135), against a device that speaks it
//! (`support::zmodem`, written apart from the engine) on a virtual serial
//! port pair: sending to its `rz`, receiving from its `sz`, resuming either
//! way, a device's announcement only ever offered, hostile file names,
//! damaged and malformed frames, cancels from either side and a device that
//! falls silent, all through the public API only.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::session::{
    ModemProtocol, OutputOptions, SerialParameters, SerialTarget, SessionEvent, SessionEvents,
    SessionId, SessionManager, SessionState, SessionTarget, TerminalSize, TransferAction,
    TransferDirection, TransferRequest, TransferState, TransferStatus, TransferTimeouts,
};
use support::serial::{VirtualDevice, VirtualSerialPorts};
use support::zmodem::{
    hex_header, part_file, ZEnded, ZFaults, ZRole, ZSeen, ZmodemDevice, ZACK, ZFILE, ZRINIT, ZRPOS,
    ZSKIP,
};
use support::{known_hosts, next_state, output_ending_with, WAIT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Short waits, so a device that falls silent fails a test quickly.
const QUICK: TransferTimeouts = TransferTimeouts {
    start: Duration::from_secs(5),
    reply: Duration::from_millis(500),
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

/// A session on `COM3`, at a Linux device's prompt.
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
    device.send(b"\r\nroot@sw1:~# ").unwrap();
    output_ending_with(&mut events, b"root@sw1:~# ").await;
    Console {
        _ports: ports,
        device,
        manager,
        id,
        events,
        folder: tempfile::tempdir().unwrap(),
    }
}

impl Console {
    fn inbox(&self) -> PathBuf {
        let inbox = self.folder.path().join("inbox");
        fs::create_dir_all(&inbox).unwrap();
        inbox
    }

    fn write_file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::write(&path, data).unwrap();
        path
    }

    fn device(&self, role: ZRole, faults: ZFaults) -> std::thread::JoinHandle<ZSeen> {
        ZmodemDevice::spawn(self.device.line().unwrap(), role, faults)
    }

    async fn start(&self, action: TransferAction, resume: bool, timeouts: TransferTimeouts) {
        self.manager
            .start_transfer(
                self.id,
                TransferRequest {
                    protocol: ModemProtocol::Zmodem,
                    action,
                    timeouts,
                    resume,
                },
            )
            .await
            .unwrap();
    }

    /// Lets what an earlier device left settle: the session's last words to
    /// it are read off the line, and the offers it made dropped, so the
    /// next device starts on a quiet line.
    async fn settle(&mut self) {
        let line = self.device.line().unwrap();
        line.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let reading = tokio::task::spawn_blocking(move || {
            let mut buffer = [0u8; 4096];
            while std::io::Read::read(&mut &line, &mut buffer).is_ok_and(|count| count > 0) {}
        });
        while let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_millis(300), self.events.next()).await
        {
            if let SessionEvent::Output(bytes) = event {
                self.events.acknowledge(bytes.len());
            }
        }
        reading.await.unwrap();
    }

    /// Waits for the open offer to close by itself.
    async fn offer_closed(&mut self) {
        tokio::time::timeout(WAIT, async {
            loop {
                match self.events.next().await {
                    Some(SessionEvent::ZmodemOfferClosed) => return,
                    Some(SessionEvent::Output(bytes)) => self.events.acknowledge(bytes.len()),
                    Some(_) => {}
                    None => panic!("the session ended"),
                }
            }
        })
        .await
        .expect("the offer did not close");
    }

    /// Waits for the device's announcement to be offered.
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

    /// The terminal has the line again: the device's output reaches it.
    async fn terminal_is_back(&mut self) {
        self.device.send(b"\r\nroot@sw1:~# again").unwrap();
        output_ending_with(&mut self.events, b"again").await;
    }
}

/// Bytes that look like a file, with every byte ZMODEM escapes in them.
fn contents(length: usize, seed: u8) -> Vec<u8> {
    (0..length)
        .map(|index| ((index * 7 + usize::from(seed)) % 256) as u8)
        .collect()
}

/// The statuses until the transfer ended.
async fn until_ended(events: &mut SessionEvents) -> Vec<TransferStatus> {
    let mut statuses = Vec::new();
    tokio::time::timeout(WAIT * 3, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Transfer(status)) => {
                    let ended = status.state.ended();
                    statuses.push(status);
                    if ended {
                        return;
                    }
                }
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the transfer did not end in time: {:?}", statuses.last()));
    statuses
}

async fn device_saw(device: std::thread::JoinHandle<ZSeen>) -> ZSeen {
    tokio::task::spawn_blocking(move || device.join().expect("the device panicked"))
        .await
        .unwrap()
}

fn listing(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn sends_files_to_a_device_rz_with_crc32_and_with_crc16() {
    for crc16_only in [false, true] {
        let mut console = console().await;
        let big = contents(20_000, 1);
        let files = vec![
            console.write_file("image.bin", &big),
            console.write_file("empty.txt", b""),
        ];
        let device = console.device(
            ZRole::Receive,
            ZFaults {
                crc16_only,
                ..ZFaults::default()
            },
        );
        console
            .start(
                TransferAction::Send(files),
                false,
                TransferTimeouts::default(),
            )
            .await;
        let statuses = until_ended(&mut console.events).await;
        let last = statuses.last().unwrap();
        assert_eq!(last.state, TransferState::Done, "{last:?}");
        assert_eq!(last.files_done, 2);
        assert_eq!(last.bytes, 20_000);
        let seen = device_saw(device).await;
        assert_eq!(
            seen.ended,
            ZEnded::Done(vec![
                ("image.bin".into(), big.clone()),
                ("empty.txt".into(), Vec::new())
            ])
        );
        assert_eq!(seen.crc32, !crc16_only);
        assert!(seen.files[0].starts_with(b"image.bin\x0020000 "));
        console.terminal_is_back().await;
    }
}

#[tokio::test]
async fn sends_within_the_buffer_a_device_gives() {
    let mut console = console().await;
    let data = contents(5000, 2);
    let file = console.write_file("small-buffer.bin", &data);
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            buffer: 2048,
            ..ZFaults::default()
        },
    );
    console
        .start(
            TransferAction::Send(vec![file]),
            false,
            TransferTimeouts::default(),
        )
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(statuses.last().unwrap().state, TransferState::Done);
    let seen = device_saw(device).await;
    assert_eq!(
        seen.ended,
        ZEnded::Done(vec![("small-buffer.bin".into(), data)])
    );
    // A new frame for each 2 KiB window, each answered.
    assert_eq!(seen.positions, vec![0, 2048, 4096]);
}

#[tokio::test]
async fn receives_from_a_device_sz_without_replacing_a_file() {
    for crc16_only in [false, true] {
        let mut console = console().await;
        let inbox = console.inbox();
        fs::write(inbox.join("config.txt"), b"mine").unwrap();
        let config = contents(3000, 3);
        let image = contents(9000, 4);
        let device = console.device(
            ZRole::Send(vec![
                ("config.txt".into(), config.clone()),
                ("image.bin".into(), image.clone()),
                ("empty".into(), Vec::new()),
            ]),
            ZFaults {
                crc16_only,
                ..ZFaults::default()
            },
        );
        assert_eq!(console.offered().await, TransferDirection::Receive);
        console
            .start(
                TransferAction::Receive(inbox.clone()),
                false,
                TransferTimeouts::default(),
            )
            .await;
        let statuses = until_ended(&mut console.events).await;
        let last = statuses.last().unwrap();
        assert_eq!(last.state, TransferState::Done, "{last:?}");
        assert_eq!(last.files_done, 3);
        assert_eq!(
            last.saved,
            vec![
                inbox.join("config (2).txt"),
                inbox.join("image.bin"),
                inbox.join("empty")
            ]
        );
        assert_eq!(fs::read(inbox.join("config.txt")).unwrap(), b"mine");
        assert_eq!(fs::read(inbox.join("config (2).txt")).unwrap(), config);
        assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), image);
        assert_eq!(fs::read(inbox.join("empty")).unwrap(), b"");
        // No part file left behind.
        assert_eq!(
            listing(&inbox),
            ["config (2).txt", "config.txt", "empty", "image.bin"]
        );
        let seen = device_saw(device).await;
        assert_eq!(seen.ended, ZEnded::Done(Vec::new()));
        assert_eq!(seen.crc32, !crc16_only);
        console.terminal_is_back().await;
    }
}

#[tokio::test]
async fn a_device_never_writes_a_file_unasked() {
    let mut console = console().await;
    let inbox = console.inbox();
    // `sz` announcing itself and pushing a file straight after.
    let device = console.device(
        ZRole::Send(vec![("pushed.sh".into(), b"rm -rf /\n".to_vec())]),
        ZFaults {
            unasked: true,
            ..ZFaults::default()
        },
    );
    assert_eq!(console.offered().await, TransferDirection::Receive);
    device_saw(device).await;
    // Its prompt back: the offer closes, and the window is told.
    console.device.send(b"\r\nroot@sw1:~# ").unwrap();
    console.offer_closed().await;
    // It all went to the terminal: nothing was written anywhere.
    console.terminal_is_back().await;
    assert!(listing(&inbox).is_empty());
    assert_eq!(listing(console.folder.path()), ["inbox"]);

    // Its prompt is back, so its program is over: turning the offer down
    // now sends it nothing (a cancel and backspaces would land in its
    // shell).
    console.manager.refuse_zmodem(console.id).unwrap();
    console.device.send(b"ls\r\n").unwrap();
    output_ending_with(&mut console.events, b"ls\r\n").await;
    let line = console.device.line().unwrap();
    line.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let said = tokio::task::spawn_blocking(move || {
        let mut said = Vec::new();
        let mut buffer = [0u8; 4096];
        while let Ok(count) = std::io::Read::read(&mut &line, &mut buffer) {
            if count == 0 {
                break;
            }
            said.extend_from_slice(&buffer[..count]);
        }
        said
    })
    .await
    .unwrap();
    assert!(!said.contains(&0x18), "{said:?}");
}

/// An offer still open is turned down: the device is told to stop, and
/// for a while no other start of it is offered, whichever way.
#[tokio::test]
async fn a_refused_offer_stops_the_device_and_holds_back_the_next() {
    let mut console = console().await;
    let rz = console.device(ZRole::Receive, ZFaults::default());
    assert_eq!(console.offered().await, TransferDirection::Send);
    console.manager.refuse_zmodem(console.id).unwrap();
    assert_eq!(device_saw(rz).await.ended, ZEnded::CancelledBySession);
    console.settle().await;
    // Its `sz` straight after: shown, not offered.
    console
        .device
        .send(&hex_header(support::zmodem::ZRQINIT, [0; 4]))
        .unwrap();
    let offered = tokio::time::timeout(Duration::from_secs(1), console.offered()).await;
    assert!(offered.is_err(), "offered again at once");
}

#[tokio::test]
async fn no_offer_without_a_whole_announcement() {
    let mut console = console().await;
    // Pieces and lookalikes: a header cut short, a damaged CRC, the
    // announcement without its ZDLE, and other headers.
    for bytes in [
        &b"**\x18B0000000000"[..],
        b"**\x18B00000000000001\r\n",
        b"**B00000000000000\r\n",
        b"**\x18B0900000000a87c\r\n",
        b"rz waiting to receive.",
    ] {
        console.device.send(bytes).unwrap();
    }
    console.device.send(b"\r\nend of noise").unwrap();
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        loop {
            match console.events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    console.events.acknowledge(bytes.len());
                    seen.extend_from_slice(&bytes);
                    if seen.ends_with(b"end of noise") {
                        return;
                    }
                }
                Some(SessionEvent::ZmodemOffer(direction)) => {
                    panic!("offered {direction:?} for noise")
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .unwrap();
    // Refusing with no offer waiting sends nothing.
    console.manager.refuse_zmodem(console.id).unwrap();
    console.device.send(b"\r\nquiet").unwrap();
    output_ending_with(&mut console.events, b"quiet").await;
    let line = console.device.line().unwrap();
    line.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut buffer = [0u8; 64];
    assert!(
        std::io::Read::read(&mut &line, &mut buffer).is_err(),
        "something was sent to the device"
    );
}

#[tokio::test]
async fn names_that_leave_the_folder_are_skipped() {
    let mut console = console().await;
    let inbox = console.inbox();
    let hostile: Vec<String> = [
        "../escaped.txt",
        "/etc/cron.d/job",
        "C:\\Windows\\evil.dll",
        "C:evil",
        "sub/dir.txt",
        "NUL.txt",
        "..",
        "file.txt:stream",
        // Shows as `reportexe.pdf`.
        "report\u{202E}fdp.exe",
    ]
    .iter()
    .map(ToString::to_string)
    // Too long for its part file: skipped, the batch goes on.
    .chain(["a".repeat(240)])
    .collect();
    let mut files: Vec<(String, Vec<u8>)> = hostile
        .iter()
        .map(|name| (name.clone(), b"nope".to_vec()))
        .collect();
    files.push(("fine.txt".into(), b"yes".to_vec()));
    let device = console.device(ZRole::Send(files), ZFaults::default());
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert_eq!(last.state, TransferState::Done, "{last:?}");
    assert_eq!(last.saved, vec![inbox.join("fine.txt")]);
    assert_eq!(last.skipped.len(), hostile.len(), "{:?}", last.skipped);
    assert_eq!(listing(&inbox), ["fine.txt"]);
    assert_eq!(listing(console.folder.path()), ["inbox"]);
    let seen = device_saw(device).await;
    let skips = seen.headers.iter().filter(|kind| **kind == ZSKIP).count();
    assert_eq!(skips, hostile.len());
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_in_the_folder_is_never_written_through() {
    let mut console = console().await;
    let inbox = console.inbox();
    let outside = console.folder.path().join("outside.txt");
    fs::write(&outside, b"keep").unwrap();
    std::os::unix::fs::symlink(&outside, inbox.join("target.txt")).unwrap();
    // A part file that is a link, offered for resuming.
    std::os::unix::fs::symlink(&outside, inbox.join(part_file("target.txt", 3, 0))).unwrap();
    let device = console.device(
        ZRole::Send(vec![("target.txt".into(), b"new".to_vec())]),
        ZFaults::default(),
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), true, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(statuses.last().unwrap().state, TransferState::Done);
    device_saw(device).await;
    assert_eq!(fs::read(&outside).unwrap(), b"keep");
    assert_eq!(fs::read(inbox.join("target (2).txt")).unwrap(), b"new");
}

#[tokio::test]
async fn a_damaged_or_oversized_subpacket_is_asked_for_again() {
    for faults in [
        ZFaults {
            damage_subpacket: Some(3),
            ..ZFaults::default()
        },
        ZFaults {
            oversize_subpacket: Some((2, 20_000)),
            ..ZFaults::default()
        },
        ZFaults {
            garbage_before_data: 30_000,
            ..ZFaults::default()
        },
    ] {
        let mut console = console().await;
        let inbox = console.inbox();
        let data = contents(8000, 5);
        let device = console.device(
            ZRole::Send(vec![("image.bin".into(), data.clone())]),
            faults.clone(),
        );
        console.offered().await;
        console
            .start(TransferAction::Receive(inbox.clone()), false, QUICK)
            .await;
        let statuses = until_ended(&mut console.events).await;
        let last = statuses.last().unwrap();
        assert_eq!(last.state, TransferState::Done, "{faults:?}: {last:?}");
        assert_eq!(
            fs::read(inbox.join("image.bin")).unwrap(),
            data,
            "{faults:?}"
        );
        let seen = device_saw(device).await;
        if faults.garbage_before_data == 0 {
            assert!(last.retries >= 1, "{faults:?}");
            assert!(
                seen.positions.len() >= 2,
                "{faults:?}: {:?}",
                seen.positions
            );
        }
    }
}

#[tokio::test]
async fn a_device_asking_again_mid_file_gets_the_data_from_there() {
    let mut console = console().await;
    let data = contents(30_000, 6);
    let file = console.write_file("image.bin", &data);
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            ask_again_after: Some(4),
            ..ZFaults::default()
        },
    );
    console
        .start(TransferAction::Send(vec![file]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert_eq!(last.state, TransferState::Done, "{last:?}");
    assert!(last.retries >= 1);
    let seen = device_saw(device).await;
    assert_eq!(seen.ended, ZEnded::Done(vec![("image.bin".into(), data)]));
    assert!(seen.positions.contains(&4096), "{:?}", seen.positions);
}

#[tokio::test]
async fn sending_resumes_where_the_device_has_the_file_up_to() {
    let mut console = console().await;
    let data = contents(10_000, 7);
    let file = console.write_file("image.bin", &data);
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            resume_at: Some(6000),
            ..ZFaults::default()
        },
    );
    console
        .start(TransferAction::Send(vec![file]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert_eq!(last.state, TransferState::Done, "{last:?}");
    // Only the rest went.
    assert_eq!(last.bytes, 4000);
    let seen = device_saw(device).await;
    let ZEnded::Done(files) = seen.ended else {
        panic!("{:?}", seen.ended);
    };
    assert_eq!(&files[0].1[6000..], &data[6000..]);
    assert_eq!(seen.positions, vec![6000]);
}

#[tokio::test]
async fn a_device_that_skips_a_file_ends_the_batch_cleanly() {
    let mut console = console().await;
    let file = console.write_file("have.bin", b"data");
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            skip: true,
            ..ZFaults::default()
        },
    );
    console
        .start(TransferAction::Send(vec![file]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert_eq!(last.state, TransferState::Done);
    assert_eq!(last.files_done, 0);
    assert_eq!(last.skipped.len(), 1);
    assert_eq!(device_saw(device).await.ended, ZEnded::Done(Vec::new()));
}

/// A receive cut short keeps its part file only if the user said so, and
/// the next receive goes on from it only if the user says so again.
#[tokio::test]
async fn a_receive_cut_short_resumes_only_when_the_user_agreed() {
    let data = contents(40_000, 8);
    let mut console = console().await;
    let inbox = console.inbox();

    // Without resume: the file cut short goes.
    let device = console.device(
        ZRole::Send(vec![("image.bin".into(), data.clone())]),
        ZFaults {
            silent_after: Some(10),
            ..ZFaults::default()
        },
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert!(matches!(
        statuses.last().unwrap().state,
        TransferState::Failed { .. }
    ));
    assert!(statuses.last().unwrap().kept.is_empty());
    device_saw(device).await;
    console.settle().await;
    assert!(listing(&inbox).is_empty(), "{:?}", listing(&inbox));

    // With resume: kept, as a part file.
    let device = console.device(
        ZRole::Send(vec![("image.bin".into(), data.clone())]),
        ZFaults {
            silent_after: Some(10),
            ..ZFaults::default()
        },
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), true, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert!(matches!(last.state, TransferState::Failed { .. }));
    let part = inbox.join(part_file("image.bin", data.len() as u64, 0));
    assert_eq!(last.kept, vec![part.clone()]);
    device_saw(device).await;
    console.settle().await;
    let had = fs::read(&part).unwrap();
    assert!(!had.is_empty() && had.len() < data.len());
    assert_eq!(had, data[..had.len()]);

    // The next receive, not resuming: from the start, the part file left
    // as it is.
    let device = console.device(
        ZRole::Send(vec![("image.bin".into(), data.clone())]),
        ZFaults::default(),
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(statuses.last().unwrap().state, TransferState::Done);
    let seen = device_saw(device).await;
    console.settle().await;
    assert_eq!(seen.positions[0], 0);
    assert_eq!(fs::read(&part).unwrap(), had);
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data);
    fs::remove_file(inbox.join("image.bin")).unwrap();

    // Resuming, but another file of that name (another size): from the
    // start, the part file left as it is.
    let other = contents(30_000, 9);
    let device = console.device(
        ZRole::Send(vec![("image.bin".into(), other.clone())]),
        ZFaults::default(),
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), true, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(statuses.last().unwrap().state, TransferState::Done);
    let seen = device_saw(device).await;
    console.settle().await;
    assert_eq!(seen.positions[0], 0);
    assert_eq!(fs::read(&part).unwrap(), had);
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), other);
    fs::remove_file(inbox.join("image.bin")).unwrap();

    // Resuming: asked from where the part file stops, then complete.
    let device = console.device(
        ZRole::Send(vec![("image.bin".into(), data.clone())]),
        ZFaults::default(),
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), true, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert_eq!(last.state, TransferState::Done, "{last:?}");
    assert_eq!(last.bytes as usize, data.len() - had.len());
    let seen = device_saw(device).await;
    assert_eq!(seen.positions[0], had.len() as u64);
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), data);
    assert_eq!(listing(&inbox), ["image.bin"]);
}

#[tokio::test]
async fn a_cancel_from_either_side_ends_it() {
    // The user cancels a receive: the device is told, nothing is kept.
    let mut console = console().await;
    let inbox = console.inbox();
    let device = console.device(
        ZRole::Send(vec![("long.bin".into(), contents(400_000, 9))]),
        ZFaults::default(),
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), false, QUICK)
        .await;
    loop {
        match console.events.next().await {
            Some(SessionEvent::Transfer(status)) if status.blocks >= 3 => break,
            Some(SessionEvent::Output(bytes)) => console.events.acknowledge(bytes.len()),
            Some(_) => {}
            None => panic!("the session ended"),
        }
    }
    console.manager.cancel_transfer(console.id).unwrap();
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(
        statuses.last().unwrap().state,
        TransferState::Cancelled { by_device: false }
    );
    assert_eq!(device_saw(device).await.ended, ZEnded::CancelledBySession);
    assert!(listing(&inbox).is_empty());
    console.terminal_is_back().await;
    console.settle().await;

    // The device cancels a send.
    let file = console.write_file("long.bin", &contents(400_000, 10));
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            cancel_after: Some(5),
            ..ZFaults::default()
        },
    );
    console
        .start(TransferAction::Send(vec![file]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(
        statuses.last().unwrap().state,
        TransferState::Cancelled { by_device: true }
    );
    assert_eq!(device_saw(device).await.ended, ZEnded::Cancelled);
    console.terminal_is_back().await;
}

#[tokio::test]
async fn typing_waits_for_the_transfer_and_then_goes_out() {
    let mut console = console().await;
    let data = contents(50_000, 11);
    let file = console.write_file("image.bin", &data);
    let device = console.device(ZRole::Receive, ZFaults::default());
    console
        .start(
            TransferAction::Send(vec![file]),
            false,
            TransferTimeouts::default(),
        )
        .await;
    console.manager.write(console.id, b"ls\r".to_vec()).unwrap();
    let statuses = until_ended(&mut console.events).await;
    assert_eq!(statuses.last().unwrap().state, TransferState::Done);
    let seen = device_saw(device).await;
    assert_eq!(seen.ended, ZEnded::Done(vec![("image.bin".into(), data)]));
    assert!(seen.after.ends_with(b"ls\r"), "{:?}", seen.after);
}

#[tokio::test]
async fn a_device_that_falls_silent_or_asks_to_run_a_command_fails_it() {
    let mut console = console().await;
    let file = console.write_file("image.bin", &contents(100_000, 12));
    let device = console.device(
        ZRole::Receive,
        ZFaults {
            silent_after: Some(3),
            ..ZFaults::default()
        },
    );
    console
        .start(TransferAction::Send(vec![file]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let TransferState::Failed { reason } = &statuses.last().unwrap().state else {
        panic!("{:?}", statuses.last());
    };
    assert!(reason.contains("stopped answering"), "{reason}");
    assert_eq!(device_saw(device).await.ended, ZEnded::Silent);
    console.settle().await;

    let inbox = console.inbox();
    let device = console.device(
        ZRole::Send(Vec::new()),
        ZFaults {
            command: Some("rm -rf ~".into()),
            ..ZFaults::default()
        },
    );
    console.offered().await;
    console
        .start(TransferAction::Receive(inbox.clone()), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let TransferState::Failed { reason } = &statuses.last().unwrap().state else {
        panic!("{:?}", statuses.last());
    };
    assert!(reason.contains("run a command"), "{reason}");
    assert_eq!(device_saw(device).await.ended, ZEnded::CancelledBySession);
    assert!(listing(&inbox).is_empty());
}

#[tokio::test]
async fn a_device_that_never_starts_fails_it_in_time() {
    let mut console = console().await;
    let inbox = console.inbox();
    console
        .start(
            TransferAction::Receive(inbox),
            false,
            TransferTimeouts {
                start: Duration::from_secs(1),
                ..QUICK
            },
        )
        .await;
    let statuses = until_ended(&mut console.events).await;
    let TransferState::Failed { reason } = &statuses.last().unwrap().state else {
        panic!("{:?}", statuses.last());
    };
    assert!(reason.contains("start its sz first"), "{reason}");
    // It asked with ZRINIT meanwhile.
    let said = console.device.received_ending_with(&[0x08; 8]).await;
    assert!(said.starts_with(b"**\x18B01"), "{said:?}");
    let _ = (ZFILE, ZRPOS);
}

/// A hostile `rz` that never reads and floods the session with requests
/// for the same window, each acknowledged: every one would be a window of
/// data to queue. The session reads the device only as fast as it writes
/// to it, so it holds little, and the transfer fails, as the same data is
/// asked for again and again; what it wrote in all is a few windows.
#[tokio::test]
async fn a_device_flooding_requests_cannot_make_the_session_queue_without_end() {
    let mut console = console().await;
    let source = console.write_file("image.bin", &contents(70_000, 3));
    let line = console.device.line().unwrap();
    let mut flood = hex_header(ZRINIT, [0, 0, 0, 0x23]);
    for _ in 0..20_000 {
        flood.extend(hex_header(ZRPOS, [0; 4]));
        flood.extend(hex_header(ZACK, 8192u32.to_le_bytes()));
    }
    let flooding = {
        let line = line.try_clone().unwrap();
        std::thread::spawn(move || {
            // Blocks while the session does not read; ends once it does
            // (the rest reaches the terminal after the transfer).
            let _ = std::io::Write::write_all(&mut &line, &flood);
        })
    };
    console
        .start(TransferAction::Send(vec![source]), false, QUICK)
        .await;
    let statuses = until_ended(&mut console.events).await;
    let last = statuses.last().unwrap();
    assert!(
        matches!(last.state, TransferState::Failed { .. }),
        "{last:?}"
    );
    // Only now does the device read: all the session sent.
    line.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let reading = tokio::task::spawn_blocking(move || {
        let mut total = 0usize;
        let mut buffer = [0u8; 65536];
        while let Ok(count) = std::io::Read::read(&mut &line, &mut buffer) {
            if count == 0 {
                break;
            }
            total += count;
        }
        total
    });
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_millis(500), console.events.next()).await
    {
        if let SessionEvent::Output(bytes) = event {
            console.events.acknowledge(bytes.len());
        }
    }
    let total = reading.await.unwrap();
    assert!(total < 256 * 1024, "the session wrote {total} bytes");
    flooding.join().unwrap();
}
