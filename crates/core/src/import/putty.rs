//! PuTTY and KiTTY import (#139): the saved sessions of PuTTY's registry
//! (`HKCU\Software\SimonTatham\PuTTY\Sessions`) and KiTTY's
//! (`HKCU\Software\9bis.com\KiTTY\Sessions`, KiTTY when it is not portable),
//! of a `.reg` export of either, of `~/.putty/sessions` and of KiTTY's
//! `Sessions` folder.
//!
//! The layout is that of PuTTY's own documentation and source (`settings.c`),
//! and was not checked against real files when this was written:
//!
//! - a session is a name (URL-escaped: `%20` is a space) and a list of named
//!   values. PuTTY has no folders; KiTTY's `Sessions` folder may have
//!   subfolders, which become folders;
//! - a registry export is text (UTF-16 with a mark, or ANSI for `REGEDIT4`):
//!   `[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\name]` then
//!   `"HostName"="host"` (a backslash or quote is written `\\` or `\"`) and
//!   `"PortNumber"=dword:00000016`. **A dword is hexadecimal** here; the
//!   registry itself is read through its Unicode functions
//!   (`registry.rs`), not `reg query`, whose output is in the console's code
//!   page;
//! - a session file of PuTTY on Linux is `Key=Value` lines, the value as it is
//!   (nothing is escaped); KiTTY writes
//!   `Key\Value\` (its values are URL-escaped like the names). **Numbers in
//!   these files are decimal**;
//! - `Default Settings` is the template of new sessions, not a session, and
//!   is left out.
//!
//! Read per session: `HostName` (`user@host` gives the username too),
//! `PortNumber`, `Protocol` (`ssh`, `telnet`, `raw` and `serial`;
//! `rlogin` is listed as not supported), `UserName`, `TerminalType`,
//! `BackspaceIsDelete`, the serial line (`SerialLine`, `SerialSpeed`,
//! `SerialDataBits`, `SerialStopHalfbits`, `SerialParity`,
//! `SerialFlowControl`), and the algorithm lists `Cipher`, `KEX` and
//! `HostKey`: **Legacy crypto is turned on only when `Cipher` puts DES or
//! Arcfour, or `KEX` puts `dh-group1-sha1`, above its `WARN`
//! marker**, which PuTTY's own default lists never do (they do offer DSA
//! above `WARN` in `HostKey`, so that list is not read for it). `PublicKeyFile` and a
//! proxy are listed, not imported, except an SSH proxy that forwards the
//! connection (`ProxyMethod` 6, PuTTY's jump host): when its `ProxyHost` is
//! the name of another SSH session, or the host and port of exactly one
//! (logged in as `ProxyUsername` when both name a user), that session is
//! the jump host; otherwise it is listed with the reason.
//!
//! **Stored logins are never read**: a value whose name says password,
//! passphrase, secret or token (PuTTY's `ProxyPassword`, KiTTY's `Password`)
//! and KiTTY's `Autocommand` (it may type one) are dropped as the file is
//! read, so no later step can show or write them.

use std::path::Path;

use super::sessions::{decode_text, Session};
use super::{cap_reason, read_reason};
use crate::names;
use crate::workspace::import::{settings_from_text, TextKind};
use crate::workspace::Settings;

#[cfg(windows)]
mod registry;

/// The largest file read, in bytes (also what a folder of session files or
/// the registry may hold in all), the largest session file, the most
/// sessions kept (and entries of a folder looked at) and the deepest folders
/// followed.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SESSIONS: usize = 200_000;
const MAX_DEPTH: usize = 64;
const MAX_USER: usize = 256;

/// What cannot be read at all.
#[derive(Debug, thiserror::Error)]
pub enum PuttyError {
    #[error("cannot read the PuTTY sessions: {0}")]
    Io(String),
    #[error("the file is not UTF-8 or UTF-16 text")]
    NotText,
    #[error("there are no PuTTY sessions here: choose a .reg export of the Sessions key, or a folder of session files")]
    NoSessions,
    #[error("there are more than {MAX_SESSIONS} sessions: import a smaller set")]
    TooMany,
    #[error(
        "the sessions take more than {} MiB in all: choose PuTTY's or KiTTY's own sessions \
         folder, or a smaller set",
        MAX_BYTES / 1024 / 1024
    )]
    TooLarge,
    #[error("PuTTY's sessions are read from the registry only on Windows: choose a .reg export or the sessions folder")]
    NoRegistry,
}

/// The sessions of PuTTY or KiTTY.
#[derive(Debug, Clone, Default)]
pub struct Putty {
    pub sessions: Vec<Session>,
}

impl Putty {
    /// Reads a `.reg` export, a single session file, or a folder of session
    /// files (`~/.putty/sessions`, KiTTY's `Sessions`).
    pub fn read(path: &Path) -> Result<Self, PuttyError> {
        let meta = std::fs::metadata(path).map_err(|e| PuttyError::Io(read_reason(&e)))?;
        let mut found = Found::default();
        if meta.is_dir() {
            let mut budget = Budget {
                entries: 0,
                bytes: MAX_BYTES,
            };
            read_dir(path, &mut Vec::new(), &mut budget, &mut found)?;
        } else {
            if meta.len() > MAX_BYTES {
                return Err(PuttyError::Io(format!(
                    "the file is larger than {} MiB",
                    MAX_BYTES / 1024 / 1024
                )));
            }
            let bytes = std::fs::read(path).map_err(|e| PuttyError::Io(read_reason(&e)))?;
            let text = decode_text(&bytes).ok_or(PuttyError::NotText)?;
            if is_reg(&text) {
                return Self::parse_reg(&text);
            }
            let stem = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Some(session) = file_session(&stem, &text, &[]) {
                found.add(session);
            }
        }
        found.finish()
    }

    /// The sessions of a `.reg` export.
    pub fn parse_reg(text: &str) -> Result<Self, PuttyError> {
        let mut found = Found::default();
        let mut current: Option<(String, Raw)> = None;
        let mut flush = |current: &mut Option<(String, Raw)>| -> Result<(), PuttyError> {
            if let Some((name, raw)) = current.take() {
                found.push(&name, &raw, &[])?;
            }
            Ok(())
        };
        for line in text.lines() {
            let line = line.trim_start_matches('\u{FEFF}').trim();
            if let Some(key) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                flush(&mut current)?;
                current = session_key(key).map(|name| (unmunge(name), Raw::default()));
                continue;
            }
            let Some((_, raw)) = current.as_mut() else {
                continue;
            };
            let Some(rest) = line.strip_prefix('"') else {
                continue;
            };
            let Some((name, value)) = split_quoted(rest) else {
                continue;
            };
            let value = value.trim();
            if let Some(quoted) = value.strip_prefix('"') {
                if let Some(text) = quoted.strip_suffix('"') {
                    raw.put(&name, Value::Text(unescape_reg(text)));
                }
            } else if let Some(hex) = value.strip_prefix("dword:") {
                if let Ok(number) = u32::from_str_radix(hex.trim(), 16) {
                    raw.put(&name, Value::Num(number));
                }
            }
        }
        flush(&mut current)?;
        found.finish()
    }

    /// Reads PuTTY's and KiTTY's sessions from this user's registry
    /// (Windows only): [`PUTTY_KEY`], then [`KITTY_KEY`].
    pub fn read_registry() -> Result<Self, PuttyError> {
        Self::read_registry_keys(&[PUTTY_KEY, KITTY_KEY])
    }

    /// Reads the sessions below these keys of `HKEY_CURRENT_USER`, in
    /// order; a key that is not there is passed over. For the tests, which
    /// write their own key.
    #[doc(hidden)]
    #[cfg(windows)]
    pub fn read_registry_keys(paths: &[&str]) -> Result<Self, PuttyError> {
        let io = |reason: String| PuttyError::Io(reason);
        let mut found = Found::default();
        let mut budget = MAX_BYTES;
        for path in paths {
            let Some(sessions) = registry::open_user_key(path).map_err(io)? else {
                continue;
            };
            let names = sessions
                .subkeys(MAX_SESSIONS)
                .map_err(|error| error.map_or(PuttyError::TooMany, io))?;
            for name in names {
                // Gone since it was listed.
                let Some(key) = sessions.open(&name).map_err(io)? else {
                    continue;
                };
                let values = key
                    .values(MAX_FILE_BYTES as usize, &mut budget)
                    .map_err(|error| error.map_or(PuttyError::TooLarge, io))?;
                let mut raw = Raw::default();
                for (value_name, data) in values {
                    let value = match data {
                        registry::Data::Text(text) => Value::Text(text),
                        registry::Data::Number(number) => Value::Num(number),
                    };
                    raw.put(&value_name, value);
                }
                found.push(&unmunge(&name), &raw, &[])?;
            }
        }
        found.finish()
    }

    /// Reads the sessions below these keys of `HKEY_CURRENT_USER` (Windows
    /// only).
    #[doc(hidden)]
    #[cfg(not(windows))]
    pub fn read_registry_keys(_paths: &[&str]) -> Result<Self, PuttyError> {
        Err(PuttyError::NoRegistry)
    }
}

/// Where PuTTY keeps its sessions, below `HKEY_CURRENT_USER`.
pub const PUTTY_KEY: &str = r"Software\SimonTatham\PuTTY\Sessions";
/// Where KiTTY keeps its sessions when it is not portable.
pub const KITTY_KEY: &str = r"Software\9bis.com\KiTTY\Sessions";

/// Sessions read so far, with the SSH proxy each one names.
#[derive(Default)]
struct Found {
    sessions: Vec<Session>,
    proxies: Vec<Option<SshProxy>>,
}

impl Found {
    fn add(&mut self, (session, proxy): (Session, Option<SshProxy>)) {
        self.sessions.push(session);
        self.proxies.push(proxy);
    }

    /// The session `name` of a registry key or export (not `Default
    /// Settings`, PuTTY's template).
    fn push(&mut self, name: &str, raw: &Raw, folders: &[String]) -> Result<(), PuttyError> {
        if name == "Default Settings" {
            return Ok(());
        }
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(PuttyError::TooMany);
        }
        self.add(map_session(raw, name, folders));
        Ok(())
    }

    /// The sessions, each SSH proxy made a jump host where it can be.
    fn finish(mut self) -> Result<Putty, PuttyError> {
        if self.sessions.is_empty() {
            return Err(PuttyError::NoSessions);
        }
        link_proxies(&mut self.sessions, &self.proxies);
        Ok(Putty {
            sessions: self.sessions,
        })
    }
}

/// A value of a session as the file gives it. A number from the registry is
/// a dword; the text of a file is decimal.
#[derive(Debug, Clone)]
enum Value {
    Text(String),
    Num(u32),
}

/// The values of one session that may be read.
#[derive(Debug, Default)]
struct Raw {
    values: Vec<(String, Value)>,
}

impl Raw {
    /// Keeps a value unless it is a stored login.
    fn put(&mut self, key: &str, value: Value) {
        if is_stored_login(key) {
            return;
        }
        self.values.push((key.to_string(), value));
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find_map(|(name, value)| match value {
                Value::Text(text) if name == key => Some(text.trim()),
                _ => None,
            })
    }

    /// A number: a dword, or the decimal text of a session file.
    fn number(&self, key: &str) -> Option<u32> {
        self.values.iter().rev().find_map(|(name, value)| {
            if name != key {
                return None;
            }
            match value {
                Value::Num(number) => Some(*number),
                Value::Text(text) => text.trim().parse().ok(),
            }
        })
    }
}

/// Whether a value's name says it holds a stored login.
fn is_stored_login(key: &str) -> bool {
    let key = key.to_lowercase();
    [
        "password",
        "passphrase",
        "passwd",
        "secret",
        "token",
        "autocommand",
    ]
    .iter()
    .any(|word| key.contains(word))
}

/// Whether the text is a registry export.
fn is_reg(text: &str) -> bool {
    let first = text
        .lines()
        .map(|line| line.trim_start_matches('\u{FEFF}').trim())
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    first.starts_with("Windows Registry Editor") || first == "REGEDIT4"
}

/// The name of the session a registry key is, when it is one.
fn session_key(key: &str) -> Option<&str> {
    // PuTTY's and KiTTY's (when it is not portable).
    const MARKS: [&str; 2] = [
        r"\simontatham\putty\sessions\",
        r"\9bis.com\kitty\sessions\",
    ];
    // `[-HKEY...]` deletes a key in a `.reg` file.
    if key.starts_with('-') {
        return None;
    }
    let lower = key.to_lowercase();
    let (at, mark) = MARKS
        .iter()
        .find_map(|mark| lower.find(mark).map(|at| (at, mark)))?;
    let name = &key[at + mark.len()..];
    (!name.is_empty() && !name.contains('\\')).then_some(name)
}

/// The text between quotes at the start of `rest` (after the opening quote),
/// and what follows the `=`.
fn split_quoted(rest: &str) -> Option<(String, &str)> {
    let mut name = String::new();
    let mut chars = rest.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => name.push(chars.next()?.1),
            '"' => return rest[at + 1..].strip_prefix('=').map(|value| (name, value)),
            c => name.push(c),
        }
    }
    None
}

/// A `.reg` string with `\\` and `\"` undone.
fn unescape_reg(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A name with `%XX` undone (PuTTY's own escaping of session names).
fn unmunge(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            if let Some(byte) = text
                .get(at + 1..at + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    match String::from_utf8(out) {
        Ok(text) => text,
        Err(error) => decode_text(error.as_bytes()).unwrap_or_default(),
    }
}

/// The session a file of `Key=Value` (PuTTY) or `Key\Value\` (KiTTY) lines
/// is, with its SSH proxy; none when the file is empty of values.
fn file_session(
    file_name: &str,
    text: &str,
    folders: &[String],
) -> Option<(Session, Option<SshProxy>)> {
    let name = unmunge(file_name);
    if name == "Default Settings" {
        return None;
    }
    let mut raw = Raw::default();
    for line in text.lines() {
        let line = line.trim_start_matches('\u{FEFF}').trim_end_matches('\r');
        let Some(at) = line.find(['=', '\\']) else {
            continue;
        };
        let key = &line[..at];
        if key.is_empty() {
            continue;
        }
        let rest = &line[at + 1..];
        let value = if line.as_bytes()[at] == b'\\' {
            // KiTTY: the value is escaped like a name and ends in a backslash.
            unmunge(rest.strip_suffix('\\').unwrap_or(rest))
        } else {
            // PuTTY on Linux writes the value as it is: nothing is escaped.
            rest.to_string()
        };
        raw.put(key, Value::Text(value));
    }
    if raw.values.is_empty() {
        return None;
    }
    Some(map_session(&raw, &name, folders))
}

/// What reading a folder may still take: entries looked at (files and
/// folders) and bytes of session files.
struct Budget {
    entries: usize,
    bytes: u64,
}

fn read_dir(
    dir: &Path,
    folders: &mut Vec<String>,
    budget: &mut Budget,
    out: &mut Found,
) -> Result<(), PuttyError> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| PuttyError::Io(read_reason(&e)))? {
        let Ok(entry) = entry else {
            continue;
        };
        // Every entry counts, folders too: a wrong folder (a home or a
        // drive) stops here, not after a walk through all of it.
        budget.entries += 1;
        if budget.entries > MAX_SESSIONS {
            return Err(PuttyError::TooMany);
        }
        entries.push(entry);
    }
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
            folders.push(unmunge(&name));
            read_dir(&entry.path(), folders, budget, out)?;
            folders.pop();
            continue;
        }
        let session_name = unmunge(&name);
        if session_name == "Default Settings" {
            continue;
        }
        let read = match std::fs::metadata(entry.path()) {
            Ok(meta) if meta.len() > MAX_FILE_BYTES => Err(format!(
                "the file is larger than {} MiB",
                MAX_FILE_BYTES / 1024 / 1024
            )),
            Ok(meta) if meta.len() > budget.bytes => return Err(PuttyError::TooLarge),
            _ => std::fs::read(entry.path())
                .map_err(|e| read_reason(&e))
                .and_then(|bytes| {
                    // What was read, whatever the size said before.
                    budget.bytes = budget.bytes.saturating_sub(bytes.len() as u64);
                    decode_text(&bytes).ok_or_else(|| "the file is not text".to_string())
                }),
        };
        let session = match read {
            Ok(text) => file_session(&name, &text, folders),
            Err(reason) => Some((unreadable(&session_name, folders, reason), None)),
        };
        if let Some(session) = session {
            out.add(session);
        }
    }
    Ok(())
}

fn unreadable(name: &str, folders: &[String], reason: String) -> Session {
    let source = source_of(name, folders);
    Session {
        key: names::folded(&source),
        source,
        folders: folders.to_vec(),
        name: name.to_string(),
        unsupported: Some(format!("cannot read the file: {reason}")),
        ..Session::default()
    }
}

fn source_of(name: &str, folders: &[String]) -> String {
    folders
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>()
        .join("/")
}

/// The name of a PuTTY proxy method.
fn proxy_name(method: u32) -> String {
    match method {
        1 => "SOCKS 4".into(),
        2 => "SOCKS 5".into(),
        3 => "HTTP".into(),
        4 => "Telnet".into(),
        5 => "a local command".into(),
        6..=8 => "SSH".into(),
        other => format!("method {other}"),
    }
}

/// The algorithms of a list above its `WARN` marker (all of it when there is
/// none): the ones PuTTY would try first.
fn preferred(list: &str) -> Vec<String> {
    let mut names = Vec::new();
    for name in list.split(',').map(|name| name.trim().to_lowercase()) {
        if name == "warn" {
            break;
        }
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

/// The old algorithms the lists name above their `WARN` marker. Only what
/// PuTTY's own default lists keep below it counts (DES and Arcfour
/// ciphers, the `dh-group1-sha1` key exchange): the default host key list
/// offers DSA above `WARN`, so DSA's place says nothing about the user.
fn old_preferred(raw: &Raw) -> Vec<String> {
    const OLD: [(&str, &[&str]); 2] = [
        ("Cipher", &["des", "arcfour"]),
        ("KEX", &["dh-group1-sha1"]),
    ];
    // PuTTY 0.58 to 0.67 saved these two key exchange lists as their
    // defaults, with `dh-group1-sha1` above `WARN`; PuTTY itself reads them
    // as the current default (`settings.c`, "Migration"), so they say nothing
    // about the user.
    const OLD_DEFAULT_KEX: [&str; 2] = [
        "dh-gex-sha1,dh-group14-sha1,dh-group1-sha1,rsa,WARN",
        "dh-group14-sha1,dh-group1-sha1,rsa,WARN,dh-gex-sha1",
    ];
    let mut found = Vec::new();
    for (key, old) in OLD {
        if let Some(list) = raw.text(key) {
            if key == "KEX"
                && OLD_DEFAULT_KEX
                    .iter()
                    .any(|default| list.trim().eq_ignore_ascii_case(default))
            {
                continue;
            }
            for name in preferred(list) {
                if old.contains(&name.as_str()) && !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    }
    found
}

/// An SSH proxy that forwards the connection (`ProxyMethod` 6): PuTTY's
/// jump host.
#[derive(Debug, Clone)]
struct SshProxy {
    /// A host name or address, or the name of a saved session.
    host: String,
    port: u16,
    /// Never shown: only used to choose between sessions.
    user: Option<String>,
}

/// PuTTY's proxy method that logs in to an SSH host and forwards the
/// connection through it.
const PROXY_SSH_FORWARD: u32 = 6;

/// What a PuTTY session becomes, and the SSH proxy it names.
fn map_session(raw: &Raw, name: &str, folders: &[String]) -> (Session, Option<SshProxy>) {
    let session = map_fields(raw, name, folders);
    let ssh = session.unsupported.is_none()
        && session.settings.protocol == Some(crate::workspace::Protocol::Ssh);
    let proxy = (ssh && raw.number("ProxyMethod") == Some(PROXY_SSH_FORWARD))
        .then(|| {
            let host = raw.text("ProxyHost").unwrap_or_default().to_string();
            let port = raw
                .number("ProxyPort")
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port != 0)
                .unwrap_or(22);
            let user = raw
                .text("ProxyUsername")
                .filter(|user| !user.is_empty())
                .map(str::to_string);
            SshProxy { host, port, user }
        })
        .filter(|proxy| !proxy.host.is_empty());
    (session, proxy)
}

/// The values of a PuTTY session.
fn map_fields(raw: &Raw, name: &str, folders: &[String]) -> Session {
    let source = source_of(name, folders);
    let mut session = Session {
        key: names::folded(&source),
        source,
        folders: folders.to_vec(),
        name: name.to_string(),
        ..Session::default()
    };
    let mut settings = Settings::default();
    let mut left_out: Vec<String> = Vec::new();

    let protocol = raw.text("Protocol").unwrap_or("ssh").to_lowercase();
    let protocol = if protocol.is_empty() {
        "ssh".to_string()
    } else {
        protocol
    };
    match protocol.as_str() {
        "ssh" | "telnet" | "raw" => {
            let host = raw.text("HostName").unwrap_or_default();
            // PuTTY accepts `user@host` in the host name box.
            let (embedded, host) = match host.rsplit_once('@') {
                Some((user, host)) => (Some(user.trim()), host.trim()),
                None => (None, host),
            };
            if host.is_empty() {
                session.unsupported = Some("the session has no host name".into());
                return finish(session, settings, left_out);
            }
            session.address = host.to_string();
            settings.protocol = settings_from_text(&["protocol"], TextKind::Choice, &protocol)
                .ok()
                .and_then(|parsed| parsed.protocol);
            if let Some(port) = raw.number("PortNumber").filter(|port| *port != 0) {
                match settings_from_text(&["port"], TextKind::Number, &port.to_string()) {
                    Ok(parsed) => settings.port = parsed.port,
                    Err(reason) => left_out.push(format!("the port {port} is not used: {reason}")),
                }
            }
            let user = raw
                .text("UserName")
                .filter(|user| !user.is_empty())
                .or(embedded.filter(|user| !user.is_empty()));
            match user {
                // `user:password@host` is not PuTTY's syntax: never keep what may be one.
                Some(user) if user.contains(':') => left_out.push(
                    "the username has a colon (it may hold a password) and is not used".into(),
                ),
                Some(user) if user.chars().count() > MAX_USER => left_out.push(format!(
                    "the username is longer than {MAX_USER} characters and is not used"
                )),
                Some(user) => session.username = Some(user.to_string()),
                None => {}
            }
            if protocol == "ssh" {
                let old = old_preferred(raw);
                if !old.is_empty() {
                    settings.legacy_crypto = Some(true);
                    left_out.push(format!(
                        "it asks for old algorithms ({}) before PuTTY's warning line: Legacy \
                         crypto is turned on",
                        old.join(", ")
                    ));
                }
                if let Some(key) = raw.text("PublicKeyFile").filter(|key| !key.is_empty()) {
                    left_out.push(format!(
                        "the private key file {key} is not imported: choose it (PuTTY's .ppk \
                         is read) when you set up the credential profile"
                    ));
                }
            }
        }
        "serial" => {
            settings.protocol = Some(crate::workspace::Protocol::Serial);
            let line = raw.text("SerialLine").unwrap_or_default();
            if line.is_empty() {
                session.unsupported = Some("the session has no serial line".into());
                return finish(session, settings, left_out);
            }
            session.address = line.to_string();
            match settings_from_text(&["serial", "port"], TextKind::Text, line) {
                Ok(parsed) => settings.serial.port = parsed.serial.port,
                Err(reason) => {
                    session.unsupported = Some(cap_reason(&format!(
                        "the serial line {line} is not usable: {reason}"
                    )));
                    return finish(session, settings, left_out);
                }
            }
            for (key, path, what) in [
                ("SerialSpeed", "baud_rate", "speed"),
                ("SerialDataBits", "data_bits", "data bits"),
            ] {
                let Some(number) = raw.number(key) else {
                    continue;
                };
                match settings_from_text(&["serial", path], TextKind::Number, &number.to_string()) {
                    Ok(parsed) if path == "baud_rate" => {
                        settings.serial.baud_rate = parsed.serial.baud_rate
                    }
                    Ok(parsed) => settings.serial.data_bits = parsed.serial.data_bits,
                    Err(reason) => {
                        left_out.push(format!("the {what} {number} is not used: {reason}"))
                    }
                }
            }
            // The stop bits are kept in half bits: 2 is one, 4 is two.
            match raw.number("SerialStopHalfbits") {
                Some(2) => settings.serial.stop_bits = Some(1),
                Some(4) => settings.serial.stop_bits = Some(2),
                Some(other) => left_out.push(format!(
                    "the stop bits ({} bits) are not imported: set them in the host's serial \
                     settings",
                    f64::from(other) / 2.0
                )),
                None => {}
            }
            // 0 none, 1 odd, 2 even, 3 mark, 4 space.
            if let Some(code) = raw.number("SerialParity") {
                let word = ["none", "odd", "even", "mark", "space"].get(code as usize);
                match word {
                    Some(word) => {
                        if let Ok(parsed) =
                            settings_from_text(&["serial", "parity"], TextKind::Choice, word)
                        {
                            settings.serial.parity = parsed.serial.parity;
                        }
                    }
                    None => left_out.push(format!("the parity code {code} is not known")),
                }
            }
            // 0 none, 1 XON/XOFF, 2 RTS/CTS, 3 DSR/DTR.
            if let Some(code) = raw.number("SerialFlowControl") {
                let word = match code {
                    0 => Some("none"),
                    1 => Some("software"),
                    2 => Some("hardware"),
                    _ => None,
                };
                match word {
                    Some(word) => {
                        if let Ok(parsed) =
                            settings_from_text(&["serial", "flow_control"], TextKind::Choice, word)
                        {
                            settings.serial.flow_control = parsed.serial.flow_control;
                        }
                    }
                    None => left_out.push(
                        "the flow control (DSR/DTR) is not imported: set it in the host's serial \
                         settings"
                            .into(),
                    ),
                }
            }
        }
        other => {
            session.unsupported = Some(format!(
                "the PuTTY protocol {other} is not supported (only SSH, Telnet, Raw and Serial)"
            ));
            return finish(session, settings, left_out);
        }
    }

    if protocol != "serial" {
        if let Some(word) = raw.text("TerminalType").filter(|word| !word.is_empty()) {
            match settings_from_text(&["terminal_type"], TextKind::Choice, word) {
                Ok(parsed) => settings.terminal_type = parsed.terminal_type,
                Err(_) => left_out.push(format!("the terminal type {word} has no equivalent")),
            }
        }
        // `BackspaceIsDelete`: 1 sends Delete, 0 sends ^H.
        if let Some(delete) = raw.number("BackspaceIsDelete") {
            let word = if delete == 0 { "control-h" } else { "delete" };
            if let Ok(parsed) = settings_from_text(&["backspace"], TextKind::Choice, word) {
                settings.backspace = parsed.backspace;
            }
        }
        // An SSH session's SSH forwarding proxy is its jump host
        // (`link_proxies`), with a note when it cannot be.
        let jump = protocol == "ssh"
            && raw.number("ProxyMethod") == Some(PROXY_SSH_FORWARD)
            && !raw.text("ProxyHost").unwrap_or_default().is_empty();
        if let Some(method) = raw
            .number("ProxyMethod")
            .filter(|method| *method != 0 && !jump)
        {
            let host = raw.text("ProxyHost").unwrap_or_default();
            let port = raw.number("ProxyPort").map(|port| format!(":{port}"));
            left_out.push(format!(
                "the proxy ({} {}{}) is not imported: set up the connection by hand",
                proxy_name(method),
                host,
                port.unwrap_or_default()
            ));
        }
    }
    finish(session, settings, left_out)
}

fn finish(mut session: Session, settings: Settings, left_out: Vec<String>) -> Session {
    session.settings = settings;
    session.left_out = left_out
        .into_iter()
        .map(|reason| cap_reason(&reason))
        .collect();
    session
}

/// Makes each session's SSH proxy its jump host: the session the proxy
/// names (PuTTY takes a saved session's name as the proxy host), else the
/// one SSH session with that host and port (logged in as the proxy's user,
/// when both name one). Else a note says why not; the proxy's username is
/// never shown.
fn link_proxies(sessions: &mut [Session], proxies: &[Option<SshProxy>]) {
    use std::collections::HashMap;
    let usable = |session: &Session| {
        session.unsupported.is_none()
            && session.settings.protocol == Some(crate::workspace::Protocol::Ssh)
    };
    // The SSH sessions by name and by host and port: their key and user.
    type Candidate = (String, Option<String>);
    let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
    let mut by_endpoint: HashMap<(String, u16), Vec<Candidate>> = HashMap::new();
    for session in sessions.iter().filter(|session| usable(session)) {
        by_name
            .entry(names::folded(&session.name))
            .or_default()
            .push(session.key.clone());
        by_endpoint
            .entry((
                session.address.to_lowercase(),
                session.settings.port.unwrap_or(22),
            ))
            .or_default()
            .push((session.key.clone(), session.username.clone()));
    }
    for (session, proxy) in sessions.iter_mut().zip(proxies) {
        let Some(proxy) = proxy else { continue };
        let at = format!("{}:{}", proxy.host, proxy.port);
        let named = by_name
            .get(&names::folded(&proxy.host))
            .map_or(&[][..], Vec::as_slice);
        let all = by_endpoint
            .get(&(proxy.host.to_lowercase(), proxy.port))
            .map_or(&[][..], Vec::as_slice);
        let matching: Vec<&String> = if named.is_empty() {
            all.iter()
                .filter(|(_, user)| match (&proxy.user, user) {
                    (Some(wanted), Some(user)) => wanted == user,
                    _ => true,
                })
                .map(|(key, _)| key)
                .collect()
        } else {
            named.iter().collect()
        };
        let note = match matching.as_slice() {
            [key] if **key == session.key => {
                format!("the SSH proxy {at} is this session itself: set its Jump host by hand")
            }
            [key] => {
                session.jump = Some((*key).clone());
                continue;
            }
            [] if all.is_empty() => format!(
                "the SSH proxy {at} is not a session here: add it as a host and set this \
                 host's Jump host"
            ),
            [] => format!(
                "the SSH proxy {at} is a session here, but logged in as another user: set this \
                 host's Jump host by hand"
            ),
            _ => format!(
                "several sessions here are the SSH proxy {at}: set this host's Jump host by hand"
            ),
        };
        session.left_out.push(cap_reason(&note));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_logins_are_named_by_these_words_in_any_case() {
        for key in [
            "Password",
            "ProxyPassword",
            "PassPhrase",
            "passwd",
            "SecretKey",
            "ApiToken",
            "Autocommand",
            "AUTOCOMMANDCR",
        ] {
            assert!(is_stored_login(key), "{key}");
        }
        for key in [
            "HostName",
            "UserName",
            "ProxyUsername",
            "PublicKeyFile",
            "KEX",
            "Cipher",
            "HostKey",
            "PortNumber",
            "TerminalType",
        ] {
            assert!(!is_stored_login(key), "{key}");
        }
    }

    #[test]
    fn a_stored_login_never_reaches_the_values_of_a_session() {
        let mut raw = Raw::default();
        raw.put("HostName", Value::Text("192.0.2.1".into()));
        raw.put("ProxyPassword", Value::Text("MADE-UP".into()));
        raw.put("Password", Value::Text("MADE-UP".into()));
        raw.put("Autocommand", Value::Text("MADE-UP".into()));
        assert_eq!(raw.values.len(), 1);
        assert!(!format!("{:?}", raw.values).contains("MADE-UP"));
    }
}
