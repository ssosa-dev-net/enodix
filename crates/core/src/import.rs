//! Importers: hosts from other sources into a workspace folder.
//!
//! [`csv`] reads spreadsheets, [`nornir`] a Nornir simple inventory. Every
//! importer follows the same rules: a preview
//! before anything is written, existing hosts are never overwritten without
//! the user's confirmation, passwords are never written to the workspace,
//! and every import ends with an [`ImportReport`].

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::names;
use crate::workspace::import::{HostWrite, ImportedValues, WriteOutcome};
use crate::workspace::{CustomField, HostId, Origin, Settings, Workspace};

pub mod ansible;
pub mod csv;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed;
pub mod mobaxterm;
pub mod netbox;
pub mod nornir;
pub mod putty;
pub mod securecrt;
pub mod sessions;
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
    /// Files the import read besides the one it was given (the `Include`s of
    /// an SSH config), with why one was not read.
    pub files: Vec<ReportEntry>,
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
    /// How it logs in, when the import knows (SSH config).
    pub login: Option<ProfileLogin>,
    /// The import made the profile (a key file or the agent, no secret):
    /// nothing is left to set up.
    #[serde(default)]
    pub created: bool,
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

/// A sync from another system writing hosts (#360).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncMark {
    /// The key of the host file that records what the sync wrote
    /// (`netbox_sync`).
    pub record: String,
    /// The system the hosts come from (its address), kept in the record so
    /// that a later sync of the same system knows its hosts wherever they
    /// are.
    pub source: Option<String>,
    /// Text fields (file keys) whose value the system gave was not taken
    /// (it held hidden characters): the value here is kept, not cleared.
    pub held_fields: Vec<String>,
    /// The same for custom fields, by key.
    pub held_custom: Vec<String>,
}

/// What an update of a synced host would clear (#360): what the last sync
/// wrote, the system no longer gives and nobody changed since.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncClears {
    /// Text fields, by file key (`serial_number`).
    pub fields: Vec<String>,
    pub tags: Vec<String>,
    /// Custom fields, by key.
    pub custom: Vec<String>,
}

impl SyncClears {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.tags.is_empty() && self.custom.is_empty()
    }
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
    /// The key of the host file that records what a sync from another
    /// system wrote (`netbox_sync`), for a sync (#360): what it wrote before
    /// and no longer gives is then cleared.
    #[serde(skip)]
    pub sync: Option<SyncMark>,
    /// An existing host takes `name` (a sync that follows a rename).
    #[serde(skip)]
    pub rename: bool,
}

impl ImportedHost {
    /// About how much memory it takes, for a [`Budget`].
    pub(crate) fn held(&self) -> usize {
        let texts = [&self.name, &self.address, &self.folder];
        let fields = self.fields.iter().map(|field| VALUE + field.value.len());
        let tags = self.tags.iter().map(|tag| VALUE + tag.len());
        let custom = self
            .custom
            .iter()
            .map(|field| VALUE + field.key.len() + field.value.len());
        let forwards = self.settings.forwards.iter();
        HOST + texts.iter().map(|text| text.len()).sum::<usize>()
            + fields.chain(tags).chain(custom).sum::<usize>()
            + forwards
                .map(|set| VALUE + set.name.len() + set.forward.len())
                .sum::<usize>()
    }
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

/// About what a value takes in memory beside its text, and a host beside its
/// values.
pub(crate) const VALUE: usize = 64;
const HOST: usize = 512;

/// How much one import may hold of what its file says once for many hosts: a
/// range of hosts, a group's data, a line for every `Host`. Far more than
/// ten thousand hosts with a hundred values each take.
const MOST_HELD: usize = 256 * 1024 * 1024;

/// An import whose hosts and values take more memory than an import may.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "its hosts and their values would take more than {} MB: import a smaller part of it",
    MOST_HELD / (1024 * 1024)
)]
pub struct TooMuch;

/// What is left of [`MOST_HELD`] for an import, whose copies are counted
/// before they are made or as they are kept.
#[derive(Debug, Clone)]
pub(crate) struct Budget(usize);

impl Default for Budget {
    fn default() -> Self {
        Self(MOST_HELD)
    }
}

impl Budget {
    /// Counts `bytes` more, unless they are more than is left.
    pub(crate) fn take(&mut self, bytes: usize) -> Result<(), TooMuch> {
        self.0 = self.0.checked_sub(bytes).ok_or(TooMuch)?;
        Ok(())
    }
}

/// Refuses a file of `size` bytes when that is more than `most`.
pub(crate) fn check_size(size: u64, most: u64) -> Result<(), String> {
    if size > most {
        return Err(format!(
            "the file is larger than {} MiB",
            most / 1024 / 1024
        ));
    }
    Ok(())
}

/// The bytes of the file at `path`, of at most `most`, or why it is not read.
pub(crate) fn read_capped(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(most + 1).read_to_end(&mut bytes))
        .map_err(|error| read_reason(&error))?;
    check_size(bytes.len() as u64, most)?;
    Ok(bytes)
}

/// [`read_capped`] for a file the user did not choose themselves: one that a
/// chosen file names, or in a chosen folder. Only a plain file is opened.
pub(crate) fn read_found(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    crate::plain_file::read(path, most).map_err(|error| match error.kind() {
        std::io::ErrorKind::FileTooLarge => check_size(u64::MAX, most).unwrap_err(),
        _ => read_reason(&error),
    })
}

/// `text` with its lines joined and its tabs as blanks: in a snippet, a line
/// break is an Enter and a tab completes a command.
pub(crate) fn on_one_line(text: &str) -> String {
    if !text.contains(['\r', '\n', '\t']) {
        return text.to_string();
    }
    let text = text.replace('\t', " ");
    let lines = text.split(['\r', '\n']).map(str::trim);
    let lines: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
    lines.join(" ")
}

/// Whether a field called `name` holds a password or another secret (a
/// token, a key, an SNMP community, credentials), which an import never
/// writes to the workspace. Judged by the name alone, erring on the side of
/// leaving a field out.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let whole = name.to_lowercase();
    let whole = whole.split(|c: char| !c.is_alphanumeric());
    let parts = words_of(name);
    // Only at the end: a `pw_id` is a pseudowire's.
    if parts.last().is_some_and(|word| word == "pw") {
        return true;
    }
    whole.chain(parts.iter().map(String::as_str)).any(|word| {
        // `password2` is one too.
        let word = word.trim_end_matches(|c: char| c.is_ascii_digit());
        matches!(
            word,
            "password"
                | "passwords"
                | "passwd"
                | "pwd"
                | "pass"
                | "pswd"
                | "passcode"
                | "passwort"
                | "kennwort"
                | "contraseña"
                | "contrasena"
                | "clave"
                | "senha"
                | "motdepasse"
                | "wachtwoord"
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
            || word.ends_with("community")
            || word.ends_with("secret")
            || word.ends_with("token")
            || word.ends_with("apikey")
            || word.ends_with("privatekey")
    })
}

/// The words of `name` in lower case, also where only a capital starts one:
/// `snmpCommunity`, `SNMPCommunity`.
fn words_of(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = vec![String::new()];
    for (at, c) in chars.iter().enumerate() {
        let lower = |at: usize| chars.get(at).is_some_and(|c| c.is_lowercase());
        let starts = c.is_uppercase() && at > 0 && (!chars[at - 1].is_uppercase() || lower(at + 1));
        if starts || !c.is_alphanumeric() {
            words.push(String::new());
        }
        if c.is_alphanumeric() {
            words
                .last_mut()
                .expect("one is there")
                .extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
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
                    [
                        (names::folded(&host.name), host.id.clone()),
                        (names::folded(host.id.stem()), host.id.clone()),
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
    write_planned_in(workspace, planned, &[], replace, report);
}

/// As [`write_planned`]; the folders it creates that are in
/// `folder_settings` get those settings.
pub(crate) fn write_planned_in(
    workspace: &mut Workspace,
    planned: &[Planned<'_>],
    folder_settings: &[(String, crate::workspace::Settings)],
    replace: &[HostId],
    report: &mut ImportReport,
) {
    let entry = |planned: &Planned<'_>, host: Option<HostId>, reason: Option<String>| ReportEntry {
        line: planned.line,
        name: planned.name.to_string(),
        host,
        reason,
    };

    let refused = loops_of_the_chosen(workspace, planned, replace);
    let mut writes = Vec::new();
    for (index, planned) in planned.iter().enumerate() {
        if refused.contains_key(&index) {
            continue;
        }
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
    let written = workspace.write_imported_in(writes, folder_settings);
    let mut outcomes = written.outcomes.into_iter();

    for (index, planned) in planned.iter().enumerate() {
        if let Some(reason) = refused.get(&index) {
            report
                .failed
                .push(entry(planned, None, Some(reason.clone())));
            continue;
        }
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

pub(crate) fn values(host: &ImportedHost) -> ImportedValues {
    ImportedValues {
        address: Some(host.address.clone()),
        text: host
            .fields
            .iter()
            .map(|field| (field.field.key(), field.value.clone()))
            .collect(),
        settings: host.settings.clone(),
        tags: (host.sync.is_some() || !host.tags.is_empty()).then(|| host.tags.clone()),
        custom: host
            .custom
            .iter()
            .map(|field| (field.key.clone(), field.value.clone()))
            .collect(),
        name: host.rename.then(|| host.name.clone()),
        sync: host.sync.clone(),
    }
}

// --- Rules every importer shares: credential profiles and jump hosts -------

/// The name the user gave the credential profile of a username.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChoice {
    pub username: String,
    pub name: String,
    /// How the profile logs in, for the imports that know (SSH config); a
    /// username may then have several profiles, one per login.
    #[serde(default)]
    pub login: Option<ProfileLogin>,
}

/// How a proposed profile logs in (the SSH config import, which reads it
/// from `IdentityFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProfileLogin {
    /// The keys of the SSH agent.
    Agent,
    /// A key file, which stays where it is: the profile refers to its path.
    KeyFile { path: String },
}

/// What tells two proposals of one username apart.
fn profile_key(username: &str, login: Option<&ProfileLogin>) -> String {
    match login {
        None => username.trim().to_string(),
        Some(ProfileLogin::Agent) => format!("{}\u{0}agent", username.trim()),
        Some(ProfileLogin::KeyFile { path }) => format!("{}\u{0}key:{path}", username.trim()),
    }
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
    /// How it logs in, when the import knows (SSH config).
    pub login: Option<ProfileLogin>,
    /// The chosen name is a profile that already exists with this username:
    /// the hosts use it and nothing is left to set up.
    pub exists: bool,
    /// Why the chosen name cannot be used (taken by another username, or by
    /// a profile of another username, or not a name): the rows of this
    /// username fail until the user chooses another.
    pub problem: Option<String>,
}

/// One previewed entry of an import: what [`settle_entries`] settles its
/// jump host and its profile through.
pub(crate) trait PreviewEntry {
    /// Its row or line in the file.
    fn line(&self) -> Option<usize>;
    /// The host's name.
    fn name(&self) -> &str;
    fn outcome(&self) -> &PreviewOutcome;
    /// The values the host would get; `None` once it fails.
    fn host(&self) -> Option<&ImportedHost>;
    /// [`Self::outcome`] and [`Self::host`], to change.
    fn result_mut(&mut self) -> (&mut PreviewOutcome, &mut Option<ImportedHost>);
    /// The username the entry gives.
    fn username(&self) -> Option<&str>;
    /// How its profile logs in, when the import knows.
    fn login(&self) -> Option<ProfileLogin> {
        None
    }

    /// The id the host would be written to; `None` once it fails.
    fn id(&self) -> Option<HostId> {
        match (self.outcome(), self.host()) {
            (PreviewOutcome::Create { id } | PreviewOutcome::Exists { id }, Some(_)) => {
                Some(id.clone())
            }
            _ => None,
        }
    }

    /// The profile the host logs in with.
    fn profile(&self) -> Option<&str> {
        self.host()?.settings.credential_profile.as_deref()
    }

    /// The host is not imported after all. Its username stays, so that the
    /// profiles proposed still show the problem.
    fn fail(&mut self, reason: String) {
        let (outcome, host) = self.result_mut();
        *outcome = PreviewOutcome::Fail { reason };
        *host = None;
    }

    /// The entry as [`write_planned`] takes it.
    fn planned(&self) -> Planned<'_> {
        Planned {
            line: self.line(),
            name: self.name(),
            outcome: self.outcome(),
            host: self.host(),
        }
    }
}

/// Why an entry fails that is the host `id`, which `first` is already.
pub(crate) fn repeated_host(first: &str, id: &HostId) -> String {
    format!("{first} is the same host, {id}: keep one of them")
}

/// Fails each entry that is a host of the workspace an earlier entry is
/// already: one by its name, the other by its file name.
fn fail_repeated_hosts<E: PreviewEntry>(entries: &mut [E]) {
    let mut first: HashMap<HostId, String> = HashMap::new();
    for entry in entries {
        let (PreviewOutcome::Exists { id }, Some(_)) = (entry.outcome(), entry.host()) else {
            continue;
        };
        if let Some(name) = first.get(id) {
            let reason = cap_reason(&repeated_host(name, id));
            entry.fail(reason);
        } else {
            first.insert(id.clone(), entry.name().to_string());
        }
    }
}

/// Settles what depends on other entries: the jump hosts and the profiles
/// of usernames, until no entry fails any more (an entry that fails takes
/// with it the entries that lead to it). Returns the profiles proposed.
pub(crate) fn settle_entries<E: PreviewEntry>(
    workspace: &Workspace,
    entries: &mut [E],
    jump_hosts: &[Option<String>],
    choices: &[ProfileChoice],
    existing: &[ExistingProfile],
) -> Vec<ProposedProfile> {
    fail_repeated_hosts(entries);
    // Entries that fail for their profile keep taking part in the plan, so
    // that the proposal shows the problem that failed them.
    let mut by_profile = vec![false; entries.len()];
    loop {
        settle_jump_hosts(workspace, entries, jump_hosts);
        let plan = plan_profiles(
            entries
                .iter()
                .enumerate()
                .filter(|(index, entry)| entry.host().is_some() || by_profile[*index])
                .filter_map(|(_, entry)| entry.username().map(|name| (name, entry.login()))),
            choices,
            existing,
        );
        let mut failed_now = false;
        for (index, entry) in entries.iter_mut().enumerate() {
            let Some(username) = entry.username().map(str::to_string) else {
                continue;
            };
            let key = profile_key(&username, entry.login().as_ref());
            if entry.host().is_none() && !by_profile[index] {
                continue;
            }
            match plan.problem_for(&key) {
                Some(problem) if !by_profile[index] => {
                    by_profile[index] = true;
                    failed_now = true;
                    entry.fail(cap_reason(&format!(
                        "the profile for user {username}: {problem}"
                    )));
                }
                Some(_) => {}
                None => {
                    if let (Some(host), Some(name)) = (entry.result_mut().1, plan.name_for(&key)) {
                        host.settings.credential_profile = Some(name.to_string());
                    }
                }
            }
        }
        if !failed_now {
            return plan.proposed;
        }
    }
}

/// The profiles the written entries name, with the username each was
/// proposed for. A profile that exists already (`proposed.exists`) is left
/// out.
pub(crate) fn profiles_to_set_up<E: PreviewEntry>(
    entries: &[E],
    proposed: &[ProposedProfile],
    report: &ImportReport,
) -> Vec<ProfileToSetUp> {
    let written: std::collections::HashSet<usize> = report
        .created
        .iter()
        .chain(&report.updated)
        .filter_map(|entry| entry.line)
        .collect();
    profiles_to_set_up_by(
        entries
            .iter()
            .map(|entry| (entry.line(), entry.username(), None, entry.profile())),
        &written,
        proposed,
    )
}

/// As [`profiles_to_set_up`], for entries that are told apart by something
/// else than their line (`written` holds the keys of those written) and that
/// may log in in different ways.
pub(crate) fn profiles_to_set_up_by<'a, K: std::hash::Hash + Eq>(
    entries: impl Iterator<
        Item = (
            Option<K>,
            Option<&'a str>,
            Option<&'a ProfileLogin>,
            Option<&'a str>,
        ),
    >,
    written: &std::collections::HashSet<K>,
    proposed: &[ProposedProfile],
) -> Vec<ProfileToSetUp> {
    use std::collections::HashSet;
    let existing: HashSet<String> = proposed
        .iter()
        .filter(|proposed| proposed.exists)
        .map(|proposed| profile_key(&proposed.username, proposed.login.as_ref()))
        .collect();
    let mut profiles: Vec<ProfileToSetUp> = Vec::new();
    let mut index_of: HashMap<(String, String), usize> = HashMap::new();
    for (line, username, login, name) in entries {
        let (Some(line), Some(username), Some(name)) = (line, username, name) else {
            continue;
        };
        if !written.contains(&line) || existing.contains(&profile_key(username, login)) {
            continue;
        }
        let key = (names::folded(name), profile_key(username, login));
        match index_of.get(&key) {
            Some(index) => profiles[*index].hosts += 1,
            None => {
                index_of.insert(key, profiles.len());
                profiles.push(ProfileToSetUp {
                    name: name.to_string(),
                    username: username.to_string(),
                    hosts: 1,
                    login: login.cloned(),
                    created: false,
                });
            }
        }
    }
    profiles
}

/// What [`plan_profiles`] decided.
pub(crate) struct ProfilePlan {
    pub proposed: Vec<ProposedProfile>,
    /// The chosen name of each username that has one and no problem.
    names: HashMap<String, String>,
    /// Why the rows of a username fail.
    problems: HashMap<String, String>,
}

impl ProfilePlan {
    /// The profile the hosts of `username` get.
    pub fn name_for(&self, key: &str) -> Option<&str> {
        self.names.get(key).map(String::as_str)
    }

    /// Why the rows of `username` fail, if they do.
    pub fn problem_for(&self, key: &str) -> Option<&str> {
        self.problems.get(key).map(String::as_str)
    }
}

/// Proposes a credential profile for each distinct username of
/// `usernames` (one per row that would be written) and checks the names the
/// user chose: a name is one name ignoring case and Unicode form, so no
/// two usernames may share one, and none may take the name of an existing
/// profile that logs in as someone else. Linear in the rows and profiles.
pub(crate) fn plan_profiles<'a>(
    usernames: impl Iterator<Item = (&'a str, Option<ProfileLogin>)>,
    choices: &[ProfileChoice],
    existing: &[ExistingProfile],
) -> ProfilePlan {
    let mut proposed: Vec<ProposedProfile> = Vec::new();
    let mut index_of: HashMap<String, usize> = HashMap::new();
    for (username, login) in usernames.map(|(name, login)| (name.trim(), login)) {
        if username.is_empty() {
            continue;
        }
        match index_of.get(&profile_key(username, login.as_ref())) {
            Some(index) => proposed[*index].rows += 1,
            None => {
                index_of.insert(profile_key(username, login.as_ref()), proposed.len());
                proposed.push(ProposedProfile {
                    username: username.to_string(),
                    suggested_name: String::new(),
                    rows: 1,
                    login,
                    exists: false,
                    problem: None,
                });
            }
        }
    }
    // The profile that has each name (ignoring case), with its username.
    let mut stored: HashMap<String, &ExistingProfile> = HashMap::new();
    for profile in existing {
        stored
            .entry(names::folded(&profile.name))
            .or_insert(profile);
    }
    let taken_by_other = |name: &str, username: &str| {
        stored
            .get(&names::folded(name))
            .copied()
            .filter(|profile| profile.username != username)
    };
    // Suggestions: the username, kept apart from every other suggestion and
    // from profiles of other usernames.
    let mut suggested: std::collections::HashSet<String> = std::collections::HashSet::new();
    // The last number given to each username (ignoring case): counting from 1
    // for each would take the square of those that differ only in case.
    let mut numbers: HashMap<String, usize> = HashMap::new();
    for profile in &mut proposed {
        let mut name = profile.username.clone();
        let number = numbers.entry(names::folded(&name)).or_insert(1);
        if *number > 1 {
            *number += 1;
            name = format!("{}-{number}", profile.username);
        }
        while suggested.contains(&names::folded(&name))
            || taken_by_other(&name, &profile.username).is_some()
        {
            *number += 1;
            name = format!("{}-{number}", profile.username);
        }
        suggested.insert(names::folded(&name));
        profile.suggested_name = name;
    }
    // The choices, checked against each other and the store.
    let chosen: Vec<Option<String>> = {
        let by_username: HashMap<String, &str> = choices
            .iter()
            .map(|choice| {
                (
                    profile_key(&choice.username, choice.login.as_ref()),
                    choice.name.trim(),
                )
            })
            .collect();
        proposed
            .iter()
            .map(|profile| {
                by_username
                    .get(&profile_key(&profile.username, profile.login.as_ref()))
                    .filter(|name| !name.is_empty())
                    .map(|name| (*name).to_string())
            })
            .collect()
    };
    let mut sharing: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, name) in chosen.iter().enumerate() {
        if let Some(name) = name {
            sharing.entry(names::folded(name)).or_default().push(index);
        }
    }
    let mut names_ok = HashMap::new();
    let mut problems = HashMap::new();
    for (index, name) in chosen.iter().enumerate() {
        let Some(name) = name else { continue };
        let username = proposed[index].username.clone();
        let key = profile_key(&username, proposed[index].login.as_ref());
        let problem = if let Err(reason) = check_profile_name(name) {
            Some(reason)
        } else if let Some(other) = sharing[&names::folded(name)]
            .iter()
            .find(|other| **other != index)
        {
            Some(format!(
                "the profile name {name} is also chosen for user {}: a profile has one \
                 login, so give each login (key or agent) its own name",
                proposed[*other].username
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
            Some(problem) => {
                problems.insert(key, problem.clone());
                profile.problem = Some(problem);
            }
            None => {
                profile.exists = stored
                    .get(&names::folded(name))
                    .is_some_and(|existing| existing.username == username);
                names_ok.insert(key, name.clone());
            }
        }
    }
    ProfilePlan {
        proposed,
        names: names_ok,
        problems,
    }
}

/// A credential profile name as the Logins view takes one: not blank,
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

/// The longest reason an entry is left out with, in characters. Names and
/// values come from the file, so a reason is cut, and none lists other
/// entries: the preview's size grows with the rows and no faster.
pub(crate) const MAX_REASON: usize = 300;

/// How many hosts of a loop a reason names.
const LOOP_NAMED: usize = 4;

/// `reason`, cut to [`MAX_REASON`] characters.
pub(crate) fn cap_reason(reason: &str) -> String {
    cut(reason, MAX_REASON)
}

/// `text`, cut to `most` characters.
pub(crate) fn cut(text: &str, most: usize) -> String {
    let mut ends = text.char_indices().map(|(at, _)| at);
    match (ends.nth(most - 1), ends.next()) {
        (Some(last), Some(_)) => format!("{}…", &text[..last]),
        _ => text.to_string(),
    }
}

/// Where the jump host of an entry is.
#[derive(Clone)]
enum Jump {
    /// The entry names none.
    None,
    /// A host of the workspace.
    Workspace(HostId),
    /// Another entry.
    Entry(usize),
    /// It cannot be used.
    Refused(String),
}

/// Gives each entry its jump host, written in `written` (one per entry): the
/// id of a host of the workspace or of the entries, else a name that only one
/// host (of the entries first, then of the workspace) has. An entry that
/// names none that is imported, itself, or a loop of entries fails, and
/// so do the entries that lead to it: a host is never written with a jump
/// host that does not exist.
///
/// Linear in the entries: names are resolved through maps built once, and
/// each chain of jump hosts is followed once, with a mark on every entry
/// seen. A file of many thousand rows settles in milliseconds.
pub(crate) fn settle_jump_hosts<E: PreviewEntry>(
    workspace: &Workspace,
    entries: &mut [E],
    written: &[Option<String>],
) {
    let count = entries.len();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    let mut not_imported: std::collections::HashSet<String> = std::collections::HashSet::new();
    let own: Vec<Option<HostId>> = entries.iter().map(PreviewEntry::id).collect();
    for (index, id) in own.iter().enumerate() {
        match id {
            Some(id) => {
                by_id.insert(names::folded(id.as_str()), index);
                by_name
                    .entry(names::folded(entries[index].name()))
                    .or_default()
                    .push(index);
            }
            None if !entries[index].name().is_empty() => {
                not_imported.insert(names::folded(entries[index].name()));
            }
            None => {}
        }
    }

    // 1. Where each entry's jump host is, resolved once.
    let mut jump: Vec<Jump> = vec![Jump::None; count];
    for index in 0..count {
        let (Some(_), Some(text)) = (&own[index], &written[index]) else {
            continue;
        };
        let text = text.trim();
        let folded = names::folded(text);
        let resolved = if let Some(id) = workspace.find_host_id(text) {
            Jump::Workspace(id)
        } else if let Some(target) = by_id.get(&folded) {
            Jump::Entry(*target)
        } else {
            match by_name.get(&folded).map(Vec::as_slice) {
                Some([one]) => Jump::Entry(*one),
                Some(_) => Jump::Refused(format!(
                    "several hosts of the file are called {text}: write the id of the jump \
                     host (its folder and file name)"
                )),
                None if not_imported.contains(&folded) => Jump::Refused(format!(
                    "jump host {text} is a host of the file that is not imported: fix its row \
                     first"
                )),
                None => match workspace.host_named(text) {
                    Some(id) => Jump::Workspace(id),
                    None => Jump::Refused(format!(
                        "jump host {text}: no host of this workspace or of the file has \
                         that id, or is the only one with that name"
                    )),
                },
            }
        };
        jump[index] = match resolved {
            Jump::Entry(target) if target == index => {
                Jump::Refused(format!("the jump host {text} is the host itself"))
            }
            Jump::Workspace(id) if own[index].as_ref() == Some(&id) => {
                Jump::Refused(format!("the jump host {text} is the host itself"))
            }
            other => other,
        };
    }

    refuse_loops_through_workspace(workspace, &own, &by_id, &mut jump);

    // 2. Follow each chain once. `state`: 0 not seen, 1 on the path being
    // followed, 2 settled well, 3 failed (with its reason in `failure`).
    let mut state = vec![0u8; count];
    let mut failure: Vec<Option<String>> = vec![None; count];
    let mut path: Vec<usize> = Vec::new();
    for start in 0..count {
        if state[start] != 0 || own[start].is_none() {
            continue;
        }
        path.clear();
        let mut at = start;
        // Whether the chain ends well; the entries left on `path` follow it.
        let ends_well = loop {
            match state[at] {
                2 => break true,
                3 => break false,
                1 => {
                    // Back on the path: the entries from `at` on form a loop.
                    let from = path.iter().position(|index| *index == at).unwrap_or(0);
                    // Named once, shortly: its length and its first hosts,
                    // never every host of it (a loop through a whole file
                    // would give every row a reason as long as the file).
                    let names: Vec<&str> = path[from..]
                        .iter()
                        .map(|index| entries[*index].name())
                        .collect();
                    let reason = loop_reason(&names);
                    for index in path.split_off(from) {
                        state[index] = 3;
                        failure[index] = Some(reason.clone());
                    }
                    break false;
                }
                _ => {}
            }
            match &jump[at] {
                Jump::None | Jump::Workspace(_) => {
                    state[at] = 1;
                    path.push(at);
                    break true;
                }
                Jump::Refused(reason) => {
                    state[at] = 3;
                    failure[at] = Some(reason.clone());
                    break false;
                }
                Jump::Entry(next) => {
                    state[at] = 1;
                    path.push(at);
                    at = *next;
                }
            }
        };
        for index in path.drain(..) {
            if ends_well {
                state[index] = 2;
            } else {
                state[index] = 3;
                failure[index] = Some(format!(
                    "jump host {} is a host of the file that is not imported: fix its row first",
                    written[index].as_deref().unwrap_or_default().trim()
                ));
            }
        }
    }

    // 3. Apply.
    for index in 0..count {
        if own[index].is_none() {
            continue;
        }
        if state[index] == 3 {
            let reason = failure[index].take().unwrap_or_default();
            entries[index].fail(cap_reason(&reason));
            continue;
        }
        let id = match &jump[index] {
            Jump::Workspace(id) => Some(id.to_string()),
            Jump::Entry(target) => own[*target].as_ref().map(ToString::to_string),
            _ => None,
        };
        if let (Some(id), Some(host)) = (id, entries[index].result_mut().1) {
            host.settings.jump_host = Some(id);
        }
    }
}

/// Why the hosts called `names`, each the jump host of the one before and the
/// first that of the last, cannot be reached.
fn loop_reason(names: &[&str]) -> String {
    let first = names[..names.len().min(LOOP_NAMED)].join(" → ");
    cap_reason(&if names.len() > LOOP_NAMED {
        format!(
            "the jump hosts form a loop of {} hosts: {first} and {} more",
            names.len(),
            names.len() - LOOP_NAMED
        )
    } else {
        format!("the jump hosts form a loop: {first} → {}", names[0])
    })
}

/// Refuses the jump host of each entry on a loop that goes through a host of
/// the workspace, as the hosts will be once every entry is written. A loop
/// the entries form by themselves is left to [`settle_jump_hosts`].
fn refuse_loops_through_workspace(
    workspace: &Workspace,
    own: &[Option<HostId>],
    by_id: &HashMap<String, usize>,
    jump: &mut [Jump],
) {
    let entry = |id: &HostId| by_id.get(&names::folded(id.as_str())).copied();
    let named = |id: &HostId| match &jump[entry(id)?] {
        Jump::Entry(target) => own[*target].clone(),
        Jump::Workspace(target) => Some(target.clone()),
        Jump::None | Jump::Refused(_) => None,
    };
    let starts = own.iter().flatten().filter(|id| named(id).is_some());
    let mut loops = jump_loops(workspace, starts, named);
    loops.retain(|ids| {
        !ids.iter()
            .all(|id| entry(id).is_some_and(|at| matches!(jump[at], Jump::Entry(_))))
    });
    for ids in loops {
        let reason = loop_of(&ids);
        for at in ids.iter().filter_map(entry) {
            if matches!(jump[at], Jump::Workspace(_) | Jump::Entry(_)) {
                jump[at] = Jump::Refused(reason.clone());
            }
        }
    }
}

/// The loops of jump hosts that the ways from `starts` end in: `named` gives
/// the jump host an import writes for a host; one it gives none for keeps
/// its own, or its folder's. Each host is passed once.
fn jump_loops<'a>(
    workspace: &Workspace,
    starts: impl Iterator<Item = &'a HostId>,
    named: impl Fn(&HostId) -> Option<HostId>,
) -> Vec<Vec<HostId>> {
    let kept = |id: &HostId| -> Option<HostId> {
        let set = match workspace.resolve_host(id) {
            Some(host) => host.settings.jump_host,
            None => {
                // A new host: the nearest folder that is there already.
                let mut folder = id.folder();
                loop {
                    if let Some(settings) = workspace.resolve_folder(folder) {
                        break settings.jump_host;
                    }
                    folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
                }
            }
        }?;
        let target = workspace.find_host_id(set.value.trim())?;
        (target != *id || set.origin == Origin::Host).then_some(target)
    };
    let mut loops = Vec::new();
    // The start whose way each host is on.
    let mut passed: HashMap<HostId, usize> = HashMap::new();
    for (start, id) in starts.enumerate() {
        let mut path: Vec<HostId> = Vec::new();
        let mut at = Some(id.clone());
        while let Some(id) = at {
            match passed.get(&id) {
                Some(way) if *way == start => {
                    let from = path.iter().position(|seen| *seen == id).unwrap_or(0);
                    loops.push(path.split_off(from));
                    break;
                }
                Some(_) => break,
                None => {
                    passed.insert(id.clone(), start);
                    at = named(&id).or_else(|| kept(&id));
                    path.push(id);
                }
            }
        }
    }
    loops
}

/// [`loop_reason`] of the hosts `ids`.
fn loop_of(ids: &[HostId]) -> String {
    let ids: Vec<&str> = ids.iter().map(HostId::as_str).collect();
    loop_reason(&ids)
}

/// Why each of `planned` that would be written cannot be: its jump host
/// would form a loop, as the hosts that exist and are not in `replace` stay
/// as they are (the preview takes every entry as written).
fn loops_of_the_chosen(
    workspace: &Workspace,
    planned: &[Planned<'_>],
    replace: &[HostId],
) -> HashMap<usize, String> {
    let mut written: HashMap<HostId, (usize, HostId)> = HashMap::new();
    let mut starts: Vec<&HostId> = Vec::new();
    for (index, planned) in planned.iter().enumerate() {
        let id = match planned.outcome {
            PreviewOutcome::Create { id } => id,
            PreviewOutcome::Exists { id } if replace.contains(id) => id,
            _ => continue,
        };
        let jump_host = planned
            .host
            .and_then(|host| host.settings.jump_host.as_ref());
        if let Some(jump_host) = jump_host {
            starts.push(id);
            written.insert(id.clone(), (index, HostId::new(jump_host)));
        }
    }
    let named = |id: &HostId| written.get(id).map(|(_, jump_host)| jump_host.clone());
    let mut refused = HashMap::new();
    for ids in jump_loops(workspace, starts.into_iter(), named) {
        let reason = loop_of(&ids);
        for (index, _) in ids.iter().filter_map(|id| written.get(id)) {
            refused.insert(*index, reason.clone());
        }
    }
    refused
}

impl ImportReport {
    /// Creates the profiles an import knows the login of (a key file or the
    /// agent, never a secret: the key stays in its file and a passphrase is
    /// asked for when the key needs one) and marks them `created`. One that
    /// cannot be stored (the store is locked, or the name is taken by
    /// another kind of login) stays in the list to set up by hand.
    pub fn create_profiles(&mut self, profiles: &crate::credentials::Profiles<'_>) {
        use crate::credentials::{AuthDraft, ProfileDraft};
        for profile in &mut self.profiles {
            let auth = match &profile.login {
                Some(ProfileLogin::KeyFile { path }) => AuthDraft::PrivateKey {
                    key_file: path.into(),
                    passphrase: Some(String::new()),
                },
                Some(ProfileLogin::Agent) => AuthDraft::Agent {
                    key: None,
                    only_this_key: false,
                },
                None => continue,
            };
            let draft = ProfileDraft {
                name: profile.name.clone(),
                username: profile.username.clone(),
                auth,
                enable_secret: None,
            };
            profile.created = profiles.save(None, &draft).is_ok();
        }
    }
}
