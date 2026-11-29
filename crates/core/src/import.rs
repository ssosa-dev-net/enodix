//! Importers: hosts from other sources into a workspace folder.
//!
//! [`csv`] reads spreadsheets, [`nornir`] a Nornir simple inventory. Every
//! importer follows the same rules: a preview
//! before anything is written, existing hosts are never overwritten without
//! the user's confirmation, passwords are never written to the workspace,
//! and every import ends with an [`ImportReport`].

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::names;
use crate::workspace::import::{HostWrite, ImportedValues, WriteOutcome};
use crate::workspace::{CustomField, HostId, Settings, Workspace};

pub mod csv;
pub mod nornir;
pub mod ssh_config;

use csv::HostField;

/// What an import did, entry by entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// New hosts.
    pub created: Vec<ReportEntry>,
    /// Existing hosts the user confirmed to take the imported values.
    pub updated: Vec<ReportEntry>,
    /// Entries deliberately left out: existing hosts not confirmed, empty
    /// entries, passwords.
    pub skipped: Vec<ReportEntry>,
    /// Entries that could not be imported: bad or missing values, or the
    /// file system refused.
    pub failed: Vec<ReportEntry>,
    /// Folders the import created, as workspace paths, parents first.
    pub created_folders: Vec<String>,
    /// The hosts were written but the workspace could not be reloaded
    /// afterwards: why.
    pub reload_error: Option<String>,
    /// Credential profiles the written hosts name that still have to be set
    /// up (an import stores no password, so it creates none).
    pub profiles: Vec<ProfileToSetUp>,
}

/// A credential profile an import named on hosts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileToSetUp {
    pub name: String,
    /// The username the file gave for it.
    pub username: String,
    /// How many written hosts use it.
    pub hosts: usize,
}

/// One line of an [`ImportReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportEntry {
    /// Where the entry starts in the imported file (1-based); `None` for
    /// what concerns the whole file, such as a password column.
    pub line: Option<usize>,
    /// The host's name, or what the entry is about (a column's header).
    pub name: String,
    /// The host created or updated, or the existing one that was skipped.
    pub host: Option<HostId>,
    /// Why it was skipped or failed.
    pub reason: Option<String>,
}

/// What would become of one imported entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreviewOutcome {
    /// A new host.
    Create { id: HostId },
    /// The host exists: skipped unless the user confirms that it takes the
    /// imported values.
    Exists { id: HostId },
    /// Nothing to import (a CSV import's empty row).
    Skip { reason: String },
    /// The entry cannot be imported.
    Fail { reason: String },
}

/// The values an entry gives a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHost {
    pub name: String,
    pub address: String,
    /// The workspace folder it goes to.
    pub folder: String,
    /// The other built-in fields with a value.
    pub fields: Vec<FieldValue>,
    /// The settings the entry gives (port, jump host as a host id,
    /// protocol, credential profile, environment, legacy crypto, terminal
    /// type, logging, serial line); what is not set is left as it is.
    pub settings: Settings,
    pub tags: Vec<String>,
    /// Custom fields with a value.
    pub custom: Vec<CustomField>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldValue {
    pub field: HostField,
    pub value: String,
}

/// Why a password is not imported.
pub(crate) const PASSWORDS_SKIPPED: &str = "passwords are never written to the workspace";

/// Why a file to import could not be read, in the user's words: a file
/// that is not there says so and what to do, not the system's "os error 2"
/// (#116).
pub(crate) fn read_reason(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "there is no such file; check the path".into()
    } else {
        error.to_string()
    }
}

/// Whether a field called `name` holds a password or another secret (a
/// token, a key, an SNMP community, credentials), which an import never
/// writes to the workspace. Judged by the name alone, erring on the side of
/// leaving a field out.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let name = name.to_lowercase();
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().any(|word| {
        matches!(
            *word,
            "password"
                | "passwords"
                | "passwd"
                | "pwd"
                | "pass"
                | "secret"
                | "secrets"
                | "passphrase"
                | "token"
                | "tokens"
                | "key"
                | "keys"
                | "psk"
                | "community"
                | "communities"
                | "credential"
                | "credentials"
                | "bearer"
        ) || word.ends_with("password")
            || word.ends_with("passwd")
            || word.ends_with("secret")
            || word.ends_with("token")
            || word.ends_with("apikey")
            || word.ends_with("privatekey")
    })
}

/// The hosts of the folder at `folder` by lower-case name, each under the
/// name its file gives it and its file name: what a new host would clash
/// with.
pub(crate) fn existing_hosts(workspace: &Workspace, folder: &str) -> HashMap<String, HostId> {
    workspace
        .folder(folder)
        .map(|folder| {
            folder
                .hosts
                .iter()
                .flat_map(|host| {
                    let file = host.id.as_str().rsplit('/').next().unwrap_or_default();
                    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
                    [
                        (names::folded(&host.name), host.id.clone()),
                        (names::folded(stem), host.id.clone()),
                    ]
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One previewed entry, as [`write_planned`] takes it.
pub(crate) struct Planned<'a> {
    pub line: Option<usize>,
    pub name: &'a str,
    pub outcome: &'a PreviewOutcome,
    pub host: Option<&'a ImportedHost>,
}

/// Writes the previewed entries (new hosts, and existing ones whose id is in
/// `replace`) and adds what became of each to `report`.
pub(crate) fn write_planned(
    workspace: &mut Workspace,
    planned: &[Planned<'_>],
    replace: &[HostId],
    report: &mut ImportReport,
) {
    let entry = |planned: &Planned<'_>, host: Option<HostId>, reason: Option<String>| ReportEntry {
        line: planned.line,
        name: planned.name.to_string(),
        host,
        reason,
    };

    let mut writes = Vec::new();
    for planned in planned {
        match (planned.outcome, planned.host) {
            (PreviewOutcome::Create { .. }, Some(host)) => writes.push(HostWrite::New {
                folder: host.folder.clone(),
                name: host.name.clone(),
                values: values(host),
            }),
            (PreviewOutcome::Exists { id }, Some(host)) if replace.contains(id) => {
                writes.push(HostWrite::Update {
                    id: id.clone(),
                    values: values(host),
                })
            }
            _ => {}
        }
    }
    let written = workspace.write_imported(writes);
    let mut outcomes = written.outcomes.into_iter();

    for planned in planned {
        match (planned.outcome, planned.host) {
            (PreviewOutcome::Create { .. }, Some(_)) => match outcomes.next() {
                Some(WriteOutcome::Created(id)) => {
                    report.created.push(entry(planned, Some(id), None))
                }
                Some(WriteOutcome::Exists(id)) => {
                    let reason = not_replaced(&id);
                    report.skipped.push(entry(planned, Some(id), Some(reason)));
                }
                Some(WriteOutcome::Failed(reason)) => {
                    report.failed.push(entry(planned, None, Some(reason)))
                }
                other => unreachable!("a new host's write gave {other:?}"),
            },
            (PreviewOutcome::Exists { id }, Some(_)) if replace.contains(id) => {
                match outcomes.next() {
                    Some(WriteOutcome::Updated(id)) => {
                        report.updated.push(entry(planned, Some(id), None))
                    }
                    Some(WriteOutcome::Failed(reason)) => {
                        report
                            .failed
                            .push(entry(planned, Some(id.clone()), Some(reason)))
                    }
                    other => unreachable!("an update gave {other:?}"),
                }
            }
            (PreviewOutcome::Create { .. }, None) => unreachable!("a new host without values"),
            (PreviewOutcome::Exists { id }, _) => {
                let reason = not_replaced(id);
                report
                    .skipped
                    .push(entry(planned, Some(id.clone()), Some(reason)));
            }
            (PreviewOutcome::Skip { reason }, _) => {
                report
                    .skipped
                    .push(entry(planned, None, Some(reason.clone())))
            }
            (PreviewOutcome::Fail { reason }, _) => {
                report
                    .failed
                    .push(entry(planned, None, Some(reason.clone())))
            }
        }
    }
    report.created_folders = written.created_folders;
    report.reload_error = written.reload_error;
}

fn not_replaced(id: &HostId) -> String {
    format!("{id} already exists; it is only replaced when you confirm it")
}

fn values(host: &ImportedHost) -> ImportedValues {
    ImportedValues {
        address: Some(host.address.clone()),
        text: host
            .fields
            .iter()
            .map(|field| (field.field.key(), field.value.clone()))
            .collect(),
        settings: host.settings.clone(),
        tags: (!host.tags.is_empty()).then(|| host.tags.clone()),
        custom: host
            .custom
            .iter()
            .map(|field| (field.key.clone(), field.value.clone()))
            .collect(),
    }
}

// --- Rules every importer shares: credential profiles and jump hosts -------

/// The name the user gave the credential profile of a username.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChoice {
    pub username: String,
    pub name: String,
}

/// A credential profile the workspace's store already has: its name and the
/// username it logs in with (never a secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingProfile {
    pub name: String,
    pub username: String,
}

/// A credential profile an import proposes: one per distinct username, in
/// the order of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedProfile {
    pub username: String,
    /// What to call it unless the user says otherwise: the username, or
    /// that with a number when another suggestion or a profile that logs in
    /// as someone else already has the name (ignoring case).
    pub suggested_name: String,
    /// How many rows give this username.
    pub rows: usize,
    /// The chosen name is a profile that already exists with this username:
    /// the hosts use it and nothing is left to set up.
    pub exists: bool,
    /// Why the chosen name cannot be used (taken by another username, or by
    /// a profile of another username, or not a name): the rows of this
    /// username fail until the user chooses another.
    pub problem: Option<String>,
}

/// What [`plan_profiles`] decided.
pub(crate) struct ProfilePlan {
    pub proposed: Vec<ProposedProfile>,
    /// The chosen name of each username that has one and no problem.
    names: HashMap<String, String>,
}

impl ProfilePlan {
    /// The profile the hosts of `username` get.
    pub fn name_for(&self, username: &str) -> Option<&str> {
        self.names.get(username.trim()).map(String::as_str)
    }

    /// Why the rows of `username` fail, if they do.
    pub fn problem_for(&self, username: &str) -> Option<&str> {
        self.proposed
            .iter()
            .find(|proposed| proposed.username == username.trim())
            .and_then(|proposed| proposed.problem.as_deref())
    }
}

/// Proposes a credential profile for each distinct username of
/// `usernames` (one per row that would be written) and checks the names the
/// user chose: a name is one profile ignoring case and Unicode form, so no
/// two usernames may share one, and none may take the name of an existing
/// profile that logs in as someone else.
pub(crate) fn plan_profiles<'a>(
    usernames: impl Iterator<Item = &'a str>,
    choices: &[ProfileChoice],
    existing: &[ExistingProfile],
) -> ProfilePlan {
    let mut proposed: Vec<ProposedProfile> = Vec::new();
    for username in usernames.map(str::trim).filter(|name| !name.is_empty()) {
        match proposed.iter_mut().find(|p| p.username == username) {
            Some(profile) => profile.rows += 1,
            None => proposed.push(ProposedProfile {
                username: username.to_string(),
                suggested_name: String::new(),
                rows: 1,
                exists: false,
                problem: None,
            }),
        }
    }
    let taken_by_other = |name: &str, username: &str| {
        existing
            .iter()
            .find(|profile| names::same_name(&profile.name, name))
            .filter(|profile| profile.username != username)
    };
    // Suggestions: the username, kept apart from every other suggestion and
    // from profiles of other usernames.
    let mut suggested: Vec<String> = Vec::new();
    for profile in &mut proposed {
        let mut name = profile.username.clone();
        let mut number = 1;
        while suggested.iter().any(|other| names::same_name(other, &name))
            || taken_by_other(&name, &profile.username).is_some()
        {
            number += 1;
            name = format!("{}-{number}", profile.username);
        }
        suggested.push(name.clone());
        profile.suggested_name = name;
    }
    // The choices, checked against each other and the store.
    let chosen: Vec<Option<String>> = proposed
        .iter()
        .map(|profile| {
            choices
                .iter()
                .find(|choice| choice.username.trim() == profile.username)
                .map(|choice| choice.name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .collect();
    let mut names_ok = HashMap::new();
    for (index, name) in chosen.iter().enumerate() {
        let Some(name) = name else { continue };
        let username = proposed[index].username.clone();
        let problem = if let Err(reason) = check_profile_name(name) {
            Some(reason)
        } else if let Some(other) =
            proposed
                .iter()
                .zip(&chosen)
                .enumerate()
                .find_map(|(other, (profile, chosen))| {
                    (other != index
                        && chosen
                            .as_deref()
                            .is_some_and(|chosen| names::same_name(chosen, name)))
                    .then(|| profile.username.clone())
                })
        {
            Some(format!(
                "the profile name {name} is also chosen for user {other}: a profile has one \
                 username, so give each username its own name"
            ))
        } else {
            taken_by_other(name, &username).map(|profile| {
                format!(
                    "a profile called {} already exists for user {}: choose another name, or \
                     none",
                    profile.name, profile.username
                )
            })
        };
        let profile = &mut proposed[index];
        match problem {
            Some(problem) => profile.problem = Some(problem),
            None => {
                profile.exists = existing.iter().any(|existing| {
                    names::same_name(&existing.name, name) && existing.username == username
                });
                names_ok.insert(username, name.clone());
            }
        }
    }
    ProfilePlan {
        proposed,
        names: names_ok,
    }
}

/// A credential profile name as the Credentials view takes one: not blank,
/// no control characters, at most [`crate::credentials::MAX_PROFILE_NAME`]
/// characters.
pub(crate) fn check_profile_name(name: &str) -> Result<(), String> {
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

/// An entry whose jump host is settled by [`settle_jump_hosts`].
pub(crate) trait JumpEntry {
    /// The host's name.
    fn name(&self) -> &str;
    /// The id the host would be written to; `None` once it fails.
    fn id(&self) -> Option<HostId>;
    /// The jump host setting, if the host is still imported.
    fn jump_host(&mut self) -> Option<&mut Option<String>>;
    /// The host is not imported after all.
    fn fail(&mut self, reason: String);
}

/// Gives each entry its jump host, written in `written` (one per entry): the
/// id of a host of the workspace or of the entries, else a name that only one
/// host (of the entries first, then of the workspace) has. An entry that
/// names none that is imported, itself, or a loop of entries fails, and
/// so do the entries that name it, until nothing changes: a host is never
/// written with a jump host that does not exist.
pub(crate) fn settle_jump_hosts<E: JumpEntry>(
    workspace: &Workspace,
    entries: &mut [E],
    written: &[Option<String>],
) {
    let mut failed: Vec<String> = Vec::new();
    loop {
        let mut changed = false;
        let mut by_name: HashMap<String, Vec<HostId>> = HashMap::new();
        let mut by_id: HashMap<String, (usize, HostId)> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            if let Some(id) = entry.id() {
                by_name
                    .entry(names::folded(entry.name()))
                    .or_default()
                    .push(id.clone());
                by_id.insert(names::folded(id.as_str()), (index, id));
            }
        }
        // The entry each entry's jump host is, when it is one of them.
        let mut next: Vec<Option<usize>> = vec![None; entries.len()];
        for index in 0..entries.len() {
            let (Some(own), Some(written)) = (entries[index].id(), &written[index]) else {
                continue;
            };
            match resolve_jump_host(workspace, written, &own, &by_name, &by_id, &failed) {
                Ok(jump) => {
                    next[index] = by_id
                        .get(&names::folded(jump.as_str()))
                        .map(|(index, _)| *index);
                    if let Some(setting) = entries[index].jump_host() {
                        *setting = Some(jump.to_string());
                    }
                }
                Err(reason) => {
                    failed.push(names::folded(entries[index].name()));
                    failed.push(names::folded(own.as_str()));
                    entries[index].fail(reason);
                    changed = true;
                }
            }
        }
        // A loop among the entries.
        for start in 0..entries.len() {
            if entries[start].id().is_none() {
                continue;
            }
            let mut path = vec![start];
            let mut at = start;
            while let Some(to) = next[at] {
                if to == start {
                    let route: Vec<&str> = path
                        .iter()
                        .map(|index| entries[*index].name())
                        .chain([entries[start].name()])
                        .collect();
                    let reason = format!("the jump hosts form a loop: {}", route.join(" → "));
                    for index in path {
                        failed.push(names::folded(entries[index].name()));
                        if let Some(id) = entries[index].id() {
                            failed.push(names::folded(id.as_str()));
                        }
                        entries[index].fail(reason.clone());
                    }
                    changed = true;
                    break;
                }
                if path.contains(&to) || entries[to].id().is_none() {
                    break;
                }
                path.push(to);
                at = to;
            }
        }
        if !changed {
            break;
        }
    }
}

fn resolve_jump_host(
    workspace: &Workspace,
    written: &str,
    own: &HostId,
    by_name: &HashMap<String, Vec<HostId>>,
    by_id: &HashMap<String, (usize, HostId)>,
    failed: &[String],
) -> Result<HostId, String> {
    let written = written.trim();
    let folded = names::folded(written);
    let id = if let Some(id) = workspace.find_host_id(written) {
        id
    } else if let Some((_, id)) = by_id.get(&folded) {
        id.clone()
    } else {
        match by_name.get(&folded).map(Vec::as_slice) {
            Some([one]) => one.clone(),
            Some(_) => {
                return Err(format!(
                    "several hosts of the file are called {written}: write the id of the jump \
                     host (its folder and file name)"
                ))
            }
            None if failed.contains(&folded) => {
                return Err(format!(
                    "jump host {written} is a host of the file that is not imported: fix its \
                     row first"
                ))
            }
            None => workspace.host_named(written).ok_or_else(|| {
                format!(
                    "jump host {written}: no host of this workspace or of the file has that id, \
                     or is the only one with that name"
                )
            })?,
        }
    };
    if id == *own {
        return Err(format!("the jump host {written} is the host itself"));
    }
    Ok(id)
}
