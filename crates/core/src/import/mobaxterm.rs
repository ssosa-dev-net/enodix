//! MobaXterm import (#140): the sessions of a `.mxtsessions` export or of the
//! `[Bookmarks]` sections of `MobaXterm.ini`.
//!
//! Both are the same INI text (Windows-1252, or UTF-8 or UTF-16 with a mark).
//! `[Bookmarks]` and `[Bookmarks_N]` are folders: `SubRep=` is the folder's
//! path (`Lab\Routers`, empty for the top). Each other line of such a section
//! is a session, `Name=` then `#`-separated groups: the reconnect prefix, the
//! icon, the session settings (`%`-separated: their first value is the
//! session type), the terminal settings, the start mode, the comment and the
//! tab colour. The layout is that described in the community's notes on the
//! format (MobaXterm documents none), and was not checked against a real
//! export when this was written:
//!
//! - session type `0` is SSH, `1` Telnet, `8` Serial; every other type (RDP,
//!   VNC, SFTP, FTP, a shell, a browser, ...) is listed as not supported;
//! - SSH settings: `1` host, `2` port, `3` username (`<default>` is none),
//!   `8` to `10` the SSH gateway (host, port, username), `14` the private
//!   key file; Telnet: `1` host, `2` port; Serial: `8` the port name and `2`
//!   the speed;
//! - terminal settings: `13` the terminal type;
//! - the comment is the description (`__DIEZE__` stands for `#`).
//!
//! A gateway is a host, not a session: it becomes the jump host when it is
//! the host (and port) of another SSH session of the file, else it is listed.
//! The key file is listed, never read. **Passwords are never read**: only
//! `[Bookmarks*]` sections are parsed, so the `[Passwords]` and similar
//! sections (stored encrypted under MobaXterm's master password) are skipped
//! unseen, and the preview says so when the file has them.
//!
//! Numbers: every number in these files is decimal.

use std::path::Path;

use super::sessions::{decode_text, description, Session};
use super::{cap_reason, read_reason};
use crate::names;
use crate::workspace::import::{settings_from_text, TextKind};
use crate::workspace::Settings;

/// The largest file read, in bytes, and the most sessions kept.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SESSIONS: usize = 200_000;

/// What cannot be read at all.
#[derive(Debug, thiserror::Error)]
pub enum MobaXtermError {
    #[error("cannot read the MobaXterm file: {0}")]
    Io(String),
    #[error("the file is not UTF-8 or UTF-16 text: save it as UTF-8 and read it again")]
    NotText,
    #[error("there is no [Bookmarks] section in this file: export the sessions (Sessions, Export) or choose MobaXterm.ini")]
    NoBookmarks,
    #[error("the file holds more than {MAX_SESSIONS} sessions: import a smaller export")]
    TooMany,
}

/// The sessions of a MobaXterm export or `MobaXterm.ini`.
#[derive(Debug, Clone, Default)]
pub struct MobaXterm {
    pub sessions: Vec<Session>,
}

impl MobaXterm {
    /// Reads the `.mxtsessions` or `MobaXterm.ini` file at `path`.
    pub fn read(path: &Path) -> Result<Self, MobaXtermError> {
        let meta = std::fs::metadata(path).map_err(|e| MobaXtermError::Io(read_reason(&e)))?;
        if !meta.is_file() {
            return Err(MobaXtermError::Io(
                "choose the export (.mxtsessions) or MobaXterm.ini, not a folder".into(),
            ));
        }
        if meta.len() > MAX_BYTES {
            return Err(MobaXtermError::Io(format!(
                "the file is larger than {} MiB",
                MAX_BYTES / 1024 / 1024
            )));
        }
        let bytes = std::fs::read(path).map_err(|e| MobaXtermError::Io(read_reason(&e)))?;
        Self::parse(&decode_text(&bytes).ok_or(MobaXtermError::NotText)?)
    }

    /// The sessions of the text of a file.
    pub fn parse(text: &str) -> Result<Self, MobaXtermError> {
        let mut sessions: Vec<Session> = Vec::new();
        let mut gateways: Vec<Option<Gateway>> = Vec::new();
        let mut folders: Vec<String> = Vec::new();
        let mut in_bookmarks = false;
        let mut saw_bookmarks = false;
        let mut has_passwords = false;
        for (index, line) in text.lines().enumerate() {
            let line = line.trim_start_matches('\u{FEFF}').trim_end_matches('\r');
            let trimmed = line.trim();
            if let Some(section) = trimmed
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                let lower = section.to_lowercase();
                in_bookmarks = lower == "bookmarks"
                    || lower
                        .strip_prefix("bookmarks_")
                        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
                saw_bookmarks |= in_bookmarks;
                has_passwords |= lower.contains("password") || lower.contains("credential");
                folders.clear();
                continue;
            }
            // Other sections (passwords, settings, ...) are never read.
            if !in_bookmarks {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            match name.trim() {
                "SubRep" => {
                    folders = value
                        .split('\\')
                        .map(|name| name.trim().to_string())
                        .filter(|name| !name.is_empty())
                        .collect();
                }
                "ImgNum" => {}
                "" => {}
                name => {
                    if sessions.len() >= MAX_SESSIONS {
                        return Err(MobaXtermError::TooMany);
                    }
                    let (session, gateway) = map_session(name, value, &folders, index + 1);
                    sessions.push(session);
                    gateways.push(gateway);
                }
            }
        }
        if !saw_bookmarks {
            return Err(MobaXtermError::NoBookmarks);
        }
        link_gateways(&mut sessions, &gateways);
        if has_passwords {
            for session in &mut sessions {
                if session.unsupported.is_none() && session.username.is_some() {
                    session.left_out.push(
                        "the passwords the file stores are never read: set up the credential \
                         profile"
                            .into(),
                    );
                }
            }
        }
        Ok(Self { sessions })
    }
}

/// The SSH gateway of a session.
#[derive(Debug, Clone)]
struct Gateway {
    host: String,
    port: u16,
    /// The user the gateway is logged in as; none for `<default>` or empty.
    user: Option<String>,
}

/// The text of a field with MobaXterm's escapes undone.
fn unescape(text: &str) -> String {
    text.replace("__PIPE__", "|")
        .replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__DIEZE__", "#")
        .replace("__PERCENT__", "%")
}

/// The path of a key file as written: `_CurrentDrive_` is MobaXterm's own
/// drive, which is not known here, so it is left as it is.
fn key_path(text: &str) -> String {
    unescape(text)
}

/// A user as MobaXterm writes it: `<default>` and empty are none.
fn user_of(text: &str) -> Option<String> {
    let user = unescape(text);
    (!user.is_empty() && !user.eq_ignore_ascii_case("<default>")).then_some(user)
}

/// The longest username a session keeps (a profile is named after it).
const MAX_USER: usize = 256;

/// The name of a serial port at the start of what MobaXterm saved, and the
/// rest: its list shows `COM3  (USB Serial Port (COM3))`. A value that is
/// only the description, `(USB Serial Port)` as saved for a device that
/// was unplugged, names no port: the port is empty.
fn serial_port(text: &str) -> (&str, &str) {
    let text = text.trim();
    if text.starts_with('(') {
        return ("", text);
    }
    match text.find(char::is_whitespace) {
        Some(end) => (&text[..end], text[end..].trim()),
        None => (text, ""),
    }
}

/// What a session line of MobaXterm becomes.
fn map_session(
    name: &str,
    value: &str,
    folders: &[String],
    line: usize,
) -> (Session, Option<Gateway>) {
    let source = folders
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>()
        .join("/");
    let mut session = Session {
        key: names::folded(&source),
        source,
        line: Some(line),
        folders: folders.to_vec(),
        name: unescape(name),
        ..Session::default()
    };
    let mut gateway = None;
    let groups: Vec<&str> = value.split('#').collect();
    let Some(settings_group) = groups.get(2) else {
        session.unsupported = Some("the line is not a session of MobaXterm".into());
        return (session, gateway);
    };
    let fields: Vec<&str> = settings_group.split('%').collect();
    let field = |index: usize| fields.get(index).copied().unwrap_or_default().trim();
    let terminal: Vec<&str> = groups.get(3).map_or(Vec::new(), |g| g.split('%').collect());
    let mut settings = Settings::default();
    let mut left_out: Vec<String> = Vec::new();

    let kind = field(0).parse::<i32>().ok();
    match kind {
        Some(0) | Some(1) => {
            let ssh = kind == Some(0);
            session.address = unescape(field(1));
            settings.protocol = settings_from_text(
                &["protocol"],
                TextKind::Choice,
                if ssh { "ssh" } else { "telnet" },
            )
            .ok()
            .and_then(|parsed| parsed.protocol);
            let port = field(2);
            if !port.is_empty() {
                match settings_from_text(&["port"], TextKind::Number, port) {
                    Ok(parsed) => settings.port = parsed.port,
                    Err(reason) => left_out.push(format!("the port {port} is not used: {reason}")),
                }
            }
            if ssh {
                match user_of(field(3)) {
                    Some(user) if user.chars().count() > MAX_USER => left_out.push(format!(
                        "the username is longer than {MAX_USER} characters and is not used"
                    )),
                    user => session.username = user,
                }
                let hosts: Vec<&str> = field(8).split("__PIPE__").collect();
                let ports: Vec<&str> = field(9).split("__PIPE__").collect();
                if hosts.iter().any(|host| !host.trim().is_empty()) {
                    if hosts.len() > 1 {
                        left_out.push(
                            "it goes through several SSH gateways: set its Jump host by hand"
                                .into(),
                        );
                    } else {
                        let host = unescape(hosts[0].trim());
                        let port = ports
                            .first()
                            .and_then(|port| port.trim().parse::<u16>().ok())
                            .filter(|port| *port != 0)
                            .unwrap_or(22);
                        let user = user_of(field(10)).filter(|u| u.chars().count() <= MAX_USER);
                        gateway = Some(Gateway { host, port, user });
                    }
                }
                let key = field(14);
                if !key.is_empty() && key != "<none>" {
                    let path = key_path(key);
                    let drive = if path.contains("_CurrentDrive_") {
                        " (_CurrentDrive_ is the drive MobaXterm runs from)"
                    } else {
                        ""
                    };
                    left_out.push(format!(
                        "the private key file {path}{drive} is not imported: choose it when you \
                         set up the credential profile"
                    ));
                }
            }
        }
        Some(8) => {
            let saved = unescape(field(8));
            let (port, description) = serial_port(&saved);
            let port = port.to_string();
            if !description.is_empty() {
                left_out.push(cap_reason(&format!(
                    "the port's description ({description}) is not used"
                )));
            }
            settings.protocol = Some(crate::workspace::Protocol::Serial);
            // As the PuTTY import: a serial session with no usable port is
            // no host.
            if port.is_empty() {
                session.unsupported = Some("the session has no serial port".into());
                session.settings = settings;
                return (session, gateway);
            }
            match settings_from_text(&["serial", "port"], TextKind::Text, &port) {
                Ok(parsed) => settings.serial.port = parsed.serial.port,
                Err(reason) => {
                    session.unsupported = Some(cap_reason(&format!(
                        "the serial port {port} is not usable: {reason}"
                    )));
                    session.settings = settings;
                    return (session, gateway);
                }
            }
            session.address = port.clone();
            // The speed, written either as it is or after a leading 100.
            const SPEEDS: [u32; 9] = [
                1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400,
            ];
            let speed = field(2);
            let known = speed
                .parse::<u32>()
                .ok()
                .filter(|speed| SPEEDS.contains(speed))
                .or_else(|| {
                    speed
                        .strip_prefix("100")
                        .and_then(|rest| rest.parse::<u32>().ok())
                        .filter(|speed| SPEEDS.contains(speed))
                });
            match known {
                Some(speed) => {
                    if let Ok(parsed) = settings_from_text(
                        &["serial", "baud_rate"],
                        TextKind::Number,
                        &speed.to_string(),
                    ) {
                        settings.serial.baud_rate = parsed.serial.baud_rate;
                    }
                }
                None => left_out.push(format!(
                    "the speed {speed} is not recognised: set the baud rate in the host's \
                     serial settings"
                )),
            }
            left_out.push(
                "the data bits, parity, stop bits and flow control are not imported: set them \
                 in the host's serial settings"
                    .into(),
            );
        }
        Some(other) => {
            session.unsupported = Some(format!(
                "the MobaXterm session type {} is not supported",
                type_name(other)
            ));
        }
        None => {
            session.unsupported = Some("the line is not a session of MobaXterm".into());
        }
    }

    // The terminal type, when there is an equivalent.
    if session.unsupported.is_none() && kind != Some(8) {
        let word = terminal.get(13).map(|word| word.trim()).unwrap_or_default();
        if !word.is_empty() {
            match settings_from_text(&["terminal_type"], TextKind::Choice, word) {
                Ok(parsed) => settings.terminal_type = parsed.terminal_type,
                Err(_) => left_out.push(format!("the terminal type {word} has no equivalent")),
            }
        }
    }
    // The comment is the description.
    if let Some(comment) = groups.get(5) {
        if let Some(field) = description(&unescape(comment)) {
            session.fields.push(field);
        }
    }
    session.settings = settings;
    session.left_out = left_out
        .into_iter()
        .map(|reason| cap_reason(&reason))
        .collect();
    (session, gateway)
}

/// The name of a MobaXterm session type.
fn type_name(kind: i32) -> String {
    let name = match kind {
        2 => "Rsh",
        3 => "XDMCP",
        4 => "RDP",
        5 => "VNC",
        6 => "FTP",
        7 => "SFTP",
        9 => "File",
        10 => "Shell",
        11 => "Browser",
        12 => "Cygwin",
        13 => "Mosh",
        14 => "AWS S3",
        15 => "WSL",
        _ => return kind.to_string(),
    };
    format!("{name} ({kind})")
}

/// Makes a session's gateway its jump host when exactly one SSH session of
/// the file has that host and port (and that username, when the gateway names
/// one); else says why not.
fn link_gateways(sessions: &mut [Session], gateways: &[Option<Gateway>]) {
    use std::collections::HashMap;
    // The SSH sessions of each host and port: their key and username.
    type Candidate = (String, Option<String>);
    let mut by_endpoint: HashMap<(String, u16), Vec<Candidate>> = HashMap::new();
    for session in sessions.iter() {
        if session.unsupported.is_none()
            && session.settings.protocol == Some(crate::workspace::Protocol::Ssh)
        {
            by_endpoint
                .entry((
                    session.address.to_lowercase(),
                    session.settings.port.unwrap_or(22),
                ))
                .or_default()
                .push((session.key.clone(), session.username.clone()));
        }
    }
    for (session, gateway) in sessions.iter_mut().zip(gateways) {
        let Some(gateway) = gateway else { continue };
        let at = format!("{}:{}", gateway.host, gateway.port);
        let all = by_endpoint
            .get(&(gateway.host.to_lowercase(), gateway.port))
            .map_or(&[][..], Vec::as_slice);
        let matching: Vec<&String> = all
            .iter()
            .filter(|(_, user)| gateway.user.is_none() || *user == gateway.user)
            .map(|(key, _)| key)
            .collect();
        let note = match matching.as_slice() {
            [key] if **key == session.key => {
                format!("the SSH gateway {at} is this session itself: set its Jump host by hand")
            }
            [key] => {
                session.jump = Some((*key).clone());
                continue;
            }
            [] if all.is_empty() => format!(
 "the SSH gateway {at} is not a session of the file: add it as a host and set this host's Jump host"
 ),
            [] => format!(
 "the SSH gateway {at} is a session of the file, but not as {}: set this host's Jump host by hand",
 gateway.user.as_deref().unwrap_or("the same user")
 ),
            _ => format!(
 "several sessions of the file are the SSH gateway {at}: set this host's Jump host by hand"
            ),
        };
        session.left_out.push(cap_reason(&note));
    }
}
