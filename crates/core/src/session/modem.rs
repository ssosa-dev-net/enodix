//! XMODEM, YMODEM (#47) and ZMODEM (#135, `zmodem.rs`) file transfers on
//! serial, SSH, telnet and raw TCP sessions (#136).
//!
//! The protocols are the ones consoles still speak to load an image or a
//! config over the console port: XMODEM with its checksum, its CRC-16 and
//! its 1 KiB blocks, and YMODEM, which adds a header block with the file's
//! name and size and sends several files in one batch.
//!
//! [`Transfer`] is the protocol engine. It does no input or output of its
//! own on the line: the session's [`Driver`] (`driver.rs`, the same for
//! `serial.rs`, `ssh.rs` and `telnet.rs`) gives it what the device sent
//! ([`Transfer::received`]) and the time when its deadline passes
//! ([`Transfer::tick`]), and hands on what it has to send
//! ([`Transfer::take_output`]). While a transfer runs the session's output
//! belongs to it: nothing reaches the terminal, and typed input waits
//! until it ends. It reads and writes the files itself, a block at a time.
//!
//! Timing and retries follow the protocols: a receiver asks to start every
//! few seconds (`C` for CRC, NAK for the checksum, falling back from one
//! to the other), a block not answered within [`TransferTimeouts::reply`]
//! is sent again, at most [`TransferTimeouts::retries`] times in a row,
//! and either side stops the other with a run of CAN bytes.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{CloseReason, QuestionId, SessionError};

mod driver;
#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;
mod zmodem;

pub(super) use driver::{Driver, Line, Step};

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const BS: u8 = 0x08;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
/// What pads the last block of a file (CP/M's end of file).
const SUB: u8 = 0x1A;
/// The receiver's request for CRC-16 blocks.
const CRC_REQUEST: u8 = b'C';

/// How many CAN bytes cancel a transfer; lrzsz sends this many, then as
/// many backspaces to wipe them off a terminal that shows them.
const CANCEL_LENGTH: usize = 8;

/// How often a receiver asks the sender to start.
const REQUEST_INTERVAL: Duration = Duration::from_secs(3);

/// How many CRC requests a receiver makes before it asks for the checksum
/// instead (for XMODEM, whose senders may not know CRC).
const CRC_REQUESTS: u32 = 3;

/// How long the line must stay quiet before a receiver asks for a block
/// again, after a damaged block or bytes where a block should start: the
/// PURGE of Christensen's and Forsberg's descriptions, which read with a
/// one-second timeout until nothing comes. What arrives meanwhile is the
/// rest of a block, never control bytes.
const PURGE_QUIET: Duration = Duration::from_secs(1);

/// How long an EOT must be followed by silence to be one: a sender says
/// nothing more until it is answered, while a block that lost its SOH
/// goes on right behind its number (block 4's is the EOT byte).
const EOT_QUIET: Duration = Duration::from_millis(250);

/// How long a YMODEM sender waits for the receiver to acknowledge the
/// empty header that ends a batch, before taking the batch as done.
const END_OF_BATCH_WAIT: Duration = Duration::from_secs(2);

/// The file transfer protocols a session speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModemProtocol {
    /// XMODEM with 128-byte blocks. Sending, it uses the checksum or the
    /// CRC as the receiver asks; receiving, it asks for the checksum.
    Xmodem,
    /// XMODEM with 128-byte blocks and CRC-16. Receiving, it asks for the
    /// CRC and falls back to the checksum if the sender does not answer.
    XmodemCrc,
    /// XMODEM-1K: 1 KiB blocks with CRC-16 (128-byte ones for the end of a
    /// file, or when the receiver only knows the checksum).
    Xmodem1k,
    /// YMODEM batch: a header block with each file's name and size, 1 KiB
    /// blocks with CRC-16, any number of files.
    Ymodem,
    /// ZMODEM (`sz`, `rz`): streamed data with CRC-32 (or CRC-16), each
    /// file's name and size, any number of files, resumed where it stopped.
    Zmodem,
}

impl ModemProtocol {
    /// The name people know it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Xmodem => "XMODEM",
            Self::XmodemCrc => "XMODEM-CRC",
            Self::Xmodem1k => "XMODEM-1K",
            Self::Ymodem => "YMODEM",
            Self::Zmodem => "ZMODEM",
        }
    }

    /// Whether it sends several files at once.
    fn several(self) -> bool {
        matches!(self, Self::Ymodem | Self::Zmodem)
    }

    fn batch(self) -> bool {
        self == Self::Ymodem
    }
}

/// What to transfer: see [`super::SessionManager::start_transfer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    pub protocol: ModemProtocol,
    pub action: TransferAction,
    #[serde(default)]
    pub timeouts: TransferTimeouts,
    /// ZMODEM receiving: a file cut short is kept (as `.<name>.part` in
    /// the folder) and the next receive of the same name goes on from
    /// where it stopped. Off, a file cut short is removed, as with the
    /// other protocols, and a part file left before is never touched.
    #[serde(default)]
    pub resume: bool,
    /// Receiving: what the device may write before the user is asked
    /// again (or the transfer ends), and the room kept free on the disk
    /// (#351, #136).
    #[serde(default)]
    pub limits: ReceiveLimits,
}

/// What a receive takes before it asks the user again, and the room it
/// keeps free on the disk (#351; XMODEM's and YMODEM's too, #136). A
/// device is untrusted: the sizes and counts it states only make it ask
/// sooner, never take more. XMODEM states nothing, so its one file is
/// never asked about: past `bytes` the transfer ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReceiveLimits {
    /// The bytes written in all. A file the device says is larger than
    /// what is left is asked about; one that says no size and passes it
    /// ends the transfer, and its part file is removed (resume or not).
    pub bytes: u64,
    /// The files taken, skipped or cut short, before the user is asked
    /// whether to take more; never past [`MAX_RECEIVE_FILES`].
    pub files: usize,
    /// The room left free on the disk beside each file: before it is made,
    /// the disk must have its size (stated, or what is left of `bytes`, up
    /// to 64 MiB) and this. ZMODEM skips a file there is no room for;
    /// XMODEM does not start, and YMODEM, which cannot skip one, ends.
    pub keep_free: u64,
}

impl Default for ReceiveLimits {
    fn default() -> Self {
        Self {
            bytes: DEFAULT_RECEIVE_BYTES,
            files: DEFAULT_RECEIVE_FILES,
            keep_free: crate::serve::tftp::FREE_SPACE_MARGIN,
        }
    }
}

/// [`ReceiveLimits::bytes`] unless the user says otherwise: 1 GiB.
pub const DEFAULT_RECEIVE_BYTES: u64 = 1024 * 1024 * 1024;
/// [`ReceiveLimits::files`] unless the user says otherwise.
pub const DEFAULT_RECEIVE_FILES: usize = 100;
/// The most files one receive takes (or skips), whatever the user says.
pub const MAX_RECEIVE_FILES: usize = 10_000;

/// The room a file of no stated size needs free on the disk (beside the
/// room kept free), at most: asking for all of a receive's total (1 GiB)
/// would refuse every such file on a disk with less free.
const UNSIZED_ROOM: u64 = 64 * 1024 * 1024;

/// How often the progress of a transfer is told, at most, once it was told
/// [`STATUS_FREELY`] times: the device decides how small its pieces are, and
/// nothing slows it down until the window has shown the last.
const STATUS_EVERY: Duration = Duration::from_millis(100);

/// How many times a transfer's status is told as it changes.
const STATUS_FREELY: u32 = 64;

/// How often, in bytes written, a receive looks again
/// whether the disk still has the room to keep free.
const ROOM_CHECK: u64 = 1024 * 1024;

/// What a receive may still take: its limits as they stand (#351).
struct Allowance {
    /// Raised by each yes.
    limits: ReceiveLimits,
    /// What each yes adds: the limits first asked for (files; bytes beside
    /// the larger file's own).
    more_files: usize,
    more_bytes: u64,
    /// The bytes written in this transfer, towards `limits.bytes`.
    taken: u64,
}

impl Allowance {
    fn new(limits: ReceiveLimits) -> Self {
        let limits = ReceiveLimits {
            files: limits.files.clamp(1, MAX_RECEIVE_FILES),
            ..limits
        };
        Self {
            limits,
            more_files: limits.files,
            more_bytes: limits.bytes,
            taken: 0,
        }
    }

    fn left(&self) -> u64 {
        self.limits.bytes.saturating_sub(self.taken)
    }

    /// The question a file waits on before it is taken, if any: `counted`
    /// files came before it.
    fn too_many(&self, counted: usize) -> Option<TransferQuestion> {
        (counted >= self.limits.files).then(|| TransferQuestion::MoreFiles {
            id: QuestionId::next(),
            files: counted,
        })
    }

    /// The same for its size: larger than what is left, or of no stated
    /// size with nothing left (it would end the batch at its first block).
    fn too_large(&self, name: &str, size: Option<u64>) -> Option<TransferQuestion> {
        let left = self.left();
        size.map_or(left == 0, |size| size > left)
            .then(|| TransferQuestion::Larger {
                id: QuestionId::next(),
                file: name.to_string(),
                size,
                left,
            })
    }

    /// The user's yes to `question`: as much again as first allowed, beside
    /// the larger file itself.
    fn allow_more(&mut self, question: &TransferQuestion) {
        match question {
            TransferQuestion::MoreFiles { .. } => {
                self.limits.files = self
                    .limits
                    .files
                    .saturating_add(self.more_files)
                    .min(MAX_RECEIVE_FILES);
            }
            TransferQuestion::Larger { size, .. } => {
                self.limits.bytes = self
                    .taken
                    .saturating_add(size.unwrap_or(0))
                    .saturating_add(self.more_bytes)
                    .max(self.limits.bytes);
            }
        }
    }

    /// Counts `bytes` about to be written of `file`; why not, if they pass
    /// the total.
    fn take(&mut self, bytes: u64, file: &str) -> Result<(), String> {
        match self.taken.checked_add(bytes) {
            Some(taken) if taken <= self.limits.bytes => {
                self.taken = taken;
                Ok(())
            }
            _ => Err(format!(
                "the device sent more than the {} bytes this receive takes; {file} is not kept",
                self.limits.bytes
            )),
        }
    }

    /// What is still to come of a file of no stated size, for
    /// [`Allowance::no_room`]: it is bounded by the total as it comes.
    fn unsized_room(&self) -> u64 {
        self.left().min(UNSIZED_ROOM)
    }

    /// Why the disk of `folder` cannot take `coming` bytes more beside the
    /// room kept free, as the TFTP server asks; `None` if it can (or does
    /// not say).
    fn no_room(&self, folder: &Path, coming: u64) -> Option<String> {
        let needed = coming.saturating_add(self.limits.keep_free);
        let free = crate::serve::names::free_space(folder)?;
        (free < needed).then(|| {
            format!(
                "not enough free space ({free} bytes free, {needed} needed with the {} kept free)",
                self.limits.keep_free
            )
        })
    }
}

/// What a ZMODEM or YMODEM receive asks the user, holding the device's next file
/// until answered ([`super::SessionManager::answer_transfer`]): the device
/// is kept waiting meanwhile, at most [`TransferTimeouts::start`]. Each
/// question has an `id` of its own; an answer naming another (a second
/// click, one made before the next question showed) is dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TransferQuestion {
    /// The receive took (or skipped) `files`, its limit: take more? Yes
    /// takes as many again; no ends the transfer.
    MoreFiles { id: QuestionId, files: usize },
    /// The device says `file` is `size` bytes, more than the `left` of the
    /// receive's total, or states no size when nothing is `left`: take
    /// it? Yes takes it, and as much again as the total first allowed; no
    /// skips the file (ZMODEM) or ends the transfer (YMODEM, which cannot
    /// skip one).
    Larger {
        id: QuestionId,
        file: String,
        size: Option<u64>,
        left: u64,
    },
}

impl TransferQuestion {
    /// The question's id, which its answer names.
    pub fn id(&self) -> QuestionId {
        match self {
            Self::MoreFiles { id, .. } | Self::Larger { id, .. } => *id,
        }
    }
}

/// What the device announced of its batch in a ZMODEM receive: the files
/// and bytes in all, counting those already through. Only what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Announced {
    pub files: u64,
    pub bytes: u64,
}

/// Which way a transfer goes, and its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "path", rename_all = "camelCase")]
pub enum TransferAction {
    /// Sends these files to the device: one for XMODEM, any number for
    /// YMODEM.
    Send(Vec<PathBuf>),
    /// Receives from the device into this file (XMODEM, which sends no
    /// name) or this folder (YMODEM and ZMODEM, each file under the name
    /// the device gives, never replacing a file already there).
    Receive(PathBuf),
}

/// How long a transfer waits for the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferTimeouts {
    /// How long to wait for the other side to start: for the receiver to
    /// ask for the file, or the sender to send the first block.
    #[serde(with = "seconds")]
    pub start: Duration,
    /// How long to wait for an answer to a block, or for the next block,
    /// before sending it or asking for it again.
    #[serde(with = "seconds")]
    pub reply: Duration,
    /// How many times in a row a block is sent or asked for again before
    /// the transfer gives up.
    pub retries: u32,
}

impl Default for TransferTimeouts {
    fn default() -> Self {
        Self {
            start: Duration::from_secs(60),
            reply: Duration::from_secs(10),
            retries: 10,
        }
    }
}

mod seconds {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(value.as_secs_f64())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let seconds = f64::deserialize(deserializer)?;
        Duration::try_from_secs_f64(seconds).map_err(serde::de::Error::custom)
    }
}

/// Whether a transfer sends files or receives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferDirection {
    Send,
    Receive,
}

/// Where a transfer stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TransferState {
    /// Waiting for the other side to start.
    Waiting,
    /// Blocks are moving.
    Running,
    /// Every file went through.
    Done,
    /// Stopped by the user (`by_device` false) or by the device.
    #[serde(rename_all = "camelCase")]
    Cancelled { by_device: bool },
    /// Gave up: the other side stopped answering, or a file failed.
    Failed { reason: String },
}

impl TransferState {
    /// Whether the transfer has ended, one way or another.
    pub fn ended(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

/// A transfer's progress, as [`super::SessionEvent::Transfer`] reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStatus {
    pub direction: TransferDirection,
    pub protocol: ModemProtocol,
    pub state: TransferState,
    /// The file being moved now (its name, without the folder), if any.
    pub file: Option<String>,
    /// Bytes of that file moved so far.
    pub file_bytes: u64,
    /// That file's size, when known: always sending, and receiving YMODEM
    /// from a device that says.
    pub file_size: Option<u64>,
    /// Files that went through whole.
    pub files_done: usize,
    /// Files to send in all (sending only).
    pub files_total: Option<usize>,
    /// Bytes of every file moved so far.
    pub bytes: u64,
    /// Blocks that went through.
    pub blocks: u64,
    /// Blocks sent or asked for again, in all.
    pub retries: u64,
    /// The files written, receiving (in full: a file cut short by a
    /// cancel or a failure is removed).
    pub saved: Vec<PathBuf>,
    /// ZMODEM and YMODEM: files refused or skipped, each as `name: why` (a
    /// receive refuses a name that is not a plain file name, YMODEM's too
    /// (#421); ZMODEM's skips a file the disk has no room for and keeps a
    /// file that ended short of its stated size apart; a device's `rz` may
    /// skip a file it has). The first 100.
    pub skipped: Vec<String>,
    /// How many files were refused or skipped, however many (#351).
    pub files_skipped: usize,
    /// ZMODEM receiving with [`TransferRequest::resume`]: the part file a
    /// file cut short was kept in, to go on with next time.
    pub kept: Vec<PathBuf>,
    /// Receiving: the limits as they stand (raised by each yes).
    pub limits: Option<ReceiveLimits>,
    /// ZMODEM receiving: what the device said its batch holds, where it
    /// says.
    pub announced: Option<Announced>,
    /// ZMODEM and YMODEM receiving: what the user is asked now, the
    /// transfer holding.
    pub question: Option<TransferQuestion>,
}

/// Why a transfer did not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransferError {
    #[error(transparent)]
    Session(#[from] SessionError),
    /// A local shell, or the system ssh tab, which runs as one.
    #[error("only serial, SSH, telnet and raw TCP sessions transfer files")]
    Unsupported,
    /// The session runs a transfer already.
    #[error("a transfer is already running on this session")]
    Running,
    /// Sending with no file.
    #[error("there is no file to send")]
    NothingToSend,
    /// Several files with XMODEM, which has no file names.
    #[error("{0} sends one file at a time; YMODEM and ZMODEM send several")]
    OneFileOnly(&'static str),
    /// A file to send that cannot be read, or a place to receive into that
    /// cannot be written.
    #[error("{path}: {reason}")]
    File { path: String, reason: String },
}

fn file_error(path: &Path, reason: impl ToString) -> TransferError {
    TransferError::File {
        path: path.display().to_string(),
        reason: reason.to_string(),
    }
}

/// CRC-16/XMODEM (polynomial 0x1021, starting at 0).
pub(super) fn crc16(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte))
}

/// A block as it goes on the line: SOH or STX, its number and complement,
/// `data` (128 or 1024 bytes), then the CRC or the checksum.
fn packet(number: u8, data: &[u8], crc: bool) -> Vec<u8> {
    let mut packet = Vec::with_capacity(data.len() + 5);
    packet.push(if data.len() == 1024 { STX } else { SOH });
    packet.push(number);
    packet.push(!number);
    packet.extend_from_slice(data);
    if crc {
        packet.extend_from_slice(&crc16(data).to_be_bytes());
    } else {
        packet.push(checksum(data));
    }
    packet
}

/// The cancel sequence: CAN bytes, then backspaces over them.
fn cancel_sequence() -> Vec<u8> {
    let mut bytes = vec![CAN; CANCEL_LENGTH];
    bytes.extend_from_slice(&[BS; CANCEL_LENGTH]);
    bytes
}

/// What a failure of the line says over SSH when not one block passed
/// (#136): the shell's PTY may change bytes on the way, which no message
/// of the device would tell.
const OVER_SSH: &str = "no block got through: the terminal (PTY) the console server gives an SSH \
     login may change bytes (CR into LF, control characters); use a port or a command of it that \
     passes them unchanged";

/// A file transfer in progress on a session.
pub(super) struct Transfer {
    protocol: ModemProtocol,
    /// Over an SSH shell: see [`OVER_SSH`].
    over_ssh: bool,
    timeouts: TransferTimeouts,
    side: Side,
    status: TransferStatus,
    /// What to send to the device.
    output: Vec<u8>,
    /// Whether `status` changed since it was last taken.
    changed: bool,
    /// When it was, with its state and its question then.
    told: Option<(Instant, TransferState, Option<QuestionId>)>,
    /// How many times it was.
    times_told: u32,
    /// When to call [`Transfer::tick`].
    deadline: Instant,
    /// Consecutive CAN bytes seen between blocks.
    cancels: usize,
    /// Bytes that came after the transfer ended: the terminal's again.
    leftover: Vec<u8>,
    /// What the device sent that is not read yet: reading stops while
    /// `output` holds [`OUTPUT_ROOM`] or more, so a device whose every
    /// short header asks for a window of data cannot make the session queue
    /// without end (#135). At most what one read of the line brought.
    unread: Vec<u8>,
    /// How much of `unread` is read.
    unread_at: usize,
}

/// What a transfer queues for the device before it reads on: a ZMODEM
/// window, escaped (at most twice its size), and some.
pub(super) const OUTPUT_ROOM: usize = 32 * 1024;

enum Side {
    Send(Sender),
    Receive(Box<Receiver>),
    ZmodemSend(Box<zmodem::Sender>),
    ZmodemReceive(Box<zmodem::Receiver>),
}

impl Transfer {
    /// The file it is at, the size said of it, and the bytes there already;
    /// neither between files.
    fn now_at(&mut self, file: Option<String>, size: Option<u64>, bytes: u64) {
        self.status.file = file;
        self.status.file_size = size;
        self.status.file_bytes = bytes;
    }

    /// A transfer as `request` asks, with its files opened: nothing is
    /// sent until [`Transfer::start`].
    pub(super) fn new(request: TransferRequest) -> Result<Self, TransferError> {
        let protocol = request.protocol;
        let (side, direction, files_total) = match request.action {
            TransferAction::Send(paths) => {
                if paths.is_empty() {
                    return Err(TransferError::NothingToSend);
                }
                if paths.len() > 1 && !protocol.several() {
                    return Err(TransferError::OneFileOnly(protocol.name()));
                }
                let total = paths.len();
                let files = paths
                    .iter()
                    .map(|path| SendFile::open(path))
                    .collect::<Result<Vec<_>, _>>()?;
                let side = if protocol == ModemProtocol::Zmodem {
                    // Its positions are 32 bits.
                    if let Some((path, _)) = paths
                        .iter()
                        .zip(&files)
                        .find(|(_, file)| file.size > u64::from(u32::MAX))
                    {
                        return Err(file_error(path, "larger than the 4 GiB ZMODEM can send"));
                    }
                    Side::ZmodemSend(Box::new(zmodem::Sender::new(files)))
                } else {
                    Side::Send(Sender::new(files))
                };
                (side, TransferDirection::Send, Some(total))
            }
            TransferAction::Receive(to) if protocol == ModemProtocol::Zmodem => {
                if !to.is_dir() {
                    return Err(file_error(&to, "not a folder"));
                }
                (
                    Side::ZmodemReceive(Box::new(zmodem::Receiver::new(
                        to,
                        request.resume,
                        request.limits,
                    ))),
                    TransferDirection::Receive,
                    None,
                )
            }
            TransferAction::Receive(to) => (
                Side::Receive(Box::new(Receiver::new(protocol, to, request.limits)?)),
                TransferDirection::Receive,
                None,
            ),
        };
        let limits = match &side {
            Side::ZmodemReceive(receiver) => Some(receiver.limits()),
            Side::Receive(receiver) => Some(receiver.allowance.limits),
            Side::Send(_) | Side::ZmodemSend(_) => None,
        };
        Ok(Self {
            protocol,
            over_ssh: false,
            timeouts: request.timeouts,
            side,
            status: TransferStatus {
                direction,
                protocol,
                state: TransferState::Waiting,
                file: None,
                file_bytes: 0,
                file_size: None,
                files_done: 0,
                files_total,
                bytes: 0,
                blocks: 0,
                retries: 0,
                saved: Vec::new(),
                skipped: Vec::new(),
                files_skipped: 0,
                kept: Vec::new(),
                limits,
                announced: None,
                question: None,
            },
            output: Vec::new(),
            changed: true,
            told: None,
            times_told: 0,
            deadline: Instant::now(),
            cancels: 0,
            leftover: Vec::new(),
            unread: Vec::new(),
            unread_at: 0,
        })
    }

    /// The transfer goes over an SSH shell: a failure with no block passed
    /// says what may be wrong there. ZMODEM's too: `rz` and `sz` set the PTY
    /// they run on to pass bytes unchanged, but not the console server's
    /// when they run on the device behind it.
    pub(super) fn over_ssh(mut self) -> Self {
        self.over_ssh = true;
        self
    }

    /// How long the device is given for one answer.
    pub(super) fn reply_wait(&self) -> Duration {
        self.timeouts.reply
    }

    /// Starts: a receiver asks for the first block, a sender waits to be
    /// asked.
    pub(super) fn start(&mut self, now: Instant) {
        self.deadline = now + self.timeouts.start;
        let mut side = std::mem::replace(&mut self.side, Side::Send(Sender::new(Vec::new())));
        match &mut side {
            Side::Send(sender) => {
                sender.waiting_since = now;
                if self.protocol.batch() {
                    // A batch begins with the first file's header.
                    sender.phase = SendPhase::HeaderRequest;
                }
                if let Some(file) = sender.files.first() {
                    self.status.file = Some(file.name.clone());
                    self.status.file_size = Some(file.size);
                }
            }
            Side::Receive(receiver) => {
                receiver.asking_since = now;
                receiver.ask(self, now);
            }
            Side::ZmodemSend(sender) => sender.start(self, now),
            Side::ZmodemReceive(receiver) => receiver.start(self, now),
        }
        self.side = side;
        self.changed = true;
    }

    /// When [`Transfer::tick`] is due.
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// What the device sent: read as far as the room for output allows,
    /// the rest kept for [`Transfer::read_on`]. The sessions give it more
    /// only once [`Transfer::wants_input`], so what it keeps is at most one
    /// read of the line.
    pub(super) fn received(&mut self, bytes: &[u8], now: Instant) {
        self.unread.drain(..self.unread_at);
        self.unread_at = 0;
        self.unread.extend_from_slice(bytes);
        self.read_on(now);
    }

    /// Whether all the device sent is read: the session reads the line
    /// again only then (and once what the transfer said is on its way).
    pub(super) fn wants_input(&self) -> bool {
        self.unread_at >= self.unread.len()
    }

    /// Reads on in what the device sent, until it is all read or the output
    /// waiting for the device is [`OUTPUT_ROOM`] or more. The session calls
    /// it once it has written that output.
    pub(super) fn read_on(&mut self, now: Instant) {
        if self.wants_input() {
            return;
        }
        let mut side = std::mem::replace(&mut self.side, Side::Send(Sender::new(Vec::new())));
        while self.unread_at < self.unread.len() && self.output.len() < OUTPUT_ROOM {
            if self.ended() {
                break;
            }
            let byte = self.unread[self.unread_at];
            self.unread_at += 1;
            match &mut side {
                Side::Send(sender) => sender.byte(self, byte, now),
                Side::Receive(receiver) => receiver.byte(self, byte, now),
                Side::ZmodemSend(sender) => sender.byte(self, byte, now),
                Side::ZmodemReceive(receiver) => receiver.byte(self, byte, now),
            }
        }
        if !self.ended() && self.wants_input() {
            if let Side::Receive(receiver) = &mut side {
                receiver.after_input(self, now);
            }
        }
        self.side = side;
        self.close_if_ended();
    }

    /// The deadline passed: send or ask again, or give up.
    pub(super) fn tick(&mut self, now: Instant) {
        if self.ended() || now < self.deadline {
            return;
        }
        let mut side = std::mem::replace(&mut self.side, Side::Send(Sender::new(Vec::new())));
        match &mut side {
            Side::Send(sender) => sender.timed_out(self, now),
            Side::Receive(receiver) => receiver.timed_out(self, now),
            Side::ZmodemSend(sender) => sender.timed_out(self, now),
            Side::ZmodemReceive(receiver) => receiver.timed_out(self, now),
        }
        self.side = side;
        self.close_if_ended();
    }

    /// The user stops the transfer: the device is told to stop too.
    pub(super) fn cancel(&mut self) {
        if self.ended() {
            return;
        }
        self.stop();
        self.close_if_ended();
    }

    /// The user answers the question the transfer asks
    /// ([`TransferStatus::question`]) named `question`; nothing if it asks
    /// none, or another.
    pub(super) fn answer(&mut self, question: QuestionId, yes: bool, now: Instant) {
        if self.ended() {
            return;
        }
        let mut side = std::mem::replace(&mut self.side, Side::Send(Sender::new(Vec::new())));
        match &mut side {
            Side::ZmodemReceive(receiver) => receiver.answer(self, question, yes, now),
            Side::Receive(receiver) => receiver.answer(self, question, yes, now),
            Side::Send(_) | Side::ZmodemSend(_) => {}
        }
        self.side = side;
        self.close_if_ended();
    }

    /// The session gives up on the device (it sends far more than it
    /// takes): it is told to stop.
    pub(super) fn give_up(&mut self, reason: impl Into<String>) {
        if self.ended() {
            return;
        }
        self.fail(reason);
        self.close_if_ended();
    }

    /// The session ended for `reason`: by the user, that is a cancel; else
    /// the transfer failed with it.
    pub(super) fn cut_short(&mut self, reason: &CloseReason) {
        self.give_up(match reason {
            CloseReason::ClosedLocally => return self.cancel(),
            CloseReason::RemoteExited { .. } => {
                "the device closed the connection before the transfer ended"
            }
            CloseReason::PortLost { .. } => "the serial port was lost before the transfer ended",
            _ => "the connection was lost before the transfer ended",
        });
    }

    /// What to send to the device now.
    pub(super) fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    /// The status, if it changed since it was last taken: a new state or
    /// question at once, mere progress in time every [`STATUS_EVERY`].
    pub(super) fn take_status(&mut self, now: Instant) -> Option<TransferStatus> {
        if !self.changed || self.status_due().is_some_and(|due| now < due) {
            return None;
        }
        self.changed = false;
        self.times_told = self.times_told.saturating_add(1);
        let question = self.status.question.as_ref().map(TransferQuestion::id);
        self.told = Some((now, self.status.state.clone(), question));
        Some(self.status.clone())
    }

    /// When progress not told yet may be.
    pub(super) fn status_due(&self) -> Option<Instant> {
        let (at, state, question) = self.told.as_ref()?;
        let only_progress = self.changed
            && self.times_told >= STATUS_FREELY
            && *state == self.status.state
            && *question == self.status.question.as_ref().map(TransferQuestion::id);
        only_progress.then(|| *at + STATUS_EVERY)
    }

    /// What the device sent after the transfer ended, for the terminal.
    pub(super) fn take_leftover(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.leftover)
    }

    pub(super) fn ended(&self) -> bool {
        self.status.state.ended()
    }

    /// A file refused or skipped (ZMODEM, YMODEM): each one counted, the list of
    /// them kept short.
    fn skip(&mut self, what: String) {
        if self.status.skipped.len() < 100 {
            self.status.skipped.push(what);
        }
        self.status.files_skipped = self.status.files_skipped.saturating_add(1);
        self.changed = true;
    }

    /// What the engine holds of the device's bytes (for the tests).
    #[cfg(any(test, fuzzing))]
    fn held(&self) -> usize {
        let decoder = match &self.side {
            Side::ZmodemSend(sender) => sender.held(),
            Side::ZmodemReceive(receiver) => receiver.held(),
            Side::Send(_) | Side::Receive(_) => 0,
        };
        decoder + self.leftover.capacity()
    }

    fn send(&mut self, bytes: &[u8]) {
        self.output.extend_from_slice(bytes);
    }

    fn running(&mut self) {
        if self.status.state == TransferState::Waiting {
            self.status.state = TransferState::Running;
            self.changed = true;
        }
    }

    fn retried(&mut self) {
        self.status.retries += 1;
        self.changed = true;
    }

    fn end(&mut self, state: TransferState) {
        if !self.ended() {
            self.status.state = state;
            // Nothing is asked of an ended transfer.
            self.status.question = None;
            self.changed = true;
        }
    }

    /// Gives up, telling the device to stop.
    fn fail(&mut self, reason: impl Into<String>) {
        self.output.extend(cancel_sequence());
        self.end(TransferState::Failed {
            reason: reason.into(),
        });
    }

    /// [`Transfer::fail`] for what the line may be to blame for: what was
    /// sent came damaged, or was never answered.
    fn fail_on_line(&mut self, reason: impl Into<String>) {
        let mut reason = reason.into();
        if self.over_ssh && self.status.blocks == 0 {
            reason = format!("{reason}; {OVER_SSH}");
        }
        self.fail(reason);
    }

    /// Asks the user `question`, the transfer holding.
    fn ask(&mut self, question: TransferQuestion) {
        self.status.question = Some(question);
        self.changed = true;
    }

    /// The question waiting, taken as answered, if it is the one named
    /// `id`: the answer to another (a second click, or one made before this
    /// question showed) is dropped, this one still asked.
    fn answered(&mut self, id: QuestionId) -> Option<TransferQuestion> {
        let answered = self.status.question.take_if(|asked| asked.id() == id)?;
        self.changed = true;
        Some(answered)
    }

    /// The user's no to a question that ends the transfer.
    fn stop(&mut self) {
        self.output.extend(cancel_sequence());
        self.end(TransferState::Cancelled { by_device: false });
    }

    /// The files of the batch so far, skipped ones counted.
    fn counted(&self) -> usize {
        self.status
            .files_done
            .saturating_add(self.status.files_skipped)
    }

    /// A run of CAN bytes between blocks means the device cancelled.
    /// Returns whether `byte` was one.
    fn cancel_byte(&mut self, byte: u8) -> bool {
        if byte == CAN {
            self.cancels += 1;
            if self.cancels >= 2 {
                self.end(TransferState::Cancelled { by_device: true });
            }
            true
        } else {
            self.cancels = 0;
            false
        }
    }

    /// Once ended, a receiver removes the file it had not finished.
    fn close_if_ended(&mut self) {
        if !self.ended() {
            return;
        }
        // What came after the end is the terminal's.
        if let Some(rest) = self.unread.get(self.unread_at..) {
            self.leftover.extend_from_slice(rest);
        }
        self.unread.clear();
        self.unread_at = 0;
        match &mut self.side {
            Side::Receive(receiver) => receiver.discard_unfinished(),
            Side::ZmodemReceive(receiver) => {
                if let Some(kept) = receiver.discard_unfinished() {
                    self.status.kept.push(kept);
                    self.changed = true;
                }
            }
            Side::Send(_) | Side::ZmodemSend(_) => {}
        }
    }
}

/// A file to send.
struct SendFile {
    name: String,
    size: u64,
    modified: Option<u64>,
    file: File,
}

impl SendFile {
    fn open(path: &Path) -> Result<Self, TransferError> {
        let file = File::open(path).map_err(|error| file_error(path, error))?;
        let metadata = file.metadata().map_err(|error| file_error(path, error))?;
        if !metadata.is_file() {
            return Err(file_error(path, "not a file"));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| file_error(path, "not a file"))?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_secs());
        Ok(Self {
            name,
            size: metadata.len(),
            modified,
            file,
        })
    }

    /// The next `size` bytes of the file, fewer at its end.
    fn read_block(&mut self, size: usize) -> io::Result<Vec<u8>> {
        let mut data = Vec::with_capacity(size);
        (&mut self.file).take(size as u64).read_to_end(&mut data)?;
        Ok(data)
    }

    /// The YMODEM header: the name, NUL, then the size and the
    /// modification time (octal seconds since 1970).
    fn header(&self) -> Vec<u8> {
        let mut header = self.name.as_bytes().to_vec();
        header.push(0);
        header.extend_from_slice(self.size.to_string().as_bytes());
        if let Some(modified) = self.modified {
            header.extend_from_slice(format!(" {modified:o}").as_bytes());
        }
        header
    }
}

/// What a sender waits for.
enum SendPhase {
    /// The receiver to ask for the next YMODEM header (or the empty one
    /// that ends the batch).
    HeaderRequest,
    /// The receiver to ask for the file's first block.
    DataRequest,
    /// The answer to `packet`.
    Answer { sent: Sent, packet: Vec<u8> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    Header,
    EndOfBatch,
    /// A data block with this many bytes of the file.
    Data(usize),
    Eot,
}

struct Sender {
    /// The files not yet sent; the first is the one being sent.
    files: Vec<SendFile>,
    phase: SendPhase,
    crc: bool,
    number: u8,
    /// Retries of the block now being sent.
    tries: u32,
    waiting_since: Instant,
}

impl Sender {
    fn new(files: Vec<SendFile>) -> Self {
        Self {
            files,
            phase: SendPhase::DataRequest,
            crc: false,
            number: 1,
            tries: 0,
            waiting_since: Instant::now(),
        }
    }

    fn byte(&mut self, transfer: &mut Transfer, byte: u8, now: Instant) {
        if transfer.cancel_byte(byte) {
            return;
        }
        match std::mem::replace(&mut self.phase, SendPhase::DataRequest) {
            SendPhase::HeaderRequest => {
                if byte == CRC_REQUEST || byte == NAK {
                    self.crc = byte == CRC_REQUEST;
                    transfer.running();
                    let (sent, data) = match self.files.first() {
                        Some(file) => (Sent::Header, file.header()),
                        None => (Sent::EndOfBatch, Vec::new()),
                    };
                    let size = if data.len() > 128 { 1024 } else { 128 };
                    let mut data = data;
                    data.resize(size, 0);
                    self.number = 0;
                    self.put(transfer, sent, packet(0, &data, self.crc), now);
                } else {
                    self.phase = SendPhase::HeaderRequest;
                }
            }
            SendPhase::DataRequest => {
                if byte == CRC_REQUEST || byte == NAK {
                    self.crc = byte == CRC_REQUEST;
                    transfer.running();
                    self.number = 1;
                    self.next_block(transfer, now);
                } else {
                    self.phase = SendPhase::DataRequest;
                }
            }
            SendPhase::Answer { sent, packet } => match byte {
                ACK => self.acknowledged(transfer, sent, now),
                NAK => self.again(transfer, sent, packet, now),
                // A receiver asking again for the header it did not get.
                CRC_REQUEST if sent == Sent::Header || sent == Sent::EndOfBatch => {
                    self.again(transfer, sent, packet, now);
                }
                _ => self.phase = SendPhase::Answer { sent, packet },
            },
        }
    }

    fn put(&mut self, transfer: &mut Transfer, sent: Sent, packet: Vec<u8>, now: Instant) {
        transfer.send(&packet);
        transfer.deadline = now
            + if sent == Sent::EndOfBatch {
                transfer.timeouts.reply.min(END_OF_BATCH_WAIT)
            } else {
                transfer.timeouts.reply
            };
        self.phase = SendPhase::Answer { sent, packet };
    }

    fn again(&mut self, transfer: &mut Transfer, sent: Sent, packet: Vec<u8>, now: Instant) {
        // YMODEM receivers answer the first EOT with a NAK, as a matter of
        // course: that is not a retry.
        let expected = sent == Sent::Eot && self.tries == 0 && transfer.protocol.batch();
        if !expected {
            self.tries += 1;
            transfer.retried();
            if self.tries > transfer.timeouts.retries {
                if sent == Sent::Eot {
                    transfer.fail(end_not_confirmed(transfer, "kept refusing"));
                } else {
                    transfer.fail_on_line("the device kept refusing the file's blocks");
                }
                return;
            }
        } else {
            self.tries += 1;
        }
        self.put(transfer, sent, packet, now);
    }

    fn acknowledged(&mut self, transfer: &mut Transfer, sent: Sent, now: Instant) {
        self.tries = 0;
        match sent {
            Sent::Header => {
                self.phase = SendPhase::DataRequest;
                self.waiting_since = now;
                transfer.deadline = now + transfer.timeouts.start;
            }
            Sent::EndOfBatch => transfer.end(TransferState::Done),
            Sent::Data(bytes) => {
                transfer.status.blocks += 1;
                transfer.status.file_bytes += bytes as u64;
                transfer.status.bytes += bytes as u64;
                transfer.changed = true;
                self.number = self.number.wrapping_add(1);
                self.next_block(transfer, now);
            }
            Sent::Eot => {
                self.files.remove(0);
                transfer.status.files_done += 1;
                transfer.changed = true;
                if transfer.protocol.batch() {
                    let next = self.files.first();
                    let name = next.map(|file| file.name.clone());
                    transfer.now_at(name, next.map(|file| file.size), 0);
                    self.phase = SendPhase::HeaderRequest;
                    transfer.deadline = now + transfer.timeouts.start;
                } else {
                    transfer.end(TransferState::Done);
                }
            }
        }
    }

    /// Sends the file's next block, or EOT at its end.
    fn next_block(&mut self, transfer: &mut Transfer, now: Instant) {
        let large = self.crc
            && transfer.protocol != ModemProtocol::Xmodem
            && transfer.protocol != ModemProtocol::XmodemCrc;
        let Some(file) = self.files.first_mut() else {
            transfer.end(TransferState::Done);
            return;
        };
        let data = match file.read_block(if large { 1024 } else { 128 }) {
            Ok(data) => data,
            Err(error) => {
                let reason = format!("cannot read {}: {error}", file.name);
                transfer.fail(reason);
                return;
            }
        };
        if data.is_empty() {
            self.put(transfer, Sent::Eot, vec![EOT], now);
            return;
        }
        let bytes = data.len();
        let mut block = data;
        // What is left of a file fits a short block: the way lrzsz ends.
        block.resize(if bytes > 128 { 1024 } else { 128 }, SUB);
        let packet = packet(self.number, &block, self.crc);
        self.put(transfer, Sent::Data(bytes), packet, now);
    }

    fn timed_out(&mut self, transfer: &mut Transfer, now: Instant) {
        match std::mem::replace(&mut self.phase, SendPhase::DataRequest) {
            SendPhase::HeaderRequest | SendPhase::DataRequest => {
                let reason = format!(
                    "the device did not ask for the file within {}; start its {} receive first",
                    seconds(transfer.timeouts.start),
                    transfer.protocol.name()
                );
                if transfer.status.state == TransferState::Running {
                    // It took a header, and then never asked for the data.
                    transfer.fail_on_line(reason);
                } else {
                    transfer.fail(reason);
                }
            }
            // lrzsz's `rb` (and receivers like it) end without
            // acknowledging the empty header: every file is through.
            SendPhase::Answer {
                sent: Sent::EndOfBatch,
                ..
            } => transfer.end(TransferState::Done),
            SendPhase::Answer { sent, packet } => {
                self.tries += 1;
                transfer.retried();
                if self.tries > transfer.timeouts.retries {
                    if sent == Sent::Eot {
                        transfer.fail(end_not_confirmed(transfer, "did not confirm"));
                    } else {
                        transfer.fail_on_line("the device stopped answering");
                    }
                } else {
                    self.put(transfer, sent, packet, now);
                }
            }
        }
    }
}

/// Why a send failed once every block of the file was acknowledged and only
/// the end of it (EOT) was not: the device may well have the whole file (a
/// receiver that ends at once can lose its last ACK), which "stopped
/// answering" would hide.
fn end_not_confirmed(transfer: &Transfer, how: &str) -> String {
    let file = transfer
        .status
        .file
        .as_deref()
        .map_or_else(|| "the file".to_string(), |name| name.to_string());
    format!(
        "every block of {file} was acknowledged, but the device {how} the end of the file: \
         it may have the whole file; check it on the device before sending it again"
    )
}

/// A file being received.
struct ReceiveFile {
    /// Where it ends up.
    path: PathBuf,
    /// Where it is written meanwhile: `path` itself for a new YMODEM
    /// file, a `.part` file beside it for XMODEM, so a file already at
    /// `path` stays as it is unless the transfer completes.
    writing: PathBuf,
    file: File,
    /// What the YMODEM header said, if anything.
    size: Option<u64>,
    written: u64,
    /// The last block, held back until the end of the file shows whether
    /// its padding must go (when the size is not known).
    last: Option<Vec<u8>>,
}

impl ReceiveFile {
    /// A new file at `path`; an error if there is one already.
    fn create(path: PathBuf, size: Option<u64>) -> io::Result<Self> {
        let file = create_new(&path)?;
        Ok(Self {
            writing: path.clone(),
            path,
            file,
            size,
            written: 0,
            last: None,
        })
    }

    /// A file that replaces `path` once complete, written beside it as
    /// `.<name>.part` (or `.<name>.2.part` and so on, if taken) meanwhile.
    fn replacing(path: PathBuf) -> io::Result<Self> {
        let folder = folder_of(&path);
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file name"))?
            .to_string_lossy()
            .into_owned();
        let mut count = 1u32;
        let (writing, file) = loop {
            let part = if count == 1 {
                format!(".{name}.part")
            } else {
                format!(".{name}.{count}.part")
            };
            let writing = folder.join(part);
            match create_new(&writing) {
                Ok(file) => break (writing, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && count < 1000 => {
                    count += 1;
                }
                Err(error) => return Err(error),
            }
        };
        let size = None;
        Ok(Self {
            path,
            writing,
            file,
            size,
            written: 0,
            last: None,
        })
    }

    /// How many bytes of a block's data are the file's: past the size its
    /// header said, all is padding.
    fn useful(&self, data: &[u8]) -> usize {
        self.size.map_or(data.len(), |size| {
            let left = size.saturating_sub(self.written);
            data.len().min(usize::try_from(left).unwrap_or(usize::MAX))
        })
    }

    /// Takes a block's data, the file's part of it.
    fn take(&mut self, data: &[u8]) -> io::Result<()> {
        if self.size.is_some() {
            self.file.write_all(data)?;
        } else if let Some(last) = self.last.replace(data.to_vec()) {
            self.file.write_all(&last)?;
        }
        self.written += data.len() as u64;
        Ok(())
    }

    /// Its name, as the messages say it.
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    /// The end of the file: the held block without its padding, then the
    /// file in its place. On an error nothing of it is left.
    fn finish(mut self) -> Result<PathBuf, String> {
        let done = self.complete();
        drop(self.file);
        match done {
            Ok(()) => {
                if self.writing != self.path {
                    if let Err(error) = fs::rename(&self.writing, &self.path) {
                        let _ = fs::remove_file(&self.writing);
                        return Err(format!("cannot write {}: {error}", self.path.display()));
                    }
                }
                Ok(self.path)
            }
            Err(reason) => {
                let _ = fs::remove_file(&self.writing);
                Err(reason)
            }
        }
    }

    fn complete(&mut self) -> Result<(), String> {
        let failed = |error: io::Error| format!("cannot write {}: {error}", self.path.display());
        if let Some(size) = self.size {
            if self.written < size {
                return Err(format!(
                    "{} ended after {} of its {size} bytes",
                    self.name(),
                    self.written
                ));
            }
        }
        if let Some(mut last) = self.last.take() {
            while last.last() == Some(&SUB) {
                last.pop();
            }
            self.file.write_all(&last).map_err(failed)?;
        }
        self.file.flush().map_err(failed)?;
        self.file.sync_all().map_err(failed)
    }

    /// Removes what was written of it.
    fn discard(self) {
        let writing = self.writing.clone();
        drop(self);
        let _ = fs::remove_file(writing);
    }
}

/// What a receiver expects next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A YMODEM header (block 0).
    Header,
    /// The next data block, or EOT.
    Data,
    /// A YMODEM file's second EOT, after a NAK of the first.
    SecondEot,
}

struct Receiver {
    to: PathBuf,
    allowance: Allowance,
    /// Bytes written since the disk's room was last looked at.
    unchecked: u64,
    /// YMODEM: a file's header held while the user is asked about it, and
    /// since when.
    held: Option<(Vec<u8>, Instant)>,
    /// XMODEM: the file already created at `to`.
    xmodem_file: Option<ReceiveFile>,
    current: Option<ReceiveFile>,
    /// YMODEM: the file coming is refused for its name (#421); its blocks
    /// are taken and dropped, so the batch goes on with the next one.
    skipping: bool,
    expect: Expect,
    crc: bool,
    /// The number of the next data block.
    number: u8,
    /// Bytes of the block coming in.
    buffer: Vec<u8>,
    /// Whether any block has arrived since the last request.
    started: bool,
    asking_since: Instant,
    /// Start requests made so far.
    requests: u32,
    /// Whether a block has begun to arrive since the first request: the
    /// sender has chosen the CRC or the checksum, so there is no falling
    /// back from one to the other any more.
    answered: bool,
    /// Discarding what arrives, since then, until the line is quiet; then
    /// the block is asked for again.
    purging: Option<Instant>,
    /// An EOT where a block would start, taken as one if the line stays
    /// quiet behind it.
    eot: bool,
    /// Retries in a row.
    tries: u32,
}

impl Drop for Receiver {
    /// A transfer dropped before it ran (refused because another one
    /// runs, or its session gone) leaves no file behind.
    fn drop(&mut self) {
        self.discard_unfinished();
    }
}

impl Receiver {
    fn new(
        protocol: ModemProtocol,
        to: PathBuf,
        limits: ReceiveLimits,
    ) -> Result<Self, TransferError> {
        let allowance = Allowance::new(limits);
        let xmodem_file = if protocol.batch() {
            if !to.is_dir() {
                return Err(file_error(&to, "not a folder"));
            }
            None
        } else {
            if to.is_dir() {
                return Err(file_error(&to, "a folder, not a file"));
            }
            if let Some(reason) = allowance.no_room(folder_of(&to), allowance.unsized_room()) {
                return Err(file_error(&to, reason));
            }
            Some(ReceiveFile::replacing(to.clone()).map_err(|error| file_error(&to, error))?)
        };
        Ok(Self {
            to,
            allowance,
            unchecked: 0,
            held: None,
            xmodem_file,
            current: None,
            skipping: false,
            expect: if protocol.batch() {
                Expect::Header
            } else {
                Expect::Data
            },
            crc: protocol != ModemProtocol::Xmodem,
            number: 1,
            buffer: Vec::new(),
            started: false,
            asking_since: Instant::now(),
            requests: 0,
            answered: false,
            purging: None,
            eot: false,
            tries: 0,
        })
    }

    /// Asks the sender to start (or to send the next header).
    fn ask(&mut self, transfer: &mut Transfer, now: Instant) {
        if transfer.protocol != ModemProtocol::Ymodem
            && transfer.protocol != ModemProtocol::Xmodem
            && self.crc
            && !self.answered
            && self.requests >= CRC_REQUESTS
        {
            self.crc = false;
        }
        transfer.send(&[if self.crc { CRC_REQUEST } else { NAK }]);
        self.requests += 1;
        transfer.deadline = (now + REQUEST_INTERVAL.min(transfer.timeouts.reply))
            .min(self.asking_since + transfer.timeouts.start);
    }

    fn packet_length(&self, first: u8) -> usize {
        let data = if first == STX { 1024 } else { 128 };
        3 + data + if self.crc { 2 } else { 1 }
    }

    fn byte(&mut self, transfer: &mut Transfer, byte: u8, now: Instant) {
        if self.held.is_some() {
            return self.while_asked(transfer, byte);
        }
        if let Some(since) = self.purging {
            // The line is not quiet yet; noise that never stops is given
            // up on after the reply timeout.
            let quiet = Self::purge_quiet(transfer);
            transfer.deadline = (now + quiet).min(since + transfer.timeouts.reply + quiet);
            return;
        }
        if self.eot {
            // Not an EOT, then: a block that lost its SOH, or noise.
            self.eot = false;
            self.purge(transfer, now);
            return;
        }
        if self.buffer.is_empty() {
            if transfer.cancel_byte(byte) {
                return;
            }
            match byte {
                SOH | STX => {
                    self.answered = true;
                    self.buffer.push(byte);
                }
                EOT => {
                    self.eot = true;
                    transfer.deadline = now + EOT_QUIET.min(transfer.timeouts.reply);
                }
                // Where a block should start: one whose SOH was damaged.
                _ if self.started || self.answered => self.purge(transfer, now),
                // Noise before the first block.
                _ => {}
            }
            return;
        }
        self.buffer.push(byte);
        if self.buffer.len() == self.packet_length(self.buffer[0]) {
            let packet = std::mem::take(&mut self.buffer);
            self.packet(transfer, &packet, now);
        }
    }

    /// After a read: a block half in waits [`TransferTimeouts::reply`] for
    /// the rest.
    fn after_input(&mut self, transfer: &mut Transfer, now: Instant) {
        if !self.buffer.is_empty() && self.held.is_none() {
            transfer.deadline = now + transfer.timeouts.reply;
        }
    }

    fn packet(&mut self, transfer: &mut Transfer, packet: &[u8], now: Instant) {
        let number = packet[1];
        let data_end = packet.len() - if self.crc { 2 } else { 1 };
        let data = &packet[3..data_end];
        let intact = packet[2] == !number
            && if self.crc {
                packet[data_end..] == crc16(data).to_be_bytes()
            } else {
                packet[data_end] == checksum(data)
            };
        if !intact {
            // Perhaps not even a block's length: what follows may be the
            // rest of it.
            self.purge(transfer, now);
            return;
        }
        self.started = true;
        transfer.running();
        match self.expect {
            Expect::Header if number == 0 => self.header(transfer, data, now),
            // Data with no header before it: nothing would be saved.
            Expect::Header => transfer.fail(format!(
                "the device sent block {number} where a YMODEM header was due; is it sending XMODEM?"
            )),
            Expect::Data | Expect::SecondEot if number == self.number => {
                self.data(transfer, data, now);
            }
            Expect::Data | Expect::SecondEot
                if number == self.number.wrapping_sub(1)
                    || (number == 0 && self.number == 1 && transfer.protocol.batch()) =>
            {
                // A block (or the header) again: our ACK was lost.
                self.accept_again(transfer, now);
                if number == 0 {
                    transfer.send(&[CRC_REQUEST]);
                }
            }
            Expect::Data | Expect::SecondEot => transfer.fail(format!(
                "the device sent block {number} where block {} was due",
                self.number
            )),
        }
    }

    /// Something other than a good block: discards what arrives until the
    /// line is quiet, then asks for the block again.
    fn purge(&mut self, transfer: &mut Transfer, now: Instant) {
        self.buffer.clear();
        self.eot = false;
        transfer.cancels = 0;
        self.purging = Some(now);
        transfer.deadline = now + Self::purge_quiet(transfer);
    }

    fn purge_quiet(transfer: &Transfer) -> Duration {
        PURGE_QUIET.min(transfer.timeouts.reply)
    }

    /// A damaged block: asks for it again.
    fn refuse(&mut self, transfer: &mut Transfer, now: Instant) {
        self.tries += 1;
        transfer.retried();
        if self.tries > transfer.timeouts.retries {
            transfer
                .fail_on_line("too many damaged blocks; is the line clean, and its speed right?");
            return;
        }
        transfer.send(&[NAK]);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    fn accept_again(&mut self, transfer: &mut Transfer, now: Instant) {
        transfer.send(&[ACK]);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    fn header(&mut self, transfer: &mut Transfer, data: &[u8], now: Instant) {
        self.tries = 0;
        let name_end = data
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(data.len());
        if name_end == 0 {
            // The empty header: the batch is over.
            transfer.send(&[ACK]);
            transfer.end(TransferState::Done);
            return;
        }
        let counted = transfer.counted();
        if counted >= MAX_RECEIVE_FILES {
            return transfer.fail(format!(
                "the device sent more than {MAX_RECEIVE_FILES} files"
            ));
        }
        if let Some(question) = self.allowance.too_many(counted) {
            return self.hold(transfer, data, question, now);
        }
        let given = &data[..name_end];
        let size = data.get(name_end + 1..).and_then(|rest| {
            let digits: Vec<u8> = rest
                .iter()
                .copied()
                .take_while(u8::is_ascii_digit)
                .collect();
            std::str::from_utf8(&digits).ok()?.parse::<u64>().ok()
        });
        // The one rule for a name a device gives, as ZMODEM checks it
        // (#421): a name that is not a plain file name is refused, listed
        // as skipped in ZMODEM's words, and the file's blocks dropped.
        // YMODEM cannot skip a file, so the sender still sends it.
        let name = match zmodem::checked_name(given) {
            Ok(name) => name,
            Err(reason) => {
                transfer.skip(zmodem::refused_name(given, reason));
                transfer.now_at(None, size, 0);
                transfer.changed = true;
                self.skipping = true;
                self.number = 1;
                self.expect = Expect::Data;
                transfer.send(&[ACK, CRC_REQUEST]);
                transfer.deadline = now + transfer.timeouts.reply;
                return;
            }
        };
        if let Some(question) = self.allowance.too_large(&name, size) {
            return self.hold(transfer, data, question, now);
        }
        let coming = size.unwrap_or_else(|| self.allowance.unsized_room());
        if let Some(reason) = self.allowance.no_room(&self.to, coming) {
            return transfer.fail(format!("{name}: {reason}"));
        }
        let file = match free_file(&self.to, &name, size) {
            Ok(file) => file,
            Err(error) => {
                transfer.fail(format!(
                    "cannot write {name} in {}: {error}",
                    self.to.display()
                ));
                return;
            }
        };
        let shown = file.path.file_name();
        let shown = shown.map(|name| name.to_string_lossy().into_owned());
        transfer.now_at(shown, size, 0);
        transfer.changed = true;
        self.current = Some(file);
        self.number = 1;
        self.expect = Expect::Data;
        transfer.send(&[ACK, CRC_REQUEST]);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    /// Holds the header of the file offered (its block's `data`) and asks
    /// the user `question`. The device gets no answer meanwhile: it says
    /// the header again as its own wait runs out.
    fn hold(
        &mut self,
        transfer: &mut Transfer,
        data: &[u8],
        question: TransferQuestion,
        now: Instant,
    ) {
        self.held = Some((data.to_vec(), now));
        transfer.ask(question);
        transfer.deadline = now + transfer.timeouts.start;
    }

    /// A byte while the user is asked: the header said again is dropped, a
    /// cancel is not.
    fn while_asked(&mut self, transfer: &mut Transfer, byte: u8) {
        if self.buffer.is_empty() {
            if !transfer.cancel_byte(byte) && matches!(byte, SOH | STX) {
                self.buffer.push(byte);
            }
            return;
        }
        self.buffer.push(byte);
        if self.buffer.len() == self.packet_length(self.buffer[0]) {
            self.buffer.clear();
        }
    }

    /// The user's answer to the question asked, if it names it.
    fn answer(&mut self, transfer: &mut Transfer, id: QuestionId, yes: bool, now: Instant) {
        if self.held.is_none() {
            return;
        }
        let Some(question) = transfer.answered(id) else {
            return;
        };
        let Some((header, _)) = self.held.take() else {
            return;
        };
        if !yes {
            // YMODEM cannot skip a file: the sender would send all of it.
            return transfer.stop();
        }
        self.allowance.allow_more(&question);
        transfer.status.limits = Some(self.allowance.limits);
        if self.buffer.is_empty() {
            self.header(transfer, &header, now);
        } else {
            // Half of the header said again is in: answered once it is whole.
            transfer.deadline = now + transfer.timeouts.reply;
        }
    }

    fn data(&mut self, transfer: &mut Transfer, data: &[u8], now: Instant) {
        self.tries = 0;
        let file = if transfer.protocol.batch() {
            self.current.as_mut()
        } else {
            self.xmodem_file.as_mut()
        };
        let Some(file) = file else {
            if self.skipping {
                // A file refused for its name: taken and dropped.
                transfer.status.blocks += 1;
                self.number = self.number.wrapping_add(1);
                transfer.send(&[ACK]);
                transfer.deadline = now + transfer.timeouts.reply;
                return;
            }
            transfer.fail("a block came before the file's header");
            return;
        };
        let data = &data[..file.useful(data)];
        let bytes = data.len() as u64;
        // Never past the total, whatever the device said of the file (or
        // did not), nor into the room kept free as it grows.
        self.unchecked += bytes;
        let refused = self
            .allowance
            .take(bytes, &file.name())
            .err()
            .or_else(|| {
                if self.unchecked < ROOM_CHECK {
                    return None;
                }
                self.unchecked = 0;
                let reason = self.allowance.no_room(folder_of(&file.path), 0)?;
                Some(format!("{}: {reason}; it is not kept", file.name()))
            })
            .or_else(|| {
                let error = file.take(data).err()?;
                Some(format!("cannot write {}: {error}", file.path.display()))
            });
        if let Some(reason) = refused {
            return transfer.fail(reason);
        }
        transfer.status.blocks += 1;
        transfer.status.file_bytes += bytes;
        transfer.status.bytes += bytes;
        transfer.changed = true;
        self.number = self.number.wrapping_add(1);
        self.expect = Expect::Data;
        transfer.send(&[ACK]);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    fn end_of_file(&mut self, transfer: &mut Transfer, now: Instant) {
        match self.expect {
            // An EOT again (our ACK was lost), or before any header. A file
            // refused for its name counts too: its second EOT's ACK can be
            // lost like any other's.
            Expect::Header => {
                if self.started
                    || transfer.status.files_done > 0
                    || transfer.status.files_skipped > 0
                {
                    transfer.send(&[ACK]);
                }
            }
            Expect::Data if transfer.protocol.batch() => {
                // YMODEM: refuse the first EOT, to be sure of it.
                self.expect = Expect::SecondEot;
                transfer.send(&[NAK]);
                transfer.deadline = now + transfer.timeouts.reply;
            }
            Expect::Data | Expect::SecondEot => {
                let file = if transfer.protocol.batch() {
                    self.current.take()
                } else {
                    self.xmodem_file.take()
                };
                transfer.send(&[ACK]);
                if let Some(file) = file {
                    match file.finish() {
                        Ok(path) => {
                            transfer.status.saved.push(path);
                            transfer.status.files_done += 1;
                            transfer.changed = true;
                        }
                        Err(reason) => {
                            transfer.fail(reason);
                            return;
                        }
                    }
                }
                if transfer.protocol.batch() {
                    self.skipping = false;
                    self.expect = Expect::Header;
                    self.started = false;
                    self.requests = 0;
                    self.asking_since = now;
                    transfer.now_at(None, None, 0);
                    self.ask(transfer, now);
                } else {
                    transfer.end(TransferState::Done);
                }
            }
        }
    }

    fn timed_out(&mut self, transfer: &mut Transfer, now: Instant) {
        if let Some((_, since)) = self.held {
            transfer.deadline = since + transfer.timeouts.start;
            if now >= transfer.deadline {
                transfer.fail(no_answer(transfer));
            }
            return;
        }
        if self.purging.take().is_some() {
            self.refuse(transfer, now);
            return;
        }
        if std::mem::take(&mut self.eot) {
            self.end_of_file(transfer, now);
            return;
        }
        self.buffer.clear();
        if !self.started {
            if now >= self.asking_since + transfer.timeouts.start {
                let what = if transfer.status.files_done > 0 {
                    "the device did not send the next file, nor end the batch"
                } else {
                    "the device did not start sending"
                };
                let reason = format!(
                    "{what} within {}; start its {} send first",
                    seconds(transfer.timeouts.start),
                    transfer.protocol.name()
                );
                if self.answered {
                    // Something came, never a whole block.
                    transfer.fail_on_line(reason);
                } else {
                    transfer.fail(reason);
                }
            } else {
                self.ask(transfer, now);
            }
            return;
        }
        self.tries += 1;
        transfer.retried();
        if self.tries > transfer.timeouts.retries {
            transfer.fail_on_line("the device stopped sending");
            return;
        }
        let ask = if self.expect == Expect::Header {
            CRC_REQUEST
        } else {
            NAK
        };
        transfer.send(&[ask]);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    /// Removes the file cut short by a cancel or a failure.
    fn discard_unfinished(&mut self) {
        for file in [self.current.take(), self.xmodem_file.take()]
            .into_iter()
            .flatten()
        {
            file.discard();
        }
    }
}

/// Why a receive ended whose question nobody answered.
fn no_answer(transfer: &Transfer) -> String {
    format!(
        "no answer within {}; the transfer stopped",
        seconds(transfer.timeouts.start)
    )
}

/// The folder `path` is in, for a name alone the current one.
fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn create_new(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// A wait as the reasons say it: "60 seconds", "0.8 seconds".
fn seconds(wait: Duration) -> String {
    if wait.subsec_millis() == 0 {
        format!("{} seconds", wait.as_secs())
    } else {
        format!("{:.1} seconds", wait.as_secs_f64())
    }
}

/// Creates `name` in `folder`, or `name (2)` and so on if it is taken.
fn free_file(folder: &Path, name: &str, size: Option<u64>) -> io::Result<ReceiveFile> {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    for count in 1u32.. {
        let candidate = if count == 1 {
            name.to_string()
        } else {
            format!("{stem} ({count}){extension}")
        };
        match ReceiveFile::create(folder.join(candidate), size) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && count < 1000 => {}
            other => return other,
        }
    }
    unreachable!("the loop returns")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_is_the_xmodem_one() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
    }

    /// The disk filling up while a file of no stated size grows (by another
    /// program, say) ends the receive, though the room was there at its
    /// start: here the room to keep rises instead.
    #[test]
    fn a_growing_file_stops_once_the_room_to_keep_free_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let mut transfer = Transfer::new(TransferRequest {
            protocol: ModemProtocol::Xmodem1k,
            action: TransferAction::Receive(folder.path().join("image.bin")),
            timeouts: TransferTimeouts::default(),
            resume: false,
            limits: ReceiveLimits {
                keep_free: 0,
                ..ReceiveLimits::default()
            },
        })
        .unwrap();
        let now = Instant::now();
        transfer.start(now);
        transfer.received(&packet(1, &[7; 1024], true), now);
        let Side::Receive(receiver) = &mut transfer.side else {
            panic!("a receive");
        };
        receiver.allowance.limits.keep_free = u64::MAX;
        let mut blocks = 1u64;
        while !transfer.ended() {
            blocks += 1;
            assert!(blocks <= ROOM_CHECK / 1024, "it was not looked at again");
            transfer.received(&packet(blocks as u8, &[7; 1024], true), now);
        }
        let TransferState::Failed { reason } = transfer.take_status(now).unwrap().state else {
            panic!("it should have failed");
        };
        assert!(reason.contains("not enough free space"), "{reason}");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    /// A device that sends in tiny pieces makes the window hear of its
    /// progress no more often than one that sends in large ones, and the
    /// last of it is told once it is due.
    #[test]
    fn progress_is_told_now_and_then_and_the_end_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let mut transfer = Transfer::new(TransferRequest {
            protocol: ModemProtocol::Xmodem,
            action: TransferAction::Receive(folder.path().join("image.bin")),
            timeouts: TransferTimeouts::default(),
            resume: false,
            limits: ReceiveLimits::default(),
        })
        .unwrap();
        let start = Instant::now();
        transfer.start(start);
        let mut told = 0;
        for number in 1..=200u8 {
            let now = start + Duration::from_millis(u64::from(number));
            transfer.received(&packet(number, &[7; 128], false), now);
            told += usize::from(transfer.take_status(now).is_some());
        }
        let freely = STATUS_FREELY as usize;
        assert!((freely..freely + 4).contains(&told), "told {told} times");
        let due = transfer.status_due().expect("some was not told");
        assert_eq!(transfer.take_status(due).unwrap().blocks, 200);
        assert_eq!(transfer.status_due(), None);
        transfer.cancel();
        assert!(transfer.take_status(due).unwrap().state.ended());
    }
}
