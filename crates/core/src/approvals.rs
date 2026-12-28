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
//! A ninth: a saved job that sends a file of this computer to devices, or
//! writes files on it (#686), because the workspace names the file or the
//! folder ([`FileJobKey`]: exactly what it does, for this workspace, so any
//! change asks again). Until then its path is not even looked at.
//!
//! A tenth: a workspace's snippet sent to a shell on this computer
//! ([`ApprovedLocalSnippet`]: by the SHA-256 of all it holds, so a changed
//! snippet asks again). On a device it does what its text says; here it runs
//! programs as the user.
//!
//! One more is not asked for by a workspace, but by what the user chose
//! themselves: a folder for config backups that lies inside another git
//! repository, which every backup then commits into ([`GitFolderKey`]: the
//! folder and that repository, so another one of either asks again).
//!
//! Neither is used until the user has said so on this computer. A
//! definition is approved by its [digest](PlatformDefinition::digest), so
//! any change to it (a command, a pattern, a name) asks again; the same
//! definition in another workspace needs no second approval, as it sends
//! the same. A backup on login is approved per host of a workspace
//! ([`LoginBackupKey`]). Built-in definitions need no approval.
//!
//! The approvals are kept in [`FILE_NAME`] in the per-user application data
//! folder, never in a workspace, as the "always" of agent forwarding is,
//! each with when it was given (#211). The file is read on every check, so
//! an approval given or taken back in another window counts at once. A
//! file that cannot be read counts as no approval, and is never
//! overwritten. How it is read and written is in `approvals/store.rs`;
//! [`KeptApprovals`] lists every approval of this computer, the forwarding
//! ones included, and takes them back.

mod list;
mod local_snippet;
mod recorded;
mod store;

pub use list::{
    ApprovalFileError, ApprovalKind, ApprovalList, ApprovalNames, Covered, KeptApproval,
    KeptApprovals, TakeBackError, TakenBack, UnknownApprovals,
};
pub use local_snippet::{ApprovedLocalSnippet, LocalSnippetQuestion};
pub(crate) use recorded::Recorded;
pub(crate) use store::{ApprovalFile, Document};

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::job::JobTarget;
use crate::logging::ActionRecord;
use crate::platform::{PlatformDefinition, PlatformInUse, PlatformSource};
use crate::workspace::{EditError, PlatformSave, SavedJob, Workspace};

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "approvals.json";

/// The lists of the file, one for each kind.
const PLATFORMS: &str = "platforms";
const LOGIN_BACKUPS: &str = "loginBackups";
const LOG_FOLDERS: &str = "logFolders";
const CA_FILES: &str = "caFiles";
const PROXY_COMMANDS: &str = "proxyCommands";
const ANTI_IDLE_TEXTS: &str = "antiIdleTexts";
const RETENTIONS: &str = "retentions";
const BREAK_SEQUENCES: &str = "breakSequences";
const FILE_JOBS: &str = "fileJobs";
const GIT_FOLDERS: &str = "gitFolders";
const LOCAL_SNIPPETS: &str = "localSnippets";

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

/// Why [`Approvals::approve_file_job`] approved nothing.
#[derive(Debug, thiserror::Error)]
pub enum ApproveFileJobError {
    /// The job is gone, or does something else than was shown.
    #[error(
        "the saved job {0} has changed since it was shown: run it again to read it as it is now"
    )]
    Changed(String),
    /// The approvals file could not be written (or read, to add to it).
    #[error("the approval could not be kept: {0}")]
    Store(#[from] io::Error),
}

/// What saving a definition in the platform editor did about its approval
/// ([`Approvals::save_platform`], #212).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "approval", rename_all = "camelCase")]
pub enum SavedPlatform {
    /// Saved as the built-in definition, which needs no approval.
    BuiltIn,
    /// Saved, and approved on this computer as saved.
    Approved,
    /// Saved, and not approved: a job's pre-flight shows it and asks.
    NotApproved {
        /// Why, for the user, to follow "not approved on this computer: ".
        reason: String,
    },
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

/// Which way a saved file job moves a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileJobAction {
    /// Reads a file of this computer and sends it to devices.
    Send,
    /// Writes files of devices into a folder of this computer.
    Fetch,
}

/// A saved job that moves a file, approved by the user (#686): all that it
/// does, as the workspace wrote it, so that another file, folder, target or
/// a yes to replacing files, or the same files opened as another workspace,
/// ask again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileJobKey {
    /// The workspace's id, or `path:` and its folder while it has none.
    pub workspace: String,
    pub action: FileJobAction,
    /// The file read, or the folder written into, on this computer.
    pub local: String,
    /// The folder on the devices, or the file on them.
    pub remote: String,
    pub overwrite: bool,
    /// The hosts it is for.
    pub target: JobTarget,
}

/// A folder inside another git repository that the user lets config backups
/// be committed from: this very folder of this very repository, both as
/// they really are (links followed), so that a folder that turned into a
/// link, or that another repository now holds, asks again. The folder is the
/// user's choice in Preferences: no workspace names one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFolderKey {
    /// The folder the backups' files are written to; when a link kept in a
    /// git repository leads there, the folder as the user named it.
    pub folder: String,
    /// The top folder of the repository they are committed to: `folder`
    /// itself, when that is a submodule.
    pub repository: String,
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

/// What the file holds, as the checks read it.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    retentions: Vec<RetentionKey>,
    #[serde(default)]
    git_folders: Vec<GitFolderKey>,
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
    #[serde(default)]
    file_jobs: Vec<FileJobKey>,
    #[serde(default)]
    local_snippets: Vec<ApprovedLocalSnippet>,
}

/// The user's approvals on this computer. Cloning gives another handle to
/// the same approvals.
#[derive(Clone)]
pub struct Approvals {
    file: ApprovalFile,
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
        Self {
            file: ApprovalFile::in_file(data_folder.join(FILE_NAME)),
        }
    }

    /// Approvals kept only as long as this value (and its clones) lives;
    /// none at first.
    pub fn in_memory() -> Self {
        Self {
            file: ApprovalFile::in_memory(),
        }
    }

    /// The same approvals, each one given or taken back through this handle
    /// (and its clones) told to `record` (#495).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        let kinds = ApprovalKind::in_approvals_file();
        self.file = self.file.with_record(Recorded::new(record, kinds));
        self
    }

    /// What is approved now; nothing when the file cannot be read.
    fn kept(&self) -> Kept {
        self.read().unwrap_or_default()
    }

    /// [`Self::kept`], or why the file cannot be read.
    fn read(&self) -> io::Result<Kept> {
        self.file.read().and_then(|document| document.typed())
    }

    /// Changes the approvals with `change`, given what is approved now. A
    /// file that cannot be read is an error, and left as it is.
    fn update(
        &self,
        change: impl FnOnce(&Kept, &mut Document) -> io::Result<()>,
    ) -> io::Result<()> {
        self.file.update(|document| {
            let kept = document.typed()?;
            change(&kept, document)
        })
    }

    /// Adds `key` to `list`, unless it is `there` already: then nothing
    /// changes, its date neither.
    fn add_once(
        &self,
        list: &str,
        key: &impl Serialize,
        there: impl FnOnce(&Kept) -> bool,
    ) -> io::Result<()> {
        self.update(|kept, document| {
            if there(kept) {
                return Ok(());
            }
            document.add(list, key)
        })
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
    /// unavailable, with why), as for every command a definition sends. One
    /// that may run is looked up again right before each run (#211).
    pub fn gate_check(
        &self,
        check: crate::files::UploadCheck,
        listed: Option<&crate::platform::ListedPlatform>,
    ) -> crate::files::UploadCheck {
        let Some(listed) = listed else {
            return check;
        };
        let platform = PlatformInUse::from(listed);
        if self.trusts(&platform) {
            return check.approved_by(PlatformApproval::new(platform, self.clone()));
        }
        check.unavailable_for(&command_refusal(&platform, CHECKSUM))
    }

    /// Why `what`, a command of the definition `listed` that is sent out of
    /// sight, is not run: it comes from the workspace, and is not approved.
    /// `None`: it may run now.
    pub(crate) fn command_refused(
        &self,
        listed: &crate::platform::ListedPlatform,
        what: &str,
    ) -> Option<String> {
        let platform = PlatformInUse::from(listed);
        (!self.trusts(&platform)).then(|| command_refusal(&platform, what))
    }

    /// Whether the definition whose digest is `digest` is approved.
    pub fn platform_approved(&self, digest: &str) -> bool {
        self.kept().platforms.iter().any(|p| p.digest == digest)
    }

    /// Approves `definition` as it is now: a change to it asks again.
    pub fn approve_platform(&self, definition: &PlatformDefinition) -> io::Result<()> {
        let key = ApprovedPlatform {
            digest: definition.digest(),
            name: definition.name.clone(),
        };
        self.add_once(PLATFORMS, &key, |kept| {
            kept.platforms.iter().any(|p| p.digest == key.digest)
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

    /// Saves `definition` in `workspace` as
    /// [`Workspace::save_platform`] does, for the user who has every value
    /// of it on screen, and approves it as saved when that adds nothing
    /// they have not read (#212): it is new, or both what the form was
    /// opened on (`opened`; `None` for a new one) and what it takes the place
    /// of (`shown`) were already approved on this computer or are the
    /// built-in one. A definition someone else changed is so not approved by
    /// an edit to one of its values; pre-flight shows it whole and asks.
    ///
    /// The two differ when the file changed while the form was open and the
    /// user, shown that, kept their own (#521): what they did not type is
    /// `opened`'s, whatever the file holds by now. The approval is
    /// [`Self::approve_shown`]'s with the digest of what was saved: another
    /// definition written by someone else before or after the save is never
    /// approved. The save stands whatever comes of the approval.
    pub fn save_platform(
        &self,
        workspace: &mut Workspace,
        opened: Option<&PlatformDefinition>,
        shown: Option<&PlatformDefinition>,
        definition: &PlatformDefinition,
    ) -> Result<SavedPlatform, EditError> {
        let PlatformSave { saved, replaced } = workspace.save_platform_over(shown, definition)?;
        if crate::platform::built_in_platform(&saved.name)
            .is_some_and(|built_in| built_in.definition() == saved)
        {
            return Ok(SavedPlatform::BuiltIn);
        }
        let kept = self.kept();
        let digest = saved.digest();
        if kept.platforms.iter().any(|p| p.digest == digest) {
            return Ok(SavedPlatform::Approved);
        }
        // `BuiltIn` asks by content: an entry in the file that changes
        // nothing is the built-in definition too.
        let read = replaced.iter().all(|old| {
            old.as_ref()
                .is_some_and(|old| trusted(PlatformSource::BuiltIn, &old.definition, &kept))
        });
        if !read {
            return Ok(SavedPlatform::NotApproved {
                reason: "the version it replaces was not approved here".into(),
            });
        }
        if opened.is_some_and(|opened| !trusted(PlatformSource::BuiltIn, opened, &kept)) {
            return Ok(SavedPlatform::NotApproved {
                reason: "the version the form was opened on was not approved here".into(),
            });
        }
        Ok(match self.approve_shown(workspace, &saved.name, &digest) {
            Ok(()) => SavedPlatform::Approved,
            Err(ApproveError::Store(error)) => SavedPlatform::NotApproved {
                reason: format!("the approval could not be kept ({error})"),
            },
            Err(
                ApproveError::NoSuchPlatform(_)
                | ApproveError::BuiltIn(_)
                | ApproveError::Changed(_),
            ) => SavedPlatform::NotApproved {
                reason: "the workspace's file was changed again since".into(),
            },
        })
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
        self.add_once(LOG_FOLDERS, &key, |kept| kept.log_folders.contains(&key))
    }

    /// Whether config backups may be committed from `key`'s folder into the
    /// repository around it.
    pub fn git_folder_approved(&self, key: &GitFolderKey) -> bool {
        self.kept().git_folders.contains(key)
    }

    /// Approves commits from `key`'s folder into its repository from now on.
    pub fn approve_git_folder(&self, key: GitFolderKey) -> io::Result<()> {
        self.add_once(GIT_FOLDERS, &key, |kept| kept.git_folders.contains(&key))
    }

    /// Whether the CA file `key` names, with its contents then, is approved
    /// for telnet over TLS (#133).
    pub fn ca_file_approved(&self, key: &CaFileKey) -> bool {
        self.kept().ca_files.contains(key)
    }

    /// Approves the CA file `key` names, with these contents, from now on;
    /// an approval of the same path with other contents is replaced.
    pub fn approve_ca_file(&self, key: CaFileKey) -> io::Result<()> {
        self.update(|_, document| {
            document.remove(CA_FILES, |kept: &CaFileKey| kept.path == key.path);
            document.add(CA_FILES, &key)
        })
    }

    /// Whether the proxy command `key` is approved to run (#127).
    pub fn proxy_command_approved(&self, key: &ProxyCommandKey) -> bool {
        self.kept().proxy_commands.contains(key)
    }

    /// Approves the proxy command `key` from now on.
    pub fn approve_proxy_command(&self, key: ProxyCommandKey) -> io::Result<()> {
        self.add_once(PROXY_COMMANDS, &key, |kept| {
            kept.proxy_commands.contains(&key)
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
        let key = ApprovedAntiIdleText {
            sha256: crate::session::AntiIdleText::new(text).digest(),
            text: text.to_owned(),
        };
        self.add_once(ANTI_IDLE_TEXTS, &key, |kept| {
            kept.anti_idle_texts
                .iter()
                .any(|kept| kept.sha256 == key.sha256)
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
        let key = ApprovedBreakSequence {
            sha256: crate::session::AntiIdleText::new(text).digest(),
            text: text.to_owned(),
        };
        self.add_once(BREAK_SEQUENCES, &key, |kept| {
            kept.break_sequences
                .iter()
                .any(|kept| kept.sha256 == key.sha256)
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
        self.update(|kept, document| {
            if covered(kept, &key.workspace, &key.host, key.kind, key.value) {
                return Ok(());
            }
            // An approval of a larger value is covered by this one.
            document.remove(RETENTIONS, |old: &RetentionKey| {
                old.workspace == key.workspace
                    && old.host == key.host
                    && old.kind == key.kind
                    && old.value > key.value
            });
            document.add(RETENTIONS, &key)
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
        self.add_once(LOGIN_BACKUPS, &key, |kept| {
            kept.login_backups.contains(&key)
        })
    }

    /// Whether the saved file job `key` is of is approved.
    pub fn file_job_approved(&self, key: &FileJobKey) -> bool {
        self.kept().file_jobs.contains(key)
    }

    fn keep_file_job(&self, key: &FileJobKey) -> io::Result<()> {
        self.add_once(FILE_JOBS, key, |kept| kept.file_jobs.contains(key))
    }

    /// Approves the saved file job called `name` of `workspace` as the user
    /// was shown it: refused unless what it does is still `digest`
    /// ([`crate::job::FileJobQuestion::digest`]).
    pub fn approve_file_job(
        &self,
        workspace: &Workspace,
        name: &str,
        digest: &str,
    ) -> Result<(), ApproveFileJobError> {
        let key = workspace
            .saved_job(name)
            .and_then(|job| FileJobKey::of(workspace, job))
            .filter(|key| key.digest() == digest)
            .ok_or_else(|| ApproveFileJobError::Changed(name.trim().to_string()))?;
        Ok(self.keep_file_job(&key)?)
    }

    /// Saves `job` in `workspace` as [`Workspace::save_job`] does, for the
    /// user who has it on screen, and approves it if it moves a file: one
    /// that is new, or that takes the place of one approved here. Renaming a
    /// job that came with the workspace is no yes to the file it names. The
    /// save stands if the approval cannot be kept: the job asks when it is
    /// run. An approval nothing in the workspace needs any more goes.
    pub fn save_job(
        &self,
        workspace: &mut Workspace,
        shown: Option<&SavedJob>,
        job: &SavedJob,
    ) -> Result<(), EditError> {
        let before = shown.and_then(|shown| FileJobKey::of(workspace, shown));
        let approve = shown.is_none()
            || before
                .as_ref()
                .is_some_and(|before| self.file_job_approved(before));
        workspace.save_job(shown, job)?;
        // Read back from the file, which somebody else may have changed since:
        // the yes is for the job on screen.
        let on_screen =
            Workspace::job_as_saved(job).and_then(|job| FileJobKey::of(workspace, &job));
        let saved = workspace
            .saved_job(&job.name)
            .and_then(|saved| FileJobKey::of(workspace, saved))
            .filter(|saved| on_screen.as_ref() == Some(saved));
        if let Some(key) = saved.filter(|_| approve) {
            let _ = self.keep_file_job(&key);
        }
        self.drop_unused(workspace, before);
        Ok(())
    }

    /// Deletes the saved job `shown` as [`Workspace::delete_job`] does, and
    /// its approval.
    pub fn delete_job(&self, workspace: &mut Workspace, shown: &SavedJob) -> Result<(), EditError> {
        let before = FileJobKey::of(workspace, shown);
        workspace.delete_job(shown)?;
        self.drop_unused(workspace, before);
        Ok(())
    }

    /// Takes the approval `key` back unless a saved job still needs it.
    fn drop_unused(&self, workspace: &Workspace, key: Option<FileJobKey>) {
        let Some(key) = key else {
            return;
        };
        let used = workspace
            .saved_jobs()
            .iter()
            .any(|job| FileJobKey::of(workspace, job).as_ref() == Some(&key));
        if !used && self.file_job_approved(&key) {
            let _ = self.update(|_, document| {
                document.remove(FILE_JOBS, |kept: &FileJobKey| *kept == key);
                Ok(())
            });
        }
    }

    /// The same as [`Self::approve_login_backup`] for this once, as it could
    /// not be kept: only recorded.
    pub(crate) fn login_backup_given_once(&self, key: &LoginBackupKey) {
        self.file.given_once(ApprovalKind::LoginBackup, key);
    }
}

/// A definition of a workspace's that is used because the user approved it,
/// for whoever keeps it beyond one use (a tab between its connections, a
/// Files tab between its uploads): the approval may be taken back meanwhile
/// (#211), so it is looked up again ([`Self::still_given`]) right before
/// each use. Equal when the definition is.
#[derive(Clone)]
pub struct PlatformApproval {
    platform: std::sync::Arc<PlatformInUse>,
    approvals: Approvals,
}

impl PlatformApproval {
    pub(crate) fn new(platform: PlatformInUse, approvals: Approvals) -> Self {
        Self {
            platform: platform.into(),
            approvals,
        }
    }

    /// Whether the definition may still be used; not when the approvals
    /// cannot be read.
    pub fn still_given(&self) -> bool {
        self.look_up().unwrap_or(false)
    }

    /// The same, telling an approval that is not there from a file that
    /// cannot be read now (another program has it open, it is damaged), for
    /// a user who can wait and look again. Nothing may be sent by the
    /// definition on an error either.
    pub(crate) fn look_up(&self) -> io::Result<bool> {
        let kept = self.approvals.read()?;
        Ok(trusted(
            self.platform.source,
            &self.platform.definition,
            &kept,
        ))
    }

    /// Why its checksum command is not run, once it may not be.
    pub(crate) fn check_refusal(&self) -> String {
        command_refusal(&self.platform, CHECKSUM)
    }
}

impl std::fmt::Debug for PlatformApproval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PlatformApproval")
            .field(&self.platform.definition.name)
            .finish()
    }
}

impl PartialEq for PlatformApproval {
    fn eq(&self, other: &Self) -> bool {
        self.platform == other.platform
    }
}

impl Eq for PlatformApproval {}

/// The command that checks an upload, in a refusal.
const CHECKSUM: &str = "its checksum command";

/// Why `what`, a command of `platform`, not approved, is not run.
fn command_refusal(platform: &PlatformInUse, what: &str) -> String {
    let whose = match platform.source {
        PlatformSource::Changed => "is a built-in one the workspace changes",
        _ => "comes from the workspace",
    };
    format!(
        "the platform definition {} {whose} and is not approved on this computer, so {what} was not run",
        platform.definition.name
    )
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
