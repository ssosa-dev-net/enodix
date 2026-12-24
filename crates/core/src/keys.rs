//! What a session's keys send (#100, #109): the inherited `backspace`,
//! `delete_key` and `terminal_type` settings of a host.
//!
//! The terminal sends Backspace as DEL (`0x7F`), Delete as `ESC [ 3 ~` and
//! the other special keys as xterm does, whatever type the session
//! announces. A host that wants something else (`^H` for Backspace, the
//! Linux console's `ESC [ [ A` for F1, say) has the key rewritten here, on
//! its way to the device, so the rewriting is the core's and each session
//! of a multi-send group gets its own host's bytes. Only the key itself
//! counts: a paste, a reply of the terminal or a mouse report is never
//! rewritten, and the key still counts as typed input.
//!
//! The tables of the announced types (#109) are the terminfo entries of
//! `vt100`, `linux` and `ansi` (ncurses 6.5, `infocmp -x`); `xterm` and
//! `xterm-256color` keep what the terminal sends. "Keys of the
//! terminal type" in `docs/guide/sessions.md` has the table and what it
//! leaves out.

use std::borrow::Cow;

use crate::layout::InputOrigin;
use crate::workspace::{BackspaceKey, DeleteKey, EffectiveSettings, TerminalType};

/// What the terminal sends for Backspace.
const TERMINAL_BACKSPACE: &[u8] = b"\x7f";
/// What the terminal sends for Delete.
const TERMINAL_DELETE: &[u8] = b"\x1b[3~";

/// What a session's keys send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    pub backspace: BackspaceKey,
    pub delete_key: DeleteKey,
    /// The terminal type the session announces, whose keys are looked up
    /// (#109); `None` for a session that announces none (a local shell, a
    /// serial line), which sends what the terminal does.
    pub terminal: Option<TerminalType>,
}

impl Default for KeyMap {
    fn default() -> Self {
        Self {
            backspace: BackspaceKey::default(),
            delete_key: DeleteKey::default(),
            terminal: Some(TerminalType::default()),
        }
    }
}

/// A special key, as the terminal sends it (xterm's sequences), without
/// its modifiers: the terminals of the tables have none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// F1 to F12.
    Function(u8),
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// An arrow, unmodified, as its final letter (`A` up to `D` left).
    Arrow(u8),
    /// A keypad key in application keypad mode (DECKPAM), as the final
    /// byte of xterm's `ESC O x`. The interface sends these for the keypad
    /// while the device has asked for them; xterm.js itself sends the plain
    /// characters.
    Keypad(u8),
}

/// What a table does with a key.
enum Sends {
    /// What the terminal sent.
    Same,
    Bytes(&'static [u8]),
}

impl Key {
    /// The key `input` is one press of, if it is a special key.
    fn parse(input: &[u8]) -> Option<Self> {
        let rest = input.strip_prefix(b"\x1b")?;
        match rest {
            [b'O', last @ b'P'..=b'S'] => Some(Self::Function(last - b'P' + 1)),
            [b'O' | b'[', b'H'] => Some(Self::Home),
            [b'O' | b'[', b'F'] => Some(Self::End),
            [b'O' | b'[', last @ b'A'..=b'D'] => Some(Self::Arrow(*last)),
            [b'O', last @ (b'M' | b'X' | b'j'..=b'y')] => Some(Self::Keypad(*last)),
            [b'[', numbers @ .., last] => {
                // `ESC [ number ; modifier final`, the modifier optional.
                let text = std::str::from_utf8(numbers).ok()?;
                let (number, modifier) = match text.split_once(';') {
                    Some((number, modifier)) => (number, Some(modifier)),
                    None => (text, None),
                };
                let digits =
                    |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
                if !digits(number) || modifier.is_some_and(|modifier| !digits(modifier)) {
                    return None;
                }
                let number: u8 = number.parse().ok()?;
                match last {
                    b'~' => Some(match number {
                        2 => Self::Insert,
                        3 => Self::Delete,
                        5 => Self::PageUp,
                        6 => Self::PageDown,
                        15 => Self::Function(5),
                        17 => Self::Function(6),
                        18 => Self::Function(7),
                        19 => Self::Function(8),
                        20 => Self::Function(9),
                        21 => Self::Function(10),
                        23 => Self::Function(11),
                        24 => Self::Function(12),
                        _ => return None,
                    }),
                    // Only the modified forms: `ESC [ 1 ; m P` and so on.
                    b'P'..=b'S' if number == 1 && modifier.is_some() => {
                        Some(Self::Function(last - b'P' + 1))
                    }
                    b'H' if number == 1 && modifier.is_some() => Some(Self::Home),
                    b'F' if number == 1 && modifier.is_some() => Some(Self::End),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a session announcing `terminal` sends for the key.
    fn sends(self, terminal: TerminalType) -> Sends {
        use Sends::{Bytes, Same};
        match terminal {
            // Keeps xterm.js's own behaviour; only the keypad, which it
            // sends as characters, goes back to them.
            TerminalType::Xterm256Color | TerminalType::Xterm => match self {
                Self::Keypad(last) => keypad_character(last).map_or(Same, Bytes),
                _ => Same,
            },
            TerminalType::Vt100 => match self {
                Self::Function(1) => Bytes(b"\x1bOP"),
                Self::Function(2) => Bytes(b"\x1bOQ"),
                Self::Function(3) => Bytes(b"\x1bOR"),
                Self::Function(4) => Bytes(b"\x1bOS"),
                Self::Function(5) => Bytes(b"\x1bOt"),
                Self::Function(6) => Bytes(b"\x1bOu"),
                Self::Function(7) => Bytes(b"\x1bOv"),
                Self::Function(8) => Bytes(b"\x1bOl"),
                Self::Function(9) => Bytes(b"\x1bOw"),
                Self::Function(10) => Bytes(b"\x1bOx"),
                // The terminfo has no other key: what the terminal sends.
                Self::Function(_)
                | Self::Home
                | Self::End
                | Self::Insert
                | Self::PageUp
                | Self::PageDown => Same,
                Self::Delete => Bytes(TERMINAL_DELETE),
                // The cursor keys follow DECCKM, as the terminal does.
                Self::Arrow(_) => Same,
                // `+` is the VT100's comma key; `*`, `/` and `=` have none.
                Self::Keypad(b'k') => Bytes(b"\x1bOl"),
                Self::Keypad(last @ (b'j' | b'o' | b'X')) => {
                    keypad_character(last).map_or(Same, Bytes)
                }
                Self::Keypad(_) => Same,
            },
            TerminalType::Linux => match self {
                Self::Function(1) => Bytes(b"\x1b[[A"),
                Self::Function(2) => Bytes(b"\x1b[[B"),
                Self::Function(3) => Bytes(b"\x1b[[C"),
                Self::Function(4) => Bytes(b"\x1b[[D"),
                Self::Function(5) => Bytes(b"\x1b[[E"),
                Self::Function(6) => Bytes(b"\x1b[17~"),
                Self::Function(7) => Bytes(b"\x1b[18~"),
                Self::Function(8) => Bytes(b"\x1b[19~"),
                Self::Function(9) => Bytes(b"\x1b[20~"),
                Self::Function(10) => Bytes(b"\x1b[21~"),
                Self::Function(11) => Bytes(b"\x1b[23~"),
                Self::Function(_) => Bytes(b"\x1b[24~"),
                Self::Home => Bytes(b"\x1b[1~"),
                Self::End => Bytes(b"\x1b[4~"),
                Self::Insert => Bytes(b"\x1b[2~"),
                Self::Delete => Bytes(TERMINAL_DELETE),
                Self::PageUp => Bytes(b"\x1b[5~"),
                Self::PageDown => Bytes(b"\x1b[6~"),
                Self::Arrow(_) => Same,
                Self::Keypad(last) => keypad_character(last).map_or(Same, Bytes),
            },
            TerminalType::Ansi => match self {
                Self::Function(_) | Self::End | Self::PageUp | Self::PageDown => Same,
                Self::Home => Bytes(b"\x1b[H"),
                Self::Insert => Bytes(b"\x1b[L"),
                Self::Delete => Bytes(TERMINAL_DELETE),
                // No application cursor mode: always `ESC [ letter`.
                Self::Arrow(b'A') => Bytes(b"\x1b[A"),
                Self::Arrow(b'B') => Bytes(b"\x1b[B"),
                Self::Arrow(b'C') => Bytes(b"\x1b[C"),
                Self::Arrow(_) => Bytes(b"\x1b[D"),
                Self::Keypad(last) => keypad_character(last).map_or(Same, Bytes),
            },
        }
    }
}

/// The character of a keypad key: what it sends when the terminal type has
/// no application keypad.
fn keypad_character(last: u8) -> Option<&'static [u8]> {
    Some(match last {
        b'p' => b"0",
        b'q' => b"1",
        b'r' => b"2",
        b's' => b"3",
        b't' => b"4",
        b'u' => b"5",
        b'v' => b"6",
        b'w' => b"7",
        b'x' => b"8",
        b'y' => b"9",
        b'j' => b"*",
        b'k' => b"+",
        b'l' => b",",
        b'm' => b"-",
        b'n' => b".",
        b'o' => b"/",
        b'X' => b"=",
        b'M' => b"\r",
        _ => return None,
    })
}

impl KeyMap {
    /// From a host's (or folder's) resolved settings, for a session that
    /// announces the host's terminal type.
    pub fn of(settings: &EffectiveSettings) -> Self {
        Self {
            backspace: settings.backspace.value,
            delete_key: settings.delete_key.value,
            terminal: Some(settings.terminal_type.value),
        }
    }

    /// The same keys for a session that announces no terminal type (a local
    /// shell, a serial line): the terminal's own special keys.
    pub fn without_terminal(mut self) -> Self {
        self.terminal = None;
        self
    }

    /// Whether `input` of `origin` is a key that may be rewritten: a typed
    /// lone Backspace, Delete or special key.
    pub fn is_key(origin: InputOrigin, input: &[u8]) -> bool {
        origin == InputOrigin::Typed
            && (input == TERMINAL_BACKSPACE
                || input == TERMINAL_DELETE
                || Key::parse(input).is_some())
    }

    /// `input` typed in the terminal, as it goes to the device: a lone key
    /// changed to what the host wants (its terminal type's sequence first,
    /// then its Backspace and Delete choices), anything else (and anything
    /// not typed) as it is.
    pub fn translate<'a>(&self, origin: InputOrigin, input: &'a [u8]) -> Cow<'a, [u8]> {
        if !Self::is_key(origin, input) {
            return Cow::Borrowed(input);
        }
        let key: Cow<'a, [u8]> = match (self.terminal, Key::parse(input)) {
            // A session that announces no type has the keypad's characters
            // (xterm.js sends the application keypad's bytes for it too).
            (None, Some(Key::Keypad(last))) => {
                keypad_character(last).map_or(Cow::Borrowed(input), Cow::Borrowed)
            }
            (Some(terminal), Some(key)) => match key.sends(terminal) {
                Sends::Same => Cow::Borrowed(input),
                Sends::Bytes(bytes) => Cow::Borrowed(bytes),
            },
            _ => Cow::Borrowed(input),
        };
        let sends: &[u8] = if key.as_ref() == TERMINAL_BACKSPACE {
            match self.backspace {
                BackspaceKey::Delete => return key,
                BackspaceKey::ControlH => b"\x08",
            }
        } else if key.as_ref() == TERMINAL_DELETE {
            match self.delete_key {
                DeleteKey::Vt220 => return key,
                DeleteKey::Delete => b"\x7f",
                DeleteKey::ControlH => b"\x08",
            }
        } else {
            return key;
        };
        Cow::Owned(sends.to_vec())
    }
}
