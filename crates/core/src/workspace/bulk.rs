//! Acting on several hosts at once (#147): connecting to each, writing one
//! setting to each, moving them to a folder and deleting them.
//!
//! Every operation first checks what it can for all the hosts together, so
//! that a refusal leaves the workspace as it was: a host that is not there,
//! a value no host file could hold, a name taken in the folder moved to, a
//! file changed outside the app. What can still fail one host after that (the
//! file system refusing a write) does not stop the others: the result names
//! each host that failed and why, and what was done is read back once.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_norway::Mapping;

use super::import::{overlay, settings_from_text};
use super::moves::Moved;
use super::settings::apply_settings;
use super::{set_key, EditError, Entry, Folder, Host, HostId, Settings, Workspace};
use crate::import::csv::{path_of, ImportSetting};

/// How many sessions a selection may open without asking first: more than
/// this asks once (see [`ConnectPlan::asks_for_count`]).
pub const CONNECT_ASK_ABOVE: usize = 5;

/// The hosts an action is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostSelection {
    /// These hosts, by id.
    Hosts { ids: Vec<HostId> },
    /// Every host in the folder at this path and the folders below it.
    Folder { path: String },
}

/// What connecting to a selection would open, and what to ask first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectPlan {
    /// The hosts to open a tab for, in tree order, each once.
    pub hosts: Vec<HostId>,
    /// Hosts of the selection that the workspace no longer has.
    pub missing: Vec<HostId>,
    /// Those of `hosts` that are production, or are reached through a
    /// production jump host (see [`Workspace::production_hosts`]): the user
    /// confirms them.
    pub production: Vec<HostId>,
    /// The number of sessions above which the user is asked.
    pub ask_above: usize,
    /// Whether there are more hosts than `ask_above`.
    pub asks_for_count: bool,
}

/// One setting to write to hosts: `value` as the host file would hold it
/// (text, `on`/`off`, a number, the id or name of a host for the jump host);
/// none or blank removes the setting from each host's own file, so that it
/// is inherited again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingEdit {
    pub setting: ImportSetting,
    pub value: Option<String>,
}

/// A host an action did not do, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostFailure {
    pub host: HostId,
    pub reason: String,
}

/// What writing a setting to hosts would do: the files that would change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingPlan {
    /// The hosts whose files would be written (the file is the host's id),
    /// in tree order.
    pub will_change: Vec<HostId>,
    /// The hosts that already have the value, or cannot take it (a host
    /// is never its own jump host), which are not touched.
    pub unchanged: Vec<HostId>,
}

/// What writing a setting to hosts did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingWritten {
    pub written: Vec<HostId>,
    pub unchanged: Vec<HostId>,
    /// Hosts whose file could not be written; the others were.
    pub failed: Vec<HostFailure>,
}

/// What deleting hosts did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsDeleted {
    pub deleted: Vec<HostId>,
    /// Hosts whose file could not be removed; the others were.
    pub failed: Vec<HostFailure>,
}

/// What the setting edit comes to, worked out once for every host.
enum Wanted {
    Remove,
    Set(Box<Settings>),
}

/// The files to write for an edit, and the hosts that need none.
struct Prepared {
    writes: Vec<(HostId, Mapping)>,
    unchanged: Vec<HostId>,
}

impl Workspace {
    /// The hosts of `selection` in tree order, each once, and those of an
    /// explicit list that the workspace does not have.
    fn selected_hosts(
        &self,
        selection: &HostSelection,
    ) -> Result<(Vec<HostId>, Vec<HostId>), EditError> {
        fn collect(folder: &Folder, wanted: Option<&BTreeSet<&HostId>>, found: &mut Vec<HostId>) {
            for host in &folder.hosts {
                if wanted.is_none_or(|wanted| wanted.contains(&host.id)) {
                    found.push(host.id.clone());
                }
            }
            for child in &folder.folders {
                collect(child, wanted, found);
            }
        }
        let mut found = Vec::new();
        match selection {
            HostSelection::Folder { path } => {
                let folder = self.existing_folder(path)?;
                collect(folder, None, &mut found);
                Ok((found, Vec::new()))
            }
            HostSelection::Hosts { ids } => {
                let wanted: BTreeSet<&HostId> = ids.iter().collect();
                collect(&self.tree, Some(&wanted), &mut found);
                let missing = ids
                    .iter()
                    .filter(|id| self.host(id).is_none())
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                Ok((found, missing))
            }
        }
    }

    /// What connecting to each host of `selection` (a tab each) comes to:
    /// the hosts, the production ones among them, and whether the number
    /// asks for a confirmation. Nothing is opened, and the hosts are never
    /// put in the multi-send group by it: each is connected as a host
    /// alone is, through its profile.
    pub fn connect_plan(&self, selection: &HostSelection) -> Result<ConnectPlan, EditError> {
        let (hosts, missing) = self.selected_hosts(selection)?;
        let production = self.production_hosts();
        let production: Vec<HostId> = hosts
            .iter()
            .filter(|id| production.contains(id))
            .cloned()
            .collect();
        Ok(ConnectPlan {
            asks_for_count: hosts.len() > CONNECT_ASK_ABOVE,
            ask_above: CONNECT_ASK_ABOVE,
            hosts,
            missing,
            production,
        })
    }

    /// The edit as the settings to overlay on each host, or why no host file
    /// could hold it.
    fn wanted(&self, edit: &SettingEdit) -> Result<Wanted, EditError> {
        let text = edit.value.as_deref().map_or("", str::trim);
        if text.is_empty() {
            return Ok(Wanted::Remove);
        }
        let invalid = |reason: String| EditError::Invalid(format!("{}: {reason}", edit.setting));
        let settings = match edit.setting {
            ImportSetting::JumpHost => {
                let id = self.find_host_id(text).ok_or_else(|| {
                    invalid(format!(
                        "{text} is not a host of the workspace; use a host's id"
                    ))
                })?;
                Settings {
                    jump_host: Some(id.to_string()),
                    ..Settings::default()
                }
            }
            ImportSetting::CredentialProfile => {
                crate::import::check_profile_name(text).map_err(invalid)?;
                Settings {
                    credential_profile: Some(text.to_string()),
                    ..Settings::default()
                }
            }
            setting => {
                settings_from_text(&path_of(setting), setting.kind(), text).map_err(invalid)?
            }
        };
        Ok(Wanted::Set(Box::new(settings)))
    }

    /// The documents of the hosts `ids` with `edit` applied.
    fn prepare_setting(&self, ids: &[HostId], edit: &SettingEdit) -> Result<Prepared, EditError> {
        self.available()?;
        let wanted = self.wanted(edit)?;
        let (hosts, missing) = self.selected_hosts(&HostSelection::Hosts { ids: ids.to_vec() })?;
        if let Some(id) = missing.first() {
            return Err(EditError::NotFound(id.to_string()));
        }
        let mut prepared = Prepared {
            writes: Vec::new(),
            unchanged: Vec::new(),
        };
        for id in hosts {
            let host = self.existing_host(&id)?;
            // A host is never its own jump host: that would be a loop.
            if let Wanted::Set(set) = &wanted {
                if edit.setting == ImportSetting::JumpHost
                    && set.jump_host.as_deref() == Some(id.as_str())
                {
                    prepared.unchanged.push(id);
                    continue;
                }
            }
            let mut settings = host.settings.clone();
            match &wanted {
                Wanted::Remove => clear(&mut settings, edit.setting),
                Wanted::Set(set) => overlay(&mut settings, set),
            }
            let mut document = host.document.clone();
            apply_settings(&mut document, &host.settings, &settings, set_key)
                .map_err(|error| EditError::Invalid(format!("{id}: {error}")))?;
            if document == host.document {
                prepared.unchanged.push(id);
            } else {
                prepared.writes.push((id, document));
            }
        }
        Ok(prepared)
    }

    /// The files that writing `edit` to the hosts `ids` would change,
    /// without writing any. Fails, as writing would, for a host the
    /// workspace lacks or a value no host file could hold.
    pub fn plan_setting(
        &self,
        ids: &[HostId],
        edit: &SettingEdit,
    ) -> Result<SettingPlan, EditError> {
        let prepared = self.prepare_setting(ids, edit)?;
        Ok(SettingPlan {
            will_change: prepared.writes.into_iter().map(|(id, _)| id).collect(),
            unchanged: prepared.unchanged,
        })
    }

    /// Writes `edit` to each of the hosts `ids`, as saving each host with
    /// that setting changed would: the file keeps its key order, and only
    /// the files the setting changes are touched. Nothing is written when
    /// the edit is refused for any host, or a file was changed outside the
    /// app since it was loaded ([`EditError::ChangedOutside`]), or a comment
    /// would go that may not ([`EditError::LosesComments`]); a write
    /// that the file system refuses after that fails that host only, and
    /// is named in [`SettingWritten::failed`].
    pub fn write_setting(
        &mut self,
        ids: &[HostId],
        edit: &SettingEdit,
    ) -> Result<SettingWritten, EditError> {
        let prepared = self.prepare_setting(ids, edit)?;
        for (id, _) in &prepared.writes {
            let host = self.existing_host(id)?;
            self.unchanged_on_disk(host)?;
        }
        let mut lost = Vec::new();
        let mut may_go = true;
        for (id, document) in &prepared.writes {
            if let Some(new) = self.rewritten(id.as_str(), document)? {
                may_go &= self.may_go(&new);
                if !new.loss.comments.is_empty() {
                    lost.push(new.loss);
                }
            }
        }
        // All of them, those that may go too: who is asked again answers for
        // the whole edit.
        if !may_go {
            return Err(EditError::LosesComments(lost));
        }
        let mut written = Vec::new();
        let mut failed = Vec::new();
        for (id, document) in prepared.writes {
            match self.write_mapping(id.as_str(), &document) {
                Ok(()) => written.push(id),
                Err(error) => failed.push(HostFailure {
                    host: id,
                    reason: error.to_string(),
                }),
            }
        }
        if !written.is_empty() {
            // The files are written: if reading them back fails, the result
            // is still given and the watcher reads the workspace again.
            let _ = self.reload();
        }
        Ok(SettingWritten {
            written,
            unchanged: prepared.unchanged,
            failed,
        })
    }

    /// Moves the hosts `ids` into the folder at `folder`, as
    /// [`Self::move_host`] moves each (the files unchanged, the references to
    /// them rewritten). Nothing is moved when a host or the folder is not
    /// there, or a name is taken in the folder, among the hosts moved too;
    /// a move the file system refuses after that fails that host only. The
    /// result is [`Moved`] with the hosts that moved and, as `to`, those
    /// that did not. Hosts already in the folder stay.
    pub fn move_hosts(
        &mut self,
        ids: &[HostId],
        folder: &str,
    ) -> Result<Moved<Vec<HostFailure>>, EditError> {
        self.available()?;
        self.existing_folder(folder)?;
        let (hosts, missing) = self.selected_hosts(&HostSelection::Hosts { ids: ids.to_vec() })?;
        if let Some(id) = missing.first() {
            return Err(EditError::NotFound(id.to_string()));
        }
        let mut stems: Vec<String> = Vec::new();
        let mut moving = Vec::new();
        for id in hosts {
            let (old_folder, file_name) = id.split();
            if old_folder == folder {
                continue;
            }
            let stem = super::yaml_stem(file_name).unwrap_or(file_name).to_string();
            self.ensure_free(folder, Entry::Host(&stem), None)?;
            if stems
                .iter()
                .any(|taken| crate::names::same_name(taken, &stem))
            {
                return Err(EditError::AlreadyExists(format!(
                    "{stem} (two of the hosts are named alike)"
                )));
            }
            stems.push(stem);
            moving.push(id);
        }
        let mut result = Moved::nothing(Vec::new());
        for id in moving {
            match self.move_host(&id, folder) {
                Ok(moved) => {
                    result.hosts.extend(moved.hosts);
                    result.rewritten.extend(moved.rewritten);
                    result.not_rewritten.extend(moved.not_rewritten);
                }
                Err(error) => result.to.push(HostFailure {
                    host: id,
                    reason: error.to_string(),
                }),
            }
        }
        result.rewritten.sort();
        result.rewritten.dedup();
        Ok(result)
    }

    /// Deletes the files of the hosts `shown`, as [`Self::delete_host`]
    /// deletes one. Nothing is deleted when a host is not there, or not as
    /// shown any more ([`EditError::ChangedOutside`]); a file the file system
    /// will not read or remove fails that host only.
    pub fn delete_hosts(&mut self, shown: &[Host]) -> Result<HostsDeleted, EditError> {
        self.available()?;
        let ids = shown.iter().map(|host| host.id.clone()).collect();
        let (mut hosts, missing) = self.selected_hosts(&HostSelection::Hosts { ids })?;
        if let Some(id) = missing.first() {
            return Err(EditError::NotFound(id.to_string()));
        }
        let mut deleted = Vec::new();
        let mut failed: Vec<HostFailure> = Vec::new();
        for host in shown {
            match self.unchanged_since_shown(host) {
                Ok(()) => {}
                Err(error @ EditError::Io { .. }) => {
                    hosts.retain(|id| *id != host.id);
                    failed.push(HostFailure {
                        host: host.id.clone(),
                        reason: error.to_string(),
                    });
                }
                Err(error) => return Err(error),
            }
        }
        let paths: Vec<&str> = hosts.iter().map(HostId::as_str).collect();
        let answers = self.discard(&paths);
        for (id, answer) in hosts.into_iter().zip(answers) {
            match answer {
                Ok(()) => deleted.push(id),
                Err(error) => failed.push(HostFailure {
                    host: id,
                    reason: error.to_string(),
                }),
            }
        }
        if !deleted.is_empty() {
            let _ = self.reload();
        }
        Ok(HostsDeleted { deleted, failed })
    }
}

/// Takes `setting` out of the settings a host sets itself.
fn clear(settings: &mut Settings, setting: ImportSetting) {
    match setting {
        ImportSetting::Protocol => settings.protocol = None,
        ImportSetting::Port => settings.port = None,
        ImportSetting::CredentialProfile => settings.credential_profile = None,
        ImportSetting::JumpHost => settings.jump_host = None,
        ImportSetting::Environment => settings.environment = None,
        ImportSetting::LegacyCrypto => settings.legacy_crypto = None,
        ImportSetting::TerminalType => settings.terminal_type = None,
        ImportSetting::Logging => settings.logging = None,
        ImportSetting::SerialPort => settings.serial.port = None,
        ImportSetting::BaudRate => settings.serial.baud_rate = None,
        ImportSetting::DataBits => settings.serial.data_bits = None,
        ImportSetting::Parity => settings.serial.parity = None,
        ImportSetting::StopBits => settings.serial.stop_bits = None,
        ImportSetting::FlowControl => settings.serial.flow_control = None,
    }
}
