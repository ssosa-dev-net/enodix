//! What the user has approved, on this computer, of what a workspace asks
//! to send out of sight (#89).
//!
//! A workspace is files: whoever can write them (a colleague, a shared
//! repository, a workspace from elsewhere) decides what is in them. Two
//! things in it would otherwise have commands sent where the user does not
//! see them:
//!
//! - a platform definition it defines or changes ([`PlatformSource`] other
//!   than built in): its disable-paging, privilege and show-config commands
//!   drive jobs and backups on login, and the enable secret of the user's
//!   own credential profile is typed when its privilege prompt pattern
//!   matches;
//! - a host's `backup_on_login` setting: it sends those commands on a
//!   second channel at every login.
//!
//! A third thing is approved the same way: a log folder the workspace
//! suggests (`log_folder` in its `_workspace.yaml`, #151), because session
//! logs can hold what a device shows, secrets included, and must not be
//! written where a workspace says without the user's yes ([`LogFolderKey`]).
//!
//! A fourth: a CA file a workspace names for telnet over TLS (`tls_ca_file`,
//! #133), because the authorities in it are trusted to vouch for the
//! devices' certificates in place of the system's, so whoever writes the
//! file could stand in the middle of the session ([`CaFileKey`]: the path
//! and a hash of its contents, so a changed file asks again).
//!
//! A fifth: a proxy command a host's settings name (`proxy_command`, #127),
//! because it is a program this computer runs, with the arguments the
//! workspace writes ([`ProxyCommandKey`]: the program's full path, the hash
//! of its bytes and the arguments as written, so another program, a
//! program replaced at the same path, a changed argument, or the same name
//! found elsewhere on the `PATH` asks again).
//!
//! A sixth: the anti-idle text a host's settings name (`anti_idle_send`,
//! #340), because it is typed into the device as if the user typed it
//! ([`ApprovedAntiIdleText`]: by the SHA-256 of the text, so a changed
//! text asks again, on every host that names it).
//!
//! A seventh: a retention a workspace sets that deletes what this computer
//! keeps (#357): `backup_keep_versions`, `backup_keep_days` and
//! `log_keep_days` ([`RetentionKey`], per host). This computer's own choice is to
//! keep everything; a workspace may keep more than an approved value, never
//! less without a new approval, and until then nothing is deleted.
//!
//! An eighth: the break sequence a host's settings name (`break_sequence`,
//! #136), which Send break types into the device ([`ApprovedBreakSequence`]:
//! by the SHA-256 of the text, as an anti-idle text, but apart from those:
//! a yes to the one is none to the other).
//!
//! Neither is used until the user has said so on this computer. A
//! definition is approved by its [digest](PlatformDefinition::digest), so
//! any change to it (a command, a pattern, a name) asks again; the same
//! definition in another workspace needs no second approval, as it sends
//! the same. A backup on login is approved per host of a workspace
//! ([`LoginBackupKey`]). Built-in definitions need no approval.
//!
//! The approvals are kept in [`FILE_NAME`] in the per-user application data
//! folder, never in a workspace, as the "always" of agent forwarding is.
//! The file is read on every check, so an approval given in another window
//! (or removed by hand) counts at once. A file that cannot be read counts
//! as no approval, and is never overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::platform::{PlatformDefinition, PlatformInUse, PlatformSource};
use crate::workspace::Workspace;

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "approvals.json";

/// Why [`Approvals::approve_shown`] approved nothing.
#[derive(Debug, thiserror::Error)]
pub enum ApproveError {
    /// The workspace has no definition of that name.
    #[error("there is no platform {0}")]
    NoSuchPlatform(String),
    /// The definition is built in, as shipped: it needs no approval.
    #[error("the platform {0} is built in and needs no approval")]
    BuiltIn(String),
    /// The definition is no longer the one shown (a live reload since).
    #[error("the platform {0} has changed since it was shown: plan again to read it as it is now")]
    Changed(String),
    /// The approvals file could not be written (or read, to add to it).
    #[error("the approval could not be kept: {0}")]
    Store(#[from] io::Error),
}

/// A platform definition the user approved: its digest, and its name then
/// (for the user reading the file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedPlatform {
    pub digest: String,
    pub name: String,
}

/// What an approval of a backup on login covers: this host of this
/// workspace, at this address and port, logging in with this profile (whose
/// enable secret the backup may type). The workspace writes all of them, so
/// all of them are kept: another host, a moved host (its id changes), a
/// changed address, port or profile, or the same files opened as another
/// workspace ask again, as for agent forwarding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginBackupKey {
    /// The workspace's id (`_workspace.yaml`).
    pub workspace: String,
    /// The host's id in that workspace.
    pub host: String,
    /// The address and port the host is reached at. An entry kept before
    /// they were part of the key reads as `""` and 0, which match no host,
    /// so that host asks again.
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub port: u16,
    /// The credential profile that applies to it, if any.
    #[serde(default)]
    pub profile: Option<String>,
}

/// A log folder a workspace suggested that the user approved (#151): this
/// workspace (by id) and this very path. The workspace writes the path, so
/// a changed path, or the same files opened as another workspace, ask again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogFolderKey {
    /// The workspace's id (`_workspace.yaml`).
    pub workspace: String,
    /// The folder, as the workspace wrote it.
    pub path: String,
}

/// A CA file for telnet over TLS that the user approved (#133): this very
/// file (its full path, after the workspace folder was put before a
/// relative one) with these very contents (their SHA-256), so another file
/// or a changed one (a `git pull`) asks again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaFileKey {
    pub path: String,
    /// `SHA256:` and the hash of the file's bytes, upper-case hexadecimal,
    /// colon separated.
    pub sha256: String,
}

/// A proxy command the user approved (#127): this very program (its full
/// path, as found when approved, and the SHA-256 of its bytes) with these
/// very arguments, as the setting writes them (`%h`, `%p` and `%r` not yet
/// replaced), so that any change to any of them (another program at the
/// same path included) asks again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyCommandKey {
    pub program: String,
    /// `SHA256:` and the hash of the program file's bytes, upper-case
    /// hexadecimal, colon separated. An entry kept without one reads as
    /// `""`, which matches no program, so it asks again.
    #[serde(default)]
    pub sha256: String,
    pub args: Vec<String>,
    /// The existing files its arguments name (a script an interpreter
    /// runs), each with the hash of its bytes, in argument order: a file
    /// changed since asks again.
    #[serde(default)]
    pub files: Vec<ArgumentFile>,
}

/// A file a proxy command's argument names, as an approval covers it: its
/// real path (symbolic links followed) and the SHA-256 of its bytes (as
/// [`ProxyCommandKey::sha256`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentFile {
    pub path: String,
    pub sha256: String,
}

/// An anti-idle text the user approved (#340): its SHA-256 (lower-case
/// hexadecimal, of its UTF-8 bytes), and the text then (for the user
/// reading the file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedAntiIdleText {
    pub sha256: String,
    pub text: String,
}

/// A break sequence the user approved (#136), kept as an anti-idle text is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedBreakSequence {
    pub sha256: String,
    pub text: String,
}

/// Which retention setting a [`RetentionKey`] approves (#357).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetentionKind {
    /// `backup_keep_versions`: how many config versions a host keeps.
    BackupVersions,
    /// `backup_keep_days`: how many days a host's config versions are kept.
    BackupDays,
    /// `log_keep_days`: how many days a host's session logs are kept.
    LogDays,
}

impl RetentionKind {
    /// The setting's key, as the workspace writes it.
    pub fn setting(self) -> &'static str {
        match self {
            Self::BackupVersions => "backup_keep_versions",
            Self::BackupDays => "backup_keep_days",
            Self::LogDays => "log_keep_days",
        }
    }
}

/// A retention the user approved for one host of a workspace (#357):
/// deleting what this computer keeps of that host down to `value` versions
/// or days. It covers that value and any larger one (which keeps more), for
/// this host (by id) of this workspace (by id) only: another host (one a
/// folder's value newly reaches included), a moved host, a smaller value,
/// or the same files opened as another workspace, ask again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionKey {
    /// The workspace's id (`_workspace.yaml`).
    pub workspace: String,
    /// The host's id in that workspace. An entry kept without one reads as
    /// `""`, which matches no host.
    #[serde(default)]
    pub host: String,
    pub kind: RetentionKind,
    /// The versions or days kept, at least 1.
    pub value: u32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    retentions: Vec<RetentionKey>,
    #[serde(default)]
    anti_idle_texts: Vec<ApprovedAntiIdleText>,
    #[serde(default)]
    break_sequences: Vec<ApprovedBreakSequence>,
    #[serde(default)]
    ca_files: Vec<CaFileKey>,
    #[serde(default)]
    proxy_commands: Vec<ProxyCommandKey>,
    #[serde(default)]
    log_folders: Vec<LogFolderKey>,
    #[serde(default)]
    platforms: Vec<ApprovedPlatform>,
    #[serde(default)]
    login_backups: Vec<LoginBackupKey>,
}

enum Store {
    File(PathBuf),
    Memory(Kept),
}

/// The user's approvals on this computer. Cloning gives another handle to
/// the same approvals.
#[derive(Clone)]
pub struct Approvals {
    store: Arc<Mutex<Store>>,
}

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Approvals")
    }
}

impl Default for Approvals {
    /// None, kept in memory ([`Self::in_memory`]).
    fn default() -> Self {
        Self::in_memory()
    }
}

impl Approvals {
    /// The approvals kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is given.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::with(Store::File(data_folder.join(FILE_NAME)))
    }

    /// Approvals kept only as long as this value (and its clones) lives;
    /// none at first.
    pub fn in_memory() -> Self {
        Self::with(Store::Memory(Kept::default()))
    }

    fn with(store: Store) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is approved now; nothing when the file cannot be read.
    fn kept(&self) -> Kept {
        match &*self.lock() {
            Store::Memory(kept) => kept.clone(),
            Store::File(file) => read(file).unwrap_or_default(),
        }
    }

    /// Changes the approvals with `change`, keeping the result.
    fn update(&self, change: impl FnOnce(&mut Kept)) -> io::Result<()> {
        match &mut *self.lock() {
            Store::Memory(kept) => {
                change(kept);
                Ok(())
            }
            Store::File(file) => {
                let mut kept = match read(file) {
                    Ok(kept) => kept,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Kept::default(),
                    // Never overwrite a file that cannot be read.
                    Err(error) => return Err(error),
                };
                change(&mut kept);
                let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other)?;
                crate::known_hosts::write_atomically(file, &text)
            }
        }
    }

    /// Whether `platform` may be used for what is sent out of sight: it is
    /// built in, or the user approved this very definition (its digest,
    /// worked out again from the definition itself).
    pub fn trusts(&self, platform: &PlatformInUse) -> bool {
        trusted(platform.source, &platform.definition, &self.kept())
    }

    /// `check` as it may run: its command is a platform definition's,
    /// sent out of sight after an upload (#166), so one from the workspace
    /// that the user has not approved is not run (the check is then
    /// unavailable, with why), as for every command a definition sends.
    pub fn gate_check(
        &self,
        check: crate::files::UploadCheck,
        listed: Option<&crate::platform::ListedPlatform>,
    ) -> crate::files::UploadCheck {
        let Some(listed) = listed else {
            return check;
        };
        let platform = PlatformInUse::from(listed);
        if !matches!(check, crate::files::UploadCheck::Command(_)) || self.trusts(&platform) {
            return check;
        }
        let whose = match platform.source {
            PlatformSource::Changed => "is a built-in one the workspace changes",
            _ => "comes from the workspace",
        };
        check.unavailable_for(&format!(
            "the platform definition {} {whose} and is not approved on this computer, so its checksum command was not run",
            platform.definition.name
        ))
    }

    /// Whether the definition whose digest is `digest` is approved.
    pub fn platform_approved(&self, digest: &str) -> bool {
        self.kept().platforms.iter().any(|p| p.digest == digest)
    }

    /// Approves `definition` as it is now: a change to it asks again.
    pub fn approve_platform(&self, definition: &PlatformDefinition) -> io::Result<()> {
        let digest = definition.digest();
        self.update(|kept| {
            if !kept.platforms.iter().any(|p| p.digest == digest) {
                kept.platforms.push(ApprovedPlatform {
                    digest,
                    name: definition.name.clone(),
                });
            }
        })
    }

    /// Approves the definition called `name` (ignoring case) of
    /// `workspace`, as the user was shown it: refused unless its digest is
    /// still `digest` (the workspace was not reloaded with another one
    /// meanwhile) and it comes from the workspace.
    pub fn approve_shown(
        &self,
        workspace: &Workspace,
        name: &str,
        digest: &str,
    ) -> Result<(), ApproveError> {
        let listed = workspace
            .platforms()
            .iter()
            .find(|listed| listed.definition.is_named(name))
            .ok_or_else(|| ApproveError::NoSuchPlatform(name.trim().to_string()))?;
        let named = listed.definition.name.clone();
        if !listed.source.from_workspace() {
            return Err(ApproveError::BuiltIn(named));
        }
        if listed.definition.digest() != digest {
            return Err(ApproveError::Changed(named));
        }
        Ok(self.approve_platform(&listed.definition)?)
    }

    /// The definitions approved, in the order they were.
    pub fn approved_platforms(&self) -> Vec<ApprovedPlatform> {
        self.kept().platforms
    }

    /// Whether session logs may go to the folder `key` names (#151).
    pub fn log_folder_approved(&self, key: &LogFolderKey) -> bool {
        self.kept().log_folders.contains(key)
    }

    /// Approves logs going to `key`'s folder from now on.
    pub fn approve_log_folder(&self, key: LogFolderKey) -> io::Result<()> {
        self.update(|kept| {
            if !kept.log_folders.contains(&key) {
                kept.log_folders.push(key);
            }
        })
    }

    /// Whether the CA file `key` names, with its contents then, is approved
    /// for telnet over TLS (#133).
    pub fn ca_file_approved(&self, key: &CaFileKey) -> bool {
        self.kept().ca_files.contains(key)
    }

    /// Approves the CA file `key` names, with these contents, from now on;
    /// an approval of the same path with other contents is replaced.
    pub fn approve_ca_file(&self, key: CaFileKey) -> io::Result<()> {
        self.update(|kept| {
            kept.ca_files.retain(|kept| kept.path != key.path);
            kept.ca_files.push(key);
        })
    }

    /// Whether the proxy command `key` is approved to run (#127).
    pub fn proxy_command_approved(&self, key: &ProxyCommandKey) -> bool {
        self.kept().proxy_commands.contains(key)
    }

    /// Approves the proxy command `key` from now on.
    pub fn approve_proxy_command(&self, key: ProxyCommandKey) -> io::Result<()> {
        self.update(|kept| {
            if !kept.proxy_commands.contains(&key) {
                kept.proxy_commands.push(key);
            }
        })
    }

    /// Whether the anti-idle text whose SHA-256 is `sha256` is approved
    /// (#340).
    pub fn anti_idle_text_approved(&self, sha256: &str) -> bool {
        self.kept()
            .anti_idle_texts
            .iter()
            .any(|kept| kept.sha256 == sha256)
    }

    /// Approves the anti-idle text `text` from now on, on every host that
    /// names it; a changed text asks again. A text the session asks about
    /// every time ([`crate::session::AntiIdleText::why_asked_every_time`])
    /// is never looked up, so approving one changes nothing.
    pub fn approve_anti_idle_text(&self, text: &str) -> io::Result<()> {
        let sha256 = crate::session::AntiIdleText::new(text).digest();
        self.update(|kept| {
            if !kept
                .anti_idle_texts
                .iter()
                .any(|kept| kept.sha256 == sha256)
            {
                kept.anti_idle_texts.push(ApprovedAntiIdleText {
                    sha256,
                    text: text.to_owned(),
                });
            }
        })
    }

    /// Whether the break sequence whose SHA-256 is `sha256` is approved
    /// (#136).
    pub fn break_sequence_approved(&self, sha256: &str) -> bool {
        self.kept()
            .break_sequences
            .iter()
            .any(|kept| kept.sha256 == sha256)
    }

    /// Approves the break sequence `text` from now on, on every host that
    /// names it. One the session asks about every time
    /// ([`crate::session::AntiIdleText::why_asked_every_time`]) is never
    /// looked up, so approving it changes nothing.
    pub fn approve_break_sequence(&self, text: &str) -> io::Result<()> {
        let sha256 = crate::session::AntiIdleText::new(text).digest();
        self.update(|kept| {
            if !kept
                .break_sequences
                .iter()
                .any(|kept| kept.sha256 == sha256)
            {
                kept.break_sequences.push(ApprovedBreakSequence {
                    sha256,
                    text: text.to_owned(),
                });
            }
        })
    }

    /// Whether a workspace's retention of `value` versions or days of
    /// `kind` may delete what this computer keeps of its host `host`
    /// (#357): 0 (keep all) always may; otherwise only once the user
    /// approved that value or a smaller one for this host. A workspace with
    /// no id has no approvals.
    pub fn retention_approved(
        &self,
        workspace: Option<&str>,
        host: &str,
        kind: RetentionKind,
        value: u32,
    ) -> bool {
        if value == 0 {
            return true;
        }
        let Some(workspace) = workspace else {
            return false;
        };
        covered(&self.kept(), workspace, host, kind, value)
    }

    /// Approves deleting down to `key`'s value from now on (and any larger
    /// value); 0 approves nothing, as it deletes nothing.
    pub fn approve_retention(&self, key: RetentionKey) -> io::Result<()> {
        if key.value == 0 {
            return Ok(());
        }
        self.update(|kept| {
            if !covered(kept, &key.workspace, &key.host, key.kind, key.value) {
                // An approval of a larger value is covered by this one.
                kept.retentions.retain(|old| {
                    !(old.workspace == key.workspace
                        && old.host == key.host
                        && old.kind == key.kind
                        && old.value > key.value)
                });
                kept.retentions.push(key);
            }
        })
    }

    /// `retention` with what is not approved for `workspace`'s host `host`
    /// left out (kept for ever): what a backup of it may delete.
    pub fn allowed_retention(
        &self,
        workspace: &str,
        host: &str,
        retention: crate::configs::Retention,
    ) -> crate::configs::Retention {
        let kept = self.kept();
        let allowed = |kind, value: Option<u32>| {
            value.filter(|value| covered(&kept, workspace, host, kind, *value))
        };
        crate::configs::Retention {
            keep_versions: allowed(RetentionKind::BackupVersions, retention.keep_versions),
            keep_days: allowed(RetentionKind::BackupDays, retention.keep_days),
        }
    }

    /// Whether backups on login of `key`'s host are approved.
    pub fn login_backup_approved(&self, key: &LoginBackupKey) -> bool {
        self.kept().login_backups.contains(key)
    }

    /// Approves backups on login of `key`'s host from now on.
    pub fn approve_login_backup(&self, key: LoginBackupKey) -> io::Result<()> {
        self.update(|kept| {
            if !kept.login_backups.contains(&key) {
                kept.login_backups.push(key);
            }
        })
    }
}

fn trusted(source: PlatformSource, definition: &PlatformDefinition, kept: &Kept) -> bool {
    if !source.from_workspace() {
        // Only as built in: a definition said to be built in that is not
        // the app's own counts as the workspace's.
        if crate::platform::built_in_platform(&definition.name)
            .is_some_and(|built_in| built_in.definition() == *definition)
        {
            return true;
        }
    }
    let digest = definition.digest();
    kept.platforms.iter().any(|p| p.digest == digest)
}

fn covered(kept: &Kept, workspace: &str, host: &str, kind: RetentionKind, value: u32) -> bool {
    kept.retentions.iter().any(|kept| {
        kept.workspace == workspace && kept.host == host && kept.kind == kind && kept.value <= value
    })
}

fn read(file: &Path) -> io::Result<Kept> {
    let text = fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
