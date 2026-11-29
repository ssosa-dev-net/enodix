//! SecureCRT import (#138): the sessions of its XML export (Tools, Export
//! Settings) or of a `Sessions` folder of `.ini` files.
//!
//! [`SecureCrt::read`] reads either (a file is the XML export, a folder the
//! `Sessions` folder) and gives the [`Session`]s [`super::sessions`] plans.
//! Per session:
//!
//! - the folders above it are folders; its name names the host;
//! - `Hostname` is the address, `[SSH2] Port` (`Port` for Telnet) the port;
//! - the protocol is `SSH2`, `Telnet` or `Serial` (with `Com Port`, `Baud
//!   Rate`, `Data Bits`, `Parity` and `Stop Bits`; the flow control is not
//!   imported);
//!   `SSH1` and every other protocol are listed as not supported;
//! - `Username` is the session's username: a credential profile is proposed
//!   for each one;
//! - `Firewall Name` of the form `Session:<path>` names another session of
//!   the file, the jump host; another firewall is left out;
//! - `Emulation` is the terminal type when there is an equivalent;
//! - a list of algorithms that holds only old ones (nothing modern for its
//!   kind) is said in the preview, and **Legacy crypto is not turned on**:
//!   SecureCRT's default lists carry old algorithms next to modern ones, so
//!   turning it on from them would weaken every imported host;
//! - `Description` is the description.
//!
//! **A stored password or passphrase is never read.** Its value is dropped
//! while the file is parsed (only that there was one is kept), it is never
//! decoded, and it appears nowhere: the session is only reported as having
//! had a stored login that was left behind.

use std::collections::HashMap;
use std::path::Path;

use super::sessions::{description, Session};
use super::{cap_reason, read_reason};
use crate::names;
use crate::workspace::import::{settings_from_text, TextKind};
use crate::workspace::Settings;

/// The most nested keys of an export and the most files of a `Sessions`
/// folder that are read: a hostile file cannot make the import run away.
const MAX_DEPTH: usize = 64;
const MAX_FILES: usize = 200_000;
/// The largest file read, in bytes.
const MAX_XML_BYTES: u64 = 256 * 1024 * 1024;
const MAX_INI_BYTES: u64 = 4 * 1024 * 1024;

/// What cannot be read at all.
#[derive(Debug, thiserror::Error)]
pub enum SecureCrtError {
    #[error("cannot read the SecureCRT file: {0}")]
    Io(String),
    #[error("{0} is not a SecureCRT export: {1}")]
    NotAnExport(String, String),
    #[error("there is no Sessions key in this file: export the sessions (Tools, Export Settings)")]
    NoSessions,
    #[error("the Sessions folder holds no session files")]
    Empty,
    #[error("the file is not UTF-8 or UTF-16 text: save it as UTF-8 and read it again")]
    NotText,
    #[error(
        "the Sessions folder holds more than {MAX_FILES} session files: import a smaller folder"
    )]
    TooMany,
}

/// The sessions of a SecureCRT export or `Sessions` folder.
#[derive(Debug, Clone, Default)]
pub struct SecureCrt {
    pub sessions: Vec<Session>,
}

impl SecureCrt {
    /// Reads the XML export at `path`, or the `.ini` files under the folder
    /// at `path`.
    pub fn read(path: &Path) -> Result<Self, SecureCrtError> {
        let meta = std::fs::metadata(path).map_err(|e| SecureCrtError::Io(read_reason(&e)))?;
        if meta.is_dir() {
            Self::read_folder(path)
        } else {
            if meta.len() > MAX_XML_BYTES {
                return Err(SecureCrtError::Io(format!(
                    "the file is larger than {} MiB",
                    MAX_XML_BYTES / 1024 / 1024
                )));
            }
            let bytes = std::fs::read(path).map_err(|e| SecureCrtError::Io(read_reason(&e)))?;
            Self::parse_xml(&decode(&bytes).ok_or(SecureCrtError::NotText)?)
        }
    }

    /// The sessions of the XML text of an export.
    pub fn parse_xml(text: &str) -> Result<Self, SecureCrtError> {
        let keys = xml_keys(text)
            .map_err(|reason| SecureCrtError::NotAnExport("the file".into(), reason))?;
        let sessions = keys
            .iter()
            .find(|key| key.name.eq_ignore_ascii_case("Sessions"))
            .ok_or(SecureCrtError::NoSessions)?;
        let mut out = Vec::new();
        let mut path = Vec::new();
        walk(sessions, &mut path, &mut out);
        Ok(Self { sessions: out })
    }

    /// The sessions of a `Sessions` folder: each `.ini` file is one, and the
    /// folders it is in are its folders.
    pub fn read_folder(root: &Path) -> Result<Self, SecureCrtError> {
        let mut out = Vec::new();
        let mut files = 0;
        read_dir(root, &mut Vec::new(), &mut files, &mut out)?;
        if out.is_empty() {
            return Err(SecureCrtError::Empty);
        }
        Ok(Self { sessions: out })
    }
}

/// The text of a file: UTF-16 or UTF-8 by its byte order mark (SecureCRT
/// writes its files with one, and often in UTF-16), else UTF-8, else the
/// bytes as Latin-1. `None` when it is not text (it holds NUL characters
/// without a UTF-16 mark).
fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], from: fn([u8; 2]) -> u16| {
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let units = bytes.chunks(2).map(|pair| from([pair[0], pair[1]]));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, u16::from_le_bytes)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, u16::from_be_bytes)?
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
        }
    };
    (!text.contains('\0')).then_some(text)
}

fn read_dir(
    dir: &Path,
    folders: &mut Vec<String>,
    files: &mut usize,
    out: &mut Vec<Session>,
) -> Result<(), SecureCrtError> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| SecureCrtError::Io(read_reason(&e)))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Links are not followed: a link could lead out of the folder.
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if folders.len() >= MAX_DEPTH {
                continue;
            }
            folders.push(name);
            read_dir(&entry.path(), folders, files, out)?;
            folders.pop();
            continue;
        }
        let Some(stem) = name
            .strip_suffix(".ini")
            .or_else(|| name.strip_suffix(".INI"))
        else {
            continue;
        };
        // SecureCRT's own files, not sessions.
        if stem == "__FolderData__" || (stem == "Default" && folders.is_empty()) {
            continue;
        }
        *files += 1;
        if *files > MAX_FILES {
            return Err(SecureCrtError::TooMany);
        }
        let source = join_source(folders, stem);
        let mut session = match std::fs::metadata(entry.path()) {
            Ok(meta) if meta.len() > MAX_INI_BYTES => unreadable(
                folders,
                stem,
                &source,
                format!(
                    "the file is larger than {} MiB",
                    MAX_INI_BYTES / 1024 / 1024
                ),
            ),
            _ => match std::fs::read(entry.path()) {
                Ok(bytes) => match decode(&bytes) {
                    Some(text) => {
                        let raw = parse_ini(&text);
                        map_session(&raw, folders.clone(), stem.to_string(), None)
                    }
                    None => unreadable(
                        folders,
                        stem,
                        &source,
                        "the file is not UTF-8 or UTF-16 text".into(),
                    ),
                },
                Err(error) => unreadable(folders, stem, &source, read_reason(&error)),
            },
        };
        session.source = source;
        out.push(session);
    }
    Ok(())
}

fn unreadable(folders: &[String], name: &str, source: &str, reason: String) -> Session {
    Session {
        source: source.to_string(),
        folders: folders.to_vec(),
        name: name.to_string(),
        key: names::folded(source),
        unsupported: Some(format!("cannot read the file: {reason}")),
        ..Session::default()
    }
}

fn join_source(folders: &[String], name: &str) -> String {
    folders
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>()
        .join("/")
}

// --- The values of a session ------------------------------------------------

/// A value of a session. Stored logins are never kept.
#[derive(Debug, Clone)]
enum Value {
    Text(String),
    /// A `dword`: hexadecimal in the files.
    Number(u32),
    Lines(Vec<String>),
}

/// The values of one session, as read.
#[derive(Debug, Default)]
struct Raw {
    values: HashMap<String, Value>,
    /// The file had a stored password or passphrase (its value was dropped).
    stored_login: bool,
    /// The session has a logon script or send strings (never read: they may
    /// hold a password).
    scripts: bool,
}

impl Raw {
    fn text(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            Value::Text(text) => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        }
    }

    fn number(&self, key: &str) -> Option<u32> {
        match self.values.get(key)? {
            Value::Number(number) => Some(*number),
            Value::Text(text) => text.trim().parse().ok(),
            Value::Lines(_) => None,
        }
    }

    fn lines(&self, key: &str) -> Vec<&str> {
        match self.values.get(key) {
            Some(Value::Lines(lines)) => lines.iter().map(String::as_str).collect(),
            Some(Value::Text(text)) => vec![text.as_str()],
            _ => Vec::new(),
        }
    }

    /// Records a value, unless it is a stored login: those are only counted.
    fn put(&mut self, key: &str, value: Value) {
        if is_stored_login(key) {
            let empty = match &value {
                Value::Text(text) => text.trim().is_empty(),
                Value::Number(number) => *number == 0,
                Value::Lines(lines) => lines.iter().all(|line| line.trim().is_empty()),
            };
            if !empty {
                self.stored_login = true;
            }
            return;
        }
        if key
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "script")
        {
            let empty = match &value {
                Value::Text(text) => text.trim().is_empty(),
                Value::Number(number) => *number == 0,
                Value::Lines(lines) => lines.iter().all(|line| line.trim().is_empty()),
            };
            if !empty {
                self.scripts = true;
            }
            return;
        }
        self.values.insert(key.to_string(), value);
    }
}

/// Whether the key holds a password, a passphrase or another secret. Not
/// `is_secret_name`: that one takes any "key" for a secret, and `Key Exchange
/// Algorithms` is in every session.
fn is_stored_login(key: &str) -> bool {
    let lower = key.to_lowercase();
    ["password", "passphrase", "passwd", "secret", "token"]
        .iter()
        .any(|word| lower.contains(word))
}

// --- The .ini files ----------------------------------------------------------

/// A session `.ini` file: `S:"Key"=text`, `D:"Key"=hexadecimal`, `Z:"Key"=count`
/// followed by that many lines, `B:"Key"=size` followed by hexadecimal.
fn parse_ini(text: &str) -> Raw {
    fn header(line: &str) -> Option<(char, &str, &str)> {
        let mut chars = line.chars();
        let kind = chars.next()?;
        if !kind.is_ascii_uppercase() || chars.next()? != ':' || chars.next()? != '"' {
            return None;
        }
        let rest = &line[3..];
        let end = rest.find("\"=")?;
        Some((kind, &rest[..end], &rest[end + 2..]))
    }
    let mut raw = Raw::default();
    // The key of the multi-line value being read, and its lines.
    let mut lines: Option<(String, Vec<String>)> = None;
    let mut skipping = false;
    let flush = |raw: &mut Raw, lines: &mut Option<(String, Vec<String>)>| {
        if let Some((key, values)) = lines.take() {
            raw.put(&key, Value::Lines(values));
        }
    };
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        match header(line) {
            Some((kind, key, value)) => {
                flush(&mut raw, &mut lines);
                skipping = false;
                match kind {
                    'S' => raw.put(key, Value::Text(value.to_string())),
                    'D' => {
                        if let Ok(number) = u32::from_str_radix(value.trim(), 16) {
                            raw.put(key, Value::Number(number));
                        }
                    }
                    'Z' => lines = Some((key.to_string(), Vec::new())),
                    // Binary data: its lines are skipped.
                    _ => skipping = true,
                }
            }
            None if skipping => {}
            None => {
                if let Some((_, values)) = &mut lines {
                    values.push(line.trim().to_string());
                }
            }
        }
    }
    flush(&mut raw, &mut lines);
    raw
}

// --- The XML export ----------------------------------------------------------

/// A `key` of an export: a folder or a session.
#[derive(Debug, Default)]
struct Key {
    name: String,
    raw: Raw,
    keys: Vec<Key>,
}

/// What an open element is while the export is read.
enum Frame {
    Key(Key),
    /// A `string`, `dword`, `binary` or `array` with a name.
    Value {
        name: String,
        kind: String,
        text: String,
        items: Vec<String>,
    },
    /// A `string` inside an `array`.
    Item(String),
    /// Anything else (the root element).
    Other,
}

/// The top-level `key`s of an export. A small reader for the one shape these
/// files have: it understands the five predefined entities and numeric
/// references, and refuses a document type or entity declaration, so a file
/// cannot expand into more than it holds.
fn xml_keys(text: &str) -> Result<Vec<Key>, String> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut roots: Vec<Key> = Vec::new();
    let mut rest = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut seen_element = false;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            append_text(&mut stack, rest);
            break;
        };
        append_text(&mut stack, &rest[..lt]);
        rest = &rest[lt..];
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->").ok_or("a comment is never closed")?;
            rest = &after[end + 3..];
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>").ok_or("a CDATA section is never closed")?;
            push_text(&mut stack, &after[..end]);
            rest = &after[end + 3..];
        } else if rest.starts_with("<?") {
            let end = rest.find("?>").ok_or("a declaration is never closed")?;
            rest = &rest[end + 2..];
        } else if rest.starts_with("<!") {
            return Err("a document type or entity declaration is not accepted".into());
        } else if let Some(after) = rest.strip_prefix("</") {
            let end = after.find('>').ok_or("a closing tag is never closed")?;
            rest = &after[end + 1..];
            close(&mut stack, &mut roots)?;
        } else {
            let end = tag_end(rest).ok_or("a tag is never closed")?;
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            let (tag, empty) = match tag.strip_suffix('/') {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            let (element, attributes) = match tag.split_once(char::is_whitespace) {
                Some((element, attributes)) => (element, attributes),
                None => (tag, ""),
            };
            seen_element = true;
            if stack.len() >= MAX_DEPTH {
                return Err("the keys are nested too deeply".into());
            }
            let name = attribute(attributes, "name").unwrap_or_default();
            let frame = match element {
                "key" => Frame::Key(Key {
                    name,
                    ..Key::default()
                }),
                "string" if matches!(stack.last(), Some(Frame::Value { kind, .. }) if kind == "array") => {
                    Frame::Item(String::new())
                }
                "string" | "dword" | "binary" | "array" | "multi" | "boolean" => Frame::Value {
                    name,
                    kind: element.to_string(),
                    text: String::new(),
                    items: Vec::new(),
                },
                _ => Frame::Other,
            };
            stack.push(frame);
            if empty {
                close(&mut stack, &mut roots)?;
            }
        }
    }
    if !stack.is_empty() {
        return Err("an element is never closed".into());
    }
    if !seen_element {
        return Err("it holds no XML".into());
    }
    Ok(roots)
}

/// The index of the `>` that ends the tag at the start of `text`, outside
/// quotes.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '>') => return Some(index),
            _ => {}
        }
    }
    None
}

/// The value of attribute `name` in the attributes of a tag.
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value_end = after[1..].find(quote)?;
        let value = &after[1..1 + value_end];
        if key == name {
            return Some(unescape(value));
        }
        rest = &after[value_end + 2..];
    }
    None
}

fn append_text(stack: &mut [Frame], text: &str) {
    if !text.is_empty() {
        push_text(stack, &unescape(text));
    }
}

fn push_text(stack: &mut [Frame], text: &str) {
    match stack.last_mut() {
        Some(Frame::Value { text: into, .. }) | Some(Frame::Item(into)) => into.push_str(text),
        _ => {}
    }
}

fn close(stack: &mut Vec<Frame>, roots: &mut Vec<Key>) -> Result<(), String> {
    let frame = stack.pop().ok_or("a closing tag has no opening tag")?;
    match frame {
        Frame::Key(key) => match stack.iter_mut().rev().find_map(|frame| match frame {
            Frame::Key(parent) => Some(parent),
            _ => None,
        }) {
            Some(parent) => parent.keys.push(key),
            None => roots.push(key),
        },
        Frame::Value {
            name,
            kind,
            text,
            items,
        } => {
            if let Some(Frame::Key(parent)) = stack
                .iter_mut()
                .rev()
                .find(|frame| matches!(frame, Frame::Key(_)))
            {
                let value = match kind.as_str() {
                    // Decimal in the XML (the `.ini` files write hexadecimal).
                    "dword" => text.trim().parse::<u32>().ok().map(Value::Number),
                    "array" => Some(Value::Lines(items)),
                    "string" => Some(Value::Text(text)),
                    _ => None,
                };
                if let Some(value) = value {
                    parent.raw.put(&name, value);
                }
            }
        }
        Frame::Item(text) => {
            if let Some(Frame::Value { items, .. }) = stack.last_mut() {
                items.push(text.trim().to_string());
            }
        }
        Frame::Other => {}
    }
    Ok(())
}

/// The predefined entities and numeric references; nothing else expands.
fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';').filter(|semi| *semi <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|n| n.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A session has a protocol, a host name or a serial port; a folder has
/// none of them.
fn is_session(key: &Key) -> bool {
    ["Protocol Name", "Hostname", "Com Port"]
        .iter()
        .any(|name| key.raw.values.contains_key(*name))
}

fn walk(folder: &Key, path: &mut Vec<String>, out: &mut Vec<Session>) {
    for key in &folder.keys {
        // The session SecureCRT's others start from, at the top.
        if path.is_empty() && key.name.eq_ignore_ascii_case("Default") {
            continue;
        }
        if is_session(key) {
            let mut session = map_session(&key.raw, path.clone(), key.name.clone(), None);
            session.source = join_source(path, &key.name);
            out.push(session);
        } else if !key.keys.is_empty() {
            path.push(key.name.clone());
            walk(key, path, out);
            path.pop();
        }
    }
}

// --- The mapping --------------------------------------------------------------

/// Reads one setting from text as a host file would, or says it is not used.
fn apply(
    left_out: &mut Vec<String>,
    path: &[&str],
    kind: TextKind,
    value: &str,
    what: &str,
) -> Option<Settings> {
    match settings_from_text(path, kind, value) {
        Ok(parsed) => Some(parsed),
        Err(reason) => {
            left_out.push(format!("{what} {value} is not used: {reason}"));
            None
        }
    }
}

/// What a session of SecureCRT becomes.
fn map_session(raw: &Raw, folders: Vec<String>, name: String, line: Option<usize>) -> Session {
    let source = join_source(&folders, &name);
    let mut session = Session {
        key: names::folded(&source),
        source,
        line,
        folders,
        name,
        ..Session::default()
    };

    let protocol = raw
        .text("Protocol Name")
        .map(str::to_lowercase)
        .unwrap_or_else(|| {
            if raw.text("Com Port").is_some() && raw.text("Hostname").is_none() {
                "serial".into()
            } else {
                "ssh2".into()
            }
        });
    let mut settings = Settings::default();
    let mut left_out: Vec<String> = Vec::new();
    match protocol.as_str() {
        "ssh2" | "telnet" => {
            let ssh = protocol == "ssh2";
            session.address = raw.text("Hostname").unwrap_or_default().to_string();
            settings.protocol = apply(
                &mut left_out,
                &["protocol"],
                TextKind::Choice,
                if ssh { "ssh" } else { "telnet" },
                "the protocol",
            )
            .and_then(|parsed| parsed.protocol);
            let port = raw.number(if ssh { "[SSH2] Port" } else { "Port" });
            if let Some(port) = port.filter(|port| *port != 0) {
                settings.port = apply(
                    &mut left_out,
                    &["port"],
                    TextKind::Number,
                    &port.to_string(),
                    "the port",
                )
                .and_then(|parsed| parsed.port);
            }
            if ssh {
                left_out.extend(old_only_algorithms(raw));
            }
        }
        "serial" => {
            let port = raw.text("Com Port").unwrap_or_default();
            session.address = port.to_string();
            settings.protocol = Some(crate::workspace::Protocol::Serial);
            let mut serial = settings.serial.clone();
            if let Some(parsed) = apply(
                &mut left_out,
                &["serial", "port"],
                TextKind::Text,
                port,
                "the serial port",
            ) {
                serial.port = parsed.serial.port;
            }
            if let Some(baud) = raw.number("Baud Rate") {
                if let Some(parsed) = apply(
                    &mut left_out,
                    &["serial", "baud_rate"],
                    TextKind::Number,
                    &baud.to_string(),
                    "the baud rate",
                ) {
                    serial.baud_rate = parsed.serial.baud_rate;
                }
            }
            if let Some(bits) = raw.number("Data Bits") {
                if let Some(parsed) = apply(
                    &mut left_out,
                    &["serial", "data_bits"],
                    TextKind::Number,
                    &bits.to_string(),
                    "the data bits",
                ) {
                    serial.data_bits = parsed.serial.data_bits;
                }
            }
            if let Some(parity) = raw.number("Parity") {
                let word = ["none", "odd", "even", "mark", "space"].get(parity as usize);
                match word {
                    Some(word) => {
                        if let Some(parsed) = apply(
                            &mut left_out,
                            &["serial", "parity"],
                            TextKind::Choice,
                            word,
                            "the parity",
                        ) {
                            serial.parity = parsed.serial.parity;
                        }
                    }
                    None => left_out.push(format!("the parity code {parity} is not known")),
                }
            }
            if let Some(stop) = raw.number("Stop Bits") {
                // SecureCRT: 0 is one stop bit, 1 one and a half, 2 two.
                match stop {
                    0 | 2 => {
                        let bits = if stop == 0 { "1" } else { "2" };
                        if let Some(parsed) = apply(
                            &mut left_out,
                            &["serial", "stop_bits"],
                            TextKind::Number,
                            bits,
                            "the stop bits",
                        ) {
                            serial.stop_bits = parsed.serial.stop_bits;
                        }
                    }
                    _ => left_out.push("1.5 stop bits have no equivalent".into()),
                }
            }
            // The keys of the line's flow control are not confirmed against a
            // real file (DTR and RTS are on in a default session), so none is
            // guessed: the host keeps its default.
            if raw
                .values
                .keys()
                .any(|key| key.to_lowercase().contains("flow"))
            {
                left_out.push(
                    "the flow control is not imported: set it in the host's serial settings".into(),
                );
            }
            settings.serial = serial;
        }
        "ssh1" => session.unsupported = Some("SSH1 is not supported".into()),
        other => {
            session.unsupported = Some(format!(
                "the protocol {} is not supported",
                raw.text("Protocol Name").unwrap_or(other)
            ));
        }
    }

    // The terminal type, when there is an equivalent.
    if let Some(emulation) = raw.text("Emulation") {
        let word = match emulation.to_lowercase().as_str() {
            "xterm" => Some("xterm"),
            "vt100" => Some("vt100"),
            "ansi" => Some("ansi"),
            "linux" => Some("linux"),
            _ => None,
        };
        match word
            .and_then(|word| settings_from_text(&["terminal_type"], TextKind::Choice, word).ok())
        {
            Some(parsed) => settings.terminal_type = parsed.terminal_type,
            None => left_out.push(format!(
                "the emulation {emulation} has no equivalent terminal type"
            )),
        }
    }

    // The username, a jump host and the description.
    session.username = raw.text("Username").map(str::to_string);
    if let Some(firewall) = raw.text("Firewall Name") {
        if !firewall.eq_ignore_ascii_case("none") {
            match firewall
                .get(..8)
                .filter(|head| head.eq_ignore_ascii_case("session:"))
            {
                Some(_) => {
                    let target = firewall[8..].trim().replace('\\', "/");
                    let target = target.trim_matches('/');
                    if !target.is_empty() {
                        session.jump = Some(names::folded(target));
                    }
                }
                None => left_out.push(format!(
                    "the firewall {firewall} is not supported: only a session can be a jump host"
                )),
            }
        }
    }
    let lines = raw.lines("Description");
    if let Some(field) = description(&lines.join(" ")) {
        session.fields.push(field);
    }
    if raw.scripts {
        left_out.push("its logon script and send strings are not imported".into());
    }
    if raw.stored_login {
        left_out.push(
            "a stored password or passphrase was left behind: it is never read or imported; \
             set up the credential profile"
                .into(),
        );
    }
    session.settings = settings;
    session.left_out = left_out
        .into_iter()
        .map(|reason| cap_reason(&reason))
        .collect();
    session
}

/// The notes for the algorithm lists of a session that hold only old
/// algorithms (nothing modern for their kind). A list that holds old ones
/// next to modern ones is SecureCRT's default and says nothing.
fn old_only_algorithms(raw: &Raw) -> Vec<String> {
    const OLD: [&str; 8] = [
        "group1-sha1",
        "group-exchange-sha1",
        "-cbc",
        "3des",
        "arcfour",
        "blowfish",
        "hmac-md5",
        "ssh-dss",
    ];
    const KINDS: [(&str, &str); 4] = [
        ("key exchange", "key exchange"),
        ("cipher list", "cipher"),
        ("mac list", "MAC"),
        ("host key algorithm", "host key"),
    ];
    let mut notes = Vec::new();
    for (word, kind) in KINDS {
        for (key, value) in &raw.values {
            if !key.to_lowercase().contains(word) {
                continue;
            }
            let Value::Text(text) = value else { continue };
            // The GSS entries are neither old nor modern.
            let names: Vec<&str> = text
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty() && !name.to_lowercase().starts_with("gss"))
                .collect();
            let old = |name: &&str| OLD.iter().any(|old| name.to_lowercase().contains(old));
            if !names.is_empty() && names.iter().all(old) {
                notes.push(format!(
                    "its {kind} list holds only old algorithms ({}): Legacy crypto is not \
                     turned on for you; turn it on in the host's settings if the device \
                     needs it",
                    names.join(", ")
                ));
            }
        }
    }
    notes.sort();
    notes
}
