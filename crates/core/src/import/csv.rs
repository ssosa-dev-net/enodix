//! CSV import: hosts from a spreadsheet.
//!
//! [`CsvTable::parse`] reads the file: the first row is the header; values
//! are separated by commas or semicolons (whichever the header uses more),
//! may be quoted (`"a, b"`, `""` for a quote, line breaks inside quotes);
//! a byte-order mark is dropped (UTF-8, or UTF-16 text), and a file that is
//! not UTF-8 is read as Windows-1252, as Excel saves "CSV (comma
//! delimited)" on a Western Windows.
//!
//! The user then maps each column ([`ColumnTarget`]; [`suggest_mapping`]
//! guesses from the headers) and picks a target folder: a [`CsvImport`].
//! [`CsvImport::preview`] shows what would happen to each row and writes
//! nothing; [`CsvImport::run`] writes the hosts and returns the
//! [`ImportReport`]. A host that exists already (same folder, same name
//! ignoring case and the file extension) is never written unless the user
//! confirmed it; confirmed, it takes the imported non-empty values (its tags
//! replaced by the row's, if the row has any) and keeps everything else. Columns that hold passwords (by their header or custom
//! key) are never written, whatever their mapping.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{
    existing_hosts, is_secret_name, write_planned, ImportReport, Planned, ProfileToSetUp,
    ReportEntry, PASSWORDS_SKIPPED,
};
pub use super::{FieldValue, ImportedHost, PreviewOutcome};
use crate::names;
use crate::workspace::import::{check_import_name, overlay, settings_from_text, TextKind};
use crate::workspace::{bad_address, BadAddress};
use crate::workspace::{join, HOST_EXTENSION};
use crate::workspace::{CustomField, HostId, Settings, Workspace};

/// What separates the values of a CSV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Separator {
    Comma,
    Semicolon,
}

impl Separator {
    fn char(self) -> char {
        match self {
            Self::Comma => ',',
            Self::Semicolon => ';',
        }
    }
}

/// A CSV file as read: the header and the rows below it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvTable {
    pub separator: Separator,
    /// The first row, each value trimmed.
    pub headers: Vec<String>,
    /// The rows after the header; blank lines are left out.
    pub rows: Vec<CsvRow>,
}

/// One row of a [`CsvTable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvRow {
    /// The line the row starts on (1-based; a quoted value may span lines).
    pub line: usize,
    /// The values as written (quotes removed), not trimmed. There may be
    /// fewer or more than there are headers.
    pub values: Vec<String>,
}

/// A file that cannot be read as CSV.
#[derive(Debug, thiserror::Error)]
pub enum CsvError {
    #[error("cannot read the file: {0}")]
    Io(String),
    #[error("the file is empty")]
    Empty,
    #[error("the file is not text")]
    NotText,
    #[error("the quote opened on line {line} is never closed")]
    UnclosedQuote { line: usize },
}

impl CsvTable {
    /// Reads the CSV file at `path`.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, CsvError> {
        let bytes =
            std::fs::read(path).map_err(|error| CsvError::Io(super::read_reason(&error)))?;
        Self::parse(&bytes)
    }

    /// Reads CSV text (see the module documentation for what is accepted).
    pub fn parse(bytes: &[u8]) -> Result<Self, CsvError> {
        let text = decode(bytes)?;
        let separator = detect_separator(&text);
        let mut records = records(&text, separator.char())?.into_iter();
        let (_, headers) = records.next().ok_or(CsvError::Empty)?;
        Ok(Self {
            separator,
            headers: headers.iter().map(|h| h.trim().to_string()).collect(),
            rows: records
                .map(|(line, values)| CsvRow { line, values })
                .collect(),
        })
    }
}

/// The text of a file: UTF-16 or UTF-8 by their byte-order mark, else UTF-8,
/// else Windows-1252.
fn decode(bytes: &[u8]) -> Result<String, CsvError> {
    let utf16 = |bytes: &[u8], from: fn([u8; 2]) -> u16| {
        if !bytes.len().is_multiple_of(2) {
            return Err(CsvError::NotText);
        }
        let units = bytes.chunks(2).map(|pair| from([pair[0], pair[1]]));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| CsvError::NotText)
    };
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, u16::from_le_bytes)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, u16::from_be_bytes)?
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => bytes.iter().map(|&b| windows_1252(b)).collect(),
        }
    };
    if text.contains('\0') {
        return Err(CsvError::NotText);
    }
    Ok(text)
}

/// The character a Windows-1252 byte stands for.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Semicolons if the first record has more of them than commas (outside
/// quotes), else commas.
fn detect_separator(text: &str) -> Separator {
    let (mut commas, mut semicolons, mut quoted) = (0, 0, false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semicolons += 1,
            '\n' | '\r' if !quoted => break,
            _ => {}
        }
    }
    if semicolons > commas {
        Separator::Semicolon
    } else {
        Separator::Comma
    }
}

/// The records of CSV text with the line each starts on; blank lines are
/// left out. Line breaks inside quoted values become `\n`.
fn records(text: &str, separator: char) -> Result<Vec<(usize, Vec<String>)>, CsvError> {
    let mut records = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut line = 1;
    let mut record_line = 1;
    // Nothing of the current field has been read yet (a quote opens it).
    let mut field_start = true;
    let mut quote_line = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quote_line.is_some() {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quote_line = None,
                '\r' | '\n' => {
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    line += 1;
                    field.push('\n');
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field_start => {
                quote_line = Some(line);
                field_start = false;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                fields.push(std::mem::take(&mut field));
                let record = std::mem::take(&mut fields);
                if !(record.len() == 1 && record[0].is_empty() && field_start) {
                    records.push((record_line, record));
                }
                line += 1;
                record_line = line;
                field_start = true;
            }
            _ if c == separator => {
                fields.push(std::mem::take(&mut field));
                field_start = true;
            }
            _ => {
                field.push(c);
                field_start = false;
            }
        }
    }
    if let Some(line) = quote_line {
        return Err(CsvError::UnclosedQuote { line });
    }
    if !fields.is_empty() || !field.is_empty() || !field_start {
        fields.push(field);
        records.push((record_line, fields));
    }
    Ok(records)
}

/// The built-in host fields a column can fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostField {
    /// The host's name, which names its file; the address when not mapped
    /// (or empty).
    Name,
    /// The management address: required.
    Address,
    Vendor,
    Platform,
    Model,
    SerialNumber,
    Site,
    Building,
    Room,
    Rack,
    RackUnit,
    /// A role id.
    Role,
    Description,
}

impl HostField {
    /// Every field, in the order of a host file.
    pub const ALL: [HostField; 13] = [
        Self::Name,
        Self::Address,
        Self::Vendor,
        Self::Platform,
        Self::Model,
        Self::SerialNumber,
        Self::Site,
        Self::Building,
        Self::Room,
        Self::Rack,
        Self::RackUnit,
        Self::Role,
        Self::Description,
    ];

    /// The field's key in a host file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Address => "address",
            Self::Vendor => "vendor",
            Self::Platform => "platform",
            Self::Model => "model",
            Self::SerialNumber => "serial_number",
            Self::Site => "site",
            Self::Building => "building",
            Self::Room => "room",
            Self::Rack => "rack",
            Self::RackUnit => "rack_unit",
            Self::Role => "role",
            Self::Description => "description",
        }
    }

    /// Headers (lower case, words separated by one space) that suggest the
    /// field.
    fn headers(self) -> &'static [&'static str] {
        match self {
            Self::Name => &[
                "name",
                "hostname",
                "host name",
                "host",
                "device",
                "device name",
            ],
            Self::Address => &[
                "address",
                "ip",
                "ip address",
                "ipv4",
                "ipv4 address",
                "management ip",
                "management address",
                "management ip address",
                "mgmt ip",
                "mgmt address",
                "mgmt ip address",
            ],
            Self::Vendor => &["vendor", "manufacturer", "make"],
            Self::Platform => &["platform", "os", "network os"],
            Self::Model => &["model", "hardware model"],
            Self::SerialNumber => &["serial", "serial number", "serial no", "sn", "s n"],
            Self::Site => &["site"],
            Self::Building => &["building"],
            Self::Room => &["room"],
            Self::Rack => &["rack"],
            Self::RackUnit => &["rack unit", "ru", "rack u", "rack position", "unit"],
            Self::Role => &["role", "device role"],
            Self::Description => &["description", "desc", "comment", "comments"],
        }
    }
}

impl fmt::Display for HostField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// What a column fills.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ColumnTarget {
    /// A built-in field; each at most once.
    Field {
        field: HostField,
    },
    /// A custom field with this key; each key at most once (ignoring case).
    Custom {
        key: String,
    },
    /// Tags, separated by `,`, `;` or `|`; any number of columns.
    Tags,
    /// The folder below the target folder, `/` or `\` between names; at
    /// most one column. Missing folders are created.
    FolderPath,
    /// A setting of the host (#142); each at most once.
    Setting {
        setting: ImportSetting,
    },
    /// The username to log in with; at most one column. Not stored on the
    /// host: the import proposes one credential profile per distinct
    /// username, named by the user ([`CsvImport::profiles`]).
    Username,
    Ignore,
}

/// The settings a column can fill (#142). A value is read as the host file
/// would read it, so one the app would refuse fails its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSetting {
    /// `ssh`, `telnet` or `serial`.
    Protocol,
    Port,
    /// The name of a credential profile (never a secret).
    CredentialProfile,
    /// The id or the name of another host: one of the workspace, or one of
    /// the file.
    JumpHost,
    Environment,
    LegacyCrypto,
    TerminalType,
    Logging,
    SerialPort,
    BaudRate,
    DataBits,
    Parity,
    StopBits,
    FlowControl,
}

impl ImportSetting {
    pub const ALL: [ImportSetting; 14] = [
        Self::Protocol,
        Self::Port,
        Self::CredentialProfile,
        Self::JumpHost,
        Self::Environment,
        Self::LegacyCrypto,
        Self::TerminalType,
        Self::Logging,
        Self::SerialPort,
        Self::BaudRate,
        Self::DataBits,
        Self::Parity,
        Self::StopBits,
        Self::FlowControl,
    ];

    /// The setting's key in a host file (`serial.baud_rate` is inside
    /// `serial`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Port => "port",
            Self::CredentialProfile => "credential_profile",
            Self::JumpHost => "jump_host",
            Self::Environment => "environment",
            Self::LegacyCrypto => "legacy_crypto",
            Self::TerminalType => "terminal_type",
            Self::Logging => "logging",
            Self::SerialPort => "serial.port",
            Self::BaudRate => "serial.baud_rate",
            Self::DataBits => "serial.data_bits",
            Self::Parity => "serial.parity",
            Self::StopBits => "serial.stop_bits",
            Self::FlowControl => "serial.flow_control",
        }
    }

    fn kind(self) -> TextKind {
        match self {
            Self::Protocol
            | Self::Environment
            | Self::TerminalType
            | Self::Parity
            | Self::FlowControl => TextKind::Choice,
            Self::LegacyCrypto | Self::Logging => TextKind::Flag,
            Self::Port | Self::BaudRate | Self::DataBits | Self::StopBits => TextKind::Number,
            Self::CredentialProfile | Self::JumpHost | Self::SerialPort => TextKind::Text,
        }
    }

    /// Headers (lower case, words separated by one space) that suggest the
    /// setting.
    fn headers(self) -> &'static [&'static str] {
        match self {
            Self::Protocol => &[
                "protocol",
                "connection protocol",
                "connection type",
                "transport",
            ],
            Self::Port => &["port", "ssh port", "tcp port", "telnet port"],
            Self::CredentialProfile => &["credential profile", "credentials profile", "profile"],
            Self::JumpHost => &[
                "jump host",
                "jumphost",
                "jump",
                "jump server",
                "bastion",
                "proxy jump",
                "proxyjump",
            ],
            Self::Environment => &["environment", "env"],
            Self::LegacyCrypto => &["legacy crypto", "legacy"],
            Self::TerminalType => &["terminal type", "term"],
            Self::Logging => &["logging", "session logging"],
            Self::SerialPort => &["serial port", "com port"],
            Self::BaudRate => &["baud", "baud rate", "speed"],
            Self::DataBits => &["data bits"],
            Self::Parity => &["parity"],
            Self::StopBits => &["stop bits"],
            Self::FlowControl => &["flow control", "flow"],
        }
    }
}

impl fmt::Display for ImportSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// Headers that name the username column.
const USERNAME_HEADERS: [&str; 7] = [
    "username",
    "user",
    "user name",
    "login",
    "login name",
    "userid",
    "user id",
];

/// A header that names a credential profile (a profile's name is not a
/// secret, whatever the word "credential" suggests).
fn is_profile_header(normal: &str) -> bool {
    ImportSetting::CredentialProfile.headers().contains(&normal)
}

/// A mapping for `headers`: the built-in field or setting a header names
/// (first column only), the username, tags, folder path, nothing for
/// passwords and empty headers, else a custom field named after the header.
pub fn suggest_mapping(headers: &[String]) -> Vec<ColumnTarget> {
    let mut taken = Vec::new();
    let mut settings_taken = Vec::new();
    let mut folder_taken = false;
    let mut username_taken = false;
    headers
        .iter()
        .map(|header| {
            let words: Vec<String> = header
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(str::to_string)
                .collect();
            let normal = words.join(" ");
            if normal.is_empty() {
                return ColumnTarget::Ignore;
            }
            let profile = is_profile_header(&normal);
            if is_secret_name(header) && !profile {
                return ColumnTarget::Ignore;
            }
            if matches!(normal.as_str(), "tags" | "tag" | "labels") {
                return ColumnTarget::Tags;
            }
            if USERNAME_HEADERS.contains(&normal.as_str()) && !username_taken {
                username_taken = true;
                return ColumnTarget::Username;
            }
            if matches!(
                normal.as_str(),
                "folder" | "folder path" | "path" | "directory"
            ) {
                if !folder_taken {
                    folder_taken = true;
                    return ColumnTarget::FolderPath;
                }
            } else if let Some(field) = HostField::ALL
                .into_iter()
                .find(|field| !taken.contains(field) && field.headers().contains(&normal.as_str()))
            {
                taken.push(field);
                return ColumnTarget::Field { field };
            } else if let Some(setting) = ImportSetting::ALL.into_iter().find(|setting| {
                !settings_taken.contains(setting) && setting.headers().contains(&normal.as_str())
            }) {
                settings_taken.push(setting);
                return ColumnTarget::Setting { setting };
            }
            ColumnTarget::Custom {
                key: header.trim().to_string(),
            }
        })
        .collect()
}

/// A mapping that cannot be imported with.
#[derive(Debug, thiserror::Error)]
pub enum MappingError {
    #[error("the file has {columns} columns but {mapping} are mapped")]
    ColumnCount { columns: usize, mapping: usize },
    /// No column fills the address. `first_row_is_a_device`: a column is
    /// named by an IP address, so the file most likely has no row of
    /// column names (a first export's mistake, #116).
    #[error("{}", if *.first_row_is_a_device {
        "no column fills the management address, and the first row looks like a device: \
         the first row must name the columns, so add one such as name,address at the top of the file"
    } else {
        "no column fills the management address: choose Management address for the column that holds it"
    })]
    NoAddress { first_row_is_a_device: bool },
    #[error("more than one column is mapped to {0}")]
    FieldTwice(HostField),
    #[error("more than one column is mapped to the folder path")]
    FolderPathTwice,
    #[error("more than one column is mapped to {0}")]
    SettingTwice(ImportSetting),
    #[error("more than one column is mapped to the username")]
    UsernameTwice,
    #[error(
        "a column is mapped to the username and another to the credential profile:          choose one, as the username column proposes the profiles"
    )]
    UsernameAndProfile,
    #[error("more than one column is mapped to the custom field `{0}`")]
    CustomTwice(String),
    #[error("a column is mapped to a custom field without a name")]
    CustomKeyEmpty,
    #[error("the target folder {0} is not in this workspace")]
    NoSuchFolder(String),
}

/// A CSV file with its mapping and the folder its hosts go to.
#[derive(Debug, Clone)]
pub struct CsvImport {
    pub table: CsvTable,
    /// One target per column of the table.
    pub mapping: Vec<ColumnTarget>,
    /// The workspace folder the hosts (and the folder path column's folders)
    /// go to; empty for the root.
    pub target: String,
    /// Whether a port written after the address (`10.0.0.1:2222`) is split
    /// off and becomes the host's Port setting; else such a row fails.
    pub split_port: bool,
    /// The credential profile the user named for each username of the
    /// username column. A username with no entry (or a blank name) gives its
    /// hosts no profile.
    pub profiles: Vec<ProfileChoice>,
}

/// The name the user gave the credential profile of a username.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChoice {
    pub username: String,
    pub name: String,
}

/// A credential profile the username column proposes: one per distinct
/// username, in the order of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedProfile {
    pub username: String,
    /// What to call it unless the user says otherwise: the username.
    pub suggested_name: String,
    /// How many rows give it.
    pub rows: usize,
}

/// What [`CsvImport::run`] would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    /// One per row of the file.
    pub rows: Vec<PreviewRow>,
    /// The folders it would create, parents first.
    pub new_folders: Vec<String>,
    /// Columns whose values would not be written (passwords).
    pub skipped_columns: Vec<ReportEntry>,
    /// The credential profiles the username column proposes.
    pub proposed_profiles: Vec<ProposedProfile>,
}

/// What would become of one row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRow {
    pub line: usize,
    /// The host's name (empty if the row gives none).
    pub name: String,
    pub outcome: PreviewOutcome,
    /// The values the host would get; `None` when the row fails or is empty.
    pub host: Option<ImportedHost>,
    /// The username the row gives, when a column is mapped to it.
    pub username: Option<String>,
}

const EMPTY_ROW: &str = "the row has nothing to import";

impl CsvImport {
    /// An import of `table` with `mapping` into `target`, splitting no port
    /// and naming no profile.
    pub fn new(table: CsvTable, mapping: Vec<ColumnTarget>, target: impl Into<String>) -> Self {
        Self {
            table,
            mapping,
            target: target.into(),
            split_port: false,
            profiles: Vec::new(),
        }
    }

    /// What importing would do, row by row. Writes nothing.
    pub fn preview(&self, workspace: &Workspace) -> Result<ImportPreview, MappingError> {
        Planner::new(self, workspace)?.plan()
    }

    /// Imports the rows. Hosts that exist already are skipped unless their
    /// id is in `replace` (the user confirmed them); then they take the
    /// row's non-empty values and keep the rest. The workspace is reloaded
    /// once at the end, if anything was written.
    pub fn run(
        &self,
        workspace: &mut Workspace,
        replace: &[HostId],
    ) -> Result<ImportReport, MappingError> {
        let preview = self.preview(workspace)?;
        let mut report = ImportReport {
            skipped: preview.skipped_columns.clone(),
            ..ImportReport::default()
        };
        let planned: Vec<Planned<'_>> = preview
            .rows
            .iter()
            .map(|row| Planned {
                line: Some(row.line),
                name: &row.name,
                outcome: &row.outcome,
                host: row.host.as_ref(),
            })
            .collect();
        write_planned(workspace, &planned, replace, &mut report);
        report.profiles = profiles_to_set_up(&preview, &report);
        Ok(report)
    }
}

/// The credential profiles the written hosts name, with the username each
/// was proposed for.
fn profiles_to_set_up(preview: &ImportPreview, report: &ImportReport) -> Vec<ProfileToSetUp> {
    let written: Vec<usize> = report
        .created
        .iter()
        .chain(&report.updated)
        .filter_map(|entry| entry.line)
        .collect();
    let mut profiles: Vec<ProfileToSetUp> = Vec::new();
    for row in preview
        .rows
        .iter()
        .filter(|row| written.contains(&row.line))
    {
        let (Some(username), Some(name)) = (
            row.username.as_ref(),
            row.host
                .as_ref()
                .and_then(|host| host.settings.credential_profile.as_ref()),
        ) else {
            continue;
        };
        match profiles
            .iter_mut()
            .find(|profile| names::same_name(&profile.name, name) && profile.username == *username)
        {
            Some(profile) => profile.hosts += 1,
            None => profiles.push(ProfileToSetUp {
                name: name.clone(),
                username: username.clone(),
                hosts: 1,
            }),
        }
    }
    profiles
}

/// The file keys of a setting as the path into a host file.
fn path_of(setting: ImportSetting) -> Vec<&'static str> {
    setting.key().split('.').collect()
}

/// A credential profile name as the Credentials view takes one: not blank,
/// no control characters, at most [`crate::credentials::MAX_PROFILE_NAME`]
/// characters.
fn check_profile_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        Err("a profile needs a name".into())
    } else if name.chars().any(char::is_control) {
        Err("a profile name cannot hold control characters".into())
    } else if name.chars().count() > crate::credentials::MAX_PROFILE_NAME {
        Err(format!(
            "a profile name can have at most {} characters",
            crate::credentials::MAX_PROFILE_NAME
        ))
    } else {
        Ok(())
    }
}

/// The distinct usernames of the rows that would be imported, in order.
fn proposed_profiles(rows: &[PreviewRow]) -> Vec<ProposedProfile> {
    let mut proposed: Vec<ProposedProfile> = Vec::new();
    for username in rows
        .iter()
        .filter(|row| row.host.is_some())
        .filter_map(|row| row.username.as_deref())
    {
        match proposed.iter_mut().find(|p| p.username == username) {
            Some(profile) => profile.rows += 1,
            None => proposed.push(ProposedProfile {
                username: username.to_string(),
                suggested_name: username.to_string(),
                rows: 1,
            }),
        }
    }
    proposed
}

/// The lower-case words of a header, one space between them.
fn normal(header: &str) -> String {
    header
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a row asks of the host beyond its values, settled once every row
/// has been planned.
#[derive(Default)]
struct Wants {
    /// The jump host as written.
    jump_host: Option<String>,
}

/// Works out what becomes of each row.
struct Planner<'a> {
    import: &'a CsvImport,
    workspace: &'a Workspace,
    /// Columns never written: passwords.
    secret: Vec<bool>,
    /// New folders by lower-case path → the path as first written.
    new_folders: HashMap<String, String>,
    new_folder_order: Vec<String>,
    /// Hosts already planned by lower-case `folder/name` → their line.
    planned: HashMap<String, usize>,
    /// Existing hosts by folder path, then lower-case file stem.
    existing: HashMap<String, HashMap<String, HostId>>,
    /// The profile name chosen for each username.
    profile_names: HashMap<String, String>,
    /// What each planned row wants settled later, by row.
    wants: Vec<Wants>,
}

impl<'a> Planner<'a> {
    fn new(import: &'a CsvImport, workspace: &'a Workspace) -> Result<Self, MappingError> {
        let headers = &import.table.headers;
        let mapping = &import.mapping;
        if mapping.len() != headers.len() {
            return Err(MappingError::ColumnCount {
                columns: headers.len(),
                mapping: mapping.len(),
            });
        }
        let mut fields = Vec::new();
        let mut custom: Vec<String> = Vec::new();
        let mut folder_path = false;
        let mut settings: Vec<ImportSetting> = Vec::new();
        let mut username = false;
        for target in mapping {
            match target {
                ColumnTarget::Setting { setting } if settings.contains(setting) => {
                    return Err(MappingError::SettingTwice(*setting))
                }
                ColumnTarget::Setting { setting } => settings.push(*setting),
                ColumnTarget::Username if username => return Err(MappingError::UsernameTwice),
                ColumnTarget::Username => username = true,
                ColumnTarget::Field { field } if fields.contains(field) => {
                    return Err(MappingError::FieldTwice(*field))
                }
                ColumnTarget::Field { field } => fields.push(*field),
                ColumnTarget::Custom { key } => {
                    let key = key.trim().to_lowercase();
                    if key.is_empty() {
                        return Err(MappingError::CustomKeyEmpty);
                    }
                    if custom.contains(&key) {
                        return Err(MappingError::CustomTwice(key));
                    }
                    custom.push(key);
                }
                ColumnTarget::FolderPath if folder_path => {
                    return Err(MappingError::FolderPathTwice)
                }
                ColumnTarget::FolderPath => folder_path = true,
                ColumnTarget::Tags | ColumnTarget::Ignore => {}
            }
        }
        if username && settings.contains(&ImportSetting::CredentialProfile) {
            return Err(MappingError::UsernameAndProfile);
        }
        if !fields.contains(&HostField::Address) {
            return Err(MappingError::NoAddress {
                first_row_is_a_device: headers
                    .iter()
                    .any(|header| header.parse::<std::net::IpAddr>().is_ok()),
            });
        }
        if workspace.folder(&import.target).is_none() {
            return Err(MappingError::NoSuchFolder(import.target.clone()));
        }
        // Ignored or not, the report says passwords were left out.
        let secret = headers
            .iter()
            .zip(mapping)
            .map(|(header, target)| {
                let profile = matches!(
                    target,
                    ColumnTarget::Setting {
                        setting: ImportSetting::CredentialProfile
                    }
                ) && is_profile_header(&normal(header));
                (is_secret_name(header) && !profile)
                    || matches!(target, ColumnTarget::Custom { key } if is_secret_name(key))
            })
            .collect();
        let profile_names = import
            .profiles
            .iter()
            .filter(|choice| !choice.name.trim().is_empty())
            .map(|choice| {
                (
                    choice.username.trim().to_string(),
                    choice.name.trim().to_string(),
                )
            })
            .collect();
        Ok(Self {
            import,
            workspace,
            secret,
            new_folders: HashMap::new(),
            new_folder_order: Vec::new(),
            planned: HashMap::new(),
            existing: HashMap::new(),
            profile_names,
            wants: Vec::new(),
        })
    }

    fn plan(mut self) -> Result<ImportPreview, MappingError> {
        let import = self.import;
        let table = &import.table;
        let skipped_columns = table
            .headers
            .iter()
            .enumerate()
            .filter(|(column, _)| self.secret[*column])
            .filter(|(column, _)| {
                table.rows.iter().any(|row| {
                    row.values
                        .get(*column)
                        .is_some_and(|v| !v.trim().is_empty())
                })
            })
            .map(|(_, header)| ReportEntry {
                line: None,
                name: header.clone(),
                host: None,
                reason: Some(PASSWORDS_SKIPPED.into()),
            })
            .collect();
        let mut rows: Vec<PreviewRow> = table.rows.iter().map(|row| self.plan_row(row)).collect();
        self.settle_jump_hosts(&mut rows);
        // Only the folders the rows that will be written need (a row that
        // failed to find its jump host has none).
        let written: Vec<String> = rows
            .iter()
            .filter_map(|row| match (&row.outcome, &row.host) {
                (PreviewOutcome::Create { .. }, Some(host)) => Some(names::folded(&host.folder)),
                _ => None,
            })
            .collect();
        self.new_folder_order.retain(|folder| {
            let folder = names::folded(folder);
            written
                .iter()
                .any(|path| *path == folder || path.starts_with(&format!("{folder}/")))
        });
        let proposed_profiles = proposed_profiles(&rows);
        Ok(ImportPreview {
            rows,
            new_folders: self.new_folder_order,
            skipped_columns,
            proposed_profiles,
        })
    }

    fn plan_row(&mut self, row: &CsvRow) -> PreviewRow {
        let mut wants = Wants::default();
        let planned = self.plan_one(row, &mut wants);
        self.wants.push(wants);
        planned
    }

    fn plan_one(&mut self, row: &CsvRow, wants: &mut Wants) -> PreviewRow {
        let line = row.line;
        let columns = self.import.table.headers.len();
        let cell = |column: usize| row.values.get(column).map_or("", |v| v.trim());

        let mut name = String::new();
        let mut address = String::new();
        let mut fields = Vec::new();
        let mut tags = Vec::new();
        let mut custom = Vec::new();
        let mut folder_path = String::new();
        let mut settings = Settings::default();
        let mut port: Option<u16> = None;
        let mut username: Option<String> = None;
        // The first value of a column the app would refuse.
        let mut refused: Option<String> = None;
        let mut empty = true;
        for (column, target) in self.import.mapping.iter().enumerate() {
            let value = cell(column);
            if self.secret[column] || value.is_empty() {
                continue;
            }
            match target {
                ColumnTarget::Ignore => continue,
                ColumnTarget::Field {
                    field: HostField::Name,
                } => name = value.to_string(),
                ColumnTarget::Field {
                    field: HostField::Address,
                } => address = value.to_string(),
                ColumnTarget::Field { field } => fields.push(FieldValue {
                    field: *field,
                    value: value.to_string(),
                }),
                ColumnTarget::Custom { key } => custom.push(CustomField::new(key.trim(), value)),
                ColumnTarget::Tags => tags.extend(
                    value
                        .split([',', ';', '|'])
                        .map(str::trim)
                        .filter(|tag| !tag.is_empty())
                        .map(str::to_string),
                ),
                ColumnTarget::FolderPath => folder_path = value.to_string(),
                ColumnTarget::Username => username = Some(value.to_string()),
                ColumnTarget::Setting { setting } => {
                    let header = &self.import.table.headers[column];
                    let read = match setting {
                        ImportSetting::JumpHost => {
                            wants.jump_host = Some(value.to_string());
                            Ok(())
                        }
                        ImportSetting::CredentialProfile => check_profile_name(value).map(|()| {
                            settings.credential_profile = Some(value.to_string());
                        }),
                        _ => settings_from_text(&path_of(*setting), setting.kind(), value).map(
                            |parsed| {
                                if *setting == ImportSetting::Port {
                                    port = parsed.port;
                                } else {
                                    overlay(&mut settings, &parsed);
                                }
                            },
                        ),
                    };
                    if let Err(reason) = read {
                        refused.get_or_insert(format!("column {header}: {reason}"));
                    }
                }
            }
            empty = false;
        }
        if name.is_empty() {
            name = address.clone();
        }
        let preview = |name: String, outcome, host, username| PreviewRow {
            line,
            name,
            outcome,
            host,
            username,
        };
        let fail = |name: String, reason: String| {
            preview(name, PreviewOutcome::Fail { reason }, None, None)
        };

        let extra = row.values.iter().skip(columns);
        if extra.clone().any(|value| !value.trim().is_empty()) {
            let count = columns + extra.count();
            return fail(
                name,
                format!("the row has {count} values; the header has {columns}"),
            );
        }
        if empty {
            return preview(
                name,
                PreviewOutcome::Skip {
                    reason: EMPTY_ROW.into(),
                },
                None,
                None,
            );
        }
        if address.is_empty() {
            return fail(name, "the row has no management address".into());
        }
        // As New host checks it (#131); a port after the address is split
        // off when the user asked for it (#142).
        if let Some(bad) = bad_address(&address) {
            let split = match &bad {
                BadAddress::Port { host, port } if self.import.split_port => {
                    Some((host.to_string(), port.to_string()))
                }
                _ => None,
            };
            let Some((host, written)) = split else {
                let reason = bad.reason(&address, |port| {
                    format!(
                        "; choose to split the port off the address, or set Port to {port} in \
                         the host's details or on its folder"
                    )
                });
                return fail(name, reason);
            };
            let Some(from_address) = written.parse::<u16>().ok().filter(|port| *port != 0) else {
                return fail(
                    name,
                    format!("{written}, after the address {address}, is not a port (1 to 65535)"),
                );
            };
            if let Some(column) = port.filter(|column| *column != from_address) {
                return fail(
                    name,
                    format!(
                        "the address {address} has port {from_address} after it, but the Port \
                         column says {column}"
                    ),
                );
            }
            port = Some(from_address);
            if name == address {
                name = host.clone();
            }
            address = host;
        }
        if let Some(reason) = refused {
            return fail(name, reason);
        }
        if let Some(username) = &username {
            if let Some(chosen) = self.profile_names.get(username.trim()) {
                if let Err(reason) = check_profile_name(chosen) {
                    return fail(name, format!("the profile for user {username}: {reason}"));
                }
                settings.credential_profile = Some(chosen.clone());
            }
        }
        let host_name = match check_import_name(&name) {
            Ok(checked) => checked.to_string(),
            Err(reason) => return fail(name, reason),
        };
        let folder = match self.folder(&folder_path) {
            Ok(folder) => folder,
            Err(reason) => return fail(name, format!("folder path {folder_path}: {reason}")),
        };
        let key = format!("{}/{}", names::folded(&folder), names::folded(&host_name));
        if let Some(first) = self.planned.get(&key) {
            return fail(
                name,
                format!("row {first} already imports {host_name} into this folder"),
            );
        }
        self.planned.insert(key, line);

        let host = ImportedHost {
            name: host_name.clone(),
            address,
            folder: folder.clone(),
            fields,
            port,
            jump_host: None,
            settings,
            tags,
            custom,
        };
        let outcome = match self.existing_host(&folder, &host_name) {
            Some(id) => PreviewOutcome::Exists { id },
            None => {
                self.note_new_folders(&folder);
                PreviewOutcome::Create {
                    id: HostId::new(join(&folder, &format!("{host_name}.{HOST_EXTENSION}"))),
                }
            }
        };
        preview(host_name, outcome, Some(host), username)
    }

    /// Gives each row its jump host: the id or name written, looked up in
    /// the workspace and in the file's own hosts. A row that names none that
    /// exists fails.
    fn settle_jump_hosts(&self, rows: &mut [PreviewRow]) {
        let mut by_name: HashMap<String, Vec<HostId>> = HashMap::new();
        let mut by_id: HashMap<String, HostId> = HashMap::new();
        for row in rows.iter() {
            if let (Some(_), PreviewOutcome::Create { id } | PreviewOutcome::Exists { id }) =
                (&row.host, &row.outcome)
            {
                by_name
                    .entry(names::folded(&row.name))
                    .or_default()
                    .push(id.clone());
                by_id.insert(names::folded(id.as_str()), id.clone());
            }
        }
        for (row, wants) in rows.iter_mut().zip(&self.wants) {
            let Some(written) = &wants.jump_host else {
                continue;
            };
            let (PreviewOutcome::Create { id } | PreviewOutcome::Exists { id }) = &row.outcome
            else {
                continue;
            };
            match self.jump_host(written, id, &by_name, &by_id) {
                Ok(jump) => {
                    if let Some(host) = &mut row.host {
                        host.jump_host = Some(jump.to_string());
                    }
                }
                Err(reason) => {
                    row.outcome = PreviewOutcome::Fail { reason };
                    row.host = None;
                    row.username = None;
                }
            }
        }
    }

    /// The host `written` names as the jump host of the host `own`: an id
    /// of the workspace or the file, else a name (of the file first, then
    /// of the workspace) that only one host has.
    fn jump_host(
        &self,
        written: &str,
        own: &HostId,
        by_name: &HashMap<String, Vec<HostId>>,
        by_id: &HashMap<String, HostId>,
    ) -> Result<HostId, String> {
        let written = written.trim();
        let id = if let Some(id) = self.workspace.find_host_id(written) {
            id
        } else if let Some(id) = by_id.get(&names::folded(written)) {
            id.clone()
        } else {
            match by_name.get(&names::folded(written)).map(Vec::as_slice) {
                Some([one]) => one.clone(),
                Some(_) => {
                    return Err(format!(
                        "several hosts of the file are called {written}: write the id of the \
                         jump host (its folder and file name)"
                    ))
                }
                None => self.workspace.host_named(written).ok_or_else(|| {
                    format!(
                        "jump host {written}: no host of this workspace or of the file has \
                         that id, or is the only one with that name"
                    )
                })?,
            }
        };
        if id == *own {
            return Err(format!("the jump host {written} is the host itself"));
        }
        Ok(id)
    }

    /// The workspace path of the folder `path` names below the target: each
    /// name matched to an existing folder ignoring case, or to a new folder
    /// another row names.
    fn folder(&self, path: &str) -> Result<String, String> {
        let mut current = self.import.target.clone();
        let mut existing = self.workspace.folder(&current);
        for name in path
            .split(['/', '\\'])
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            let name = check_import_name(name)?;
            let child = existing.and_then(|folder| {
                folder
                    .folders
                    .iter()
                    .find(|child| names::same_name(&child.name, name))
            });
            current = match child {
                Some(child) => child.path.clone(),
                None => {
                    let path = join(&current, name);
                    self.new_folders
                        .get(&names::folded(&path))
                        .cloned()
                        .unwrap_or(path)
                }
            };
            existing = child;
        }
        Ok(current)
    }

    /// Records the folders of `folder` that do not exist yet.
    fn note_new_folders(&mut self, folder: &str) {
        let mut current = String::new();
        for name in folder.split('/').filter(|n| !n.is_empty()) {
            current = join(&current, name);
            if self.workspace.folder(&current).is_none()
                && !self.new_folders.contains_key(&names::folded(&current))
            {
                self.new_folders
                    .insert(names::folded(&current), current.clone());
                self.new_folder_order.push(current.clone());
            }
        }
    }

    /// The host of the folder at `folder` that a new host called `name`
    /// would clash with: by file name, or by the name in its file.
    fn existing_host(&mut self, folder: &str, name: &str) -> Option<HostId> {
        let workspace = self.workspace;
        let hosts = self
            .existing
            .entry(folder.to_string())
            .or_insert_with(|| existing_hosts(workspace, folder));
        hosts.get(&names::folded(name)).cloned()
    }
}
