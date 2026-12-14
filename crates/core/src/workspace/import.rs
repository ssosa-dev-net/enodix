//! Writing imported hosts (see [`crate::import`]): many hosts in one go,
//! with one reload at the end, never over a file that is already there.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};

use serde_norway::{Mapping, Value};

use super::{
    check_name, io_error, join, updated_document, write_mapping, yaml_stem, CustomField, EditError,
    Host, HostId, Settings, Workspace, HOST_EXTENSION,
};
use crate::import::{SyncClears, SyncMark};
use crate::names;

/// The values an import sets on a host. `None` leaves a field as it is;
/// `Some` of blank text clears it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ImportedValues {
    pub address: Option<String>,
    /// Built-in text fields by file key (`vendor`, `rack_unit`, ...).
    pub text: Vec<(&'static str, String)>,
    /// The settings an entry gives (port, jump host, protocol, credential
    /// profile, environment, legacy crypto, terminal type, logging, serial
    /// line); only what is set is applied.
    pub settings: Settings,
    pub tags: Option<Vec<String>>,
    /// Custom fields by key; blank values remove the field.
    pub custom: Vec<(String, String)>,
    /// A new name for the host (`name:` in its file; the file keeps its
    /// name): only a sync that follows a rename sets it.
    pub name: Option<String>,
    /// A sync from another system (#360): the key of the host file that
    /// records what the sync wrote (`netbox_sync`). With it, `text`, `tags`
    /// and `custom` are everything the system gives now: what the last sync
    /// wrote and the system no longer gives is cleared, and the tags and
    /// custom fields the user added are kept.
    pub sync: Option<SyncMark>,
}

/// What a sync wrote on a host the last time, as its record in the host
/// file keeps it: a short hash of each text field and custom field value it
/// wrote (so a value the user changed since is never taken for the
/// sync's), and the tags it owns.
#[derive(Debug, Default)]
struct SyncRecord {
    /// Whether the host file has a record at all.
    found: bool,
    source: Option<String>,
    fields: Vec<(String, String)>,
    tags: Vec<String>,
    custom: Vec<(String, String)>,
}

/// The short hash a record keeps of a value.
fn value_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.trim().as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl SyncRecord {
    /// The record under `key` in `document`; empty when there is none (a
    /// new host, or one an earlier version synced) or it is not readable.
    fn read(document: &Mapping, key: &str) -> Self {
        let pairs = |record: &Mapping, name: &str| -> Vec<(String, String)> {
            match record.get(name) {
                Some(Value::Mapping(items)) => items
                    .iter()
                    .filter_map(|(key, hash)| {
                        Some((key.as_str()?.to_string(), hash.as_str()?.to_string()))
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };
        match document.get(key) {
            Some(Value::Mapping(record)) => Self {
                found: true,
                source: record
                    .get("source")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                fields: pairs(record, "fields"),
                tags: match record.get("tags") {
                    Some(Value::Sequence(items)) => items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect(),
                    _ => Vec::new(),
                },
                custom: pairs(record, "custom"),
            },
            _ => Self::default(),
        }
    }

    fn to_value(&self) -> Value {
        let pairs = |items: &[(String, String)]| {
            Value::Mapping(
                items
                    .iter()
                    .map(|(key, hash)| (key.as_str().into(), hash.as_str().into()))
                    .collect(),
            )
        };
        let mut record = Mapping::new();
        if let Some(source) = &self.source {
            record.insert("source".into(), source.as_str().into());
        }
        record.insert("fields".into(), pairs(&self.fields));
        record.insert(
            "tags".into(),
            Value::Sequence(self.tags.iter().map(|tag| tag.as_str().into()).collect()),
        );
        record.insert("custom".into(), pairs(&self.custom));
        Value::Mapping(record)
    }
}

/// What a sync's `values` would do to `host` beyond setting them: what it
/// clears, and the record it leaves.
struct SyncPlan {
    clears: SyncClears,
    record: SyncRecord,
}

fn has_tag(list: &[String], tag: &str) -> bool {
    list.iter().any(|known| names::same_name(known, tag))
}

/// What the sync of `values` clears on `host` and records. A text field or
/// custom field is cleared only when the last sync wrote it, the system no
/// longer gives it, it was not held back (a value screened out), and it
/// still holds what the sync wrote. A tag is cleared only when the sync
/// owns it: one the host had before the sync first gave it is the user's.
fn sync_plan(host: &Host, values: &ImportedValues, sync: &SyncMark) -> SyncPlan {
    let old = SyncRecord::read(&host.document, &sync.record);
    let mut clears = SyncClears::default();
    let mut record = SyncRecord {
        found: true,
        source: sync.source.clone(),
        ..SyncRecord::default()
    };

    for (key, value) in &values.text {
        record.fields.push(((*key).to_string(), value_hash(value)));
    }
    for (key, hash) in &old.fields {
        if values.text.iter().any(|(given, _)| given == key) {
            continue;
        }
        let current = host.text_value(key);
        let unchanged = current.as_deref().map(value_hash).as_ref() == Some(hash);
        if sync.held_fields.contains(key) {
            if unchanged {
                record.fields.push((key.clone(), hash.clone()));
            }
        } else if unchanged {
            clears.fields.push(key.clone());
        }
    }

    for (key, value) in &values.custom {
        record.custom.push((key.clone(), value_hash(value)));
    }
    for (key, hash) in &old.custom {
        if values.custom.iter().any(|(given, _)| given == key) {
            continue;
        }
        let current = host.custom.iter().find(|field| &field.key == key);
        let unchanged = current.map(|field| value_hash(&field.value)).as_ref() == Some(hash);
        if sync.held_custom.contains(key) {
            if unchanged {
                record.custom.push((key.clone(), hash.clone()));
            }
        } else if unchanged {
            clears.custom.push(key.clone());
        }
    }

    let given = values.tags.as_deref().unwrap_or_default();
    for tag in given {
        // Owned: it was before, or the sync brings it now. A host with no
        // record was synced by an earlier version, which wrote the tags it
        // has that the system gives.
        if has_tag(&old.tags, tag) || !has_tag(&host.tags, tag) || !old.found {
            record.tags.push(tag.clone());
        }
    }
    for tag in &host.tags {
        if has_tag(&old.tags, tag) && !has_tag(given, tag) {
            clears.tags.push(tag.clone());
        }
    }
    SyncPlan { clears, record }
}

/// What an update with `values` would clear on `host`; `None` when the
/// values are not a sync's.
pub(crate) fn sync_clears(host: &Host, values: &ImportedValues) -> Option<SyncClears> {
    let sync = values.sync.as_ref()?;
    Some(sync_plan(host, values, sync).clears)
}

impl Host {
    /// The system the sync whose record is `record` (`netbox_sync`) last
    /// wrote this host from, if it recorded one.
    pub(crate) fn synced_from(&self, record: &str) -> Option<String> {
        SyncRecord::read(&self.document, record).source
    }

    /// A hash of the host file as loaded: any edit changes it.
    pub(crate) fn content_hash(&self) -> String {
        value_hash(&serde_norway::to_string(&self.document).unwrap_or_default())
    }

    /// The value of the built-in text field `key` (`serial_number`).
    fn text_value(&self, key: &str) -> Option<String> {
        use super::*;
        match key {
            VENDOR => self.vendor.clone(),
            PLATFORM => self.settings.platform.clone(),
            MODEL => self.model.clone(),
            SERIAL_NUMBER => self.serial_number.clone(),
            SITE => self.site.clone(),
            BUILDING => self.building.clone(),
            ROOM => self.room.clone(),
            RACK => self.rack.clone(),
            RACK_UNIT => self.rack_unit.clone(),
            ROLE => self.role.clone(),
            DESCRIPTION => self.description.clone(),
            _ => None,
        }
    }
}

/// A host an import writes.
#[derive(Debug, Clone)]
pub(crate) enum HostWrite {
    /// A new host file `<name>.yaml` in the folder at `folder` (a workspace
    /// path; folders that do not exist yet are created).
    New {
        folder: String,
        name: String,
        values: ImportedValues,
    },
    /// The user confirmed that the existing host `id` takes the values.
    Update { id: HostId, values: ImportedValues },
}

/// What became of one [`HostWrite`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WriteOutcome {
    Created(HostId),
    Updated(HostId),
    /// A new host's file name was taken on disk by then (by this host, as
    /// another file name spelling it): nothing was written.
    Exists(HostId),
    Failed(String),
}

/// What [`Workspace::write_imported`] did.
pub(crate) struct Written {
    /// One per write, in order.
    pub outcomes: Vec<WriteOutcome>,
    /// The folders it created, parents first.
    pub created_folders: Vec<String>,
    /// Why the workspace could not be reloaded afterwards, if it could not.
    pub reload_error: Option<String>,
}

/// The entries of one directory, ignoring case: every name, and the host
/// file names by stem.
#[derive(Default)]
struct Entries {
    /// Lower-case name → the name on disk.
    names: HashMap<String, String>,
    hosts: HashMap<String, String>,
}

impl Entries {
    fn read(dir: &std::path::Path) -> io::Result<Self> {
        let mut entries = Self::default();
        match fs::read_dir(dir) {
            Ok(list) => {
                for entry in list {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if entry.path().is_file() {
                        if let Some(stem) = yaml_stem(&name) {
                            entries.hosts.insert(names::folded(stem), name.clone());
                        }
                    }
                    entries.names.insert(names::folded(&name), name);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(entries)
    }

    /// The existing file a host called `name` would clash with.
    fn clash(&self, name: &str) -> Option<String> {
        let lower = names::folded(name);
        if let Some(file) = self.hosts.get(&lower) {
            return Some(file.clone());
        }
        self.names
            .get(&format!("{lower}.{HOST_EXTENSION}"))
            .cloned()
    }
}

/// How the text of a setting is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextKind {
    /// One of a fixed list, in any case.
    Choice,
    /// `true`/`false`, `yes`/`no`, `on`/`off` or `1`/`0`.
    Flag,
    Number,
    Text,
}

/// The settings that the one setting at `path` (`["port"]`, or
/// `["serial", "baud_rate"]`) set to `text` gives: read as a host file
/// would be, so a value the app would refuse is refused with its words.
pub(crate) fn settings_from_text(
    path: &[&str],
    kind: TextKind,
    text: &str,
) -> Result<Settings, String> {
    let text = text.trim();
    let value = match kind {
        TextKind::Choice => Value::String(text.to_lowercase()),
        TextKind::Flag => match text.to_lowercase().as_str() {
            "true" | "yes" | "y" | "on" | "1" => Value::Bool(true),
            "false" | "no" | "n" | "off" | "0" => Value::Bool(false),
            _ => Value::String(text.to_string()),
        },
        TextKind::Number => text.parse::<u64>().map_or_else(
            |_| Value::String(text.to_string()),
            |n| Value::Number(n.into()),
        ),
        TextKind::Text => Value::String(text.to_string()),
    };
    let mut document = Mapping::new();
    match path {
        [key] => {
            document.insert((*key).into(), value);
        }
        [outer, key] => {
            let mut inner = Mapping::new();
            inner.insert((*key).into(), value);
            document.insert((*outer).into(), Value::Mapping(inner));
        }
        _ => unreachable!("a setting is one or two keys deep"),
    }
    super::settings::settings_from_document(&document)
}

/// Checks a host or folder name an import would create.
pub(crate) fn check_import_name(name: &str) -> Result<&str, String> {
    check_name(name).map_err(|error| error.to_string())
}

impl Workspace {
    /// Writes imported hosts, then reloads once (if anything was written).
    /// A new host whose file name is taken on disk meanwhile is not
    /// written ([`WriteOutcome::Exists`]).
    pub(crate) fn write_imported(&mut self, writes: Vec<HostWrite>) -> Written {
        self.write_imported_in(writes, &[])
    }

    /// As [`Self::write_imported`], and each folder it creates that is in
    /// `folder_settings` gets those settings in its `_folder.yaml` (the
    /// settings of a folder that exists are never touched).
    pub(crate) fn write_imported_in(
        &mut self,
        writes: Vec<HostWrite>,
        folder_settings: &[(String, Settings)],
    ) -> Written {
        let mut outcomes = Vec::with_capacity(writes.len());
        let mut created_folders = Vec::new();
        let mut listings: HashMap<String, Entries> = HashMap::new();
        let mut wrote = false;
        for write in writes {
            let outcome = match write {
                HostWrite::New {
                    folder,
                    name,
                    values,
                } => self.write_new(
                    &folder,
                    &name,
                    &values,
                    folder_settings,
                    &mut listings,
                    &mut created_folders,
                    &mut wrote,
                ),
                HostWrite::Update { id, values } => match self.write_update(&id, &values) {
                    Ok(changed) => {
                        wrote |= changed;
                        WriteOutcome::Updated(id)
                    }
                    Err(error) => WriteOutcome::Failed(error.to_string()),
                },
            };
            outcomes.push(outcome);
        }
        // The files are written either way; the tree shows them on the
        // next refresh.
        let reload_error = if wrote {
            self.reload().err().map(|error| error.to_string())
        } else {
            None
        };
        Written {
            outcomes,
            created_folders,
            reload_error,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_new(
        &self,
        folder: &str,
        name: &str,
        values: &ImportedValues,
        folder_settings: &[(String, Settings)],
        listings: &mut HashMap<String, Entries>,
        created_folders: &mut Vec<String>,
        wrote: &mut bool,
    ) -> WriteOutcome {
        if let Err(error) =
            self.ensure_folders(folder, folder_settings, listings, created_folders, wrote)
        {
            return WriteOutcome::Failed(error.to_string());
        }
        if !listings.contains_key(folder) {
            match Entries::read(&self.root.join(folder)) {
                Ok(entries) => listings.insert(folder.to_string(), entries),
                Err(error) => return WriteOutcome::Failed(io_error(folder)(error).to_string()),
            };
        }
        if let Some(existing) = listings[folder].clash(name) {
            return WriteOutcome::Exists(HostId::new(join(folder, &existing)));
        }

        let file_name = format!("{name}.{HOST_EXTENSION}");
        let id = HostId::new(join(folder, &file_name));
        let blank = Host::blank(id.clone(), name);
        let mut edit = blank.clone();
        let record = apply(&mut edit, values);
        let mut document = match updated_document(&blank, &edit) {
            Ok(document) => document,
            Err(error) => return WriteOutcome::Failed(error.to_string()),
        };
        record_sync(&mut document, values, record);
        match self.create_file(id.as_str(), &document) {
            Ok(()) => {}
            // Created by someone else between the listing and now.
            Err(EditError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
                return WriteOutcome::Exists(id)
            }
            Err(error) => return WriteOutcome::Failed(error.to_string()),
        }
        *wrote = true;
        let entries = listings.get_mut(folder).expect("listed above");
        entries
            .names
            .insert(names::folded(&file_name), file_name.clone());
        entries.hosts.insert(names::folded(name), file_name);
        WriteOutcome::Created(id)
    }

    /// Creates the folders of `path` that are not there yet.
    fn ensure_folders(
        &self,
        path: &str,
        folder_settings: &[(String, Settings)],
        listings: &mut HashMap<String, Entries>,
        created_folders: &mut Vec<String>,
        wrote: &mut bool,
    ) -> Result<(), EditError> {
        if path.is_empty() || self.root.join(path).is_dir() {
            return Ok(());
        }
        let mut current = String::new();
        for name in path.split('/') {
            let next = join(&current, name);
            let dir = self.root.join(&next);
            if !dir.is_dir() {
                fs::create_dir(&dir).map_err(io_error(&next))?;
                *wrote = true;
                created_folders.push(next.clone());
                if let Some((_, settings)) = folder_settings.iter().find(|(path, _)| *path == next)
                {
                    let mut document = Mapping::new();
                    super::settings::apply_settings(
                        &mut document,
                        &Settings::default(),
                        settings,
                        super::set_folder_key,
                    )?;
                    if !document.is_empty() {
                        self.create_file(&join(&next, super::FOLDER_SETTINGS_FILE), &document)?;
                    }
                }
                listings.insert(next.clone(), Entries::default());
                if let Some(parent) = listings.get_mut(&current) {
                    parent.names.insert(names::folded(name), name.to_string());
                }
            }
            current = next;
        }
        Ok(())
    }

    /// Writes a new file, failing if one is there already.
    fn create_file(&self, file: &str, document: &Mapping) -> Result<(), EditError> {
        let text = serde_norway::to_string(document).map_err(|error| EditError::Io {
            file: file.to_string(),
            source: io::Error::other(error),
        })?;
        let path = self.root.join(file);
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io_error(file))?;
        out.write_all(text.as_bytes()).map_err(|error| {
            drop(fs::remove_file(&path));
            io_error(file)(error)
        })
    }

    /// Gives the existing host `id` the imported values; returns whether its
    /// file changed. A file changed, broken or removed outside the app since
    /// it was loaded is not written over ([`EditError::ChangedOutside`]),
    /// as with any other save (#149): the edit made in another program
    /// between the preview and the import stays.
    fn write_update(&self, id: &HostId, values: &ImportedValues) -> Result<bool, EditError> {
        let current = self.existing_host(id)?;
        let mut edit = current.clone();
        let record = apply(&mut edit, values);
        let mut document = updated_document(current, &edit)?;
        record_sync(&mut document, values, record);
        if document == current.document {
            return Ok(false);
        }
        self.unchanged_on_disk(current)?;
        write_mapping(&self.root, id.as_str(), &document)?;
        Ok(true)
    }
}

impl Host {
    /// A host with nothing set, as a new file starts.
    fn blank(id: HostId, name: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            address: String::new(),
            vendor: None,
            model: None,
            serial_number: None,
            site: None,
            building: None,
            room: None,
            rack: None,
            rack_unit: None,
            role: None,
            description: None,
            tags: Vec::new(),
            custom: Vec::new(),
            settings: Settings::default(),
            document: Mapping::new(),
        }
    }

    fn text_field_mut(&mut self, key: &str) -> Option<&mut Option<String>> {
        use super::*;
        Some(match key {
            VENDOR => &mut self.vendor,
            PLATFORM => &mut self.settings.platform,
            MODEL => &mut self.model,
            SERIAL_NUMBER => &mut self.serial_number,
            SITE => &mut self.site,
            BUILDING => &mut self.building,
            ROOM => &mut self.room,
            RACK => &mut self.rack,
            RACK_UNIT => &mut self.rack_unit,
            ROLE => &mut self.role,
            DESCRIPTION => &mut self.description,
            _ => return None,
        })
    }
}

/// Sets the record a sync leaves (see [`sync_plan`]) in `document`.
fn record_sync(document: &mut Mapping, values: &ImportedValues, record: Option<SyncRecord>) {
    if let (Some(sync), Some(record)) = (&values.sync, record) {
        super::set_key(document, &sync.record, record.to_value());
    }
}

/// Sets `values` on `host`. For a sync, what [`sync_plan`] clears is
/// cleared too, and the record to leave is returned.
fn apply(host: &mut Host, values: &ImportedValues) -> Option<SyncRecord> {
    let plan = values
        .sync
        .as_ref()
        .map(|sync| sync_plan(host, values, sync));
    if let Some(name) = &values.name {
        host.name = name.clone();
    }
    if let Some(address) = &values.address {
        host.address = address.clone();
    }
    if let Some(plan) = &plan {
        for key in &plan.clears.fields {
            if let Some(field) = host.text_field_mut(key) {
                *field = None;
            }
        }
    }
    for (key, value) in &values.text {
        if let Some(field) = host.text_field_mut(key) {
            *field = Some(value.clone());
        }
    }
    overlay(&mut host.settings, &values.settings);
    match (&plan, &values.tags) {
        (Some(plan), tags) => {
            // The user's own tags stay; the system's are what it gives now.
            host.tags.retain(|tag| !has_tag(&plan.clears.tags, tag));
            for tag in tags.as_deref().unwrap_or_default() {
                if !has_tag(&host.tags, tag) {
                    host.tags.push(tag.clone());
                }
            }
        }
        (None, Some(tags)) => host.tags = tags.clone(),
        (None, None) => {}
    }
    if let Some(plan) = &plan {
        host.custom
            .retain(|field| !plan.clears.custom.contains(&field.key));
    }
    for (key, value) in &values.custom {
        let existing = host.custom.iter().position(|field| &field.key == key);
        match (existing, value.trim().is_empty()) {
            (Some(index), true) => {
                host.custom.remove(index);
            }
            (Some(index), false) => host.custom[index].value = value.clone(),
            (None, true) => {}
            (None, false) => host.custom.push(CustomField::new(key, value)),
        }
    }
    plan.map(|plan| plan.record)
}

/// Sets what `from` sets of the settings imports fill, leaving the rest.
pub(crate) fn overlay(into: &mut Settings, from: &Settings) {
    fn set<T: Clone>(into: &mut Option<T>, from: &Option<T>) {
        if from.is_some() {
            into.clone_from(from);
        }
    }
    set(&mut into.protocol, &from.protocol);
    set(&mut into.port, &from.port);
    set(&mut into.jump_host, &from.jump_host);
    set(&mut into.credential_profile, &from.credential_profile);
    set(&mut into.legacy_crypto, &from.legacy_crypto);
    set(&mut into.keepalive, &from.keepalive);
    set(&mut into.keepalive_max, &from.keepalive_max);
    // Forwards of the same name are replaced, the others kept.
    for forward in &from.forwards {
        match into.forwards.iter_mut().find(|f| f.name == forward.name) {
            Some(own) => own.clone_from(forward),
            None => into.forwards.push(forward.clone()),
        }
    }
    set(&mut into.logging, &from.logging);
    set(&mut into.environment, &from.environment);
    set(&mut into.terminal_type, &from.terminal_type);
    set(&mut into.backspace, &from.backspace);
    set(&mut into.serial.port, &from.serial.port);
    set(&mut into.serial.baud_rate, &from.serial.baud_rate);
    set(&mut into.serial.data_bits, &from.serial.data_bits);
    set(&mut into.serial.parity, &from.serial.parity);
    set(&mut into.serial.stop_bits, &from.serial.stop_bits);
    set(&mut into.serial.flow_control, &from.serial.flow_control);
}
