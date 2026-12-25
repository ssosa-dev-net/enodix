//! A device that speaks ZMODEM, for the transfer tests (`zmodem_transfer.rs`,
//! `zmodem_ssh.rs`): the far end of a line, as `sz` and `rz` (lrzsz) on a
//! Linux-based device would be.
//!
//! It is written apart from the core's engine, from Chuck Forsberg's
//! description of the protocol, so a mistake in one is not repeated in the
//! other. It runs on a blocking thread ([`ZmodemDevice::spawn`]) over any
//! byte stream with read timeouts (a virtual serial line, or a socket the
//! test SSH server relays a shell channel to), and can misbehave on purpose
//! ([`ZFaults`]).

use std::collections::VecDeque;
use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use super::modem::crc16;

pub const ZPAD: u8 = b'*';
pub const ZDLE: u8 = 0x18;
pub const ZRQINIT: u8 = 0;
pub const ZRINIT: u8 = 1;
pub const ZACK: u8 = 3;
pub const ZFILE: u8 = 4;
pub const ZSKIP: u8 = 5;
pub const ZNAK: u8 = 6;
pub const ZFIN: u8 = 8;
pub const ZRPOS: u8 = 9;
pub const ZDATA: u8 = 10;
pub const ZEOF: u8 = 11;
pub const ZCOMMAND: u8 = 18;
pub const ZCRCE: u8 = b'h';
pub const ZCRCG: u8 = b'i';
pub const ZCRCQ: u8 = b'j';
pub const ZCRCW: u8 = b'k';
const CANFDX: u8 = 0x01;
const CANOVIO: u8 = 0x02;
const CANFC32: u8 = 0x20;

/// How long the device waits for the session at any one step.
const PATIENCE: Duration = Duration::from_secs(10);

/// A hex header, as `sz` and `rz` write theirs.
pub fn hex_header(kind: u8, data: [u8; 4]) -> Vec<u8> {
    let mut body = vec![kind];
    body.extend_from_slice(&data);
    let crc = crc16(&body);
    body.extend_from_slice(&crc.to_be_bytes());
    let mut out = b"**\x18B".to_vec();
    for byte in body {
        out.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    out.extend_from_slice(b"\r\n\x11");
    out
}

/// The part file a receive writes for a file the sender states as `size`
/// bytes, changed at `modified` (seconds; this device states 0):
/// `.<name>.<key>.part`, the key the CRC-32 of `size mtime-octal`.
pub fn part_file(name: &str, size: u64, modified: u64) -> String {
    let key = crc32(format!("{size} {modified:o}").as_bytes());
    format!(".{name}.{key:08x}.part")
}

/// CRC-32 (IEEE), bit by bit.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// How the device misbehaves.
#[derive(Debug, Clone, Default)]
pub struct ZFaults {
    /// Sending: the first time data subpacket `n` (from 1, across the
    /// transfer) goes out, one of its bytes is flipped.
    pub damage_subpacket: Option<u64>,
    /// Sending: the first time subpacket `n` goes out, it is sent with
    /// this many bytes of junk before its end (longer than any subpacket).
    pub oversize_subpacket: Option<(u64, usize)>,
    /// Sending: this many random bytes (never a CAN) before the file's
    /// first ZDATA.
    pub garbage_before_data: usize,
    /// Sends ten CANs once this many data subpackets went (or came).
    pub cancel_after: Option<u64>,
    /// Stops answering and sending after this many data subpackets.
    pub silent_after: Option<u64>,
    /// Sending: headers and data with CRC-16 only, whatever the session
    /// can take. Receiving: says it cannot take CRC-32.
    pub crc16_only: bool,
    /// Sending: ZFILE and the data right after ZRQINIT, without waiting to
    /// be asked: a device trying to write a file unasked.
    pub unasked: bool,
    /// Sending: ZCOMMAND instead of a file, asking the session to run it.
    pub command: Option<String>,
    /// Receiving: answers ZFILE with ZRPOS at this position (it has the
    /// start of the file: `rz` resuming).
    pub resume_at: Option<u64>,
    /// Receiving: answers ZFILE with ZSKIP.
    pub skip: bool,
    /// Receiving: once this many subpackets came, asks for the data again
    /// from where it stands (ZRPOS), as after a damaged one.
    pub ask_again_after: Option<u64>,
    /// Receiving: a buffer this large in ZRINIT (0: no limit).
    pub buffer: u16,
    /// Sending: each ZFILE states this many bytes more than the file has,
    /// and ZEOF comes where the data ends: a file cut short at the source.
    pub overstate: u64,
    /// Sending: ZFILE states no size (nor anything after the name).
    pub no_size: bool,
    /// Sending: each time the session answers a ZFILE with ZRINIT (it has
    /// not taken it: it asks the user), offers another file
    /// (`intruder.bin`) and sends data for it unasked, then its ZFILE again.
    pub intrude_while_held: bool,
    /// Sending: offers the file of this name twice in a row, as when
    /// a second ZRINIT crosses its ZFILE.
    pub offer_twice: Option<String>,
    /// Sending: takes the first ZSKIP for damaged, and offers the file again
    /// at once.
    pub lose_a_skip: bool,
}

/// What the device does.
#[derive(Debug, Clone)]
pub enum ZRole {
    /// `sz`: sends these files (name, data).
    Send(Vec<(String, Vec<u8>)>),
    /// `rz`: receives a batch.
    Receive,
    /// A hostile `rz`: announces itself, then sends this many pairs of
    /// ZRPOS(0) and ZACK(8192) in one go, each asking for a window of data
    /// again, while it counts what the session sends it
    /// ([`ZSeen::received`]).
    Flood(usize),
}

/// How the device's side ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZEnded {
    /// The batch went through (receiving: the files, by the names given).
    Done(Vec<(String, Vec<u8>)>),
    /// The session cancelled (a run of CANs).
    CancelledBySession,
    /// The device cancelled ([`ZFaults::cancel_after`]).
    Cancelled,
    /// The device fell silent ([`ZFaults::silent_after`]).
    Silent,
    /// The device waited for the session in vain: what it waited for.
    GaveUp(String),
}

/// What the device saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZSeen {
    pub ended: ZEnded,
    /// Data subpackets sent or taken.
    pub subpackets: u64,
    /// Whether the session's frames carried CRC-32.
    pub crc32: bool,
    /// The headers the session sent, by type, in order.
    pub headers: Vec<u8>,
    /// The ZFILE info subpackets, as sent or received.
    pub files: Vec<Vec<u8>>,
    /// The positions the session asked for with ZRPOS (sending), or the
    /// ZDATA positions it sent (receiving).
    pub positions: Vec<u64>,
    /// What came after the device's side ended, for a short while.
    pub after: Vec<u8>,
    /// [`ZRole::Flood`]: all the session sent it.
    pub received: usize,
}

/// One decoded unit of a frame.
enum Unit {
    Byte(u8),
    End(u8),
}

enum Fault {
    Timeout,
    Cancelled,
}

pub struct ZmodemDevice {
    line: TcpStream,
    pending: VecDeque<u8>,
    faults: ZFaults,
    subpackets: u64,
    crc32: bool,
    headers: Vec<u8>,
    files: Vec<Vec<u8>>,
    positions: Vec<u64>,
    damaged: bool,
    oversized: bool,
}

impl ZmodemDevice {
    /// Plays `role` on `line` on a thread of its own; the handle gives what
    /// it saw.
    pub fn spawn(line: TcpStream, role: ZRole, faults: ZFaults) -> std::thread::JoinHandle<ZSeen> {
        std::thread::spawn(move || {
            let mut device = ZmodemDevice {
                line,
                pending: VecDeque::new(),
                faults,
                subpackets: 0,
                crc32: false,
                headers: Vec::new(),
                files: Vec::new(),
                positions: Vec::new(),
                damaged: false,
                oversized: false,
            };
            let mut received = 0;
            let ended = match role {
                ZRole::Send(files) => device.send(&files),
                ZRole::Receive => device.receive(),
                ZRole::Flood(pairs) => {
                    received = device.flood(pairs);
                    ZEnded::GaveUp("nothing: it only floods".into())
                }
            };
            let after = if ended == ZEnded::Silent {
                Vec::new()
            } else {
                device.drain(Duration::from_millis(300))
            };
            ZSeen {
                ended,
                subpackets: device.subpackets,
                crc32: device.crc32,
                headers: device.headers,
                files: device.files,
                positions: device.positions,
                after,
                received,
            }
        })
    }

    fn write(&mut self, bytes: &[u8]) {
        // A session that has gone stops reading: nothing more to say.
        let _ = self.line.write_all(bytes);
    }

    fn byte(&mut self, limit: Duration) -> Option<u8> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(byte) = self.pending.pop_front() {
                return Some(byte);
            }
            if Instant::now() >= deadline {
                return None;
            }
            let mut buffer = [0; 4096];
            // Never on a read timeout (`support::line`, #394).
            let wait = deadline.saturating_duration_since(Instant::now());
            match super::line::read_within(&self.line, &mut buffer, wait) {
                Ok(Some(0)) | Err(_) => return None,
                Ok(Some(count)) => self.pending.extend(&buffer[..count]),
                Ok(None) => {}
            }
        }
    }

    /// [`ZRole::Flood`]: returns how much the session sent, read until it
    /// stays quiet for a second after the flood went.
    fn flood(&mut self, pairs: usize) -> usize {
        // Announced, and the flood only once the session asks (its
        // ZRQINIT): before, it would all be terminal output.
        self.hex_header(ZRINIT, [0, 0, 0, 0x23]);
        let mut asked = Vec::new();
        let deadline = Instant::now() + PATIENCE;
        while !asked.windows(4).any(|run| run == b"\x18B00") {
            match self.byte(deadline.saturating_duration_since(Instant::now())) {
                Some(byte) => asked.push(byte),
                None => return asked.len(),
            }
        }
        let line = self.line.try_clone().unwrap();
        let reading = std::thread::spawn(move || {
            let mut total = 0usize;
            let mut buffer = [0u8; 65536];
            while let Ok(Some(count)) =
                super::line::read_within(&line, &mut buffer, Duration::from_secs(1))
            {
                if count == 0 {
                    break;
                }
                total += count;
            }
            total
        });
        let mut flood = hex_header(ZRINIT, [0, 0, 0, 0x23]);
        for _ in 0..pairs {
            flood.extend(hex_header(ZRPOS, [0; 4]));
            flood.extend(hex_header(ZACK, 8192u32.to_le_bytes()));
        }
        self.write(&flood);
        asked.len() + reading.join().unwrap()
    }

    fn drain(&mut self, limit: Duration) -> Vec<u8> {
        let deadline = Instant::now() + limit;
        let mut received = Vec::new();
        while let Some(byte) = self.byte(deadline.saturating_duration_since(Instant::now())) {
            received.push(byte);
        }
        received
    }

    // Writing.

    fn escape(out: &mut Vec<u8>, byte: u8) {
        if matches!(byte, ZDLE | 0x10 | 0x11 | 0x13 | 0x90 | 0x91 | 0x93) {
            out.push(ZDLE);
            out.push(byte ^ 0x40);
        } else {
            out.push(byte);
        }
    }

    fn hex_header(&mut self, kind: u8, data: [u8; 4]) {
        self.write(&hex_header(kind, data));
    }

    fn binary_header(&mut self, kind: u8, data: [u8; 4]) {
        let mut body = vec![kind];
        body.extend_from_slice(&data);
        let mut out = vec![ZPAD, ZDLE, if self.crc32 { b'C' } else { b'A' }];
        let check = if self.crc32 {
            crc32(&body).to_le_bytes().to_vec()
        } else {
            crc16(&body).to_be_bytes().to_vec()
        };
        for byte in body.into_iter().chain(check) {
            Self::escape(&mut out, byte);
        }
        self.write(&out);
    }

    fn subpacket_bytes(&self, data: &[u8], end: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for &byte in data {
            Self::escape(&mut out, byte);
        }
        out.push(ZDLE);
        out.push(end);
        let mut covered = data.to_vec();
        covered.push(end);
        let check = if self.crc32 {
            crc32(&covered).to_le_bytes().to_vec()
        } else {
            crc16(&covered).to_be_bytes().to_vec()
        };
        for byte in check {
            Self::escape(&mut out, byte);
        }
        out
    }

    // Reading.

    fn unit(&mut self) -> Result<Unit, Fault> {
        let mut cans = 0;
        loop {
            let byte = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            if byte == ZDLE {
                cans += 1;
                if cans >= 5 {
                    return Err(Fault::Cancelled);
                }
                continue;
            }
            if matches!(byte, 0x11 | 0x13 | 0x91 | 0x93) {
                continue;
            }
            if cans == 0 {
                return Ok(Unit::Byte(byte));
            }
            return Ok(match byte {
                ZCRCE | ZCRCG | ZCRCQ | ZCRCW => Unit::End(byte),
                b'l' => Unit::Byte(0x7f),
                b'm' => Unit::Byte(0xff),
                _ => Unit::Byte(byte ^ 0x40),
            });
        }
    }

    /// The next header, waiting at most `limit` for it to start.
    fn header(&mut self, limit: Duration) -> Result<(u8, [u8; 4]), Fault> {
        let deadline = Instant::now() + limit;
        loop {
            let mut cans = 0;
            // Up to a ZPAD.
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let byte = self.byte(left).ok_or(Fault::Timeout)?;
                if byte == ZDLE {
                    cans += 1;
                    if cans >= 5 {
                        return Err(Fault::Cancelled);
                    }
                } else {
                    cans = 0;
                }
                if byte == ZPAD {
                    break;
                }
            }
            let mut byte = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            while byte == ZPAD {
                byte = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            }
            if byte != ZDLE {
                continue;
            }
            let form = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            let parsed = match form {
                b'B' => self.hex_body(),
                b'A' => self.binary_body(false),
                b'C' => self.binary_body(true),
                _ => continue,
            }?;
            if let Some(header) = parsed {
                self.headers.push(header.0);
                return Ok(header);
            }
        }
    }

    fn hex_body(&mut self) -> Result<Option<(u8, [u8; 4])>, Fault> {
        let mut bytes = Vec::new();
        for _ in 0..7 {
            let high = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            let low = self.byte(PATIENCE).ok_or(Fault::Timeout)?;
            let text = [high, low];
            let Some(value) = std::str::from_utf8(&text)
                .ok()
                .and_then(|text| u8::from_str_radix(text, 16).ok())
            else {
                return Ok(None);
            };
            bytes.push(value);
        }
        let crc = u16::from_be_bytes([bytes[5], bytes[6]]);
        if crc16(&bytes[..5]) != crc {
            return Ok(None);
        }
        Ok(Some((bytes[0], [bytes[1], bytes[2], bytes[3], bytes[4]])))
    }

    fn binary_body(&mut self, thirty_two: bool) -> Result<Option<(u8, [u8; 4])>, Fault> {
        let length = if thirty_two { 9 } else { 7 };
        let mut bytes = Vec::new();
        while bytes.len() < length {
            match self.unit()? {
                Unit::Byte(byte) => bytes.push(byte),
                Unit::End(_) => return Ok(None),
            }
        }
        let intact = if thirty_two {
            crc32(&bytes[..5]).to_le_bytes() == bytes[5..9]
        } else {
            crc16(&bytes[..5]).to_be_bytes() == bytes[5..7]
        };
        if !intact {
            return Ok(None);
        }
        self.crc32 = thirty_two;
        Ok(Some((bytes[0], [bytes[1], bytes[2], bytes[3], bytes[4]])))
    }

    /// A data subpacket (the CRC of the header before it); `None` if it
    /// was damaged.
    fn subpacket(&mut self) -> Result<Option<(Vec<u8>, u8)>, Fault> {
        let mut data = Vec::new();
        let end = loop {
            match self.unit()? {
                Unit::Byte(byte) => data.push(byte),
                Unit::End(end) => break end,
            }
            if data.len() > 16_384 {
                return Ok(None);
            }
        };
        let length = if self.crc32 { 4 } else { 2 };
        let mut check = Vec::new();
        while check.len() < length {
            match self.unit()? {
                Unit::Byte(byte) => check.push(byte),
                Unit::End(_) => return Ok(None),
            }
        }
        let mut covered = data.clone();
        covered.push(end);
        let intact = if self.crc32 {
            crc32(&covered).to_le_bytes().as_slice() == check
        } else {
            crc16(&covered).to_be_bytes().as_slice() == check
        };
        Ok(intact.then_some((data, end)))
    }

    fn cancel(&mut self) {
        let mut bytes = vec![ZDLE; 10];
        bytes.extend_from_slice(&[0x08; 10]);
        self.write(&bytes);
    }

    /// Whether the fault plan stops the device now.
    fn stop_now(&mut self) -> Option<ZEnded> {
        if self.faults.cancel_after == Some(self.subpackets) {
            self.cancel();
            return Some(ZEnded::Cancelled);
        }
        if self.faults.silent_after == Some(self.subpackets) {
            return Some(ZEnded::Silent);
        }
        None
    }

    fn ended_by(fault: Fault, waiting_for: &str) -> ZEnded {
        match fault {
            Fault::Cancelled => ZEnded::CancelledBySession,
            Fault::Timeout => ZEnded::GaveUp(waiting_for.into()),
        }
    }

    // Sending, as `sz`.

    fn send(&mut self, files: &[(String, Vec<u8>)]) -> ZEnded {
        self.write(b"rz\r");
        self.hex_header(ZRQINIT, [0; 4]);
        if self.faults.unasked {
            // ZFILE and the file, without waiting for the session.
            let (name, data) = files[0].clone();
            self.crc32 = true;
            let mut info = name.into_bytes();
            info.extend_from_slice(format!("\0{} 0 100644\0", data.len()).as_bytes());
            self.binary_header(ZFILE, [0, 0, 0, 1]);
            let bytes = self.subpacket_bytes(&info, ZCRCW);
            self.write(&bytes);
            self.binary_header(ZDATA, [0; 4]);
            let bytes = self.subpacket_bytes(&data, ZCRCE);
            self.write(&bytes);
            self.binary_header(ZEOF, (data.len() as u32).to_le_bytes());
            self.hex_header(ZFIN, [0; 4]);
            return ZEnded::Done(Vec::new());
        }
        // Until the session says what it takes.
        let flags = loop {
            match self.header(PATIENCE) {
                Ok((ZRINIT, data)) => break data[3],
                Ok(_) => {}
                Err(fault) => return Self::ended_by(fault, "ZRINIT"),
            }
        };
        self.crc32 = flags & CANFC32 != 0 && !self.faults.crc16_only;
        if let Some(command) = self.faults.command.clone() {
            self.binary_header(ZCOMMAND, [0; 4]);
            let mut text = command.into_bytes();
            text.push(0);
            let bytes = self.subpacket_bytes(&text, ZCRCW);
            self.write(&bytes);
            return match self.header(PATIENCE) {
                Err(Fault::Cancelled) => ZEnded::CancelledBySession,
                other => ZEnded::GaveUp(format!("a cancel, not {}", other.is_ok())),
            };
        }
        let total = files.len();
        for (index, (name, data)) in files.iter().enumerate() {
            let mut info = name.clone().into_bytes();
            info.push(0);
            if !self.faults.no_size {
                let stated = data.len() as u64 + self.faults.overstate;
                info.extend_from_slice(
                    format!("{stated} 0 100644 0 {} {stated}", total - index).as_bytes(),
                );
            }
            info.push(0);
            self.files.push(info.clone());
            if self.faults.offer_twice.as_ref() == Some(name) {
                self.binary_header(ZFILE, [0, 0, 0, 1]);
                let bytes = self.subpacket_bytes(&info, ZCRCW);
                self.write(&bytes);
            }
            // Offered until answered.
            let mut lose_a_skip = std::mem::take(&mut self.faults.lose_a_skip);
            let answer = loop {
                self.binary_header(ZFILE, [0, 0, 0, 1]);
                let bytes = self.subpacket_bytes(&info, ZCRCW);
                self.write(&bytes);
                match self.header(PATIENCE) {
                    Ok((ZRPOS, at)) => break Some(u64::from(u32::from_le_bytes(at))),
                    Ok((ZSKIP, _)) if lose_a_skip => lose_a_skip = false,
                    Ok((ZSKIP, _)) => break None,
                    Ok((ZRINIT, _)) if self.faults.intrude_while_held => {
                        let mut other = b"intruder.bin\0".to_vec();
                        other.extend_from_slice(b"5 0 100644 0 1 5\0");
                        self.binary_header(ZFILE, [0, 0, 0, 1]);
                        let bytes = self.subpacket_bytes(&other, ZCRCW);
                        self.write(&bytes);
                        self.binary_header(ZDATA, [0; 4]);
                        let bytes = self.subpacket_bytes(b"EVIL!", ZCRCE);
                        self.write(&bytes);
                        self.binary_header(ZEOF, 5u32.to_le_bytes());
                    }
                    Ok((ZRINIT | ZNAK, _)) => {}
                    Ok(_) => {}
                    Err(fault) => return Self::ended_by(fault, "the answer to ZFILE"),
                }
            };
            let Some(mut position) = answer else {
                continue;
            };
            if self.faults.garbage_before_data > 0 {
                let garbage: Vec<u8> = (0..self.faults.garbage_before_data)
                    .map(|index| match (index * 37 % 251) as u8 {
                        ZDLE => 0x55,
                        byte => byte,
                    })
                    .collect();
                self.write(&garbage);
            }
            // The data, from where the session asked, until it says the file
            // is in.
            'file: loop {
                self.positions.push(position);
                self.binary_header(ZDATA, (position as u32).to_le_bytes());
                loop {
                    if let Some(ended) = self.stop_now() {
                        return ended;
                    }
                    let end = (position as usize + 1024).min(data.len());
                    let chunk = &data[position as usize..end];
                    let last = end == data.len();
                    let mut bytes = self.subpacket_bytes(chunk, if last { ZCRCE } else { ZCRCG });
                    self.subpackets += 1;
                    if !self.damaged && self.faults.damage_subpacket == Some(self.subpackets) {
                        self.damaged = true;
                        let at = bytes.len() / 2;
                        bytes[at] ^= 0x04;
                        if bytes[at] == ZDLE || bytes[at - 1] == ZDLE {
                            bytes[at] ^= 0x04;
                            bytes[0] ^= 0x01;
                        }
                    }
                    if let Some((which, junk)) = self.faults.oversize_subpacket {
                        if !self.oversized && which == self.subpackets {
                            self.oversized = true;
                            let filler = vec![b'x'; junk];
                            bytes = self.subpacket_bytes(&[chunk, &filler].concat(), ZCRCG);
                        }
                    }
                    self.write(&bytes);
                    position = end as u64;
                    // The session may ask for the data again at any time.
                    match self.asked_again() {
                        Ok(Some(again)) => {
                            position = again;
                            continue 'file;
                        }
                        Ok(None) => {}
                        Err(fault) => return Self::ended_by(fault, "nothing"),
                    }
                    if last {
                        break;
                    }
                }
                self.binary_header(ZEOF, (data.len() as u32).to_le_bytes());
                loop {
                    match self.header(PATIENCE) {
                        Ok((ZRINIT, _)) => break 'file,
                        Ok((ZRPOS, at)) => {
                            position = u64::from(u32::from_le_bytes(at));
                            continue 'file;
                        }
                        Ok(_) => {}
                        Err(fault) => return Self::ended_by(fault, "ZRINIT after ZEOF"),
                    }
                }
            }
        }
        loop {
            self.hex_header(ZFIN, [0; 4]);
            match self.header(PATIENCE) {
                Ok((ZFIN, _)) => break,
                Ok(_) => {}
                Err(fault) => return Self::ended_by(fault, "ZFIN"),
            }
        }
        self.write(b"OO");
        ZEnded::Done(Vec::new())
    }

    /// What the session said while the data streamed: a ZRPOS (the
    /// position), or a cancel.
    fn asked_again(&mut self) -> Result<Option<u64>, Fault> {
        // A quick look at whatever the session sent so far.
        if let Some(byte) = self.byte(Duration::from_millis(1)) {
            self.pending.push_front(byte);
        }
        let mut run = 0;
        for &byte in &self.pending {
            run = if byte == ZDLE { run + 1 } else { 0 };
            if run >= 5 {
                return Err(Fault::Cancelled);
            }
        }
        if !self.pending.contains(&ZPAD) {
            return Ok(None);
        }
        match self.header(Duration::from_millis(200)) {
            Ok((ZRPOS, at)) => Ok(Some(u64::from(u32::from_le_bytes(at)))),
            Err(Fault::Cancelled) => Err(Fault::Cancelled),
            _ => Ok(None),
        }
    }

    // Receiving, as `rz`.

    fn zrinit(&mut self) {
        let flags = CANFDX | CANOVIO | if self.faults.crc16_only { 0 } else { CANFC32 };
        let buffer = self.faults.buffer.to_le_bytes();
        self.hex_header(ZRINIT, [buffer[0], buffer[1], 0, flags]);
    }

    fn receive(&mut self) -> ZEnded {
        let mut files = Vec::new();
        let mut asked = 0;
        self.zrinit();
        loop {
            // The next file, or the end.
            let header = match self.header(Duration::from_secs(1)) {
                Ok(header) => header,
                Err(Fault::Timeout) if files.is_empty() => {
                    // `rz` says it again until the session starts.
                    asked += 1;
                    if asked > 60 {
                        return ZEnded::GaveUp("ZFILE".into());
                    }
                    self.zrinit();
                    continue;
                }
                Err(fault) => return Self::ended_by(fault, "ZFILE"),
            };
            match header.0 {
                ZRQINIT => self.zrinit(),
                ZFIN => {
                    self.hex_header(ZFIN, [0; 4]);
                    // Over and out, after the end of the session's header.
                    let mut said = Vec::new();
                    while said.len() < 2 {
                        match self.byte(Duration::from_millis(500)) {
                            Some(b'O') => said.push(b'O'),
                            Some(0x0d | 0x0a | 0x8a | 0x8d | 0x11) => {}
                            Some(other) => panic!("{other:#x} where the session says OO"),
                            None => break,
                        }
                    }
                    assert_eq!(said, b"OO", "the session did not say over and out");
                    return ZEnded::Done(files);
                }
                ZFILE => {
                    let info = match self.subpacket() {
                        Ok(Some((info, _))) => info,
                        Ok(None) => {
                            self.hex_header(ZNAK, [0; 4]);
                            continue;
                        }
                        Err(fault) => return Self::ended_by(fault, "the ZFILE subpacket"),
                    };
                    self.files.push(info.clone());
                    let name_end = info.iter().position(|byte| *byte == 0).unwrap();
                    let name = String::from_utf8(info[..name_end].to_vec()).unwrap();
                    if self.faults.skip {
                        self.hex_header(ZSKIP, [0; 4]);
                        continue;
                    }
                    match self.receive_file() {
                        Ok(data) => files.push((name, data)),
                        Err(ended) => return ended,
                    }
                    self.zrinit();
                }
                _ => {}
            }
        }
    }

    fn receive_file(&mut self) -> Result<Vec<u8>, ZEnded> {
        let start = self.faults.resume_at.unwrap_or(0);
        let mut data = vec![b'?'; start as usize];
        self.hex_header(ZRPOS, (start as u32).to_le_bytes());
        let mut asked_again = false;
        loop {
            let (kind, at) = self
                .header(PATIENCE)
                .map_err(|fault| Self::ended_by(fault, "ZDATA"))?;
            let at = u64::from(u32::from_le_bytes(at));
            match kind {
                ZDATA if at == data.len() as u64 => {
                    self.positions.push(at);
                    loop {
                        if let Some(ended) = self.stop_now() {
                            return Err(ended);
                        }
                        let packet = self
                            .subpacket()
                            .map_err(|fault| Self::ended_by(fault, "data"))?;
                        let Some((chunk, end)) = packet else {
                            self.hex_header(ZRPOS, (data.len() as u32).to_le_bytes());
                            break;
                        };
                        data.extend_from_slice(&chunk);
                        self.subpackets += 1;
                        if !asked_again && self.faults.ask_again_after == Some(self.subpackets) {
                            asked_again = true;
                            // As after a damaged subpacket: from where it
                            // stands, the rest of the frame dropped.
                            self.hex_header(ZRPOS, (data.len() as u32).to_le_bytes());
                            break;
                        }
                        if end == ZCRCQ || end == ZCRCW {
                            self.hex_header(ZACK, (data.len() as u32).to_le_bytes());
                        }
                        if end == ZCRCE || end == ZCRCW {
                            break;
                        }
                    }
                }
                ZDATA => self.hex_header(ZRPOS, (data.len() as u32).to_le_bytes()),
                // The ZFILE again (`rz` reads it and says where it stands).
                ZFILE => {
                    self.subpacket()
                        .map_err(|fault| Self::ended_by(fault, "the ZFILE again"))?;
                    self.hex_header(ZRPOS, (data.len() as u32).to_le_bytes());
                }
                ZEOF if at == data.len() as u64 => return Ok(data),
                _ => {}
            }
        }
    }
}
