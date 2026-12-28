//! ZMODEM (#135): what `sz` and `rz` (lrzsz) speak on Linux-based devices
//! and terminal servers. One end starts, the other answers; a file goes
//! as a stream of data subpackets the receiver can ask to resume at any
//! position (ZRPOS), so a transfer cut short goes on where it stopped.
//!
//! The engine is the same sans-IO shape as XMODEM's ([`super::Transfer`]
//! holds it): [`Decoder`] turns the device's bytes into frames one byte at
//! a time, [`Sender`] and [`Receiver`] answer them, and everything they
//! send goes through the transfer's output.
//!
//! What the device sends is untrusted. The decoder keeps no more than one
//! subpacket ([`MAX_SUBPACKET`] bytes) and a header's few bytes; nothing is
//! allocated from a size the device states; a file name is refused unless
//! it is a plain name in the chosen folder ([`checked_name`]); a file never
//! replaces one already there; a device that asks to run a command
//! (ZCOMMAND) has the transfer cancelled. A device's `sz` or `rz` showing
//! up in the session's output only makes an offer ([`OfferWatch`]): no file
//! is written until the user starts the receive.

#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;

use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::super::QuestionId;
use super::{
    crc16, no_answer, seconds, Allowance, Announced, ReceiveLimits, SendFile, Transfer,
    TransferDirection, TransferQuestion, TransferState, MAX_RECEIVE_FILES, ROOM_CHECK,
};

const ZPAD: u8 = b'*';
const ZDLE: u8 = 0x18;
const ZBIN: u8 = b'A';
const ZHEX: u8 = b'B';
const ZBIN32: u8 = b'C';
const XON: u8 = 0x11;
const XOFF: u8 = 0x13;

// Frame types.
const ZRQINIT: u8 = 0;
const ZRINIT: u8 = 1;
const ZSINIT: u8 = 2;
const ZACK: u8 = 3;
const ZFILE: u8 = 4;
const ZSKIP: u8 = 5;
const ZNAK: u8 = 6;
const ZABORT: u8 = 7;
const ZFIN: u8 = 8;
const ZRPOS: u8 = 9;
const ZDATA: u8 = 10;
const ZEOF: u8 = 11;
const ZFERR: u8 = 12;
const ZCHALLENGE: u8 = 14;
const ZCAN: u8 = 16;
const ZFREECNT: u8 = 17;
const ZCOMMAND: u8 = 18;

// How a data subpacket ends.
/// End of the frame; no answer.
const ZCRCE: u8 = b'h';
/// More subpackets follow; no answer.
const ZCRCG: u8 = b'i';
/// More subpackets follow; the receiver answers ZACK.
const ZCRCQ: u8 = b'j';
/// End of the frame; the receiver answers ZACK.
const ZCRCW: u8 = b'k';
const ZRUB0: u8 = b'l';
const ZRUB1: u8 = b'm';

// What a receiver can do (ZRINIT's ZF0).
const CANFDX: u8 = 0x01;
const CANOVIO: u8 = 0x02;
const CANFC32: u8 = 0x20;
const ESCCTL: u8 = 0x40;

/// ZFILE's ZF0: a binary file, no conversion.
const ZCBIN: u8 = 1;

/// The longest data subpacket taken: lrzsz sends at most 1 KiB, or 8 KiB
/// with `-8`. Anything longer is damage, or a hostile device.
pub(super) const MAX_SUBPACKET: usize = 8192;
/// The subpackets sent.
const SUBPACKET: usize = 1024;
/// How much is sent before waiting for the receiver's ZACK.
const WINDOW: usize = 8 * SUBPACKET;
/// A run of this many CAN bytes cancels, as lrzsz takes it.
const CANCEL_RUN: usize = 5;
/// The longest file name taken: its part file, `.<name>.<key>.<n>.part`
/// (19 bytes more), must fit the 255 bytes of a name on every system;
/// a longer one is skipped, not the batch failed.
const MAX_NAME: usize = 255 - 19;
/// How long a receiver waits for the sender's closing "OO".
const OVER_AND_OUT: Duration = Duration::from_secs(1);
/// How many times a sender says ZFIN before taking the batch as done.
const FIN_TRIES: u32 = 3;
/// How often a side that waits for the other to start asks again.
const REQUEST_INTERVAL: Duration = Duration::from_secs(3);
/// No offer is made within this long of the last one or of a refusal:
/// `rz` asks every ten seconds until it gives up.
pub(super) const OFFER_REPEAT: Duration = Duration::from_secs(30);

/// An offer is open while the device sent a ZMODEM header within this long
/// (`sz` and `rz` say theirs again every ten seconds).
const OFFER_LIVE: Duration = Duration::from_secs(15);

/// A frame's header: its type and four bytes (a position, little endian,
/// or flags, ZF0 last).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Header {
    kind: u8,
    data: [u8; 4],
}

impl Header {
    fn at(kind: u8, position: u64) -> Self {
        Self {
            kind,
            data: u32::try_from(position).unwrap_or(u32::MAX).to_le_bytes(),
        }
    }

    fn flags(kind: u8, zf0: u8) -> Self {
        Self {
            kind,
            data: [0, 0, 0, zf0],
        }
    }

    fn position(self) -> u64 {
        u64::from(u32::from_le_bytes(self.data))
    }

    fn zf0(self) -> u8 {
        self.data[3]
    }

    /// Whether data subpackets follow this header.
    fn carries_data(self) -> bool {
        matches!(self.kind, ZSINIT | ZFILE | ZDATA | ZCOMMAND)
    }
}

/// Which CRC a frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Crc {
    Sixteen,
    ThirtyTwo,
}

impl Crc {
    fn length(self) -> usize {
        match self {
            Self::Sixteen => 2,
            Self::ThirtyTwo => 4,
        }
    }

    fn of(self, bytes: &[u8]) -> Vec<u8> {
        match self {
            Self::Sixteen => crc16(bytes).to_be_bytes().to_vec(),
            Self::ThirtyTwo => crc32(bytes).to_le_bytes().to_vec(),
        }
    }
}

/// CRC-32 (IEEE 802.3), as ZMODEM's 32-bit frames carry it.
pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

// Writing frames.

/// ZDLE escaping, as the receiver asked for it.
#[derive(Debug, Clone, Copy, Default)]
struct Escaper {
    /// Escape every control character (the receiver's ESCCTL).
    controls: bool,
    last: u8,
}

impl Escaper {
    fn put(&mut self, out: &mut Vec<u8>, byte: u8) {
        let escape = match byte {
            ZDLE | 0x10 | 0x90 | XON | 0x91 | XOFF | 0x93 => true,
            // `@` CR is a telnet escape on some terminal servers.
            0x0d | 0x8d => self.controls || self.last & 0x7f == b'@',
            _ => self.controls && byte & 0x60 == 0,
        };
        if escape {
            out.push(ZDLE);
            out.push(byte ^ 0x40);
        } else {
            out.push(byte);
        }
        self.last = byte;
    }

    fn put_all(&mut self, out: &mut Vec<u8>, bytes: &[u8]) {
        for &byte in bytes {
            self.put(out, byte);
        }
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A hex header, the form for headers that start or end a session: `**`
/// ZDLE `B`, then the type, the four bytes and the CRC-16 in hex, CR LF,
/// and an XON for a receiver whose line flow control got stuck.
fn hex_header(header: Header) -> Vec<u8> {
    let mut bytes = vec![header.kind];
    bytes.extend_from_slice(&header.data);
    let crc = crc16(&bytes);
    bytes.extend_from_slice(&crc.to_be_bytes());
    let mut out = vec![ZPAD, ZPAD, ZDLE, ZHEX];
    for byte in bytes {
        out.push(HEX[usize::from(byte >> 4)]);
        out.push(HEX[usize::from(byte & 0x0f)]);
    }
    out.extend_from_slice(&[b'\r', 0x8a]);
    if header.kind != ZFIN && header.kind != ZACK {
        out.push(XON);
    }
    out
}

/// A binary header, with the CRC the receiver can take.
fn binary_header(header: Header, crc: Crc, escaper: &mut Escaper) -> Vec<u8> {
    let mut bytes = vec![header.kind];
    bytes.extend_from_slice(&header.data);
    let check = crc.of(&bytes);
    let mut out = vec![
        ZPAD,
        ZDLE,
        if crc == Crc::ThirtyTwo { ZBIN32 } else { ZBIN },
    ];
    escaper.put_all(&mut out, &bytes);
    escaper.put_all(&mut out, &check);
    out
}

/// A data subpacket: the data, ZDLE and how it ends, then the CRC of both.
fn subpacket(data: &[u8], end: u8, crc: Crc, escaper: &mut Escaper) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 8);
    escaper.put_all(&mut out, data);
    out.push(ZDLE);
    out.push(end);
    let mut covered = data.to_vec();
    covered.push(end);
    escaper.put_all(&mut out, &crc.of(&covered));
    out
}

// Reading frames.

/// What the decoder made of the bytes so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    Header(Header),
    /// A data subpacket, checked, and how it ended (`ZCRCE` and so on).
    Data {
        data: Vec<u8>,
        end: u8,
    },
    /// A header whose CRC or form was wrong.
    BadHeader,
    /// A subpacket whose CRC or escapes were wrong, or one too long.
    BadData,
    /// A run of CAN bytes: the other side cancelled.
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Looking for the next header's ZPAD.
    Hunt,
    /// ZPAD seen.
    Pad,
    /// ZPAD ZDLE seen: the header's form comes next.
    Form,
    /// A hex header's digits.
    Hex,
    /// A binary header's bytes.
    Binary(Crc),
    /// After a hex header that carries data: its CR LF, then the data.
    HexEnd { skipped: u8 },
    /// A data subpacket.
    Data(Crc),
    /// A subpacket's CRC, after its end.
    DataCrc { crc: Crc, end: u8 },
}

/// The device's bytes as frames, one byte at a time. Its memory is
/// bounded: one subpacket of at most [`MAX_SUBPACKET`] bytes.
pub(super) struct Decoder {
    state: State,
    /// ZDLE seen: the next byte is escaped.
    escaped: bool,
    /// Consecutive CAN bytes.
    cans: usize,
    /// A hex header's digits, or a binary header's bytes.
    header: Vec<u8>,
    data: Vec<u8>,
    check: Vec<u8>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            state: State::Hunt,
            escaped: false,
            cans: 0,
            header: Vec::with_capacity(14),
            data: Vec::new(),
            check: Vec::with_capacity(4),
        }
    }
}

/// What an escaped (or plain) byte turned out to be.
enum Unescaped {
    /// Nothing yet (a ZDLE, or flow control to ignore).
    Nothing,
    Byte(u8),
    /// ZDLE and a subpacket's end.
    End(u8),
    /// An escape that means nothing.
    Bad,
}

impl Decoder {
    /// Drops what is half read and looks for the next header: what follows
    /// is not wanted (a subpacket after an error, before the ZRPOS asked
    /// for has been answered).
    pub(super) fn hunt(&mut self) {
        self.state = State::Hunt;
        self.escaped = false;
        self.header.clear();
        self.data = Vec::new();
        self.check.clear();
    }

    /// The bytes held now (for the tests: bounded whatever comes).
    #[cfg(any(test, fuzzing))]
    fn held(&self) -> usize {
        self.header.capacity() + self.data.capacity() + self.check.capacity()
    }

    fn unescape(&mut self, byte: u8) -> Unescaped {
        if !self.escaped {
            return match byte {
                ZDLE => {
                    self.escaped = true;
                    Unescaped::Nothing
                }
                XON | XOFF | 0x91 | 0x93 => Unescaped::Nothing,
                _ => Unescaped::Byte(byte),
            };
        }
        match byte {
            // More CANs: counted towards a cancel.
            ZDLE | XON | XOFF | 0x91 | 0x93 => Unescaped::Nothing,
            ZCRCE | ZCRCG | ZCRCQ | ZCRCW => {
                self.escaped = false;
                Unescaped::End(byte)
            }
            ZRUB0 => {
                self.escaped = false;
                Unescaped::Byte(0x7f)
            }
            ZRUB1 => {
                self.escaped = false;
                Unescaped::Byte(0xff)
            }
            _ if byte & 0x60 == 0x40 => {
                self.escaped = false;
                Unescaped::Byte(byte ^ 0x40)
            }
            _ => {
                self.escaped = false;
                Unescaped::Bad
            }
        }
    }

    /// Takes one byte; returns what it completed, if anything.
    pub(super) fn feed(&mut self, byte: u8) -> Option<Event> {
        if byte == ZDLE {
            self.cans += 1;
            if self.cans >= CANCEL_RUN {
                self.cans = 0;
                self.hunt();
                return Some(Event::Cancel);
            }
        } else {
            self.cans = 0;
        }
        match self.state {
            State::Hunt => {
                if byte & 0x7f == ZPAD {
                    self.state = State::Pad;
                }
                None
            }
            State::Pad => {
                match byte & 0x7f {
                    ZPAD => {}
                    _ if byte == ZDLE => self.state = State::Form,
                    _ => self.state = State::Hunt,
                }
                None
            }
            State::Form => {
                self.header.clear();
                self.escaped = false;
                self.state = match byte & 0x7f {
                    ZHEX => State::Hex,
                    ZBIN => State::Binary(Crc::Sixteen),
                    ZBIN32 => State::Binary(Crc::ThirtyTwo),
                    ZPAD => State::Pad,
                    _ => State::Hunt,
                };
                None
            }
            State::Hex => {
                let digit = byte & 0x7f;
                if digit == XON || digit == XOFF {
                    return None;
                }
                let Some(value) = (digit as char).to_digit(16) else {
                    self.hunt();
                    return Some(Event::BadHeader);
                };
                self.header.push(value as u8);
                if self.header.len() < 14 {
                    return None;
                }
                let bytes: Vec<u8> = self
                    .header
                    .chunks(2)
                    .map(|pair| (pair[0] << 4) | pair[1])
                    .collect();
                self.header.clear();
                let header = checked_header(&bytes, Crc::Sixteen);
                match header {
                    Some(header) if header.carries_data() => {
                        self.state = State::HexEnd { skipped: 0 };
                        self.data = Vec::new();
                        Some(Event::Header(header))
                    }
                    Some(header) => {
                        self.state = State::Hunt;
                        Some(Event::Header(header))
                    }
                    None => {
                        self.hunt();
                        Some(Event::BadHeader)
                    }
                }
            }
            State::HexEnd { skipped } => {
                if skipped < 2 && matches!(byte, b'\r' | 0x8d | b'\n' | 0x8a) {
                    self.state = State::HexEnd {
                        skipped: skipped + 1,
                    };
                    return None;
                }
                self.state = State::Data(Crc::Sixteen);
                self.feed_data(byte, Crc::Sixteen)
            }
            State::Binary(crc) => match self.unescape(byte) {
                Unescaped::Nothing => None,
                Unescaped::End(_) | Unescaped::Bad => {
                    self.hunt();
                    Some(Event::BadHeader)
                }
                Unescaped::Byte(value) => {
                    self.header.push(value);
                    if self.header.len() < 5 + crc.length() {
                        return None;
                    }
                    let bytes = std::mem::take(&mut self.header);
                    match checked_header(&bytes, crc) {
                        Some(header) if header.carries_data() => {
                            self.state = State::Data(crc);
                            self.data = Vec::new();
                            Some(Event::Header(header))
                        }
                        Some(header) => {
                            self.state = State::Hunt;
                            Some(Event::Header(header))
                        }
                        None => {
                            self.hunt();
                            Some(Event::BadHeader)
                        }
                    }
                }
            },
            State::Data(crc) => self.feed_data(byte, crc),
            State::DataCrc { crc, end } => match self.unescape(byte) {
                Unescaped::Nothing => None,
                Unescaped::End(_) | Unescaped::Bad => {
                    self.hunt();
                    Some(Event::BadData)
                }
                Unescaped::Byte(value) => {
                    self.check.push(value);
                    if self.check.len() < crc.length() {
                        return None;
                    }
                    let mut data = std::mem::take(&mut self.data);
                    data.push(end);
                    let intact = crc.of(&data) == self.check;
                    data.pop();
                    self.check.clear();
                    if !intact {
                        self.hunt();
                        return Some(Event::BadData);
                    }
                    self.state = if end == ZCRCG || end == ZCRCQ {
                        State::Data(crc)
                    } else {
                        State::Hunt
                    };
                    Some(Event::Data { data, end })
                }
            },
        }
    }

    fn feed_data(&mut self, byte: u8, crc: Crc) -> Option<Event> {
        match self.unescape(byte) {
            Unescaped::Nothing => None,
            Unescaped::Bad => {
                self.hunt();
                Some(Event::BadData)
            }
            Unescaped::End(end) => {
                self.check.clear();
                self.state = State::DataCrc { crc, end };
                None
            }
            Unescaped::Byte(value) => {
                if self.data.len() >= MAX_SUBPACKET {
                    self.hunt();
                    return Some(Event::BadData);
                }
                if self.data.capacity() == 0 {
                    self.data.reserve_exact(SUBPACKET);
                }
                self.data.push(value);
                None
            }
        }
    }
}

/// A header from its bytes (type, four bytes, CRC), if the CRC is right.
fn checked_header(bytes: &[u8], crc: Crc) -> Option<Header> {
    let (body, check) = bytes.split_at(5);
    if crc.of(body) != check {
        return None;
    }
    Some(Header {
        kind: body[0],
        data: [body[1], body[2], body[3], body[4]],
    })
}

// Offers.

/// Watches a session's output, outside a transfer, for a device's `sz` or
/// `rz` starting: a complete hex ZRQINIT (it sends) or ZRINIT (it
/// receives) header with a right CRC, nothing less. No offer is made
/// within [`OFFER_REPEAT`] of the last one, whichever way, nor of a
/// refusal.
///
/// An offer stays open (so that refusing it sends the device a cancel)
/// only while the device still talks ZMODEM: until it sends text again (its
/// program ended: the prompt) or [`OFFER_LIVE`] passes without a ZMODEM
/// header from it (`sz` and `rz` say theirs again every ten seconds).
#[derive(Debug, Default)]
pub(in crate::session) struct OfferWatch {
    /// How much of `**` ZDLE `B` has been seen.
    prefix: usize,
    digits: Vec<u8>,
    /// When the last offer was made, or refused.
    last: Option<Instant>,
    /// An offer made and not yet answered: when the device last sent a
    /// ZMODEM header.
    pending: Option<Instant>,
    /// The open offer closed by itself since [`OfferWatch::take_closed`].
    closed: bool,
}

impl OfferWatch {
    /// Looks at output on its way to the terminal; returns the transfer
    /// to offer the user, if the device just asked for one.
    pub(in crate::session) fn output(
        &mut self,
        bytes: &[u8],
        now: Instant,
    ) -> Option<TransferDirection> {
        self.expire(now);
        let (mut found, mut header, mut text) = (None, false, false);
        for &byte in bytes {
            let outside = self.prefix == 0;
            match self.byte(byte) {
                Some(Seen::Offer(direction)) => {
                    found = Some(direction);
                    header = true;
                }
                Some(Seen::Header) => header = true,
                None => text |= outside && self.prefix == 0 && (0x20..0x7f).contains(&byte),
            }
        }
        if self.pending.is_some() {
            if header {
                // Still talking ZMODEM (`sz` starts each try with `rz`).
                self.pending = Some(now);
            } else if text {
                // Text alone: its program is over.
                self.pending = None;
                self.closed = true;
            }
        }
        let direction = found?;
        if self.pending.is_some() {
            // Offered already: still open.
            return None;
        }
        if self
            .last
            .is_some_and(|at| now.saturating_duration_since(at) < OFFER_REPEAT)
        {
            return None;
        }
        self.last = Some(now);
        self.pending = Some(now);
        Some(direction)
    }

    fn expire(&mut self, now: Instant) {
        if self
            .pending
            .is_some_and(|at| now.saturating_duration_since(at) >= OFFER_LIVE)
        {
            self.pending = None;
            self.closed = true;
        }
    }

    /// When the open offer closes unless the device talks ZMODEM again:
    /// the session calls [`OfferWatch::tick`] then.
    pub(in crate::session) fn deadline(&self) -> Option<Instant> {
        self.pending.map(|at| at + OFFER_LIVE)
    }

    /// Closes the offer if its time is up.
    pub(in crate::session) fn tick(&mut self, now: Instant) {
        self.expire(now);
    }

    /// Whether the open offer closed by itself (the device printed text,
    /// or went quiet) since last asked: the window then drops it.
    pub(in crate::session) fn take_closed(&mut self) -> bool {
        std::mem::take(&mut self.closed)
    }

    fn byte(&mut self, byte: u8) -> Option<Seen> {
        if self.prefix < 4 {
            let expected = [ZPAD, ZPAD, ZDLE, ZHEX][self.prefix];
            if byte == expected {
                self.prefix += 1;
            } else if byte == ZPAD && self.prefix == 2 {
                // A third `*`: still two before the ZDLE.
            } else {
                self.prefix = usize::from(byte == ZPAD);
            }
            return None;
        }
        let Some(value) = (byte as char).to_digit(16) else {
            self.reset();
            self.prefix = usize::from(byte == ZPAD);
            return None;
        };
        self.digits.push(value as u8);
        if self.digits.len() < 14 {
            return None;
        }
        let bytes: Vec<u8> = self
            .digits
            .chunks(2)
            .map(|pair| (pair[0] << 4) | pair[1])
            .collect();
        self.reset();
        let header = checked_header(&bytes, Crc::Sixteen)?;
        Some(match header.kind {
            // The device's `sz`: it sends, the app would receive.
            ZRQINIT => Seen::Offer(TransferDirection::Receive),
            // Its `rz`: it receives, the app would send.
            ZRINIT => Seen::Offer(TransferDirection::Send),
            _ => Seen::Header,
        })
    }

    fn reset(&mut self) {
        self.prefix = 0;
        self.digits.clear();
    }

    /// The user started a transfer: the next announcement is a new offer.
    pub(in crate::session) fn started(&mut self) {
        self.last = None;
        self.pending = None;
        self.closed = false;
    }

    /// The user refused: returns whether the offer is still open (the
    /// device is then told to stop). Nothing is offered again for
    /// [`OFFER_REPEAT`].
    pub(in crate::session) fn refused(&mut self, now: Instant) -> bool {
        self.expire(now);
        self.closed = false;
        self.last = Some(now);
        self.pending.take().is_some()
    }
}

/// A complete, checked hex header in a session's output.
enum Seen {
    /// One that starts a transfer: offered.
    Offer(TransferDirection),
    /// Any other: the device still talks ZMODEM.
    Header,
}

// Sending.

/// Where a sender stands.
enum SendPhase {
    /// ZRQINIT said; waiting for the receiver's ZRINIT.
    Init,
    /// ZFILE sent; waiting for ZRPOS (or ZSKIP).
    File,
    /// A window of data sent, ending in ZCRCW; waiting for its ZACK.
    Window {
        /// The window's first byte.
        from: u64,
        subpackets: u64,
    },
    /// The last data and ZEOF sent; waiting for ZRINIT.
    Eof { from: u64, subpackets: u64 },
    /// ZFIN sent; waiting for the receiver's ZFIN.
    Fin,
}

pub(super) struct Sender {
    files: Vec<SendFile>,
    decoder: Decoder,
    phase: SendPhase,
    crc: Crc,
    escaper: Escaper,
    /// The largest window the receiver takes.
    window: usize,
    subpacket: usize,
    /// The file's position: what is sent next.
    position: u64,
    /// The window in flight was sent on a ZACK, not on a ZRPOS.
    after_ack: bool,
    /// The furthest the receiver acknowledged of this file.
    acked: u64,
    tries: u32,
    asking_since: Instant,
}

impl Sender {
    pub(super) fn new(files: Vec<SendFile>) -> Self {
        Self {
            files,
            decoder: Decoder::default(),
            phase: SendPhase::Init,
            crc: Crc::Sixteen,
            escaper: Escaper::default(),
            window: WINDOW,
            subpacket: SUBPACKET,
            position: 0,
            after_ack: false,
            acked: 0,
            tries: 0,
            asking_since: Instant::now(),
        }
    }

    #[cfg(any(test, fuzzing))]
    pub(super) fn held(&self) -> usize {
        self.decoder.held()
    }

    /// Asks the device's `rz` to say what it takes.
    pub(super) fn start(&mut self, transfer: &mut Transfer, now: Instant) {
        self.asking_since = now;
        if let Some(file) = self.files.first() {
            transfer.status.file = Some(file.name.clone());
            transfer.status.file_size = Some(file.size);
        }
        self.ask(transfer, now);
    }

    fn ask(&mut self, transfer: &mut Transfer, now: Instant) {
        transfer.send(&hex_header(Header::at(ZRQINIT, 0)));
        transfer.deadline = (now + REQUEST_INTERVAL.min(transfer.timeouts.reply))
            .min(self.asking_since + transfer.timeouts.start);
    }

    pub(super) fn byte(&mut self, transfer: &mut Transfer, byte: u8, now: Instant) {
        match self.decoder.feed(byte) {
            Some(Event::Header(header)) => self.header(transfer, header, now),
            Some(Event::Cancel) => transfer.end(TransferState::Cancelled { by_device: true }),
            // A receiver sends no data; a damaged header is sent again.
            Some(Event::Data { .. } | Event::BadData | Event::BadHeader) | None => {}
        }
    }

    fn header(&mut self, transfer: &mut Transfer, header: Header, now: Instant) {
        match header.kind {
            ZCAN | ZABORT | ZFERR => {
                return transfer.end(TransferState::Cancelled { by_device: true });
            }
            ZCHALLENGE => {
                let mut answer = Header::at(ZACK, 0);
                answer.data = header.data;
                return transfer.send(&hex_header(answer));
            }
            _ => {}
        }
        match (&self.phase, header.kind) {
            (SendPhase::Init, ZRINIT) => {
                let flags = header.zf0();
                self.crc = if flags & CANFC32 != 0 {
                    Crc::ThirtyTwo
                } else {
                    Crc::Sixteen
                };
                self.escaper = Escaper {
                    controls: flags & ESCCTL != 0,
                    last: 0,
                };
                let buffer = usize::from(u16::from_le_bytes([header.data[0], header.data[1]]));
                if buffer > 0 {
                    self.window = buffer.clamp(64, WINDOW);
                    self.subpacket = self.window.min(SUBPACKET);
                }
                transfer.running();
                self.tries = 0;
                self.offer_file(transfer, now);
            }
            (SendPhase::Init, ZNAK) => self.ask(transfer, now),
            // The receiver missed the ZFILE. A ZRINIT here is not that: `rz`
            // sends one at its start and one for the ZRQINIT, and a ZFILE
            // sent again for it would be answered twice, so a second window
            // would always be on its way (as lrzsz's `sz`, it is let be; the
            // reply timeout sends the ZFILE again if it was lost).
            (SendPhase::File, ZNAK) => self.again(transfer, now),
            (SendPhase::File | SendPhase::Window { .. } | SendPhase::Eof { .. }, ZRPOS) => {
                let resumed = matches!(self.phase, SendPhase::File);
                let position = header.position();
                if let SendPhase::Window { from, .. } | SendPhase::Eof { from, .. } = self.phase {
                    if self.after_ack && position == from {
                        // The receiver took everything before this window
                        // and acknowledged it: a ZRPOS for its start is its
                        // answer to a stale copy of an earlier window still
                        // arriving, and the window in flight follows it.
                        // Sending it again would put one more stale copy on
                        // the line each time. Were this window damaged
                        // itself, the reply timeout sends it again.
                        return;
                    }
                }
                self.after_ack = false;
                let Some(file) = self.files.first() else {
                    return;
                };
                if position > file.size {
                    return transfer.fail(format!(
                        "the device asked for {} from byte {position}, past its end",
                        file.name
                    ));
                }
                if !resumed {
                    self.tries += 1;
                    transfer.retried();
                    if self.tries > transfer.timeouts.retries {
                        return transfer
                            .fail_on_line("the device kept asking for the file's data again");
                    }
                } else if position > 0 {
                    // The device has the start of it: the rest goes.
                    transfer.status.file_bytes = position;
                    transfer.changed = true;
                }
                self.position = position;
                self.send_window(transfer, now);
            }
            (SendPhase::File, ZSKIP) => {
                // The device does not want this one (it has it, say).
                let file = self.files.remove(0);
                transfer.skip(format!("{}: the device skipped it", file.name));
                self.next_file(transfer, now);
            }
            (&SendPhase::Window { from, subpackets }, ZACK) => {
                let end = header.position();
                if end != self.position {
                    return;
                }
                // Only new ground clears the retries: a device that asks
                // for the same data again and again, acknowledging it each
                // time, runs out of them.
                if end > self.acked {
                    self.acked = end;
                    self.tries = 0;
                }
                transfer.status.blocks += subpackets;
                let moved = end.saturating_sub(from);
                transfer.status.file_bytes = end;
                transfer.status.bytes += moved;
                transfer.changed = true;
                self.after_ack = true;
                self.send_window(transfer, now);
            }
            (&SendPhase::Eof { from, subpackets }, ZRINIT) => {
                let file = self.files.remove(0);
                transfer.status.blocks += subpackets;
                transfer.status.bytes += file.size.saturating_sub(from);
                transfer.status.file_bytes = file.size;
                transfer.status.files_done += 1;
                transfer.changed = true;
                self.tries = 0;
                self.next_file(transfer, now);
            }
            (SendPhase::Fin, ZFIN) => {
                transfer.send(b"OO");
                transfer.end(TransferState::Done);
            }
            (SendPhase::Fin, ZRINIT) => transfer.send(&hex_header(Header::at(ZFIN, 0))),
            _ => {}
        }
    }

    /// Offers the first file left, or ends the batch.
    fn next_file(&mut self, transfer: &mut Transfer, now: Instant) {
        if let Some(file) = self.files.first() {
            transfer.now_at(Some(file.name.clone()), Some(file.size), 0);
            transfer.changed = true;
            self.offer_file(transfer, now);
        } else {
            transfer.now_at(None, None, 0);
            transfer.changed = true;
            self.phase = SendPhase::Fin;
            transfer.send(&hex_header(Header::at(ZFIN, 0)));
            transfer.deadline = now + transfer.timeouts.reply.min(super::END_OF_BATCH_WAIT);
        }
    }

    /// ZFILE: the name, the size, the time and what is left of the batch.
    fn offer_file(&mut self, transfer: &mut Transfer, now: Instant) {
        let Some(file) = self.files.first() else {
            return self.next_file(transfer, now);
        };
        let left: u64 = self.files.iter().map(|file| file.size).sum();
        let mut info = file.name.as_bytes().to_vec();
        info.push(0);
        info.extend_from_slice(
            format!(
                "{} {:o} 100644 0 {} {left}",
                file.size,
                file.modified.unwrap_or(0),
                self.files.len()
            )
            .as_bytes(),
        );
        info.push(0);
        let mut out = binary_header(Header::flags(ZFILE, ZCBIN), self.crc, &mut self.escaper);
        out.extend(subpacket(&info, ZCRCW, self.crc, &mut self.escaper));
        transfer.send(&out);
        self.position = 0;
        self.after_ack = false;
        self.acked = 0;
        self.phase = SendPhase::File;
        transfer.deadline = now + transfer.timeouts.reply;
    }

    /// ZDATA at the position, then subpackets up to a window: the last one
    /// asks for a ZACK, or at the end of the file ZEOF follows.
    fn send_window(&mut self, transfer: &mut Transfer, now: Instant) {
        let from = self.position;
        let (crc, chunk, window) = (self.crc, self.subpacket, self.window);
        let Some(file) = self.files.first_mut() else {
            return;
        };
        let size = file.size;
        if let Err(error) = file.file.seek(SeekFrom::Start(from)) {
            let reason = format!("cannot read {}: {error}", file.name);
            return transfer.fail(reason);
        }
        let mut out = binary_header(Header::at(ZDATA, from), crc, &mut self.escaper);
        let mut sent = 0usize;
        let mut subpackets = 0u64;
        loop {
            let want = chunk.min(window - sent);
            let data = match file.read_block(want) {
                Ok(data) => data,
                Err(error) => {
                    let reason = format!("cannot read {}: {error}", file.name);
                    return transfer.fail(reason);
                }
            };
            sent += data.len();
            subpackets += 1;
            let position = from + sent as u64;
            if position >= size || data.len() < want {
                out.extend(subpacket(&data, ZCRCE, crc, &mut self.escaper));
                out.extend(binary_header(
                    Header::at(ZEOF, position),
                    crc,
                    &mut self.escaper,
                ));
                self.position = position;
                self.phase = SendPhase::Eof { from, subpackets };
                break;
            }
            if sent >= window {
                out.extend(subpacket(&data, ZCRCW, crc, &mut self.escaper));
                self.position = position;
                self.phase = SendPhase::Window { from, subpackets };
                break;
            }
            out.extend(subpacket(&data, ZCRCG, crc, &mut self.escaper));
        }
        transfer.send(&out);
        transfer.deadline = now + transfer.timeouts.reply;
    }

    /// Sends again what is not answered.
    fn again(&mut self, transfer: &mut Transfer, now: Instant) {
        self.tries += 1;
        transfer.retried();
        if self.tries > transfer.timeouts.retries {
            return transfer.fail_on_line("the device stopped answering");
        }
        match self.phase {
            SendPhase::Init => self.ask(transfer, now),
            SendPhase::File => self.offer_file(transfer, now),
            SendPhase::Window { from, .. } | SendPhase::Eof { from, .. } => {
                self.position = from;
                self.after_ack = false;
                self.send_window(transfer, now);
            }
            SendPhase::Fin => {
                transfer.send(&hex_header(Header::at(ZFIN, 0)));
                transfer.deadline = now + transfer.timeouts.reply.min(super::END_OF_BATCH_WAIT);
            }
        }
    }

    pub(super) fn timed_out(&mut self, transfer: &mut Transfer, now: Instant) {
        match self.phase {
            SendPhase::Init => {
                if now >= self.asking_since + transfer.timeouts.start {
                    transfer.fail(format!(
                        "the device did not ask for the file within {}; start its rz first",
                        seconds(transfer.timeouts.start)
                    ));
                } else {
                    self.ask(transfer, now);
                }
            }
            // Every file is through; a receiver that does not say goodbye
            // does not undo that.
            SendPhase::Fin if self.tries + 1 >= FIN_TRIES => transfer.end(TransferState::Done),
            _ => self.again(transfer, now),
        }
    }
}

// Receiving.

/// A file being received: written as `.<name>.part` in the folder, then
/// moved to a name that is free.
struct Incoming {
    /// The name it gets (checked).
    name: String,
    part: PathBuf,
    file: File,
    size: Option<u64>,
    /// Bytes in the part file: the position asked for next.
    written: u64,
}

impl Incoming {
    /// The part file for `name`: the one a transfer cut short left, to go
    /// on with when `resume`, else a new one. Never through a link.
    ///
    /// A part file is `.<name>.<key>.part`, the key the CRC-32 of the size
    /// and time the sender stated (`size mtime-octal`): a transfer goes on
    /// only with the part file of the same name, size and time, never with
    /// one of another file that had the name (another version, another
    /// device), nor with a `.<name>.<key>.<n>.part` (one made beside a part
    /// file kept). A sender that states no size never resumes.
    /// The bytes of the part file [`Incoming::open`] would go on with, as
    /// it stands; 0 if none (or not resuming).
    fn resumable(folder: &Path, name: &str, stated: (u64, u64), resume: bool) -> u64 {
        let (size, modified) = stated;
        if !resume {
            return 0;
        }
        let part = folder.join(format!(".{name}.{}.part", part_key(size, modified)));
        fs::symlink_metadata(part)
            .ok()
            .filter(|metadata| metadata.file_type().is_file() && metadata.len() <= size)
            .map_or(0, |metadata| metadata.len())
    }

    fn open(
        folder: &Path,
        name: &str,
        stated: (Option<u64>, u64),
        resume: bool,
    ) -> io::Result<Self> {
        let (size, modified) = stated;
        let base = match size {
            Some(size) => format!(".{name}.{}", part_key(size, modified)),
            None => format!(".{name}"),
        };
        let part = folder.join(format!("{base}.part"));
        if resume && size.is_some() {
            if let Ok(metadata) = fs::symlink_metadata(&part) {
                let fits = size.is_none_or(|size| metadata.len() <= size);
                if metadata.file_type().is_file() && fits {
                    let mut file = open_no_link(&part)?;
                    // Opened by name: still the file looked at, not a link
                    // put there since.
                    let opened = file.metadata()?;
                    if opened.is_file() && opened.len() == metadata.len() {
                        file.seek(SeekFrom::End(0))?;
                        return Ok(Self {
                            name: name.to_string(),
                            part,
                            file,
                            size,
                            written: metadata.len(),
                        });
                    }
                }
            }
        }
        let mut count = 1u32;
        loop {
            let part = if count == 1 {
                part.clone()
            } else {
                folder.join(format!("{base}.{count}.part"))
            };
            match crate::downloaded::create_new(&part) {
                Ok(file) => {
                    return Ok(Self {
                        name: name.to_string(),
                        part,
                        file,
                        size,
                        written: 0,
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && count < 1000 => {
                    count += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let end = self.written + data.len() as u64;
        if self.size.is_some_and(|size| end > size) {
            return Err(format!(
                "the device sent more of {} than the {} bytes it said",
                self.name,
                self.size.unwrap_or(0)
            ));
        }
        if end > u64::from(u32::MAX) {
            return Err(format!("{} is larger than ZMODEM's 4 GiB", self.name));
        }
        self.file
            .write_all(data)
            .map_err(|error| format!("cannot write {}: {error}", self.part.display()))?;
        self.written = end;
        Ok(())
    }

    /// The whole file: moved from its part file to a free name, `name`,
    /// then `name (2)` and so on.
    fn finish(self, folder: &Path) -> Result<PathBuf, String> {
        let failed = |error: io::Error| format!("cannot write {}: {error}", self.name);
        self.file.sync_all().map_err(failed)?;
        drop(self.file);
        let (stem, extension) = match self.name.rfind('.') {
            Some(dot) if dot > 0 => (&self.name[..dot], &self.name[dot..]),
            _ => (self.name.as_str(), ""),
        };
        for count in 1u32..1000 {
            let candidate = if count == 1 {
                self.name.clone()
            } else {
                format!("{stem} ({count}){extension}")
            };
            let path = folder.join(candidate);
            // Claimed first (never replacing anything, never through a
            // link), then the part file put in its place.
            match crate::downloaded::create_new(&path) {
                Ok(claimed) => {
                    drop(claimed);
                    return match fs::rename(&self.part, &path) {
                        Ok(()) => Ok(path),
                        Err(error) => {
                            let _ = fs::remove_file(&path);
                            Err(failed(error))
                        }
                    };
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(failed(error)),
            }
        }
        Err(format!(
            "no free name for {} in {}",
            self.name,
            folder.display()
        ))
    }
}

/// The key in a part file's name: what the sender stated of the file.
fn part_key(size: u64, modified: u64) -> String {
    format!("{:08x}", crc32(format!("{size} {modified:o}").as_bytes()))
}

/// Opens an existing file to write to, never through a link: on Unix
/// `O_NOFOLLOW` refuses one; on Windows the link itself is opened (not
/// its target), which the caller's check then refuses as no file.
fn open_no_link(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}

/// Where a receiver stands.
enum ReceivePhase {
    /// ZRINIT said; waiting for ZFILE (or ZFIN).
    Init,
    /// Receiving a file: waiting for ZDATA at the position, its data, or
    /// ZEOF.
    File,
    /// ZFIN answered; waiting for the sender's "OO", of which `said` came.
    /// Before it comes the line end of its ZFIN, `skipped` so far.
    Closing { said: u8, skipped: u8 },
    /// A file offered and held while the user is asked
    /// ([`TransferQuestion`]), since then: the device is kept offering it
    /// (ZRINIT, to which `sz` says its ZFILE again).
    Asking { since: Instant },
}

pub(super) struct Receiver {
    folder: PathBuf,
    /// Whether a file cut short is kept, and gone on with next time: only
    /// when the user said so.
    resume: bool,
    decoder: Decoder,
    phase: ReceivePhase,
    current: Option<Incoming>,
    /// What the header of the subpackets now arriving said: whether they
    /// are wanted (ZDATA at the right position, ZFILE, ZSINIT).
    reading: Option<u8>,
    /// The ZFILE subpacket, once in.
    tries: u32,
    asking_since: Instant,
    /// What it may still take (#351).
    allowance: Allowance,
    /// Bytes written since the disk's room was last looked at.
    unchecked: u64,
    /// Whether a frame came damaged: the device sends, so the line may be
    /// what is wrong.
    came_damaged: bool,
    /// The file cut short passed the total, or could not be written (a
    /// full disk): its part file goes, resume or not.
    over_total: bool,
    /// The ZFILE subpacket of the file held while the user is asked.
    held: Vec<u8>,
    /// The file refused last, until the device offers another.
    refused: Option<Refused>,
}

/// A file refused ([`Receiver::refuse`]).
struct Refused {
    /// Its ZFILE subpacket.
    info: Vec<u8>,
    /// Whether the device offered it once more since our ZSKIP.
    again: bool,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.discard_unfinished();
    }
}

impl Receiver {
    pub(super) fn new(folder: PathBuf, resume: bool, limits: ReceiveLimits) -> Self {
        Self {
            folder,
            resume,
            decoder: Decoder::default(),
            phase: ReceivePhase::Init,
            current: None,
            reading: None,
            tries: 0,
            asking_since: Instant::now(),
            allowance: Allowance::new(limits),
            unchecked: 0,
            came_damaged: false,
            over_total: false,
            held: Vec::new(),
            refused: None,
        }
    }

    /// The limits as they stand.
    pub(super) fn limits(&self) -> ReceiveLimits {
        self.allowance.limits
    }

    #[cfg(any(test, fuzzing))]
    pub(super) fn held(&self) -> usize {
        self.decoder.held()
    }

    fn zrinit() -> Vec<u8> {
        hex_header(Header::flags(ZRINIT, CANFDX | CANOVIO | CANFC32))
    }

    pub(super) fn start(&mut self, transfer: &mut Transfer, now: Instant) {
        self.asking_since = now;
        self.ask(transfer, now);
    }

    fn ask(&mut self, transfer: &mut Transfer, now: Instant) {
        transfer.send(&Self::zrinit());
        transfer.deadline = (now + REQUEST_INTERVAL.min(transfer.timeouts.reply))
            .min(self.asking_since + transfer.timeouts.start);
    }

    pub(super) fn byte(&mut self, transfer: &mut Transfer, byte: u8, now: Instant) {
        if let ReceivePhase::Closing { said, skipped } = self.phase {
            match byte {
                b'O' if said == 1 => return transfer.end(TransferState::Done),
                b'O' => self.phase = ReceivePhase::Closing { said: 1, skipped },
                b'\r' | 0x8d | b'\n' | 0x8a | XON if said == 0 && skipped < 3 => {
                    self.phase = ReceivePhase::Closing {
                        said,
                        skipped: skipped + 1,
                    };
                }
                // Not the sender's goodbye: the terminal's, from here on.
                _ => {
                    if said == 1 {
                        transfer.leftover.push(b'O');
                    }
                    transfer.leftover.push(byte);
                    transfer.end(TransferState::Done);
                }
            }
            return;
        }
        match self.decoder.feed(byte) {
            Some(Event::Header(header)) => self.header(transfer, header, now),
            Some(Event::Data { data, end }) => self.data(transfer, &data, end, now),
            Some(Event::BadData) => {
                self.came_damaged = true;
                self.damaged(transfer, now);
            }
            Some(Event::Cancel) => transfer.end(TransferState::Cancelled { by_device: true }),
            Some(Event::BadHeader) => self.came_damaged = true,
            None => {}
        }
    }

    fn header(&mut self, transfer: &mut Transfer, header: Header, now: Instant) {
        self.reading = None;
        match header.kind {
            ZRQINIT => {
                if matches!(self.phase, ReceivePhase::Init) {
                    transfer.send(&Self::zrinit());
                }
            }
            ZSINIT | ZFILE => self.reading = Some(header.kind),
            ZDATA => {
                let Some(file) = &self.current else {
                    // Data for no file: the ZRPOS was not seen yet, or the
                    // device is confused; say what is wanted.
                    self.decoder.hunt();
                    return self.ask(transfer, now);
                };
                if header.position() == file.written {
                    self.reading = Some(ZDATA);
                    transfer.running();
                    transfer.deadline = now + transfer.timeouts.reply;
                } else {
                    // Not where the file stands: what is in flight is
                    // dropped until the device goes back.
                    self.decoder.hunt();
                    self.again(transfer, now);
                }
            }
            ZEOF => {
                let Some(file) = &self.current else {
                    // Our ZRINIT after the last file was lost.
                    if matches!(self.phase, ReceivePhase::Init) {
                        transfer.send(&Self::zrinit());
                    }
                    return;
                };
                // An end before what we have is one sent before our ZRPOS
                // arrived: the data comes again.
                if header.position() == file.written {
                    self.end_of_file(transfer, now);
                }
            }
            ZFIN => {
                if let Some(file) = &self.current {
                    let reason = format!("the device ended the transfer during {}", file.name);
                    return transfer.fail(reason);
                }
                if matches!(self.phase, ReceivePhase::Asking { .. }) {
                    // The device gave up on the file held: so is the question.
                    self.held = Vec::new();
                    transfer.status.question = None;
                    transfer.changed = true;
                }
                transfer.send(&hex_header(Header::at(ZFIN, 0)));
                self.phase = ReceivePhase::Closing {
                    said: 0,
                    skipped: 0,
                };
                transfer.deadline = now + OVER_AND_OUT.min(transfer.timeouts.reply);
            }
            ZCOMMAND => {
                self.decoder.hunt();
                transfer.fail("the device asked to run a command on this computer; refused");
            }
            ZFREECNT => transfer.send(&hex_header(Header::at(ZACK, 0))),
            ZCHALLENGE => {
                let mut answer = Header::at(ZACK, 0);
                answer.data = header.data;
                transfer.send(&hex_header(answer));
            }
            ZABORT | ZCAN | ZFERR => transfer.end(TransferState::Cancelled { by_device: true }),
            _ => {}
        }
    }

    fn data(&mut self, transfer: &mut Transfer, data: &[u8], end: u8, now: Instant) {
        match self.reading {
            Some(ZSINIT) => {
                // The sender's attention string: never used here.
                self.reading = None;
                transfer.send(&hex_header(Header::at(ZACK, 0)));
            }
            Some(ZFILE) => {
                self.reading = None;
                self.file(transfer, data, now);
            }
            Some(ZDATA) => self.file_data(transfer, data, end, now),
            _ => {}
        }
    }

    /// A file offered: refused if its name is not plain, otherwise opened
    /// (or gone on with) and asked for from where it stands.
    fn file(&mut self, transfer: &mut Transfer, info: &[u8], now: Instant) {
        if let Some(file) = &self.current {
            // The sender did not see our ZRPOS: said again.
            let position = file.written;
            transfer.send(&hex_header(Header::at(ZRPOS, position)));
            transfer.deadline = now + transfer.timeouts.reply;
            return;
        }
        if !matches!(self.phase, ReceivePhase::Init) {
            return;
        }
        if let Some(refused) = self.refused.as_mut().filter(|refused| refused.info == info) {
            // The file refused last, not another one: a ZRINIT of ours
            // crossed the offer, or our ZSKIP came damaged. Not answered at
            // once: where only the offer crossed, the device would take a
            // second ZSKIP for the next file. Where it goes on with neither,
            // the ZSKIP is said again.
            refused.again = true;
            transfer.deadline = transfer
                .deadline
                .min(now + REQUEST_INTERVAL.min(transfer.timeouts.reply));
            return;
        }
        self.refused = None;
        let counted = transfer.counted();
        if counted >= MAX_RECEIVE_FILES {
            return transfer.fail(format!(
                "the device sent more than {MAX_RECEIVE_FILES} files"
            ));
        }
        let name_end = info
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(info.len());
        let given = &info[..name_end];
        // `size mtime-octal mode-octal serial files-left bytes-left`, as
        // lrzsz writes it; a sender may stop after any of them.
        let rest = info.get(name_end + 1..).unwrap_or_default();
        fn number(from: &[u8], radix: u32, longest: usize) -> (Option<u64>, &[u8]) {
            let from = &from[from.iter().take_while(|byte| **byte == b' ').count()..];
            let digits = from
                .iter()
                .take_while(|byte| char::from(**byte).is_digit(radix))
                .count();
            let value = std::str::from_utf8(&from[..digits.min(longest)])
                .ok()
                .and_then(|digits| u64::from_str_radix(digits, radix).ok());
            (value, &from[digits..])
        }
        let (size, rest) = number(rest, 10, 20);
        let (modified, rest) = number(rest, 8, 22);
        let (_mode, rest) = number(rest, 8, 22);
        let (_serial, rest) = number(rest, 10, 20);
        let (files_left, rest) = number(rest, 10, 20);
        let (bytes_left, _) = number(rest, 10, 20);
        let modified = modified.unwrap_or(0);
        if let (Some(files), Some(bytes)) = (files_left, bytes_left) {
            // What it says it holds, counting what is through: shown, never
            // trusted (each file is checked as it comes).
            let announced = Announced {
                files: (counted as u64).saturating_add(files),
                bytes: transfer.status.bytes.saturating_add(bytes),
            };
            if transfer.status.announced != Some(announced) {
                transfer.status.announced = Some(announced);
                transfer.changed = true;
            }
        }
        if let Some(question) = self.allowance.too_many(counted) {
            return self.hold(transfer, info, question, now);
        }
        let name = match checked_name(given) {
            Ok(name) => name,
            Err(reason) => {
                return self.refuse(transfer, info, refused_name(given, reason), now);
            }
        };
        if size.is_some_and(|size| size > u64::from(u32::MAX)) {
            let reason = format!("{name}: larger than the 4 GiB ZMODEM can send");
            return self.refuse(transfer, info, reason, now);
        }
        if let Some(question) = self.allowance.too_large(&name, size) {
            return self.hold(transfer, info, question, now);
        }
        // Room for it on the disk beside the room kept free: what is still
        // to come of its stated size (less the part file it goes on with),
        // or some for a file of no stated size (a full disk fails it and
        // removes its part file).
        let coming = match size {
            Some(size) => size.saturating_sub(Incoming::resumable(
                &self.folder,
                &name,
                (size, modified),
                self.resume,
            )),
            None => self.allowance.unsized_room(),
        };
        if let Some(reason) = self.allowance.no_room(&self.folder, coming) {
            return self.refuse(transfer, info, format!("{name}: {reason}"), now);
        }
        let incoming = match Incoming::open(&self.folder, &name, (size, modified), self.resume) {
            Ok(incoming) => incoming,
            Err(error) => {
                return transfer.fail(format!(
                    "cannot write {name} in {}: {error}",
                    self.folder.display()
                ))
            }
        };
        transfer.running();
        transfer.now_at(Some(name), size, incoming.written);
        transfer.changed = true;
        let position = incoming.written;
        self.current = Some(incoming);
        self.phase = ReceivePhase::File;
        self.tries = 0;
        transfer.send(&hex_header(Header::at(ZRPOS, position)));
        transfer.deadline = now + transfer.timeouts.reply;
    }

    fn file_data(&mut self, transfer: &mut Transfer, data: &[u8], end: u8, now: Instant) {
        let Some(file) = &mut self.current else {
            return;
        };
        if let Err(reason) = self.allowance.take(data.len() as u64, &file.name) {
            // Past the total: the transfer ends, and what it wrote of the
            // file goes, resume or not.
            self.over_total = true;
            return transfer.fail(reason);
        }
        // Nor into the room kept free as it grows.
        self.unchecked += data.len() as u64;
        if self.unchecked >= ROOM_CHECK {
            self.unchecked = 0;
            if let Some(reason) = self.allowance.no_room(&self.folder, 0) {
                self.over_total = true;
                return transfer.fail(format!("{}: {reason}; it is not kept", file.name));
            }
        }
        if let Err(reason) = file.write(data) {
            // The disk full, say: what it holds of the file is no use to
            // keep.
            self.over_total = true;
            return transfer.fail(reason);
        }
        self.tries = 0;
        transfer.status.blocks += 1;
        transfer.status.file_bytes = file.written;
        transfer.status.bytes += data.len() as u64;
        transfer.changed = true;
        let position = file.written;
        match end {
            ZCRCQ | ZCRCW => transfer.send(&hex_header(Header::at(ZACK, position))),
            _ => {}
        }
        if end == ZCRCE || end == ZCRCW {
            self.reading = None;
        }
        transfer.deadline = now + transfer.timeouts.reply;
    }

    fn end_of_file(&mut self, transfer: &mut Transfer, now: Instant) {
        let Some(file) = self.current.take() else {
            return;
        };
        if let Some(size) = file.size.filter(|size| file.written < *size) {
            // Short of the size it said: never saved as if whole. Kept as
            // its part file to go on with when the user said so, else
            // removed; the batch goes on.
            let (name, written) = (file.name.clone(), file.written);
            let what = match self.set_aside(file) {
                Some(kept) => {
                    transfer.status.kept.push(kept);
                    "kept as a part file to go on with"
                }
                None => "not kept",
            };
            transfer.skip(format!(
                "{name}: shorter than the device said ({written} of {size} bytes); {what}"
            ));
            transfer.now_at(None, None, 0);
            self.phase = ReceivePhase::Init;
            self.asking_since = now;
            return self.ask(transfer, now);
        }
        match file.finish(&self.folder) {
            Ok(path) => {
                transfer.status.saved.push(path);
                transfer.status.files_done += 1;
                transfer.now_at(None, None, 0);
                transfer.changed = true;
            }
            Err(reason) => return transfer.fail(reason),
        }
        self.phase = ReceivePhase::Init;
        self.asking_since = now;
        self.ask(transfer, now);
    }

    /// A damaged subpacket: the file is asked for again from where it
    /// stands; what is in flight meanwhile is dropped.
    fn damaged(&mut self, transfer: &mut Transfer, now: Instant) {
        match self.reading.take() {
            Some(ZDATA) => self.again(transfer, now),
            Some(ZFILE) => transfer.send(&hex_header(Header::at(ZNAK, 0))),
            _ => {}
        }
    }

    fn again(&mut self, transfer: &mut Transfer, now: Instant) {
        self.tries += 1;
        transfer.retried();
        if self.tries > transfer.timeouts.retries {
            return transfer.fail_on_line("too many damaged frames; is the line clean?");
        }
        let position = self.current.as_ref().map_or(0, |file| file.written);
        transfer.send(&hex_header(Header::at(ZRPOS, position)));
        transfer.deadline = now + transfer.timeouts.reply;
    }

    pub(super) fn timed_out(&mut self, transfer: &mut Transfer, now: Instant) {
        match self.phase {
            ReceivePhase::Closing { .. } => transfer.end(TransferState::Done),
            ReceivePhase::Asking { since } => {
                if now >= since + transfer.timeouts.start {
                    transfer.fail(no_answer(transfer));
                } else {
                    self.keep_offering(transfer, since, now);
                }
            }
            ReceivePhase::Init => {
                if now >= self.asking_since + transfer.timeouts.start {
                    let what = if transfer.status.files_done > 0 {
                        "the device did not send the next file, nor end the batch"
                    } else {
                        "the device did not start sending"
                    };
                    let reason = format!(
                        "{what} within {}; start its sz first",
                        seconds(transfer.timeouts.start)
                    );
                    if self.came_damaged {
                        transfer.fail_on_line(reason);
                    } else {
                        transfer.fail(reason);
                    }
                } else if self.refused.as_ref().is_some_and(|refused| refused.again) {
                    // Offered again and nothing else since: our ZSKIP was
                    // lost.
                    if let Some(refused) = &mut self.refused {
                        refused.again = false;
                    }
                    transfer.send(&hex_header(Header::at(ZSKIP, 0)));
                    transfer.deadline = (now + REQUEST_INTERVAL.min(transfer.timeouts.reply))
                        .min(self.asking_since + transfer.timeouts.start);
                } else {
                    self.ask(transfer, now);
                }
            }
            ReceivePhase::File => {
                self.tries += 1;
                transfer.retried();
                if self.tries > transfer.timeouts.retries {
                    return transfer.fail_on_line("the device stopped sending");
                }
                self.decoder.hunt();
                self.reading = None;
                let position = self.current.as_ref().map_or(0, |file| file.written);
                transfer.send(&hex_header(Header::at(ZRPOS, position)));
                transfer.deadline = now + transfer.timeouts.reply;
            }
        }
    }

    /// A file cut short: kept to go on with if the user said so (and it
    /// holds anything), otherwise removed.
    pub(super) fn discard_unfinished(&mut self) -> Option<PathBuf> {
        let file = self.current.take()?;
        self.set_aside(file)
    }

    /// Closes a file not finished: its part file kept to go on with if the
    /// user said so, it holds anything and did not pass the total;
    /// otherwise removed.
    fn set_aside(&self, file: Incoming) -> Option<PathBuf> {
        let Incoming {
            part,
            file,
            written,
            ..
        } = file;
        let _ = file.sync_all();
        drop(file);
        if self.resume && written > 0 && !self.over_total {
            Some(part)
        } else {
            let _ = fs::remove_file(&part);
            None
        }
    }

    /// A file refused before it is made (its name, its size, no room for
    /// it; `info` is its ZFILE subpacket): counted as skipped, and the
    /// device told to go on to the next.
    fn refuse(&mut self, transfer: &mut Transfer, info: &[u8], reason: String, now: Instant) {
        self.refused = Some(Refused {
            info: info.to_vec(),
            again: false,
        });
        transfer.skip(reason);
        transfer.send(&hex_header(Header::at(ZSKIP, 0)));
        self.asking_since = now;
        transfer.deadline = now + transfer.timeouts.reply;
    }

    /// Holds the file offered (`info`, its ZFILE subpacket) and asks the
    /// user `question` (#351).
    fn hold(
        &mut self,
        transfer: &mut Transfer,
        info: &[u8],
        question: TransferQuestion,
        now: Instant,
    ) {
        self.held = info.to_vec();
        self.phase = ReceivePhase::Asking { since: now };
        transfer.ask(question);
        transfer.deadline = now + REQUEST_INTERVAL.min(transfer.timeouts.reply);
    }

    /// While asking: ZRINIT again, to which `sz` offers its file again (it
    /// gives up after ten seconds of silence).
    fn keep_offering(&mut self, transfer: &mut Transfer, since: Instant, now: Instant) {
        transfer.send(&Self::zrinit());
        transfer.deadline = (now + REQUEST_INTERVAL.min(transfer.timeouts.reply))
            .min(since + transfer.timeouts.start);
    }

    /// The user's answer to the question asked (#351), if it names it.
    pub(super) fn answer(
        &mut self,
        transfer: &mut Transfer,
        id: QuestionId,
        yes: bool,
        now: Instant,
    ) {
        if !matches!(self.phase, ReceivePhase::Asking { .. }) {
            return;
        }
        let Some(question) = transfer.answered(id) else {
            return;
        };
        let info = std::mem::take(&mut self.held);
        self.phase = ReceivePhase::Init;
        self.asking_since = now;
        match (question, yes) {
            (question, true) => {
                self.allowance.allow_more(&question);
                transfer.status.limits = Some(self.allowance.limits);
                self.file(transfer, &info, now);
            }
            (TransferQuestion::MoreFiles { .. }, false) => transfer.stop(),
            (TransferQuestion::Larger { file, size, .. }, false) => {
                let reason = match size {
                    Some(size) => format!("{file}: {size} bytes, more than you agreed to take"),
                    None => format!("{file}: of no stated size, past what you agreed to take"),
                };
                self.refuse(transfer, &info, reason, now);
            }
        }
    }
}

/// A name the device gave, if it is a plain file name: it must stay in the
/// chosen folder and be a name every system takes as it is, by the one
/// rule for a name a device gives ([`crate::names::plain_file_name`], the
/// TFTP server's and the Files tab's too, #351), no longer than
/// [`MAX_NAME`] bytes, UTF-8, not one Windows acts on by itself
/// ([`crate::downloaded::acts_by_itself`]) and not one of this receive's own
/// part files (`.<name>.<key>.part`, which a resume would go on with).
pub(super) fn checked_name(given: &[u8]) -> Result<String, &'static str> {
    if given.is_empty() {
        return Err("no name");
    }
    if given.len() > MAX_NAME {
        return Err("a name too long");
    }
    let Ok(name) = std::str::from_utf8(given) else {
        return Err("a name that is not UTF-8");
    };
    crate::names::plain_file_name(name)?;
    crate::downloaded::acts_by_itself(name)?;
    if name.starts_with('.') && name.to_ascii_lowercase().ends_with(".part") {
        return Err("a name this app keeps for a file cut short");
    }
    if name.starts_with('.') {
        // Shells and other programs read hidden files by themselves: the
        // device must not choose what they find.
        return Ok(format!("_{name}"));
    }
    Ok(name.to_string())
}

/// How a receive lists a file it refused for its name (`given`, as the
/// device sent it): the name escaped and cut to 80 characters, so what
/// hides in it shows, then why (`"cfg\u{202e}nib.exe": a character that
/// shows as nothing or turns the text around`). ZMODEM's and YMODEM's.
pub(super) fn refused_name(given: &[u8], reason: &str) -> String {
    let shown: String = String::from_utf8_lossy(given)
        .chars()
        .take(80)
        .flat_map(char::escape_default)
        .collect();
    format!("\"{shown}\": {reason}")
}

#[cfg(test)]
mod tests {
    use rand::{Rng, RngExt};

    use super::super::{ModemProtocol, Side};
    use super::super::{TransferAction, TransferRequest, TransferTimeouts};
    use super::*;

    #[test]
    fn crc32_is_the_ieee_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_hex_header_is_the_one_lrzsz_writes() {
        // `rz`'s ZRINIT with CANFDX, CANOVIO and CANFC32, as lrzsz sends it.
        let header = hex_header(Header::flags(ZRINIT, CANFDX | CANOVIO | CANFC32));
        assert_eq!(&header[..4], b"**\x18B");
        assert_eq!(&header[4..18], b"0100000023be50");
        assert_eq!(
            &hex_header(Header::at(ZRQINIT, 0))[4..18],
            b"00000000000000"
        );
    }

    fn decode(bytes: &[u8]) -> Vec<Event> {
        let mut decoder = Decoder::default();
        bytes
            .iter()
            .filter_map(|&byte| decoder.feed(byte))
            .collect()
    }

    #[test]
    fn frames_read_back_as_written() {
        for crc in [Crc::Sixteen, Crc::ThirtyTwo] {
            for controls in [false, true] {
                let mut escaper = Escaper { controls, last: 0 };
                let data: Vec<u8> = (0..=255u8).chain(0..=255u8).collect();
                let mut bytes = binary_header(Header::at(ZDATA, 70_000), crc, &mut escaper);
                bytes.extend(subpacket(&data, ZCRCG, crc, &mut escaper));
                bytes.extend(subpacket(b"", ZCRCE, crc, &mut escaper));
                // Nothing a line or a terminal server would act on.
                let body = &bytes[3..];
                assert!(!body.contains(&XON) && !body.contains(&XOFF) && !body.contains(&0x10));
                bytes.extend(hex_header(Header::at(ZEOF, 512)));
                assert_eq!(
                    decode(&bytes),
                    vec![
                        Event::Header(Header::at(ZDATA, 70_000)),
                        Event::Data { data, end: ZCRCG },
                        Event::Data {
                            data: Vec::new(),
                            end: ZCRCE
                        },
                        Event::Header(Header::at(ZEOF, 512)),
                    ],
                    "{crc:?} {controls}"
                );
            }
        }
    }

    #[test]
    fn damage_is_noticed() {
        let mut escaper = Escaper::default();
        let mut bytes = binary_header(Header::at(ZDATA, 0), Crc::ThirtyTwo, &mut escaper);
        bytes.extend(subpacket(b"hello", ZCRCW, Crc::ThirtyTwo, &mut escaper));
        let at = bytes.len() - 7;
        bytes[at] ^= 0x01;
        let events = decode(&bytes);
        assert_eq!(events[0], Event::Header(Header::at(ZDATA, 0)));
        assert_eq!(events[1], Event::BadData);
        let mut header = hex_header(Header::at(ZRPOS, 9));
        header[6] = b'f';
        assert_eq!(decode(&header), vec![Event::BadHeader]);
    }

    #[test]
    fn five_cans_cancel_and_four_do_not() {
        assert_eq!(decode(&[ZDLE; 4]), Vec::new());
        assert_eq!(decode(&[ZDLE; 5]), vec![Event::Cancel]);
        let mut escaper = Escaper::default();
        let mut bytes = binary_header(Header::at(ZDATA, 0), Crc::Sixteen, &mut escaper);
        bytes.extend_from_slice(b"abc");
        bytes.extend_from_slice(&[ZDLE; 8]);
        assert_eq!(decode(&bytes).last(), Some(&Event::Cancel));
    }

    #[test]
    fn a_subpacket_too_long_is_dropped_not_kept() {
        let mut escaper = Escaper::default();
        let mut bytes = binary_header(Header::at(ZDATA, 0), Crc::Sixteen, &mut escaper);
        bytes.extend(std::iter::repeat_n(b'x', MAX_SUBPACKET * 4));
        let mut decoder = Decoder::default();
        let mut events = Vec::new();
        for byte in bytes {
            events.extend(decoder.feed(byte));
            assert!(decoder.held() <= MAX_SUBPACKET + 64);
        }
        assert!(events.contains(&Event::BadData));
    }

    #[test]
    fn offers_need_a_whole_header_with_its_crc() {
        let now = Instant::now();
        let mut watch = OfferWatch::default();
        let mut sz = b"rz\r".to_vec();
        sz.extend(hex_header(Header::at(ZRQINIT, 0)));
        // A byte at a time, as a slow line gives it.
        let mut found = None;
        for byte in &sz {
            found = found.or(watch.output(&[*byte], now));
        }
        assert_eq!(found, Some(TransferDirection::Receive));
        // Not again straight away: `sz` and `rz` repeat themselves.
        assert_eq!(watch.output(&sz, now + Duration::from_secs(5)), None);
        let rz = hex_header(Header::flags(ZRINIT, CANFDX | CANOVIO | CANFC32));
        // Nor the other way while the first is open.
        assert_eq!(watch.output(&rz, now + Duration::from_secs(6)), None);
        assert!(watch.refused(now + Duration::from_secs(7)));
        assert!(!watch.refused(now + Duration::from_secs(7)));
        // A refusal holds offers back too, whichever way.
        assert_eq!(watch.output(&rz, now + Duration::from_secs(20)), None);
        assert_eq!(
            watch.output(&rz, now + Duration::from_secs(40)),
            Some(TransferDirection::Send)
        );
        // Taken up: the next is offered at once.
        watch.started();
        assert_eq!(
            watch.output(&sz, now + Duration::from_secs(41)),
            Some(TransferDirection::Receive)
        );

        let mut watch = OfferWatch::default();
        let mut cut = rz.clone();
        cut.truncate(15);
        assert_eq!(watch.output(&cut, now), None);
        let mut damaged = rz.clone();
        damaged[10] = b'7';
        assert_eq!(watch.output(&damaged, now), None);
        assert_eq!(watch.output(b"**\x18B0100000023be5", now), None);
        assert_eq!(watch.output(b"**B0100000023be50\r\n", now), None);
        // Other headers are no offer.
        assert_eq!(watch.output(&hex_header(Header::at(ZRPOS, 0)), now), None);
    }

    /// Refusing sends the device a cancel only while its `sz` or `rz` still
    /// runs: not once it printed its prompt again, nor once it went quiet.
    #[test]
    fn an_offer_closes_when_the_device_is_done_with_zmodem() {
        let now = Instant::now();
        let sz = hex_header(Header::at(ZRQINIT, 0));
        let mut watch = OfferWatch::default();
        assert!(watch.output(&sz, now).is_some());
        // Its repeats keep it open, past the time it would close alone.
        assert_eq!(watch.output(&sz, now + Duration::from_secs(10)), None);
        assert_eq!(watch.output(&sz, now + Duration::from_secs(20)), None);
        assert!(watch.refused(now + Duration::from_secs(30)));

        let mut watch = OfferWatch::default();
        assert!(watch.output(&sz, now).is_some());
        assert!(!watch.take_closed());
        watch.output(b"\r\nuser@device:~$ ", now + Duration::from_secs(1));
        // Closed: the window is told once.
        assert!(watch.take_closed());
        assert!(!watch.take_closed());
        assert_eq!(watch.deadline(), None);
        assert!(!watch.refused(now + Duration::from_secs(2)));

        let mut watch = OfferWatch::default();
        assert!(watch.output(&sz, now).is_some());
        assert_eq!(watch.deadline(), Some(now + OFFER_LIVE));
        watch.tick(now + OFFER_LIVE - Duration::from_secs(1));
        assert!(!watch.take_closed());
        watch.tick(now + OFFER_LIVE);
        assert!(watch.take_closed());
        assert!(!watch.refused(now + OFFER_LIVE));
    }

    /// Random output, with now and then most of an announcement, is never
    /// offered. What follows the part of an announcement is a byte that
    /// cannot go on with it: random bytes there now and then were its last
    /// two digits (`00` after a ZRQINIT's twelve, `51` after a ZRINIT's
    /// `0100000000aa`), a whole announcement rightly offered (#394). The
    /// seed is in the message, to replay a failure.
    #[test]
    fn random_output_makes_no_offer() {
        use rand::SeedableRng;
        let seed: u64 = rand::random();
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
        let mut watch = OfferWatch::default();
        let now = Instant::now();
        for round in 0..2000 {
            let length = rng.random_range(0..4096);
            let mut bytes: Vec<u8> = (0..length).map(|_| rng.random()).collect();
            // Now and then most of an announcement, never all of it.
            if rng.random_bool(0.3) {
                let header = hex_header(Header::at(rng.random_range(0..2), 0));
                let keep = rng.random_range(0..17);
                let at = rng.random_range(0..=bytes.len());
                let part = header[..keep].iter().copied().chain(*b"\r");
                bytes.splice(at..at, part);
            }
            assert_eq!(
                watch.output(&bytes, now),
                None,
                "seed {seed}, round {round}"
            );
        }
    }

    #[test]
    fn names_that_leave_the_folder_or_alias_a_device_are_refused() {
        for name in [
            &b""[..],
            b".",
            b"..",
            b"../x",
            b"/etc/passwd",
            b"C:\\boot.ini",
            b"C:x",
            b"a\\b",
            b"file.txt:stream",
            b"NUL",
            b"nul.txt",
            b"COM1",
            b"lpt9.log",
            b"CON .txt",
            b"trailing.",
            b"trailing ",
            b"tab\there",
            b"q?",
            b"\xff\xfe",
        ] {
            assert!(
                checked_name(name).is_err(),
                "{:?}",
                String::from_utf8_lossy(name)
            );
        }
        assert!(checked_name(&[b'a'; 256]).is_err());
        // Too long for its part file beside it: skipped, not failed.
        assert!(checked_name(&[b'a'; MAX_NAME + 1]).is_err());
        assert!(checked_name(&[b'a'; MAX_NAME]).is_ok());
        // Shown as another name: `report\u{202E}fdp.exe` reads
        // `reportexe.pdf`.
        for name in [
            "report\u{202E}fdp.exe",
            "a\u{200B}b.txt",
            "\u{FEFF}bom.txt",
            "iso\u{2066}late.txt",
            "line\u{2028}break.txt",
            "tag\u{E0041}.txt",
            // Blank fillers and variation selectors, as the TFTP server
            // refuses them (#351).
            "\u{3164}",
            "\u{2800}.txt",
            "a\u{115F}\u{1160}.txt",
            "\u{FFA0}",
            "emoji\u{FE0F}.txt",
            "\u{0600}a.txt",
            // This receive's own part files.
            ".image.bin.0123abcd.part",
            ".x.PART",
        ] {
            assert!(checked_name(name.as_bytes()).is_err(), "{name:?}");
        }
        for name in [
            &b"ios.bin"[..],
            b"COM10.bin",
            b"console.log",
            b"r\xc3\xa9sum\xc3\xa9.txt",
        ] {
            assert!(
                checked_name(name).is_ok(),
                "{:?}",
                String::from_utf8_lossy(name)
            );
        }
        assert_eq!(checked_name(b".profile").unwrap(), "_.profile");
    }

    /// As XMODEM's and YMODEM's: a file of no stated size stops growing once
    /// the room to keep free is gone, and is not kept.
    #[test]
    fn a_growing_file_stops_once_the_room_to_keep_free_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let mut transfer = transfer(TransferAction::Receive(folder.path().to_owned()), true);
        let now = Instant::now();
        let crc = Crc::Sixteen;
        let mut escaper = Escaper {
            controls: false,
            last: 0,
        };
        let mut offer = binary_header(Header::flags(ZFILE, ZCBIN), crc, &mut escaper);
        offer.extend(subpacket(b"image.bin\0", ZCRCW, crc, &mut escaper));
        transfer.received(&offer, now);
        transfer.received(&binary_header(Header::at(ZDATA, 0), crc, &mut escaper), now);
        transfer.received(&subpacket(&[7; 1024], ZCRCG, crc, &mut escaper), now);
        assert_eq!(transfer.status.bytes, 1024);
        let Side::ZmodemReceive(receiver) = &mut transfer.side else {
            panic!("a receive");
        };
        receiver.allowance.limits.keep_free = u64::MAX;
        let mut blocks = 1;
        while !transfer.ended() {
            blocks += 1;
            assert!(blocks <= ROOM_CHECK / 1024, "it was not looked at again");
            transfer.received(&subpacket(&[7; 1024], ZCRCG, crc, &mut escaper), now);
            let _ = transfer.take_output();
        }
        let TransferState::Failed { reason } = &transfer.status.state else {
            panic!("{:?}", transfer.status.state);
        };
        assert!(reason.contains("not enough free space"), "{reason}");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    fn transfer(action: TransferAction, resume: bool) -> Transfer {
        let mut transfer = Transfer::new(TransferRequest {
            protocol: ModemProtocol::Zmodem,
            action,
            timeouts: TransferTimeouts {
                start: Duration::from_secs(5),
                reply: Duration::from_millis(200),
                retries: 3,
            },
            resume,
            limits: super::ReceiveLimits::default(),
        })
        .unwrap();
        transfer.start(Instant::now());
        transfer
    }

    /// A device that answers every window with ZRPOS(0) and ZACK of the
    /// window, in one long burst: the transfer never queues much more than
    /// [`OUTPUT_ROOM`] before it is written, keeps no more than the burst,
    /// and gives up, as the same data is asked for again and again.
    #[test]
    fn a_device_asking_without_end_cannot_make_the_output_grow() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("image.bin");
        fs::write(&source, vec![7; 70_000]).unwrap();
        let mut transfer = transfer(TransferAction::Send(vec![source]), false);
        let now = Instant::now();
        let mut burst = hex_header(Header::flags(ZRINIT, CANFDX | CANOVIO | CANFC32));
        for _ in 0..5000 {
            burst.extend(hex_header(Header::at(ZRPOS, 0)));
            burst.extend(hex_header(Header::at(ZACK, 8192)));
        }
        transfer.received(&burst, now);
        let mut most = 0;
        let mut rounds = 0;
        loop {
            let output = transfer.take_output();
            most = most.max(output.len());
            if transfer.ended() || transfer.wants_input() {
                break;
            }
            rounds += 1;
            assert!(rounds < 1000, "never stops");
            // Written: it reads on.
            transfer.read_on(now);
        }
        assert!(
            most <= super::super::OUTPUT_ROOM + 3 * WINDOW,
            "{most} bytes queued at once"
        );
        assert!(
            matches!(transfer.status.state, TransferState::Failed { .. }),
            "{:?}",
            transfer.status.state
        );
    }

    /// Random bytes, and frames with random fields, damaged at random:
    /// neither side panics, writes outside its folder, or holds more than
    /// a subpacket.
    #[test]
    fn hostile_bytes_never_panic_and_hold_little() {
        let mut rng = rand::rng();
        for round in 0..300 {
            let folder = tempfile::tempdir().unwrap();
            let inbox = folder.path().join("inbox");
            fs::create_dir(&inbox).unwrap();
            let source = folder.path().join("source.bin");
            fs::write(&source, vec![0x18; 3000]).unwrap();
            let mut transfer = if round % 2 == 0 {
                transfer(TransferAction::Receive(inbox.clone()), round % 4 == 0)
            } else {
                transfer(TransferAction::Send(vec![source]), false)
            };
            let mut now = Instant::now();
            for _ in 0..200 {
                let bytes = hostile_chunk(&mut rng);
                transfer.received(&bytes, now);
                let _ = transfer.take_output();
                let _ = transfer.take_status(now);
                let _ = transfer.take_leftover();
                if rng.random_bool(0.1) {
                    now += Duration::from_millis(rng.random_range(0..400));
                    transfer.tick(now);
                }
                assert!(transfer.held() <= 2 * MAX_SUBPACKET + 1024);
                if transfer.ended() {
                    break;
                }
            }
            transfer.cancel();
            drop(transfer);
            // Nothing beside the inbox but what the test put there.
            let mut beside: Vec<_> = fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            beside.sort();
            assert_eq!(beside, ["inbox", "source.bin"]);
        }
    }

    fn hostile_chunk(rng: &mut impl Rng) -> Vec<u8> {
        let crc = if rng.random_bool(0.5) {
            Crc::Sixteen
        } else {
            Crc::ThirtyTwo
        };
        let mut escaper = Escaper {
            controls: rng.random_bool(0.2),
            last: 0,
        };
        let header = Header {
            kind: rng.random_range(0..20),
            data: rng.random(),
        };
        let mut bytes = match rng.random_range(0..6) {
            0 => (0..rng.random_range(0..2000))
                .map(|_| rng.random())
                .collect(),
            1 => hex_header(header),
            2 => binary_header(header, crc, &mut escaper),
            3 => {
                let mut info: Vec<u8> = match rng.random_range(0..5) {
                    0 => b"../../escape.txt".to_vec(),
                    1 => b"C:\\Windows\\x".to_vec(),
                    2 => b"NUL".to_vec(),
                    3 => b"ok.bin".to_vec(),
                    _ => (0..rng.random_range(0..300))
                        .map(|_| rng.random())
                        .collect(),
                };
                info.push(0);
                info.extend_from_slice(b"18446744073709551615 0 0");
                let mut bytes = binary_header(Header::flags(ZFILE, ZCBIN), crc, &mut escaper);
                bytes.extend(subpacket(&info, ZCRCW, crc, &mut escaper));
                bytes
            }
            4 => {
                let data: Vec<u8> = (0..rng.random_range(0..3000))
                    .map(|_| rng.random())
                    .collect();
                let ends = [ZCRCE, ZCRCG, ZCRCQ, ZCRCW];
                subpacket(&data, ends[rng.random_range(0..4)], crc, &mut escaper)
            }
            _ => vec![ZDLE; rng.random_range(0..7)],
        };
        // Damage: a flipped byte, or a piece cut off.
        if !bytes.is_empty() && rng.random_bool(0.3) {
            let at = rng.random_range(0..bytes.len());
            bytes[at] ^= 1 << rng.random_range(0..8);
        }
        if !bytes.is_empty() && rng.random_bool(0.2) {
            bytes.truncate(rng.random_range(0..bytes.len()));
        }
        bytes
    }
}
