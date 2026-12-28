//! Nornir import: the hosts of a Nornir simple inventory.
//!
//! A simple inventory is a hosts file, optionally with a groups file and a
//! defaults file ([`NornirInventory::parse`] / [`NornirInventory::read`]).
//! Each host goes to the target folder as a host file named after its key:
//! `hostname` is the management address, `port` the port setting,
//! `platform` the platform field. Values a host does not set itself come
//! from its groups as Nornir resolves them (its groups in order, each
//! followed by its own parent groups, depth first), then from the defaults;
//! `data` is resolved key by key the same way, and every entry becomes a
//! custom field (nested mappings as `parent.child` keys, lists of plain
//! values joined with `, `, anything else as JSON). Numbers and booleans
//! without quotes are taken as they are written (`65000.10`, #593). Every
//! group a host belongs to, its groups' parents included, becomes a tag;
//! without a groups file, the groups a host names are its tags.
//!
//! Never imported: passwords and other secrets (any key named like one, at
//! any depth: reported once per place in the files), usernames (they belong
//! in a credential profile), `connection_options`, and keys a simple
//! inventory does not have; each is listed in the report as skipped. Hosts
//! that exist already are handled as in every import (see
//! [`crate::import`]).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::Serialize;
use serde_norway::{Mapping, Value};

use super::csv::HostField;
use super::{
    cap_reason, cut, existing_hosts, is_secret_name, on_one_line, repeated_host, write_planned_in,
    Budget, FieldValue, ImportReport, ImportedHost, Planned, PreviewOutcome, ReportEntry, TooMuch,
    PASSWORDS_SKIPPED, VALUE,
};
use crate::names::{self, misleading, visible};
use crate::workspace::depth::{nested_deeper_than, refuse_expanding};
use crate::workspace::import::check_import_name;
use crate::workspace::written::{self, plain, without_marks};
use crate::workspace::{bad_address, BadAddress};
use crate::workspace::{join, CustomField, HostId, Protocol, Settings, Workspace, HOST_EXTENSION};

/// One of the files of a simple inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NornirFile {
    Hosts,
    Groups,
    Defaults,
    /// An Ansible inventory (#144), read on the same path.
    Ansible,
}

impl NornirFile {
    /// What the file's top level must be.
    fn expected(self) -> &'static str {
        match self {
            Self::Hosts | Self::Groups => "a mapping of names to entries",
            Self::Defaults => "a mapping of settings",
            Self::Ansible => {
                "a mapping of groups (`all:` with its `hosts:` and `children:`) or an INI \
                 inventory; a list of hosts is neither"
            }
        }
    }
}

impl fmt::Display for NornirFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hosts => "hosts",
            Self::Groups => "groups",
            Self::Defaults => "defaults",
            Self::Ansible => "Ansible inventory",
        })
    }
}

/// Inventory files that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum NornirError {
    #[error("cannot read the {file} file: {reason}")]
    Io { file: NornirFile, reason: String },
    #[error("the {file} file is not valid YAML: {reason}")]
    Yaml { file: NornirFile, reason: String },
    #[error("the {file} file is not {}", file.expected())]
    NotAMapping { file: NornirFile },
    #[error("the {file} file has more than {max} hosts: import a smaller inventory")]
    TooManyHosts { file: NornirFile, max: usize },
    #[error("the {file} file cannot be imported: {reason}")]
    TooMuch { file: NornirFile, reason: TooMuch },
}

/// An import that cannot run.
#[derive(Debug, thiserror::Error)]
pub enum NornirImportError {
    #[error("the target folder {0} is not in this workspace")]
    NoSuchFolder(String),
    #[error("the inventory cannot be imported: {0}")]
    TooMuch(#[from] TooMuch),
}

/// A host or group of an inventory file.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) name: String,
    /// Where its key is in its file, when it could be found.
    pub(super) line: Option<usize>,
    pub(super) value: Value,
}

/// A simple inventory as read: its hosts, groups and defaults.
#[derive(Debug, Clone)]
pub struct NornirInventory {
    pub(super) hosts: Vec<Entry>,
    /// `None` without a groups file.
    pub(super) groups: Option<Vec<Entry>>,
    pub(super) defaults: Option<Mapping>,
}

impl NornirInventory {
    /// Reads the files at these paths.
    pub fn read(
        hosts: &Path,
        groups: Option<&Path>,
        defaults: Option<&Path>,
    ) -> Result<Self, NornirError> {
        let hosts = read_text(hosts, NornirFile::Hosts)?;
        let groups = groups
            .map(|p| read_text(p, NornirFile::Groups))
            .transpose()?;
        let defaults = defaults
            .map(|p| read_text(p, NornirFile::Defaults))
            .transpose()?;
        Self::parse(&hosts, groups.as_deref(), defaults.as_deref())
    }

    /// Reads the text of a hosts file, and of a groups and a defaults file
    /// if there are any. Empty files are empty inventories.
    pub fn parse(
        hosts: &str,
        groups: Option<&str>,
        defaults: Option<&str>,
    ) -> Result<Self, NornirError> {
        Ok(Self {
            hosts: entries(hosts, NornirFile::Hosts)?,
            groups: groups
                .map(|text| entries(text, NornirFile::Groups))
                .transpose()?,
            defaults: defaults
                .map(|text| mapping(text, NornirFile::Defaults))
                .transpose()?,
        })
    }
}

/// The largest inventory file read, in bytes.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The text of the inventory file at `path`.
pub(super) fn read_text(path: &Path, file: NornirFile) -> Result<String, NornirError> {
    super::read_capped(path, MAX_BYTES)
        .and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| "stream did not contain valid UTF-8".into())
        })
        .map_err(|reason| NornirError::Io { file, reason })
}

/// The top-level mapping of an inventory file (empty for an empty file), its
/// numbers and booleans kept as they are written.
pub(super) fn mapping(text: &str, file: NornirFile) -> Result<Mapping, NornirError> {
    let yaml = |reason: String| NornirError::Yaml { file, reason };
    let mut value = yaml_value(text).map_err(yaml)?;
    value
        .apply_merge()
        .map_err(|error| yaml(error.to_string()))?;
    match value {
        Value::Null => Ok(Mapping::new()),
        Value::Mapping(mapping) => Ok(mapping),
        _ => Err(NornirError::NotAMapping { file }),
    }
}

/// How deep an inventory may be nested: as deep as the YAML library reads
/// (deeper only where an alias stands for what is nested).
const MAX_NESTING: usize = 128;

/// Reads YAML text as [`written::parse`] does. Nested deeper than
/// [`MAX_NESTING`] it is refused before the library reads it, which takes
/// minutes to say so of a file of a few hundred kilobytes (#601).
pub(super) fn yaml_value(text: &str) -> Result<Value, String> {
    if nested_deeper_than(text, MAX_NESTING) {
        return Err(format!("it is nested deeper than {MAX_NESTING} levels"));
    }
    refuse_expanding(text)?;
    written::parse(text).map_err(|error| error.to_string())
}

/// The named entries of a hosts or groups file, in file order.
fn entries(text: &str, file: NornirFile) -> Result<Vec<Entry>, NornirError> {
    let lines = top_level_lines(text);
    Ok(mapping(text, file)?
        .into_iter()
        .filter_map(|(key, value)| {
            let name = scalar_text(&key)?;
            Some(Entry {
                line: lines.get(&name).copied(),
                name,
                value,
            })
        })
        .collect())
}

/// The line (1-based) of each key written at the start of a line: the
/// top-level keys of a block-style YAML file.
fn top_level_lines(text: &str) -> HashMap<String, usize> {
    let mut lines = HashMap::new();
    for (index, line) in text.lines().enumerate() {
        let Some(first) = line.chars().next() else {
            continue;
        };
        if first.is_whitespace() || matches!(first, '#' | '-' | '.' | '%' | '{' | '[') {
            continue;
        }
        let key = match first {
            '\'' | '"' => line[1..].find(first).map(|end| &line[1..=end]),
            _ => line.find(':').map(|end| line[..end].trim_end()),
        };
        if let Some(key) = key {
            let key = if first == '\'' {
                key.replace("''", "'")
            } else {
                key.to_string()
            };
            lines.entry(key).or_insert(index + 1);
        }
    }
    lines
}

/// A plain value as text, as it was written and without a tag of the file's
/// own (`None` for null, lists and mappings).
pub(super) fn scalar_text(value: &Value) -> Option<String> {
    written::scalar_text(value).or_else(|| match value {
        Value::Tagged(tagged) => scalar_text(&tagged.value),
        _ => None,
    })
}

/// A value as it reads in YAML, for messages.
fn yaml_text(value: &Value) -> String {
    scalar_text(value).unwrap_or_else(|| {
        serde_norway::to_string(&without_marks(value))
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    })
}

/// The keys of a simple inventory's hosts, groups and defaults.
const HOSTNAME: &str = "hostname";
const PORT: &str = "port";
const PLATFORM: &str = "platform";
const USERNAME: &str = "username";
const GROUPS: &str = "groups";
const DATA: &str = "data";
const CONNECTION_OPTIONS: &str = "connection_options";

const USERNAME_SKIPPED: &str = "usernames belong in a credential profile; not imported";
const CONNECTION_OPTIONS_SKIPPED: &str =
    "connection options are not imported, apart from the port and an SSH or Telnet transport";
const UNKNOWN_SKIPPED: &str = "not part of a Nornir simple inventory; not imported";
const UNDEFINED_GROUP: &str = "not defined in the groups file: its hosts get the tag only";
const HIDDEN_SKIPPED: &str = "it holds control or invisible characters; not imported";
const GROUP_NOT_A_MAPPING: &str = "the group's entry is not a mapping; not used";

/// Which of a host's groups makes its folder, when the import keeps groups
/// as folders (#144).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupFolder {
    /// The first group the host names.
    First,
    /// The last group the host names.
    Last,
}

/// A simple inventory and the folder its hosts go to.
#[derive(Debug, Clone)]
pub struct NornirImport {
    pub inventory: NornirInventory,
    /// The workspace folder the hosts go to; empty for the root.
    pub target: String,
    /// Put each host in the folder of one of its groups (below `target`;
    /// the group's parent groups are the folders above it, and its own
    /// port and platform go to the folder it creates); `None`: all hosts
    /// in `target`.
    pub group_folders: Option<GroupFolder>,
}

/// What [`NornirImport::run`] would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NornirPreview {
    /// One per host of the hosts file, in file order.
    pub hosts: Vec<NornirPreviewHost>,
    /// What is never imported: passwords, usernames, connection options,
    /// unknown keys, groups the groups file lacks.
    pub skipped: Vec<ReportEntry>,
    /// The folders the import would create for groups, parents first.
    pub new_folders: Vec<String>,
    /// The settings each new folder would get (its group's port and
    /// platform): its hosts take them from it.
    pub folder_settings: Vec<(String, Settings)>,
}

/// What would become of one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NornirPreviewHost {
    /// Where the host's key is in the hosts file.
    pub line: Option<usize>,
    /// The host's key.
    pub name: String,
    pub outcome: PreviewOutcome,
    /// The values the host would get; `None` when it fails.
    pub host: Option<ImportedHost>,
}

impl NornirImport {
    /// What importing would do, host by host. Writes nothing.
    pub fn preview(&self, workspace: &Workspace) -> Result<NornirPreview, NornirImportError> {
        if workspace.folder(&self.target).is_none() {
            return Err(NornirImportError::NoSuchFolder(self.target.clone()));
        }
        Ok(Resolver::new(&self.inventory, self.group_folders).preview(workspace, &self.target)?)
    }

    /// Imports the hosts. Hosts that exist already are skipped unless their
    /// id is in `replace` (the user confirmed them); then they take the
    /// imported values and keep the rest. The workspace is reloaded once at
    /// the end, if anything was written.
    pub fn run(
        &self,
        workspace: &mut Workspace,
        replace: &[HostId],
    ) -> Result<ImportReport, NornirImportError> {
        let preview = self.preview(workspace)?;
        let mut report = ImportReport {
            skipped: preview.skipped.clone(),
            ..ImportReport::default()
        };
        let planned: Vec<Planned<'_>> = preview
            .hosts
            .iter()
            .map(|host| Planned {
                line: host.line,
                name: &host.name,
                outcome: &host.outcome,
                host: host.host.as_ref(),
            })
            .collect();
        write_planned_in(
            workspace,
            &planned,
            &preview.folder_settings,
            replace,
            &mut report,
        );
        Ok(report)
    }
}

/// One level a host takes values from: itself, a group, the defaults; with
/// its secrets removed.
struct Level {
    mapping: Mapping,
}

impl Level {
    fn get(&self, key: &str) -> Option<&Value> {
        self.mapping.get(key).filter(|value| !value.is_null())
    }
}

/// Resolves the hosts of an inventory.
struct Resolver<'a> {
    inventory: &'a NornirInventory,
    /// Groups by name, secrets removed; `None` for one whose entry is not a
    /// mapping.
    groups: HashMap<&'a str, Option<Level>>,
    defaults: Option<Level>,
    skipped: Vec<ReportEntry>,
    /// Undefined groups already reported.
    undefined: HashSet<String>,
    group_folders: Option<GroupFolder>,
    /// The folders known by lower-case path: their spelling, and the group
    /// that makes them (none: they exist already).
    known: HashMap<String, (String, Option<String>)>,
    /// The folders of groups that would be created, and their settings.
    new_folders: Vec<String>,
    folder_settings: Vec<(String, Settings)>,
    /// Groups already reported as making the folder of another group.
    merged: HashSet<String>,
    /// What the hosts may still take: each has a copy of what it inherits.
    budget: Budget,
}

impl<'a> Resolver<'a> {
    fn new(inventory: &'a NornirInventory, group_folders: Option<GroupFolder>) -> Self {
        let mut skipped = Vec::new();
        let defaults = inventory.defaults.as_ref().map(|defaults| {
            let place = Place {
                label: "defaults".into(),
                line: None,
            };
            level(defaults.clone(), &place, false, &mut skipped)
        });
        let mut groups = HashMap::new();
        for group in inventory.groups.iter().flatten() {
            let place = Place {
                label: format!("group {}", group.name),
                line: group.line,
            };
            let level = match &group.value {
                Value::Null => Some(Level {
                    mapping: Mapping::new(),
                }),
                Value::Mapping(mapping) => Some(level(mapping.clone(), &place, true, &mut skipped)),
                _ => {
                    skipped.push(place.entry(None, GROUP_NOT_A_MAPPING));
                    None
                }
            };
            groups.entry(group.name.as_str()).or_insert(level);
        }
        Self {
            inventory,
            groups,
            defaults,
            skipped,
            undefined: HashSet::new(),
            group_folders,
            known: HashMap::new(),
            new_folders: Vec::new(),
            folder_settings: Vec::new(),
            merged: HashSet::new(),
            budget: Budget::default(),
        }
    }

    fn preview(mut self, workspace: &Workspace, target: &str) -> Result<NornirPreview, TooMuch> {
        if self.group_folders.is_some() {
            fn collect(
                folder: &crate::workspace::Folder,
                out: &mut HashMap<String, (String, Option<String>)>,
            ) {
                for sub in &folder.folders {
                    out.insert(names::folded(&sub.path), (sub.path.clone(), None));
                    collect(sub, out);
                }
            }
            collect(workspace.tree(), &mut self.known);
        }
        // The hosts of each folder that exist already.
        let mut existing_in: HashMap<String, HashMap<String, HostId>> = HashMap::new();
        // Hosts planned by folder and lower-case name → their name and line.
        let mut planned: HashMap<(String, String), (&str, Option<usize>)> = HashMap::new();
        // The hosts of the workspace that are planned → the first's name.
        let mut taken: HashMap<HostId, &str> = HashMap::new();
        let mut hosts = Vec::new();
        for entry in &self.inventory.hosts {
            let result = self.host(entry, target);
            let preview = |outcome, host| NornirPreviewHost {
                line: entry.line,
                name: entry.name.clone(),
                outcome,
                host,
            };
            let host = match result {
                Ok(host) => host,
                Err(NoHost::Reason(reason)) => {
                    let reason = cap_reason(&reason);
                    hosts.push(preview(PreviewOutcome::Fail { reason }, None));
                    continue;
                }
                Err(NoHost::TooMuch(all)) => return Err(all),
            };
            self.budget.take(host.held())?;
            let key = (host.folder.clone(), names::folded(&host.name));
            if let Some((first, line)) = planned.get(&key) {
                let first = match line {
                    Some(line) => format!("{first} (line {line})"),
                    None => first.to_string(),
                };
                let reason = format!("{first} already imports a host with this name");
                hosts.push(preview(PreviewOutcome::Fail { reason }, None));
                continue;
            }
            planned.insert(key.clone(), (&entry.name, entry.line));
            let existing = existing_in
                .entry(host.folder.clone())
                .or_insert_with(|| existing_hosts(workspace, &host.folder));
            let outcome = match existing.get(&key.1) {
                Some(id) => match taken.get(id) {
                    Some(first) => PreviewOutcome::Fail {
                        reason: repeated_host(first, id),
                    },
                    None => {
                        taken.insert(id.clone(), &entry.name);
                        PreviewOutcome::Exists { id: id.clone() }
                    }
                },
                None => PreviewOutcome::Create {
                    id: HostId::new(join(
                        &host.folder,
                        &format!("{}.{HOST_EXTENSION}", host.name),
                    )),
                },
            };
            let host = (!matches!(outcome, PreviewOutcome::Fail { .. })).then_some(host);
            hosts.push(preview(outcome, host));
        }
        Ok(NornirPreview {
            hosts,
            skipped: self.skipped,
            new_folders: self.new_folders,
            folder_settings: self.folder_settings,
        })
    }

    /// The values the host `entry` gets, or why it cannot be imported.
    fn host(&mut self, entry: &Entry, target: &str) -> Result<ImportedHost, NoHost> {
        let place = Place {
            label: format!("host {}", entry.name),
            line: entry.line,
        };
        let own = match &entry.value {
            Value::Null => Mapping::new(),
            Value::Mapping(mapping) => mapping.clone(),
            _ => return Err("the host's entry is not a mapping".to_string().into()),
        };
        let own = level(own, &place, true, &mut self.skipped);
        let name = check_import_name(&entry.name)?.to_string();

        let groups = self.extended_groups(&own)?;
        let plan = self.folder_for(&own, target)?;
        let mut chain: Vec<&Level> = vec![&own];
        chain.extend(
            groups
                .iter()
                .filter_map(|group| self.groups.get(group.as_str()))
                .flatten(),
        );
        chain.extend(&self.defaults);
        let inherited = |key: &str| chain.iter().find_map(|level| level.get(key));

        let address = match inherited(HOSTNAME) {
            None => {
                let reason = "no hostname: not set on the host, its groups or the defaults";
                return Err(reason.to_string().into());
            }
            Some(value) => scalar_text(value)
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("hostname {} is not an address", yaml_text(value)))?,
        };
        let (protocol, disagree) = transport_protocol(&chain);
        if let Some(protocol) = protocol.filter(|_| !disagree.is_empty()) {
            let named = disagree
                .iter()
                .map(|(plugin, said)| format!("{plugin}: {}", protocol_name(*said)))
                .collect::<Vec<_>>()
                .join(", ");
            let reason = format!(
                "the connection plugins disagree on the transport ({named}); {} is imported, \
                 the first named: check the host's protocol",
                protocol_name(protocol)
            );
            self.skipped.push(ReportEntry {
                line: entry.line,
                name: format!("host {}: {CONNECTION_OPTIONS}", entry.name),
                host: None,
                reason: Some(super::cap_reason(&reason)),
            });
        }
        // Level by level: a level's own `port`, else the port of one of its
        // SSH connection plugins; the nearest level wins.
        let mut found: Option<u16> = None;
        for level in &chain {
            if let Some(value) = level.get(PORT) {
                found = Some(port(value)?);
                break;
            }
            if let Some(plugin) = plugin_port(level) {
                found = Some(plugin);
                break;
            }
        }
        let mut port = found;
        // As New host checks it (#131); a port after the hostname is taken
        // as the port setting, which a Nornir inventory has.
        let address = match bad_address(&address) {
            None => address,
            Some(BadAddress::Port { host, port: after }) => {
                let after: u16 =
                    after
                        .parse()
                        .ok()
                        .filter(|after| *after > 0)
                        .ok_or_else(|| {
                            format!("hostname {address} has {after} after it, which is not a port")
                        })?;
                if let Some(set) = port.filter(|set| *set != after) {
                    return Err(format!(
                        "hostname {address} has port {after} after it, but port is {set}: write \
                         the hostname without the port, or make them the same"
                    )
                    .into());
                }
                port = Some(after);
                host.to_string()
            }
            Some(bad) => return Err(bad.reason(&address, |_| String::new()).into()),
        };
        let mut fields = Vec::new();
        if let Some(value) = inherited(PLATFORM) {
            let platform = scalar_text(value)
                .ok_or_else(|| format!("platform {} is not text", yaml_text(value)))?;
            if !platform.trim().is_empty() {
                fields.push(FieldValue {
                    field: HostField::Platform,
                    value: on_one_line(platform.trim()),
                });
            }
        }

        // Data, key by key, nearest level first.
        let mut data: Vec<(String, &Value)> = Vec::new();
        let mut seen = HashSet::new();
        for level in &chain {
            let Some(Value::Mapping(mapping)) = level.get(DATA) else {
                continue;
            };
            for (key, value) in mapping {
                let Some(key) = scalar_text(key) else {
                    continue;
                };
                if seen.insert(key.clone()) {
                    data.push((key, value));
                }
            }
        }
        let mut custom = Vec::new();
        let mut left = self.budget.clone();
        for (key, value) in data {
            custom_fields(&key, value, &mut left, &mut custom)?;
        }

        // What the folders of the groups already say is not written again.
        if port.is_some() && port == plan.port {
            port = None;
        }
        fields.retain(|field| {
            field.field != HostField::Platform
                || Some(field.value.as_str()) != plan.platform.as_deref()
        });
        Ok(ImportedHost {
            name,
            address,
            folder: plan.folder,
            fields,
            settings: Settings {
                port,
                protocol,
                ..Settings::default()
            },
            tags: groups,
            custom,
            sync: None,
            rename: false,
        })
    }

    /// The folder a host goes to, and the port and platform its new
    /// folders give it. With groups as folders, that is the folder of the
    /// group the host picks, below the folders of that group's parents (the
    /// first parent of each); the new ones get their group's own port and
    /// platform.
    fn folder_for(&mut self, own: &Level, target: &str) -> Result<FolderPlan, String> {
        let mut plan = FolderPlan {
            folder: target.to_string(),
            port: None,
            platform: None,
        };
        let Some(mode) = self.group_folders else {
            return Ok(plan);
        };
        let named = group_names(own.get(GROUPS))?;
        let picked = match mode {
            GroupFolder::First => named.first(),
            GroupFolder::Last => named.last(),
        };
        let Some(picked) = picked else {
            return Ok(plan);
        };
        let mut chain = vec![picked.clone()];
        while chain.len() < MAX_FOLDER_DEPTH {
            let Some(Some(level)) = self.groups.get(chain[chain.len() - 1].as_str()) else {
                break;
            };
            let Some(parent) = group_names(level.get(GROUPS))
                .ok()
                .and_then(|parents| parents.into_iter().next())
            else {
                break;
            };
            if chain.contains(&parent) {
                break;
            }
            chain.push(parent);
        }
        chain.reverse();
        for (index, group) in chain.iter().enumerate() {
            let parent = index.checked_sub(1).map(|above| chain[above].as_str());
            let name = folder_name(group, parent);
            // Folders are found ignoring case, as the file system does: one
            // that exists, or that another group of another spelling makes,
            // is used under its own spelling and keeps its settings.
            let wanted = join(&plan.folder, name);
            let key = names::folded(&wanted);
            let ours = match self.known.get(&key) {
                Some((actual, None)) => {
                    plan.folder = actual.clone();
                    false
                }
                Some((actual, Some(owner))) => {
                    plan.folder = actual.clone();
                    // Another group makes this folder already (another
                    // spelling, or `Lab` and `Madrid/Lab` both in `Madrid`):
                    // its hosts share it, and the folder keeps the first
                    // group's values. Said once per group.
                    if owner != group && self.merged.insert(group.clone()) {
                        let line = self
                            .inventory
                            .groups
                            .iter()
                            .flatten()
                            .find(|entry| entry.name == *group)
                            .and_then(|entry| entry.line);
                        let reason = format!(
                            "makes the folder {actual}, as group {owner} does: its hosts go \
                             there too, and its own port and platform stay on them"
                        );
                        self.skipped.push(ReportEntry {
                            line,
                            name: format!("group {group}"),
                            host: None,
                            reason: Some(super::cap_reason(&reason)),
                        });
                    }
                    owner == group
                }
                None => {
                    check_import_name(name).map_err(|error| {
                        format!("group {} cannot be a folder: {error}", cut(group, 80))
                    })?;
                    self.known
                        .insert(key, (wanted.clone(), Some(group.clone())));
                    self.new_folders.push(wanted.clone());
                    plan.folder = wanted;
                    true
                }
            };
            if !ours {
                continue;
            }
            let level = self.groups.get(group.as_str()).and_then(Option::as_ref);
            let group_port = level
                .and_then(|level| level.get(PORT))
                .and_then(|value| port(value).ok());
            let group_platform = level
                .and_then(|level| level.get(PLATFORM))
                .and_then(scalar_text)
                .map(|text| on_one_line(text.trim()))
                .filter(|text| !text.is_empty());
            if (group_port.is_some() || group_platform.is_some())
                && !self
                    .folder_settings
                    .iter()
                    .any(|(path, _)| *path == plan.folder)
            {
                self.folder_settings.push((
                    plan.folder.clone(),
                    Settings {
                        port: group_port,
                        platform: group_platform.clone(),
                        ..Settings::default()
                    },
                ));
            }
            // The nearest new folder that sets a value gives it.
            plan.port = group_port.or(plan.port);
            plan.platform = group_platform.or(plan.platform);
        }
        Ok(plan)
    }

    /// The groups the host is in: those it names, each followed by its own
    /// parent groups (depth first), each once. Groups the groups file lacks
    /// are reported once.
    fn extended_groups(&mut self, own: &Level) -> Result<Vec<String>, String> {
        let named = group_names(own.get(GROUPS))?;
        let mut groups = Vec::new();
        let mut seen = HashSet::new();
        let mut stack: Vec<String> = named.into_iter().rev().collect();
        while let Some(group) = stack.pop() {
            if !seen.insert(group.clone()) {
                continue;
            }
            groups.push(group.clone());
            match self.groups.get(group.as_str()) {
                Some(Some(level)) => {
                    // A parent list that is not one is left out.
                    let parents = group_names(level.get(GROUPS)).unwrap_or_default();
                    stack.extend(parents.into_iter().rev());
                }
                Some(None) => {}
                // Reported once, and only when there is a groups file.
                None if self.inventory.groups.is_some() && self.undefined.insert(group.clone()) => {
                    let place = Place {
                        label: format!("group {group}"),
                        line: None,
                    };
                    self.skipped.push(place.entry(None, UNDEFINED_GROUP));
                }
                None => {}
            }
        }
        Ok(groups)
    }
}

/// Why a host is not imported.
enum NoHost {
    /// It fails by itself.
    Reason(String),
    /// Nothing is imported.
    TooMuch(TooMuch),
}

impl From<String> for NoHost {
    fn from(reason: String) -> Self {
        Self::Reason(reason)
    }
}

impl From<TooMuch> for NoHost {
    fn from(all: TooMuch) -> Self {
        Self::TooMuch(all)
    }
}

/// The folder a host goes to and what the new folders above it set.
struct FolderPlan {
    folder: String,
    port: Option<u16>,
    platform: Option<String>,
}

/// The deepest chain of parent groups made into folders.
const MAX_FOLDER_DEPTH: usize = 32;

/// The connection plugins whose `port` is the SSH or Telnet port. NETCONF's
/// and NAPALM's are not: NAPALM's is the port of its driver's own API (NETCONF
/// for Junos, eAPI for EOS, NX-API for NX-OS) and only some drivers use SSH.
const PORT_PLUGINS: [&str; 3] = ["netmiko", "paramiko", "scrapli"];

/// The port of the first of a level's connection plugins that has one.
fn plugin_port(level: &Level) -> Option<u16> {
    let Some(Value::Mapping(plugins)) = level.get(CONNECTION_OPTIONS) else {
        return None;
    };
    plugins.iter().find_map(|(name, options)| {
        let name = scalar_text(name)?.to_lowercase();
        if !PORT_PLUGINS.contains(&name.as_str()) {
            return None;
        }
        options
            .as_mapping()?
            .get("port")
            .and_then(|value| port(value).ok())
    })
}

/// The folder a group makes below the folder of `parent` (its first parent
/// group, the folder above): its name, or the part after `<parent>/` when
/// it is named by its path below that parent, as the Python bridge names
/// the groups of a workspace's folders (`Madrid/Lab` in `Madrid`), so that
/// its inventory comes back as the folders it came from (#255). Any other
/// name with a `/` stays whole, and is refused as a folder name.
fn folder_name<'g>(group: &'g str, parent: Option<&str>) -> &'g str {
    parent
        .and_then(|parent| group.strip_prefix(parent))
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|name| !name.is_empty())
        .unwrap_or(group)
}

/// The protocol the connection options of a host name (the first along its
/// levels): a Telnet or SSH transport (`extras.device_type` ending in
/// `_telnet`, or `extras.transport`, as Netmiko, Scrapli and NAPALM name it).
/// With it, when the plugins of that level do not all agree, what each one
/// says (a Netmiko `device_type` such as `cisco_ios` says SSH), for a note:
/// the first named still wins.
fn transport_protocol(chain: &[&Level]) -> (Option<Protocol>, Vec<(String, Protocol)>) {
    for level in chain {
        let Some(Value::Mapping(plugins)) = level.get(CONNECTION_OPTIONS) else {
            continue;
        };
        let Some(protocol) = plugins
            .iter()
            .filter_map(|(_, options)| options.as_mapping())
            .find_map(protocol_of)
        else {
            continue;
        };
        let said: Vec<(String, Protocol)> = plugins
            .iter()
            .filter_map(|(name, options)| {
                let name = scalar_text(name)?;
                let options = options.as_mapping()?;
                let protocol = protocol_of(options).or_else(|| implied_protocol(&name, options))?;
                Some((name, protocol))
            })
            .collect();
        let disagree = said.iter().any(|(_, said)| *said != protocol);
        return (Some(protocol), if disagree { said } else { Vec::new() });
    }
    (None, Vec::new())
}

/// The protocol a plugin uses without naming it: Netmiko's `device_type`
/// is SSH unless it ends in `_telnet` or `_serial` (or is its
/// `terminal_server`). Only used to notice plugins that disagree.
fn implied_protocol(plugin: &str, options: &Mapping) -> Option<Protocol> {
    if !plugin.eq_ignore_ascii_case("netmiko") {
        return None;
    }
    let device = options
        .get("extras")?
        .as_mapping()?
        .get("device_type")
        .and_then(scalar_text)?
        .trim()
        .to_lowercase();
    let other = device.is_empty()
        || device.ends_with("_telnet")
        || device.ends_with("_serial")
        || device == "terminal_server";
    (!other).then_some(Protocol::Ssh)
}

/// How a transport is named in a note.
fn protocol_name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Serial => "Serial",
        Protocol::Raw => "Raw",
    }
}

/// The protocol one plugin's options name, if they do.
fn protocol_of(options: &Mapping) -> Option<Protocol> {
    let extras = options.get("extras")?.as_mapping()?;
    let optional = extras.get("optional_args").and_then(Value::as_mapping);
    let words = [
        extras.get("device_type"),
        extras.get("transport"),
        optional.and_then(|optional| optional.get("transport")),
    ];
    for word in words.into_iter().flatten().filter_map(scalar_text) {
        let word = word.trim().to_lowercase();
        if word.ends_with("_telnet") || word == "telnet" || word == "asynctelnet" {
            return Some(Protocol::Telnet);
        }
        if matches!(
            word.as_str(),
            "ssh" | "ssh2" | "system" | "paramiko" | "asyncssh" | "asyncssh2"
        ) {
            return Some(Protocol::Ssh);
        }
    }
    None
}

/// Where something was found in the files, for the report.
struct Place {
    /// `defaults`, `group <name>` or `host <name>`.
    label: String,
    line: Option<usize>,
}

impl Place {
    /// A report entry about `key` here (`None`: the place itself).
    fn entry(&self, key: Option<&str>, reason: &str) -> ReportEntry {
        ReportEntry {
            line: self.line,
            name: cap_reason(&visible(&match key {
                Some(key) => format!("{}: {key}", self.label),
                None => self.label.clone(),
            })),
            host: None,
            reason: Some(reason.into()),
        }
    }
}

/// A host's, group's or defaults' entry made into a [`Level`]: secrets
/// removed at any depth, and what is never imported reported, in file
/// order.
fn level(
    mapping: Mapping,
    place: &Place,
    has_groups: bool,
    skipped: &mut Vec<ReportEntry>,
) -> Level {
    let mut kept = Mapping::new();
    for (key, mut value) in mapping {
        let name = scalar_text(&key).unwrap_or_default();
        // Only what a host gets: the rest is listed as a whole.
        let shown = matches!(name.as_str(), PLATFORM | DATA | GROUPS);
        if let Some(reason) = unfit(&name, &value, shown) {
            if !value.is_null() {
                skipped.push(place.entry(Some(&name), reason));
            }
            continue;
        }
        let mut removed = Vec::new();
        remove_unfit(&mut value, &name, shown, &mut removed);
        for (path, reason) in removed {
            skipped.push(place.entry(Some(&path), reason));
        }
        let reason = match name.as_str() {
            HOSTNAME | PORT | PLATFORM | DATA => None,
            GROUPS if has_groups => None,
            USERNAME => Some(USERNAME_SKIPPED),
            CONNECTION_OPTIONS => Some(CONNECTION_OPTIONS_SKIPPED),
            _ => Some(UNKNOWN_SKIPPED),
        };
        if let Some(reason) = reason {
            skipped.push(place.entry(Some(&name), reason));
        }
        // The port and the transport of connection options are used.
        if reason.is_none() || name == CONNECTION_OPTIONS {
            kept.insert(key, value);
        }
    }
    Level { mapping: kept }
}

/// Removes what is [`unfit`] from the mappings and lists in `value`, at any
/// depth, adding each one's dotted path (`path.key`) and why to `removed`, in
/// file order.
fn remove_unfit(
    value: &mut Value,
    path: &str,
    shown: bool,
    removed: &mut Vec<(String, &'static str)>,
) {
    match value {
        Value::Mapping(mapping) => {
            let mut kept = Mapping::new();
            for (key, mut value) in std::mem::take(mapping) {
                let name = scalar_text(&key).unwrap_or_default();
                let here = format!("{path}.{name}");
                if let Some(reason) = unfit(&name, &value, shown) {
                    if !value.is_null() {
                        removed.push((cap_reason(&here), reason));
                    }
                    continue;
                }
                remove_unfit(&mut value, &here, shown, removed);
                kept.insert(key, value);
            }
            *mapping = kept;
        }
        Value::Sequence(items) => {
            let mut kept = Vec::new();
            for (index, mut item) in std::mem::take(items).into_iter().enumerate() {
                let here = format!("{path}.{index}");
                if let Some(reason) = unfit("", &item, shown) {
                    removed.push((cap_reason(&here), reason));
                    continue;
                }
                remove_unfit(&mut item, &here, shown, removed);
                kept.push(item);
            }
            *items = kept;
        }
        Value::Tagged(tagged) => remove_unfit(&mut tagged.value, path, shown, removed),
        _ => {}
    }
}

/// Why a value called `name` is never kept: a secret, or, when a host would
/// get it (`shown`), a name or text that does not show as it is. The lines of
/// a text are joined ([`on_one_line`]) where a host gets it.
fn unfit(name: &str, value: &Value, shown: bool) -> Option<&'static str> {
    if is_secret_name(name) || is_vault(value) || names_a_secret(value) {
        return Some(PASSWORDS_SKIPPED);
    }
    let hides = |text: String| misleading(&on_one_line(&text));
    let found = shown && (misleading(name) || scalar_text(value).is_some_and(hides));
    found.then_some(HIDDEN_SKIPPED)
}

/// Whether a value is the text of a dictionary (or a list of them), as
/// Ansible and JSON write one, with a key named like a secret.
fn names_a_secret(value: &Value) -> bool {
    let Value::String(text) = value else {
        return false;
    };
    text.trim_start().starts_with(['{', '['])
        && text
            .split([',', '{', '}', '[', ']'])
            .filter_map(|part| part.split_once(':'))
            .any(|(key, _)| is_secret_name(key))
}

/// Whether a value is encrypted material of Ansible Vault (tagged `!vault`,
/// or the text of one): a secret, never kept.
fn is_vault(value: &Value) -> bool {
    match value {
        Value::Tagged(tagged) => tagged.tag == "!vault",
        Value::String(text) => text.trim_start().starts_with("$ANSIBLE_VAULT;"),
        _ => false,
    }
}

/// The group names of a `groups` value (a list, or one name).
fn group_names(value: Option<&Value>) -> Result<Vec<String>, String> {
    let not_names = || "groups is not a list of group names".to_string();
    match value {
        None => Ok(Vec::new()),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(|item| {
                scalar_text(item)
                    .map(|name| on_one_line(name.trim()))
                    .filter(|name| !name.is_empty())
                    .ok_or_else(not_names)
            })
            .collect(),
        Some(value) => scalar_text(value)
            .map(|name| vec![on_one_line(name.trim())])
            .ok_or_else(not_names),
    }
}

/// A port setting: a whole number from 1 to 65535.
fn port(value: &Value) -> Result<u16, String> {
    let number = match plain(value) {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    };
    number
        .and_then(|number| u16::try_from(number).ok())
        .filter(|port| *port > 0)
        .ok_or_else(|| {
            format!(
                "port {} is not a port number (1 to 65535)",
                yaml_text(value)
            )
        })
}

/// The custom fields a data entry gives: one per plain value, nested
/// mappings as `key.child`. They are counted in `budget` one by one, as the
/// key of a mapping is copied into each.
fn custom_fields(
    key: &str,
    value: &Value,
    budget: &mut Budget,
    out: &mut Vec<CustomField>,
) -> Result<(), TooMuch> {
    let mut add = |text: &str| {
        if !text.trim().is_empty() {
            budget.take(VALUE + key.len() + text.len())?;
            out.push(CustomField::new(key, text));
        }
        Ok(())
    };
    if let Some(text) = scalar_text(value) {
        return add(&on_one_line(&text));
    }
    match value {
        Value::Tagged(tagged) => return custom_fields(key, &tagged.value, budget, out),
        Value::Mapping(mapping) => {
            for (child, value) in mapping {
                if let Some(child) = scalar_text(child) {
                    custom_fields(&format!("{key}.{child}"), value, budget, out)?;
                }
            }
        }
        Value::Sequence(items) => {
            let texts: Option<Vec<String>> = items
                .iter()
                .map(|item| scalar_text(item).map(|text| on_one_line(&text)))
                .collect();
            let text = match texts {
                Some(values) => values.join(", "),
                None => serde_json::to_string(&without_marks(value))
                    .unwrap_or_else(|_| yaml_text(value)),
            };
            return add(&text);
        }
        // Null: every other plain value has a text.
        _ => {}
    }
    Ok(())
}
