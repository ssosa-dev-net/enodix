//! The user's keymap (#101): any key combination sent to the session as a
//! string, as a snippet, as Break, or run as one of the app's actions. It
//! lives with the other key bindings in the preferences (per user, never in
//! a workspace); this module is what a mapping means: reading the escapes
//! of a string, cutting it into the writes that count as typing, and
//! settling which entries are in force.
//!
//! A string mapping that leaves its text on the line (no line break), or
//! that is one key's sequence alone (Enter, Escape and Enter, keypad Enter),
//! is typed input of the session: the interface writes its one
//! [`ResolvedKey::chunks`] entry as a key typed, so it reaches the multi-send
//! group, stops a snippet's steps and a paste in progress, and is held to the
//! core's rules for typing ([`crate::paste::is_typing`]) like any key. A
//! string that is exactly one key's sequence is therefore rewritten for the
//! host's terminal type like that key ([`crate::keys`]); anything longer is
//! sent as it is.
//!
//! A string with a line break and any other text ([`needs_paste`]), even one
//! command and its Enter, is a stored line sent by one key: it is not typing
//! but a paste ([`ResolvedKey::paste`]), through the paste gates like a
//! snippet's text (the plan, the group's plan, the question on a production
//! host, the command guard) (#341). So a mapped line never reaches a
//! production host or the multi-send group with fewer questions than the
//! same line pasted, and when it stops a snippet's steps none of it reaches
//! the device (a paste is refused whole), its Enter included.
//!
//! Which keys can be mapped follows [`crate::preferences::normalize_chord`]:
//! with Ctrl or Alt, or a function key (F1 to F24) on its own. Plain letters
//! and the like never, so that no mapping can take over typing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::preferences::{reserved_key, SHORTCUT_ACTIONS};

/// The most a string mapping sends, in bytes once its escapes are read.
pub const MAX_SEND_BYTES: usize = 256;

/// What a mapped key does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum KeyAction {
    /// Types a string into the session. `text` is as the user wrote it,
    /// with escapes ([`decode_escapes`]).
    Send { text: String },
    /// Sends the snippet of that name, as its own key does.
    Snippet { name: String },
    /// Sends Break (serial and telnet sessions).
    Break,
    /// Runs one of the app's actions ([`SHORTCUT_ACTIONS`]): the key is a
    /// second key for it.
    Action { id: String },
}

/// A mapping as the interface acts on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedKey {
    /// For a string mapping that is typed (no line break, or one key's
    /// sequence alone), what to type: always one write, so no part of it can
    /// go on after another part stopped a snippet's steps. Empty when there
    /// is a problem, for the other kinds, and for a text sent as a paste
    /// ([`ResolvedKey::paste`]).
    pub chunks: Vec<String>,
    /// For a string mapping with a line break and other text (one command
    /// and its Enter, two commands), the whole text: it is sent as a paste,
    /// through the paste gates (the plan, the group's plan, the question on
    /// a production host, the command guard), never as typing. Its line
    /// breaks are LF; the terminal pastes every line break as CR (Enter),
    /// so a mapping's `\n` or `\r\n` reaches the device as CR.
    pub paste: Option<String>,
    /// For a string mapping, how many bytes its text is once its escapes
    /// are read (what [`MAX_SEND_BYTES`] limits), as the user wrote it; 0
    /// for the other kinds and when the text cannot be read.
    pub bytes: usize,
    /// Why the mapping is not in force, in words for the user; `None`: it
    /// is. A mapping with a problem is kept as it is, never dropped.
    pub problem: Option<String>,
}

/// The text a key the user mapped pastes (#374, #375), as only the
/// user's own preferences give it ([`crate::preferences::Preferences::mapped_paste`]).
/// Planned with [`crate::paste::PasteGate::plan_mapped`], the control
/// characters the user wrote in it ask nothing by themselves, and the
/// plan says to send its lines without the bracketed-paste markers; every
/// other question of a paste stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedPaste(String);

impl MappedPaste {
    pub(crate) fn of(resolved: &ResolvedKey) -> Option<Self> {
        if resolved.problem.is_some() {
            return None;
        }
        resolved.paste.clone().map(Self)
    }

    /// The text, as [`ResolvedKey::paste`] has it.
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// Reads the escapes of a string mapping into the text it types:
/// `\r \n \t \e \a \b \f \v \0`, `\\`, `\^`, `\xNN` (a byte, so the bytes
/// together must be UTF-8), and `^X` notation (`^C` is 0x03, `^[` is Escape,
/// `^?` is DEL; a `^` before anything else is itself). Anything else after a
/// backslash is an error, so a slip is seen, not sent.
pub fn decode_escapes(text: &str) -> Result<String, String> {
    let mut bytes: Vec<u8> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(e) = chars.next() else {
                    return Err("the text ends with a lone backslash (write \\\\ for one)".into());
                };
                match e {
                    'r' => bytes.push(b'\r'),
                    'n' => bytes.push(b'\n'),
                    't' => bytes.push(b'\t'),
                    'e' => bytes.push(0x1b),
                    'a' => bytes.push(0x07),
                    'b' => bytes.push(0x08),
                    'f' => bytes.push(0x0c),
                    'v' => bytes.push(0x0b),
                    '0' => bytes.push(0),
                    '\\' => bytes.push(b'\\'),
                    '^' => bytes.push(b'^'),
                    'x' => {
                        let hex: String = chars.by_ref().take(2).collect();
                        match (hex.len() == 2).then(|| u8::from_str_radix(&hex, 16)) {
                            Some(Ok(byte)) => bytes.push(byte),
                            _ => return Err("\\x needs two hex digits, as in \\x1b".into()),
                        }
                    }
                    other => {
                        return Err(format!(
                            "\\{other} is not an escape (use \\r \\n \\t \\e \\a \\b \\f \\v \\0 \\\\ \\^ \\xNN)"
                        ))
                    }
                }
            }
            '^' => match chars.peek().copied() {
                Some(next) if matches!(next, 'A'..='Z' | 'a'..='z' | '@' | '[' | '\\' | ']' | '^' | '_') =>
                {
                    chars.next();
                    bytes.push((next.to_ascii_uppercase() as u8) ^ 0x40);
                }
                Some('?') => {
                    chars.next();
                    bytes.push(0x7f);
                }
                _ => bytes.push(b'^'),
            },
            other => {
                let mut buffer = [0u8; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    if bytes.is_empty() {
        return Err("the text is empty".into());
    }
    if bytes.len() > MAX_SEND_BYTES {
        return Err(format!(
            "the text is {} bytes once its escapes are read; at most {MAX_SEND_BYTES}",
            bytes.len()
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "the bytes are not valid UTF-8 (the terminal sends text)".to_string())?;
    if text.contains('\u{85}') {
        return Err("U+0085 (NEL) cannot be typed into a session".into());
    }
    Ok(text)
}

/// Whether a decoded text must be sent as a paste: it holds a line break (CR,
/// LF, CR LF, keypad Enter `ESC O M`) and anything else, so that typing it
/// would take more than one write ([`typed_chunks`]). One command and its
/// Enter is a paste (#341): it is a stored line, which is what the paste
/// gates are for. A text with no line break is typing (it stays on the line
/// for the user to send), and so is one line break alone (with an Escape
/// before it or not), which is what the key itself sends.
pub fn needs_paste(text: &str) -> bool {
    typed_chunks(text).len() > 1
}

/// A mapped text to paste with its line breaks (CR LF, a lone CR) as LF.
/// A mapping writes Enter as `\r`, but a lone CR in a paste asks on every
/// host, as drawn it can hide what came before it. Nothing is lost by it:
/// the terminal pastes every line break (CR, LF, CR LF) as one CR, so the
/// device gets Enter for each, whichever the mapping wrote.
fn as_pasted(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Cuts `text` into the writes that count as typing
/// ([`crate::paste::is_typing`]): each line break (CR, LF, CR LF, keypad
/// Enter `ESC O M`, with an Escape before it) on its own, the text between
/// as it is.
pub fn typed_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = text;
    let mut current = String::new();
    while !rest.is_empty() {
        let token = ["\x1bOM", "\r\n", "\r", "\n"]
            .iter()
            .find(|token| rest.starts_with(**token));
        match token {
            Some(token) => {
                // An Escape right before a line break goes with it.
                let escape = current.ends_with('\x1b') && *token != "\x1bOM";
                if escape {
                    current.pop();
                }
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                }
                chunks.push(if escape {
                    format!("\x1b{token}")
                } else {
                    (*token).to_string()
                });
                rest = &rest[token.len()..];
            }
            None => {
                let c = rest.chars().next().unwrap();
                current.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Reads `keymap` (chords already in their written form) against the other
/// bindings: which entries are in force, and why one is not. `shortcuts` are
/// the moved shortcuts and `snippet_keys` the snippet keys of the same
/// preferences. A mapping is never dropped for a clash; it is flagged and
/// left alone until the user resolves it:
///
/// - a key the app keeps (copy, paste, search, the tab and font keys, the
///   side views) is the app's;
/// - a key the user already moved a shortcut or a snippet to is that
///   binding's (the older one, in the same list of bindings);
/// - a default shortcut key is the mapping's, as the user's own binding
///   wins: the action is left without a key (`Preferences::effective_shortcuts`).
pub fn resolve(
    keymap: &BTreeMap<String, KeyAction>,
    shortcuts: &BTreeMap<String, String>,
    snippet_keys: &BTreeMap<String, String>,
) -> BTreeMap<String, ResolvedKey> {
    keymap
        .iter()
        .map(|(chord, action)| {
            let mut chunks = Vec::new();
            let mut paste = None;
            let mut bytes = 0;
            let mut problem = None;
            if let Some(what) = reserved_key(chord) {
                problem = Some(format!("{chord} is kept by the app: it {what}"));
            } else if let Some((id, _)) = shortcuts.iter().find(|(_, held)| *held == chord) {
                problem = Some(format!("{chord} is already the key of the shortcut {}", id));
            } else if let Some(snippet) = snippet_keys.get(chord) {
                problem = Some(format!(
                    "{chord} is already the key of the snippet {snippet}"
                ));
            }
            if problem.is_none() {
                match action {
                    KeyAction::Send { text } => match decode_escapes(text) {
                        Ok(decoded) => {
                            bytes = decoded.len();
                            if needs_paste(&decoded) {
                                paste = Some(as_pasted(&decoded));
                            } else {
                                chunks = typed_chunks(&decoded);
                            }
                        }
                        Err(why) => problem = Some(why),
                    },
                    KeyAction::Action { id } if !SHORTCUT_ACTIONS.iter().any(|(a, _)| a == id) => {
                        problem = Some(format!("there is no action {id}"));
                    }
                    _ => {}
                }
            }
            (
                chord.clone(),
                ResolvedKey {
                    chunks,
                    paste,
                    bytes,
                    problem,
                },
            )
        })
        .collect()
}
