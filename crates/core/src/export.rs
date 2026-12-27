//! "Export hosts…" (#148): the hosts the window shows (the typed words and
//! the saved filter, as the core matches them) written to a file the user
//! picked, as CSV in the columns the CSV import reads back, or as the JSON
//! the headless binary's `inventory` prints.
//!
//! The CSV carries what each host sets itself, never what it inherits, so
//! importing it into an empty workspace gives the same hosts: a setting the
//! host does not set stays empty and keeps inheriting. It cannot carry the
//! settings of folders (nor their descriptions and tags), a host's tags
//! inherited from a folder, the settings the import has no column for
//! (timeouts, keepalives, anti-idle, backups, paste pacing, encoding, key
//! mapping, agent forwarding, log options, upload checks, reconnect, web
//! links, port forwards, pinned buttons), the username (a host does not
//! store one) and the extra keys of a host file. Custom fields named like a
//! secret are never written, and neither is anything else secret: no
//! credential store is read. Custom fields whose names the import would
//! read as a built-in column or as a duplicate, and tags containing a
//! separator, are left out and listed in [`HostsExport::left_out`], and so
//! is every own setting of a host that has no column (`<id>: connect_timeout`).
//!
//! A host's jump host is written as the id the import will give it
//! (`folder/<name>.yaml`, which differs from the host's own id when its
//! `name:` is not its file name). When the jump host is not among the hosts
//! exported (a filtered export), or shares its folder and name with another
//! exported host, the cell is left empty and the host is listed. Two hosts
//! of one folder with one name (ignoring case) are listed too: an import
//! writes only one of them. A cell a spreadsheet would run as a formula
//! (starting with `=`, `+`, `-`, `@`, a tab or a carriage return) is written
//! with a `'` in front, which the CSV import takes off again. The JSON is the
//! whole resolved inventory (see [`crate::inventory`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::import::csv::{guard, suggest_mapping, ColumnTarget, HostField, ImportSetting};
use crate::inventory::{self, Limit};
use crate::names;
use crate::scrollback::{save_text, SaveError};
use crate::workspace::{join, Host, HostId, SavedFilter, Settings, Workspace, HOST_EXTENSION};

/// What a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// The CSV import's columns.
    Csv,
    /// The inventory export (`enodix-cli inventory`).
    Json,
}

impl Format {
    /// JSON for a `.json` file name (ignoring case), else CSV.
    pub fn for_path(path: &Path) -> Self {
        let json = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
        if json {
            Self::Json
        } else {
            Self::Csv
        }
    }
}

/// Why nothing was exported.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// A condition of the filter is not valid.
    #[error("{0}")]
    Filter(String),
    #[error(transparent)]
    Save(#[from] SaveError),
}

/// An export, made but not yet written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostsExport {
    pub format: Format,
    /// The file's text.
    pub text: String,
    /// How many hosts it holds.
    pub hosts: usize,
    /// Fields that could not be written, by host (`id: tag x`) or for all
    /// of them (`custom.key`); see the module docs.
    pub left_out: Vec<String>,
}

/// What was saved.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsSaved {
    pub hosts: usize,
    pub left_out: Vec<String>,
}

/// The hosts `filter` shows, by id; every host when it has no conditions.
pub fn shown_hosts(
    workspace: &Workspace,
    filter: &SavedFilter,
) -> Result<Vec<HostId>, ExportError> {
    if filter.conditions.is_empty() {
        let all = inventory::export(workspace, &Limit::All).expect("everything can be exported");
        return Ok(all.hosts.into_iter().map(|host| host.id).collect());
    }
    workspace
        .apply_filter(filter)
        .map(|view| view.hosts)
        .map_err(ExportError::Filter)
}

/// Writes the hosts `filter` shows to `path`, as the file's extension says
/// (`.json`, else CSV), replacing the file.
pub fn save_shown(
    workspace: &Workspace,
    filter: &SavedFilter,
    path: &Path,
) -> Result<HostsSaved, ExportError> {
    let ids = shown_hosts(workspace, filter)?;
    let export = export_hosts(workspace, &ids, Format::for_path(path));
    save_text(path, &export.text)?;
    Ok(HostsSaved {
        hosts: export.hosts,
        left_out: export.left_out,
    })
}

/// The hosts `ids` (ones the workspace does not have are skipped) as a file.
pub fn export_hosts(workspace: &Workspace, ids: &[HostId], format: Format) -> HostsExport {
    match format {
        Format::Csv => csv(workspace, ids),
        Format::Json => json(workspace, ids),
    }
}

fn json(workspace: &Workspace, ids: &[HostId]) -> HostsExport {
    let present: Vec<String> = ids
        .iter()
        .filter(|id| workspace.host(id).is_some())
        .map(|id| id.as_str().to_owned())
        .collect();
    let export = inventory::export(workspace, &Limit::Hosts(present))
        .expect("the hosts are in the workspace");
    let left_out = export
        .hosts
        .iter()
        .flat_map(|host| {
            host.withheld
                .iter()
                .map(|key| format!("{}: {key}", host.id))
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&export).expect("an inventory is JSON");
    text.push('\n');
    HostsExport {
        format: Format::Json,
        text,
        hosts: export.hosts.len(),
        left_out,
    }
}

/// One column: its header and a host's
/// text for it.
struct Column {
    header: String,
    value: Box<dyn Fn(&Host) -> String>,
}

fn csv(workspace: &Workspace, ids: &[HostId]) -> HostsExport {
    let hosts: Vec<&Host> = ids.iter().filter_map(|id| workspace.host(id)).collect();
    let mut left_out = Vec::new();
    let mut columns: Vec<Column> = Vec::new();
    let jump_cells = jump_cells(workspace, &hosts, &mut left_out);
    for host in &hosts {
        for key in dropped_settings(&host.settings) {
            left_out.push(format!("{}: {key}", host.id));
        }
    }

    for field in HostField::ALL {
        let value = move |host: &Host| field_text(host, field);
        let required = matches!(field, HostField::Name | HostField::Address);
        if required || hosts.iter().any(|host| !value(host).is_empty()) {
            columns.push(Column {
                header: field.key().to_owned(),
                value: Box::new(value),
            });
        }
    }
    for host in &hosts {
        for tag in host.tags.iter().filter(|tag| has_separator(tag)) {
            left_out.push(format!("{}: tag {tag}", host.id));
        }
    }
    if hosts.iter().any(|host| !host.tags.is_empty()) {
        columns.push(Column {
            header: "tags".into(),
            value: Box::new(|host| {
                host.tags
                    .iter()
                    .filter(|tag| !has_separator(tag))
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            }),
        });
    }
    if hosts.iter().any(|host| host.id.as_str().contains('/')) {
        columns.push(Column {
            header: "folder".into(),
            value: Box::new(|host| {
                host.id
                    .as_str()
                    .rsplit_once('/')
                    .map_or("", |(folder, _)| folder)
                    .to_owned()
            }),
        });
    }
    for setting in ImportSetting::ALL {
        let cells = jump_cells.clone();
        let value = move |host: &Host| {
            if setting == ImportSetting::JumpHost {
                cells.get(&host.id).cloned().unwrap_or_default()
            } else {
                setting_text(&host.settings, setting)
            }
        };
        if hosts.iter().any(|host| !value(host).is_empty()) {
            columns.push(Column {
                header: setting_header(setting).to_owned(),
                value: Box::new(value),
            });
        }
    }

    // Custom fields: one column per key (ignoring case), if the import
    // would read its header as that custom field.
    let mut keys: Vec<String> = Vec::new();
    let mut withheld: Vec<String> = Vec::new();
    for host in &hosts {
        for field in &host.custom {
            if crate::import::is_secret_name(&field.key) {
                if !withheld.contains(&field.key) {
                    withheld.push(field.key.clone());
                }
            } else if let Some(chosen) =
                keys.iter().find(|key| key.eq_ignore_ascii_case(&field.key))
            {
                if *chosen != field.key {
                    left_out.push(format!(
                        "{}: custom.{} (written under the name custom.{chosen})",
                        host.id, field.key
                    ));
                }
            } else {
                keys.push(field.key.clone());
            }
        }
    }
    for key in withheld {
        left_out.push(format!("custom.{key}"));
    }
    for key in keys {
        let header = key.trim().to_owned();
        let mut probe: Vec<String> = columns.iter().map(|c| c.header.clone()).collect();
        probe.push(header.clone());
        let target = ColumnTarget::Custom {
            key: header.clone(),
        };
        let formula = guard(&header) != header.as_str();
        if header.is_empty() || formula || suggest_mapping(&probe).last() != Some(&target) {
            left_out.push(format!("custom.{key}"));
            continue;
        }
        let wanted = key.clone();
        columns.push(Column {
            header,
            value: Box::new(move |host| {
                host.custom
                    .iter()
                    .find(|field| field.key.eq_ignore_ascii_case(&wanted))
                    .map(|field| field.value.clone())
                    .unwrap_or_default()
            }),
        });
    }

    let mut text = String::from('\u{feff}');
    let line = |cells: Vec<String>| cells.join(",") + "\r\n";
    text.push_str(&line(columns.iter().map(|c| quote(&c.header)).collect()));
    for host in &hosts {
        text.push_str(&line(
            columns
                .iter()
                .map(|c| quote(&guard(&(c.value)(host))))
                .collect(),
        ));
    }
    HostsExport {
        format: Format::Csv,
        text,
        hosts: hosts.len(),
        left_out,
    }
}

fn has_separator(tag: &str) -> bool {
    tag.contains([',', ';', '|'])
}

/// Adds a row to `text`, a CSV file for spreadsheets. A cell that one would
/// run as a formula gets a `'` in front.
pub(crate) fn csv_row<T: AsRef<str>>(text: &mut String, cells: &[T]) {
    let cells: Vec<String> = cells
        .iter()
        .map(|cell| quote(&crate::import::csv::guard(cell.as_ref())))
        .collect();
    text.push_str(&cells.join(","));
    text.push_str("\r\n");
}

/// A cell, quoted when it holds a separator, a quote or a line break, or
/// would lose its edges to trimming.
pub(crate) fn quote(cell: &str) -> String {
    let plain = !cell.contains([',', ';', '"', '\n', '\r']) && cell == cell.trim();
    if plain {
        cell.to_owned()
    } else {
        format!("\"{}\"", cell.replace('"', "\"\""))
    }
}

fn field_text(host: &Host, field: HostField) -> String {
    let own = |value: &Option<String>| value.clone().unwrap_or_default();
    match field {
        HostField::Name => host.name.clone(),
        HostField::Address => host.address.clone(),
        HostField::Vendor => own(&host.vendor),
        HostField::Platform => own(&host.settings.platform),
        HostField::Model => own(&host.model),
        HostField::SerialNumber => own(&host.serial_number),
        HostField::Site => own(&host.site),
        HostField::Building => own(&host.building),
        HostField::Room => own(&host.room),
        HostField::Rack => own(&host.rack),
        HostField::RackUnit => own(&host.rack_unit),
        HostField::Role => own(&host.role),
        HostField::Description => own(&host.description),
    }
}

/// The text the import reads back as the setting's value; empty when the
/// host does not set it.
fn setting_text(settings: &Settings, setting: ImportSetting) -> String {
    let serial = &settings.serial;
    match setting {
        ImportSetting::Protocol => word(&settings.protocol),
        ImportSetting::Port => number(settings.port),
        ImportSetting::CredentialProfile => settings.credential_profile.clone().unwrap_or_default(),
        ImportSetting::JumpHost => settings.jump_host.clone().unwrap_or_default(),
        ImportSetting::Environment => word(&settings.environment),
        ImportSetting::LegacyCrypto => flag(settings.legacy_crypto),
        ImportSetting::TerminalType => word(&settings.terminal_type),
        ImportSetting::Logging => flag(settings.logging),
        ImportSetting::SerialPort => serial.port.clone().unwrap_or_default(),
        ImportSetting::BaudRate => number(serial.baud_rate),
        ImportSetting::DataBits => number(serial.data_bits),
        ImportSetting::Parity => word(&serial.parity),
        ImportSetting::StopBits => number(serial.stop_bits),
        ImportSetting::FlowControl => word(&serial.flow_control),
    }
}

/// An enum's file word (`ssh`), empty for `None`.
fn word(value: &impl serde::Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        _ => String::new(),
    }
}

fn number<T: ToString>(value: Option<T>) -> String {
    value.map(|n| n.to_string()).unwrap_or_default()
}

fn flag(value: Option<bool>) -> String {
    value.map(|on| on.to_string()).unwrap_or_default()
}

/// The header of a setting's column: its file key, with the serial
/// parameters named as the import's suggestions know them.
fn setting_header(setting: ImportSetting) -> &'static str {
    match setting {
        ImportSetting::SerialPort => "serial_port",
        ImportSetting::BaudRate => "baud_rate",
        ImportSetting::DataBits => "data_bits",
        ImportSetting::Parity => "parity",
        ImportSetting::StopBits => "stop_bits",
        ImportSetting::FlowControl => "flow_control",
        other => other.key(),
    }
}

/// The id the CSV import gives the host a row writes: its folder and
/// `<name>.yaml`.
fn import_id(host: &Host) -> String {
    let folder = host
        .id
        .as_str()
        .rsplit_once('/')
        .map_or("", |(folder, _)| folder);
    join(folder, &format!("{}.{HOST_EXTENSION}", host.name.trim()))
}

/// What each host's `jump_host` cell holds (an id the import will create),
/// leaving out of the map the hosts whose jump host cannot be written, and
/// listing them, and the hosts the import would write as one.
fn jump_cells(
    workspace: &Workspace,
    hosts: &[&Host],
    left_out: &mut Vec<String>,
) -> HashMap<HostId, String> {
    let mut first: HashMap<String, &HostId> = HashMap::new();
    let mut shared: HashSet<String> = HashSet::new();
    for host in hosts {
        let key = names::folded(&import_id(host));
        match first.get(&key) {
            Some(earlier) => {
                shared.insert(key);
                left_out.push(format!(
                    "{}: same folder and name as {earlier}, so an import writes only one of them",
                    host.id
                ));
            }
            None => {
                first.insert(key, &host.id);
            }
        }
    }
    let exported: HashMap<&HostId, &Host> = hosts.iter().map(|host| (&host.id, *host)).collect();
    let mut cells = HashMap::new();
    for host in hosts {
        let Some(reference) = host.settings.jump_host.as_deref().map(str::trim) else {
            continue;
        };
        if reference.is_empty() {
            continue;
        }
        let target = workspace
            .find_host_id(reference)
            .or_else(|| workspace.host_named(reference));
        let Some(target) = target else {
            left_out.push(format!(
                "{}: jump host {reference} is not in the workspace",
                host.id
            ));
            continue;
        };
        let Some(jump) = exported.get(&target) else {
            left_out.push(format!(
                "{}: jump host {reference} is not among the hosts exported",
                host.id
            ));
            continue;
        };
        let id = import_id(jump);
        if shared.contains(&names::folded(&id)) {
            left_out.push(format!(
                "{}: jump host {reference} has the folder and name of another exported host",
                host.id
            ));
            continue;
        }
        cells.insert(host.id.clone(), id);
    }
    cells
}

/// The keys of the host's own settings that no CSV column carries.
fn dropped_settings(settings: &Settings) -> Vec<&'static str> {
    let own = [
        ("agent_forwarding", settings.agent_forwarding.is_some()),
        ("x11_forwarding", settings.x11_forwarding.is_some()),
        ("answer_login", settings.answer_login.is_some()),
        ("enter_enable", settings.enter_enable.is_some()),
        ("connect_timeout", settings.connect_timeout.is_some()),
        ("keepalive", settings.keepalive.is_some()),
        ("keepalive_max", settings.keepalive_max.is_some()),
        ("anti_idle", settings.anti_idle.is_some()),
        ("anti_idle_send", settings.anti_idle_send.is_some()),
        ("break_sequence", settings.break_sequence.is_some()),
        ("verify_uploads", settings.verify_uploads.is_some()),
        ("auto_reconnect", settings.auto_reconnect.is_some()),
        ("log_timestamps", settings.log_timestamps.is_some()),
        ("log_time_zone", settings.log_time_zone.is_some()),
        ("log_header", settings.log_header.is_some()),
        ("backup_on_login", settings.backup_on_login.is_some()),
        (
            "backup_keep_versions",
            settings.backup_keep_versions.is_some(),
        ),
        ("backup_keep_days", settings.backup_keep_days.is_some()),
        ("paste_line_delay", settings.paste_line_delay.is_some()),
        ("paste_wait_prompt", settings.paste_wait_prompt.is_some()),
        ("encoding", settings.encoding.is_some()),
        ("backspace", settings.backspace.is_some()),
        ("delete_key", settings.delete_key.is_some()),
        ("enter_sends", settings.enter_sends.is_some()),
        ("local_echo", settings.local_echo.is_some()),
        ("web_links", !settings.web_links.is_empty()),
        ("forwards", !settings.forwards.is_empty()),
        ("buttons", !settings.buttons.is_empty()),
    ];
    own.into_iter()
        .filter(|(_, set)| *set)
        .map(|(key, _)| key)
        .collect()
}
