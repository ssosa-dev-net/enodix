//! The few messages of the X11 protocol the app reads and writes itself:
//! the setup a program starts its connection with, and, to an X server,
//! what makes and checks an untrusted cookie (the SECURITY extension).

use subtle::ConstantTimeEq;

/// The only way to prove who one is that is forwarded: a cookie.
pub(crate) const COOKIE_PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";

/// How long such a cookie is.
pub(crate) const COOKIE_BYTES: usize = 16;

/// The longest name, and the longest data, of an authorization that is read.
const MAX_AUTHORIZATION_BYTES: usize = 256;

/// The fixed part of a program's setup.
const SETUP_HEAD: usize = 12;

/// The fixed part of a server's answer to it.
pub(crate) const ANSWER_HEAD: usize = 8;

/// What stands at the start of an answer that lets the program in.
pub(crate) const LET_IN: u8 = 1;

/// How many zero bytes follow `length` bytes, to a multiple of four.
fn padding(length: usize) -> usize {
    length.next_multiple_of(4) - length
}

/// How a program starts its connection to an X server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Setup {
    /// The program writes numbers with the high byte first.
    big_endian: bool,
    version: (u16, u16),
    protocol: Vec<u8>,
    data: Vec<u8>,
}

/// It is no X11 setup.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NoSetup;

impl Setup {
    /// The setup of a program on this computer.
    pub(crate) fn of_ours() -> Self {
        Self {
            big_endian: false,
            version: (11, 0),
            protocol: Vec::new(),
            data: Vec::new(),
        }
    }

    /// Reads the setup `bytes` start with, and how long it is; `Ok(None)`
    /// if more must come first.
    pub(crate) fn read(bytes: &[u8]) -> Result<Option<(Self, usize)>, NoSetup> {
        let big_endian = match bytes.first() {
            None => return Ok(None),
            Some(b'B') => true,
            Some(b'l') => false,
            Some(_) => return Err(NoSetup),
        };
        let Some(head) = bytes.get(..SETUP_HEAD) else {
            return Ok(None);
        };
        let number = |at: usize| number(big_endian, [head[at], head[at + 1]]);
        let (protocol, data) = (usize::from(number(6)), usize::from(number(8)));
        if protocol > MAX_AUTHORIZATION_BYTES || data > MAX_AUTHORIZATION_BYTES {
            return Err(NoSetup);
        }
        let data_at = SETUP_HEAD + protocol + padding(protocol);
        let whole = data_at + data + padding(data);
        if bytes.len() < whole {
            return Ok(None);
        }
        let setup = Self {
            big_endian,
            version: (number(2), number(4)),
            protocol: bytes[SETUP_HEAD..SETUP_HEAD + protocol].to_vec(),
            data: bytes[data_at..data_at + data].to_vec(),
        };
        Ok(Some((setup, whole)))
    }

    /// Whether the program shows `cookie`.
    pub(crate) fn shows(&self, cookie: &[u8]) -> bool {
        self.protocol == COOKIE_PROTOCOL.as_bytes() && bool::from(self.data.ct_eq(cookie))
    }

    /// The same setup with `cookie` in place of what the program shows; with
    /// none, it shows nothing.
    pub(crate) fn showing(&self, cookie: Option<&[u8]>) -> zeroize::Zeroizing<Vec<u8>> {
        let (protocol, data) = match cookie {
            Some(cookie) => (COOKIE_PROTOCOL.as_bytes(), cookie),
            None => (&[][..], &[][..]),
        };
        let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(
            SETUP_HEAD + protocol.len() + data.len() + 8,
        ));
        bytes.extend([if self.big_endian { b'B' } else { b'l' }, 0]);
        // Both are short: a name of 18 bytes, a cookie from a file of ours.
        let lengths = [protocol.len(), data.len()].map(|n| u16::try_from(n).unwrap_or(0));
        for value in [self.version.0, self.version.1, lengths[0], lengths[1], 0] {
            bytes.extend(if self.big_endian {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            });
        }
        for part in [protocol, data] {
            bytes.extend(part);
            bytes.extend(std::iter::repeat_n(0, padding(part.len())));
        }
        bytes
    }

    /// How many bytes follow the first [`ANSWER_HEAD`] of the answer to it.
    pub(crate) fn rest_of_answer(&self, head: [u8; ANSWER_HEAD]) -> usize {
        usize::from(number(self.big_endian, [head[6], head[7]])) * 4
    }

    /// The answer that turns the program away, which it shows its user.
    pub(crate) fn turned_away(&self, reason: &str) -> Vec<u8> {
        let mut reason = reason.as_bytes().to_vec();
        reason.truncate(usize::from(u8::MAX));
        let padded = reason.len() + padding(reason.len());
        let mut bytes = vec![0, u8::try_from(reason.len()).unwrap_or(0)];
        for value in [11, 0, u16::try_from(padded / 4).unwrap_or(0)] {
            bytes.extend(if self.big_endian {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            });
        }
        reason.resize(padded, 0);
        bytes.extend(reason);
        bytes
    }
}

fn number(big_endian: bool, bytes: [u8; 2]) -> u16 {
    if big_endian {
        u16::from_be_bytes(bytes)
    } else {
        u16::from_le_bytes(bytes)
    }
}

/// The extension that makes untrusted cookies.
pub(crate) const SECURITY: &str = "SECURITY";

/// Asks whether the server has the extension `name`.
pub(crate) fn query_extension(name: &str) -> Vec<u8> {
    let length = u16::try_from(name.len()).unwrap_or(0);
    let mut bytes = vec![98, 0];
    bytes.extend((2 + length.div_ceil(4)).to_le_bytes());
    bytes.extend(length.to_le_bytes());
    bytes.extend([0, 0]);
    bytes.extend(name.as_bytes());
    bytes.extend(std::iter::repeat_n(0, padding(name.len())));
    bytes
}

/// Asks the SECURITY extension (`opcode`) for a new untrusted cookie, gone
/// `seconds` after no connection uses it any more.
pub(crate) fn generate_untrusted(opcode: u8, seconds: u32) -> Vec<u8> {
    const GENERATE: u8 = 1;
    /// The values given: how long (bit 0) and how trusted (bit 1).
    const TIMEOUT_AND_TRUST: u32 = 0b11;
    const UNTRUSTED: u32 = 1;
    let name = COOKIE_PROTOCOL.as_bytes();
    let mut bytes = vec![opcode, GENERATE];
    let words = 3 + name.len().div_ceil(4) + 2;
    bytes.extend(u16::try_from(words).unwrap_or(0).to_le_bytes());
    bytes.extend(u16::try_from(name.len()).unwrap_or(0).to_le_bytes());
    bytes.extend([0, 0]);
    bytes.extend(TIMEOUT_AND_TRUST.to_le_bytes());
    bytes.extend(name);
    bytes.extend(std::iter::repeat_n(0, padding(name.len())));
    bytes.extend(seconds.to_le_bytes());
    bytes.extend(UNTRUSTED.to_le_bytes());
    bytes
}

/// How long the fixed part of everything a server sends is.
pub(crate) const PACKET: usize = 32;

/// What a server sent, by the fixed part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Packet {
    /// The answer, and how many bytes of it follow.
    Reply(usize),
    /// The request was refused, with this code.
    Error(u8),
    /// Nothing asked for, and how many bytes of it follow.
    Event(usize),
}

impl Packet {
    pub(crate) fn of(head: &[u8; PACKET]) -> Self {
        let words = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let more = usize::try_from(words)
            .unwrap_or(usize::MAX)
            .saturating_mul(4);
        match head[0] {
            0 => Self::Error(head[1]),
            1 => Self::Reply(more),
            // GenericEvent, the only longer one.
            kind if kind & 0x7f == 35 => Self::Event(more),
            _ => Self::Event(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE: [u8; COOKIE_BYTES] = *b"0123456789abcdef";

    fn setup(big_endian: bool) -> Setup {
        Setup {
            big_endian,
            version: (11, 0),
            protocol: COOKIE_PROTOCOL.into(),
            data: COOKIE.into(),
        }
    }

    #[test]
    fn a_setup_is_read_as_written_in_either_byte_order() {
        for big_endian in [false, true] {
            let mut bytes = setup(big_endian).showing(Some(&COOKIE)).to_vec();
            let length = bytes.len();
            assert_eq!(length, 12 + 20 + 16);
            for part in 0..length {
                assert_eq!(Setup::read(&bytes[..part]), Ok(None), "{part}");
            }
            bytes.extend(b"more");
            assert_eq!(Setup::read(&bytes), Ok(Some((setup(big_endian), length))));
        }
    }

    #[test]
    fn what_is_no_setup_or_shows_too_much_is_not_read() {
        assert_eq!(Setup::read(b"GET / HTTP/1.1"), Err(NoSetup));
        let mut long = setup(false).showing(Some(&COOKIE)).to_vec();
        long[8..10].copy_from_slice(&257u16.to_le_bytes());
        assert_eq!(Setup::read(&long), Err(NoSetup));
    }

    #[test]
    fn only_the_whole_cookie_under_its_own_name_counts() {
        assert!(setup(false).shows(&COOKIE));
        for (protocol, data) in [
            (COOKIE_PROTOCOL, &COOKIE[..15]),
            (COOKIE_PROTOCOL, b"0123456789abcdeF"),
            (COOKIE_PROTOCOL, b""),
            ("XDM-AUTHORIZATION-1", &COOKIE),
            ("", &COOKIE),
        ] {
            let shown = Setup {
                protocol: protocol.into(),
                data: data.into(),
                ..setup(false)
            };
            assert!(!shown.shows(&COOKIE), "{protocol} {data:?}");
        }
    }

    /// Whatever a device sends is read to its end or refused, and never
    /// taken for the right cookie.
    #[test]
    fn anything_at_all_can_come_as_a_setup() {
        // Always the same: xorshift.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let whole = setup(true).showing(Some(&COOKIE)).to_vec();
        for _ in 0..20_000 {
            let mut bytes = whole.clone();
            for _ in 0..=random() % 4 {
                let at = random() as usize % bytes.len();
                bytes[at] = random() as u8;
            }
            bytes.truncate(random() as usize % (bytes.len() + 1));
            if let Ok(Some((read, length))) = Setup::read(&bytes) {
                assert!(length <= bytes.len());
                let _ = read.rest_of_answer([255; ANSWER_HEAD]);
                assert_eq!(
                    read.shows(&COOKIE),
                    read.data == COOKIE && read.protocol == COOKIE_PROTOCOL.as_bytes()
                );
            }
        }
    }

    #[test]
    fn a_program_turned_away_is_told_why_in_its_own_byte_order() {
        let answer = setup(true).turned_away("no luck");
        assert_eq!(answer, b"\0\x07\0\x0b\0\0\0\x02no luck\0");
    }
}
