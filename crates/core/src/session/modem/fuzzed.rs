//! XMODEM and YMODEM driven by a fuzzer's script ([`crate::fuzzing`]), and
//! what ZMODEM's driver (`zmodem/fuzzed.rs`) shares with it.

use super::*;
use crate::fuzzing::Script;

pub(crate) use super::zmodem::fuzzed::zmodem;

/// What a receive may write before it asks or ends: small, so that a
/// script can reach it.
const LIMITS: ReceiveLimits = ReceiveLimits {
    bytes: 20_000,
    files: 3,
    keep_free: 0,
};

/// How often the clock may be moved to the transfer's deadline before one
/// whose device says nothing more must have ended.
const MOST_TICKS: usize = 200;

/// The most a transfer queues for the device before it is written: the room
/// it reads on within, and what the last byte read there can add (a window
/// of data, each byte escaped, and the frames around it).
const MOST_OUTPUT: usize = OUTPUT_ROOM + 32 * 1024;

/// A transfer in a folder of its own, with a clock the script moves.
pub(super) struct Driven<'a> {
    pub(super) transfer: Transfer,
    folder: &'a Path,
    now: Instant,
    /// The user has let the device send more than [`LIMITS`].
    allowed_more: bool,
}

impl<'a> Driven<'a> {
    /// A transfer over `protocol`: a send of one file (two in a batch), or
    /// a receive into `inbox` in `folder`.
    pub(super) fn start(
        protocol: ModemProtocol,
        receive: bool,
        resume: bool,
        folder: &'a Path,
    ) -> Self {
        let inbox = folder.join("inbox");
        fs::create_dir(&inbox).unwrap();
        let action = if receive {
            TransferAction::Receive(if protocol.several() {
                inbox
            } else {
                inbox.join("image.bin")
            })
        } else {
            let mut sources = vec![(folder.join("source.bin"), vec![ESCAPED; 3000])];
            if protocol.several() {
                sources.push((folder.join("empty.txt"), Vec::new()));
            }
            TransferAction::Send(
                sources
                    .into_iter()
                    .map(|(path, bytes)| {
                        fs::write(&path, bytes).unwrap();
                        path
                    })
                    .collect(),
            )
        };
        let mut transfer = Transfer::new(TransferRequest {
            protocol,
            action,
            timeouts: TransferTimeouts {
                start: Duration::from_secs(5),
                reply: Duration::from_millis(200),
                retries: 3,
            },
            resume,
            limits: LIMITS,
        })
        .unwrap();
        let now = Instant::now();
        transfer.start(now);
        Self {
            transfer,
            folder,
            now,
            allowed_more: false,
        }
    }

    pub(super) fn ended(&self) -> bool {
        self.transfer.ended()
    }

    /// The device sends `bytes`, and what the transfer answers is written
    /// each time it waits for that, as a session does it.
    pub(super) fn device_sends(&mut self, bytes: &[u8]) {
        self.transfer.received(bytes, self.now);
        // Each turn reads one byte at least.
        for _ in 0..=bytes.len() {
            let output = self.transfer.take_output();
            assert!(output.len() <= MOST_OUTPUT, "{} bytes queued", output.len());
            if self.ended() || self.transfer.wants_input() {
                break;
            }
            self.transfer.read_on(self.now);
        }
        assert!(self.ended() || self.transfer.wants_input(), "it reads on");
        let _ = self.transfer.take_status(self.now);
        let taken = self.transfer.status.bytes;
        assert!(
            // A send counts again what the device asks for again.
            self.allowed_more
                || self.transfer.status.direction != TransferDirection::Receive
                || taken <= LIMITS.bytes,
            "{taken} bytes taken"
        );
        assert!(self.transfer.take_leftover().len() <= bytes.len());
        assert!(
            self.transfer.held() <= 2 * zmodem::MAX_SUBPACKET + 1024,
            "{} bytes held",
            self.transfer.held()
        );
    }

    /// Time goes by, up to a second and a bit.
    pub(super) fn wait(&mut self, script: &mut Script) {
        self.now += Duration::from_millis(u64::from(script.byte()) * 5);
        self.transfer.tick(self.now);
        let output = self.transfer.take_output();
        assert!(output.len() <= MOST_OUTPUT, "{} bytes queued", output.len());
    }

    /// The user answers the question asked, if there is one.
    pub(super) fn answer(&mut self, script: &mut Script) {
        let yes = script.byte() & 1 == 1;
        if let Some(question) = &self.transfer.status.question {
            let id = question.id();
            self.allowed_more |= yes;
            self.transfer.answer(id, yes, self.now);
        }
    }

    /// The device says nothing more: the transfer ends by itself, leaves
    /// nothing outside the folder chosen, and there only what it may.
    pub(super) fn finish(mut self) {
        let mut ticks = 0;
        while !self.ended() {
            assert!(ticks < MOST_TICKS, "a silent device holds the transfer");
            ticks += 1;
            self.now = self.now.max(self.transfer.deadline());
            self.transfer.tick(self.now);
            let _ = self.transfer.take_output();
        }
        let kept = std::mem::take(&mut self.transfer.status.kept);
        let saved = std::mem::take(&mut self.transfer.status.saved);
        let (folder, allowed_more) = (self.folder, self.allowed_more);
        drop(self);

        let mut left: Vec<PathBuf> = Vec::new();
        let mut written = 0;
        for entry in fs::read_dir(folder.join("inbox")).unwrap() {
            let entry = entry.unwrap();
            let metadata = entry.metadata().unwrap();
            assert!(metadata.is_file(), "{:?} is no file", entry.file_name());
            written += metadata.len();
            left.push(entry.path());
        }
        left.sort();
        let mut told: Vec<PathBuf> = saved.into_iter().chain(kept).collect();
        told.sort();
        told.dedup();
        assert_eq!(left, told, "what is there is not what the status says");
        assert!(allowed_more || written <= LIMITS.bytes, "{written} bytes");

        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            match entry.file_name().to_str() {
                Some("inbox") => fs::remove_dir_all(entry.path()).unwrap(),
                Some("source.bin" | "empty.txt") => fs::remove_file(entry.path()).unwrap(),
                _ => panic!("{:?} is outside the folder chosen", entry.file_name()),
            }
        }
    }
}

/// A byte that every protocol here escapes or gives a meaning.
const ESCAPED: u8 = CAN;

pub(crate) fn xymodem(data: &[u8], folder: &Path) {
    let mut script = Script::new(data);
    let how = script.byte();
    let protocol = match how >> 1 & 0x03 {
        0 => ModemProtocol::Xmodem,
        1 => ModemProtocol::XmodemCrc,
        2 => ModemProtocol::Xmodem1k,
        _ => ModemProtocol::Ymodem,
    };
    let mut driven = Driven::start(protocol, how & 1 == 0, false, folder);
    while !script.done() && !driven.ended() {
        match script.byte() % 8 {
            0 => driven.wait(&mut script),
            1 => driven.answer(&mut script),
            // The end of a file: an EOT, and quiet behind it.
            2 => {
                driven.device_sends(&[EOT]);
                driven.now = driven.transfer.deadline();
                driven.transfer.tick(driven.now);
                let _ = driven.transfer.take_output();
            }
            // A block, whole: a fuzzer does not find a right CRC.
            3..=5 => {
                let how = script.byte();
                let number = script.byte();
                let mut block = script.chunk().into_owned();
                let size = if how & 1 == 0 { 128 } else { 1024 };
                block.resize(size, if how & 2 == 0 { 0 } else { SUB });
                driven.device_sends(&packet(number, &block, how & 4 == 0));
            }
            _ => driven.device_sends(&script.chunk()),
        }
    }
    driven.finish();
}
