//! Config history: every device configuration a backup fetched, kept per
//! host until the user deletes it.
//!
//! A [`ConfigStore`] lives under the app's data area, never in a workspace,
//! and keeps each workspace's hosts apart by the workspace id:
//! `<root>/<workspace id>/<tree path>/<host folder>/<version>.txt`, a
//! version being named by its save time in UTC (`YYYY-MM-DD_HH-MM-SSZ`,
//! `_2`... when several are saved in one second). Until #163 versions were
//! named by local time without the `Z`; those files are still read, never
//! renamed, and ordered by the instant their local time names (see
//! [`ConfigStore::versions`]), so that the hour a clock repeats when it goes
//! back cannot put the wrong version first. [`ConfigStore::save`]
//! keeps a new version only when the configuration changed since the latest
//! one, leaving out of the comparison the lines that match the platform
//! definition's ignored-lines pattern (such as a timestamp); the file kept
//! holds every line. Nothing is pruned unless the host's retention settings
//! say so ([`Retention`], [`ConfigStore::prune`]; #163) and nothing is
//! encrypted: a backup is as sensitive as the configuration it holds.
//!
//! A host's folder is named after its file: the file's stem for a file
//! ending in `.yaml` (`r1.yaml` → `r1`, as every host had before #127),
//! the whole file name for any other (`r1.yml` → `r1.yml`), and for a
//! `.yaml` file whose stem itself ends like a host file (`r1.yml.yaml`).
//! So no two host files of one folder share a folder: before #127 every
//! host had its stem, and `r1.yaml` and `r1.yml` kept one history between
//! them. A host whose folder changed name finds the history kept under its
//! stem once [`ConfigStore::claim_history`] has run for its workspace;
//! history two hosts already shared is never split or copied (see there).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use chrono::{DateTime, LocalResult, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::approvals::Approvals;
use crate::diff::{diff_lines, lines, DiffLine};
use crate::history::files_in;
use crate::logging::ActionRecord;
use crate::names::is_plain_name;
use crate::workspace::{Host, HostId, Workspace};

mod git;
mod mask;
mod recorded;
pub use git::{
    GitOutcome, GitRepositories, MayHoldSecret, OuterRepository, RefusedFile, GIT_FILE_EXTENSION,
};
pub(crate) use mask::{begins_block, block_end, mask_each_line, TypedLines};
pub use mask::{mask_config, mask_secrets, MaskRules, Masked, MASK};

/// The extension of a version's file.
pub const VERSION_EXTENSION: &str = "txt";

/// What [`ConfigStore::save`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveOutcome {
    /// The configuration changed (or is the host's first): kept as
    /// `version`.
    Saved {
        version: String,
        /// Set when it is far smaller than the version before it (#512).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shrunk: Option<Shrunk>,
    },
    /// The configuration is the same as the latest version, `version`,
    /// apart from ignored lines: nothing was written.
    Unchanged { version: String },
}

impl SaveOutcome {
    /// The version that holds the configuration now.
    pub fn version(&self) -> &str {
        match self {
            Self::Saved { version, .. } | Self::Unchanged { version } => version,
        }
    }
}

/// How much smaller a new version is than the one before it, when it is far
/// smaller (#512): kept all the same, but worth a look, as an answer that is
/// no whole configuration may pass for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shrunk {
    /// The lines of the version before, blank ones aside.
    pub from: usize,
    /// The lines of the new one.
    pub to: usize,
}

impl Shrunk {
    /// A smaller difference in lines is never far smaller: a short
    /// configuration halves easily.
    const LEAST: usize = 10;

    /// `Some` when `after` has less than half the lines of `before`.
    fn between(before: &str, after: &str) -> Option<Self> {
        let count = |text: &str| text.lines().filter(|line| !line.trim().is_empty()).count();
        let (from, to) = (count(before), count(after));
        (to * 2 < from && from - to >= Self::LEAST).then_some(Self { from, to })
    }
}

impl std::fmt::Display for Shrunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "far smaller than the version before it: {} lines, was {}",
            self.to, self.from
        )
    }
}

/// How long a host's versions are kept (#163): the `backup_keep_versions`
/// and `backup_keep_days` settings. Both unset (the default) keeps every
/// version, for ever; when both are set a version goes if either says so.
/// The newest version is never removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Retention {
    /// Keep at most this many versions (at least 1).
    pub keep_versions: Option<u32>,
    /// Remove versions replaced by a newer one more than this many days
    /// ago, never the one just before the newest (#530).
    pub keep_days: Option<u32>,
}

impl Retention {
    /// From the settings' values, where 0 means "not set".
    pub fn from_settings(keep_versions: u32, keep_days: u32) -> Self {
        Self {
            keep_versions: (keep_versions > 0).then_some(keep_versions),
            keep_days: (keep_days > 0).then_some(keep_days),
        }
    }

    /// Whether it keeps everything.
    pub fn keeps_everything(&self) -> bool {
        self.keep_versions.is_none() && self.keep_days.is_none()
    }
}

/// What [`ConfigStore::prune`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pruned {
    /// The versions removed, newest first.
    pub removed: Vec<String>,
    /// Why deleting by age removed nothing this time, if it was held.
    pub held: Option<PruneHeld>,
}

/// Why [`ConfigStore::prune`] held deleting by age (#357): it would have
/// removed too much at once for a pass to be trusted. Nothing was removed
/// for its age; what the number of versions removes still goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PruneHeld {
    /// The newest version is older than the days kept (a clock ahead, or a
    /// configuration unchanged that long): every version but the newest two
    /// would go.
    #[serde(rename_all = "camelCase")]
    NewestTooOld {
        newest_days: i64,
        keep_days: u32,
        would_remove: usize,
    },
    /// The pass would remove more than half of the host's versions.
    #[serde(rename_all = "camelCase")]
    TooMany {
        would_remove: usize,
        versions: usize,
        keep_days: u32,
    },
}

impl PruneHeld {
    /// Why, in the user's words.
    pub fn explanation(&self) -> String {
        let versions = |n: usize| {
            if n == 1 {
                "1 version".to_string()
            } else {
                format!("{n} versions")
            }
        };
        match self {
            Self::NewestTooOld {
                newest_days,
                keep_days,
                would_remove,
            } => format!(
                "Nothing deleted by age: the newest version is {newest_days} days old, more than the {keep_days} days kept, so the clock may be ahead; deleting by age would remove {}.",
                versions(*would_remove)
            ),
            Self::TooMany {
                would_remove,
                versions: all,
                keep_days,
            } => format!(
                "Nothing deleted by age: keeping {keep_days} days would remove {} of {all} at once, more than half; the clock may be wrong.",
                versions(*would_remove)
            ),
        }
    }
}

/// A kept version of a host's configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigVersion {
    /// Its name: the UTC time it was saved, `YYYY-MM-DD_HH-MM-SSZ[_n]`
    /// (older versions: the local time, `YYYY-MM-DD_HH-MM-SS[_n]`).
    pub id: String,
    /// How many lines it has.
    pub lines: usize,
    /// Its size in bytes.
    pub bytes: u64,
}

/// The name of the note, in a host's folder, of when a backup last found
/// its configuration unchanged (removed when a version is saved). Not a
/// version: versions end in [`VERSION_EXTENSION`].
const UNCHANGED_NOTE: &str = ".unchanged";

/// What a host's last backup did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LastBackup {
    /// It kept the host's first version.
    First,
    /// It kept a version that differs from the one before.
    Changed,
    /// It found the configuration the same as the newest version.
    Unchanged,
}

/// A host with kept configurations ([`ConfigStore::backed_up`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackedUpHost {
    pub host: HostId,
    /// How many versions are kept.
    pub versions: usize,
    /// The newest version's name.
    pub newest: String,
    /// When it was last backed up, as a version's name without its
    /// counter (`YYYY-MM-DD_HH-MM-SSZ`, UTC; older ones local): the newest
    /// version's time, or a later backup's that changed nothing.
    pub last_backup: String,
    pub last: LastBackup,
}

/// A search across the latest configuration of each host
/// ([`ConfigStore::search`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfigSearch {
    /// The text to find in a line: literal text, or a regular expression
    /// when `regex` is set.
    pub query: String,
    /// `query` is a regular expression (the `regex` crate's syntax).
    pub regex: bool,
    /// Letter case counts. Off by default: a search ignores case.
    pub case_sensitive: bool,
    /// The most matching lines to return (0 = [`SEARCH_LIMIT`]; never more
    /// than that).
    pub limit: usize,
    /// How many lines before and after a match to return with it (at most
    /// [`SEARCH_CONTEXT`]).
    pub context: usize,
}

impl Default for ConfigSearch {
    fn default() -> Self {
        Self {
            query: String::new(),
            regex: false,
            case_sensitive: false,
            limit: 0,
            context: 2,
        }
    }
}

/// The most matching lines a search returns.
pub const SEARCH_LIMIT: usize = 500;
/// The most lines of context a search returns around a match.
pub const SEARCH_CONTEXT: usize = 5;

/// A line of a host's latest configuration that matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigMatch {
    pub host: HostId,
    /// The version searched: the host's newest.
    pub version: String,
    /// The line's number, from 1.
    pub line: usize,
    /// The matching line.
    pub text: String,
    /// The lines before it (up to the context asked for), in order.
    pub before: Vec<String>,
    /// The lines after it.
    pub after: Vec<String>,
}

/// What [`ConfigStore::search`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSearchResults {
    /// The matching lines, host by host in the order given, then by line.
    pub matches: Vec<ConfigMatch>,
    /// More lines matched than were returned (the search stopped at the
    /// limit).
    pub capped: bool,
    /// How many hosts with a backed-up configuration were searched (all of
    /// them, unless `capped`: then those up to the one the limit was hit in).
    pub hosts_searched: usize,
    /// Hosts whose latest version could not be read, with why.
    pub unreadable: Vec<String>,
}

/// The latest versions of two hosts and the diff between them
/// ([`ConfigStore::compare_hosts`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostComparison {
    /// The first host's newest version.
    pub old_version: String,
    /// The second host's newest version.
    pub new_version: String,
    /// The first host's lines are `old`, the second's `new`.
    pub lines: Vec<DiffLine>,
}

/// Why kept configurations cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A workspace id that cannot name a folder.
    #[error("configurations cannot be kept for the workspace id {0:?}")]
    BadWorkspaceId(String),
    /// A host id that cannot name a folder (such as one going up).
    #[error("configurations cannot be kept for the host {0}")]
    BadHostId(HostId),
    #[error("{host} has no configuration version {version}")]
    NoSuchVersion { host: HostId, version: String },
    /// A host with nothing backed up yet, where its latest version is needed.
    #[error("{0} has no backed-up configuration yet")]
    NoVersions(HostId),
    /// The ignored-lines pattern cannot be used.
    #[error("the ignored-lines pattern cannot be used: {0}")]
    Pattern(String),
    /// The search text or expression cannot be used.
    #[error("the search cannot be used: {0}")]
    SearchPattern(String),
    /// An empty search.
    #[error("there is nothing to search for")]
    EmptySearch,
    #[error("{} is not a folder", .0.display())]
    NotAFolder(PathBuf),
    #[error("{}: {error}", .path.display())]
    Io { path: PathBuf, error: io::Error },
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ConfigError + '_ {
    move |error| ConfigError::Io {
        path: path.to_path_buf(),
        error,
    }
}

/// Where configurations are kept. Clones share one lock, so that two saves
/// of a host never both decide against the same latest version.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    root: PathBuf,
    saving: Arc<Mutex<()>>,
    clock: Clock,
    /// The git repositories runs are committed to (#163), by workspace.
    git: Arc<Mutex<GitRepositories>>,
    /// Held while a run is written and committed there.
    git_running: Arc<Mutex<()>>,
    /// Which folders inside another repository may be committed from: none,
    /// as it starts.
    approvals: Approvals,
    /// How long one `git` call may take (#163).
    git_timeout: Arc<Mutex<std::time::Duration>>,
    /// Secrets are masked in what the git store commits (#163, part 4):
    /// on as it starts.
    git_mask: Arc<AtomicBool>,
    /// Where the versions are recorded (#617).
    record: ActionRecord,
    /// When the records were last told what waits for them.
    told: Arc<Mutex<Option<Instant>>>,
}

/// What tells the store the time (tests set it).
#[derive(Clone)]
struct Clock(Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>);

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clock")
    }
}

impl ConfigStore {
    /// A store in `root` (created when the first version is saved).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            saving: Arc::default(),
            clock: Clock(Arc::new(Utc::now)),
            git: Arc::default(),
            git_running: Arc::default(),
            approvals: Approvals::default(),
            git_timeout: Arc::new(Mutex::new(git::GIT_TIMEOUT)),
            git_mask: Arc::new(AtomicBool::new(true)),
            record: ActionRecord::default(),
            told: Arc::default(),
        }
    }

    /// The same store, that tells `record` of each version it keeps, deletes
    /// and moves (#617).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        self.record = record;
        self
    }

    /// The same store going by the user's `approvals` where a repository is
    /// not the backups' own ([`ConfigStore::outer_repository`]). They are
    /// read at every run.
    #[must_use]
    pub fn with_approvals(mut self, approvals: Approvals) -> Self {
        self.approvals = approvals;
        self
    }

    /// The same store reading the time from `clock` instead of the
    /// system's (for tests of clocks that go back).
    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.clock = Clock(Arc::new(clock));
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder holding the versions of `host` in `workspace` (it may not
    /// exist yet).
    pub fn host_folder(&self, workspace: &str, host: &HostId) -> Result<PathBuf, ConfigError> {
        let (parent, file) = self.parent_folder(workspace, host)?;
        let name = folder_name(file);
        if !is_plain_name(&name) {
            return Err(ConfigError::BadHostId(host.clone()));
        }
        Ok(parent.join(name))
    }

    /// The folder of `host`'s tree path in `workspace`, and its file name.
    fn parent_folder<'a>(
        &self,
        workspace: &str,
        host: &'a HostId,
    ) -> Result<(PathBuf, &'a str), ConfigError> {
        if !is_plain_name(workspace) {
            return Err(ConfigError::BadWorkspaceId(workspace.to_string()));
        }
        let path = host.as_str();
        let (parents, file) = path.rsplit_once('/').unwrap_or(("", path));
        let mut folder = self.root.join(workspace);
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            if !is_plain_name(part) {
                return Err(ConfigError::BadHostId(host.clone()));
            }
            folder.push(part);
        }
        Ok((folder, file))
    }

    /// Where versions of `host` were kept before #127 (its file's stem),
    /// when that is not its folder now.
    fn older_folder(&self, workspace: &str, host: &HostId) -> Option<PathBuf> {
        let (parent, file) = self.parent_folder(workspace, host).ok()?;
        let stem = stem(file);
        (stem != folder_name(file) && is_plain_name(&stem)).then(|| parent.join(stem))
    }

    /// Gives the hosts of `workspace` whose folder changed name with #127
    /// (any file not ending in `.yaml`) the versions kept for them under
    /// their file's stem, moving them file by file into their own folder.
    /// Run when a workspace is opened, before anything else reads its
    /// history; running it again does nothing more.
    ///
    /// Versions under a stem are a host's only when no other host of its
    /// folder is kept there or would have been: `r1.yml` takes `r1/` when
    /// there is no `r1.yaml` (or `R1.YML` where names differ by case).
    /// When there is, that folder was **shared** by both hosts before #127:
    /// its versions cannot be told apart, so none is moved, copied or
    /// deleted. If one of the hosts still has its folder there (`r1.yaml`),
    /// they stay its history, as they always were; the others start their
    /// own. If none does, they stay where they are, under neither host.
    /// Either way the folder is reported ([`SharedHistory`]), every time.
    ///
    /// A move cut short (the app closed half way) goes on the next time; a
    /// version already in the host's folder under the same name is never
    /// written over, and stays where it was, reported.
    pub fn claim_history(&self, workspace: &Workspace) -> Claimed {
        let mut claimed = Claimed::default();
        let Some(id) = workspace.id() else {
            return claimed;
        };
        self.know_workspace(workspace);
        self.tell_waiting();
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut folders = vec![workspace.tree()];
        while let Some(folder) = folders.pop() {
            folders.extend(folder.folders.iter());
            for host in &folder.hosts {
                self.claim_host(id, host, &folder.hosts, &mut claimed);
            }
        }
        claimed.shared.sort_by(|a, b| a.folder.cmp(&b.folder));
        claimed.shared.dedup_by(|a, b| a.folder == b.folder);
        claimed
    }

    fn claim_host(&self, workspace: &str, host: &Host, siblings: &[Host], claimed: &mut Claimed) {
        let Some(older) = self.older_folder(workspace, &host.id) else {
            return;
        };
        let Ok(own) = self.host_folder(workspace, &host.id) else {
            return;
        };
        let versions = match files_in(&older) {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => return,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                claimed.left.push((
                    host.id.clone(),
                    format!(
                        "the configurations kept for it under {} could not be read: {error}",
                        older.display()
                    ),
                ));
                return;
            }
        };
        // Every other host of the folder kept there now, or before #127.
        let name = stem(file_of(&host.id)).to_lowercase();
        let mut keeper = None;
        let mut sharing = Vec::new();
        for other in siblings.iter().filter(|other| other.id != host.id) {
            // Only a name equal but for case can be the same folder.
            let file = file_of(&other.id);
            if folder_name(file).to_lowercase() != name && stem(file).to_lowercase() != name {
                continue;
            }
            let now = self.host_folder(workspace, &other.id).ok();
            let before = self.older_folder(workspace, &other.id);
            if now.as_deref().is_some_and(|now| same_place(now, &older)) {
                keeper = Some(other.id.clone());
                sharing.push(other.id.clone());
            } else if before
                .as_deref()
                .is_some_and(|before| same_place(before, &older))
            {
                sharing.push(other.id.clone());
            }
        }
        if !sharing.is_empty() {
            sharing.push(host.id.clone());
            sharing.sort();
            claimed.shared.push(SharedHistory {
                folder: older,
                hosts: sharing,
                kept_by: keeper,
                versions: versions.iter().filter(|file| is_version_file(file)).count(),
            });
            return;
        }
        if let Err(error) = crate::private::make_folders(&own) {
            claimed.left.push((
                host.id.clone(),
                format!(
                    "its configurations stay in {}: {} could not be created: {error}",
                    older.display(),
                    own.display()
                ),
            ));
            return;
        }
        let (mut stayed, mut moved) = (Vec::new(), Vec::new());
        for file in versions {
            let to = own.join(&file);
            if fs::symlink_metadata(&to).is_ok() {
                if !is_version_file(&file) {
                    // A note or a temporary file: the host's own is newer.
                    let _ = fs::remove_file(older.join(&file));
                    continue;
                }
                stayed.push(format!(
                    "{} (a file of that name is in {} already)",
                    file.to_string_lossy(),
                    own.display()
                ));
                continue;
            }
            match fs::rename(older.join(&file), &to) {
                Ok(()) => moved.push(file),
                Err(error) => stayed.push(format!("{} ({error})", file.to_string_lossy())),
            }
        }
        self.record_moved(workspace, &older, &own, &moved);
        if stayed.is_empty() {
            // Only if empty: it may also be a tree folder of the same name.
            let _ = fs::remove_dir(&older);
        } else {
            claimed.left.push((
                host.id.clone(),
                format!(
                    "these of its configurations stay in {}: {}",
                    older.display(),
                    stayed.join(", ")
                ),
            ));
        }
    }

    /// Holds saves back while `work` runs (moving a host's versions), so
    /// that none lands in a folder being moved.
    pub(crate) fn while_not_saving<T>(&self, work: impl FnOnce() -> T) -> T {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        work()
    }

    /// Keeps `text` as a new version of `host`'s configuration, unless it
    /// is the same as the latest version once the lines matching `ignored`
    /// (a pattern, applied to each line) are left out of both.
    pub fn save(
        &self,
        workspace: &str,
        host: &HostId,
        text: &str,
        ignored: Option<&str>,
    ) -> Result<SaveOutcome, ConfigError> {
        let ignored = match ignored.filter(|pattern| !pattern.trim().is_empty()) {
            Some(pattern) => {
                Some(Regex::new(pattern).map_err(|error| ConfigError::Pattern(error.to_string()))?)
            }
            None => None,
        };
        let folder = self.host_folder(workspace, host)?;
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut now = (self.clock.0)();
        let mut shrunk = None;
        if let Some((latest, at)) = version_entries(&folder)?.into_iter().next() {
            // A clock set back never puts a new version before the newest.
            now = now.max(at);
            let path = version_path(&folder, &latest);
            let kept = fs::read(&path).map_err(io_error(&path))?;
            let kept = String::from_utf8_lossy(&kept);
            if significant(&kept, ignored.as_ref()) == significant(text, ignored.as_ref()) {
                // Only a note for the backups view: failing to write it
                // does not fail the backup.
                let _ = crate::private::write(&folder.join(UNCHANGED_NOTE), stamp_of(now));
                return Ok(SaveOutcome::Unchanged { version: latest });
            }
            shrunk = Shrunk::between(&kept, text);
        }
        crate::private::make_folders(&folder).map_err(io_error(&folder))?;
        let stamp = stamp_of(now);
        // Written whole under a name of its own (another process, such as
        // the headless binary, may save the same host now: #159), then
        // given the first version name nobody has, claimed so that it is
        // never taken twice: a version is never read half written, and two
        // saves in the same second never overwrite one another.
        let temporary = folder.join(format!(
            ".{stamp}.{}.{}.{VERSION_EXTENSION}.tmp",
            std::process::id(),
            TEMPORARY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        // Only the user can read a device's configuration (#97).
        crate::private::write(&temporary, text).map_err(io_error(&temporary))?;
        let claimed = claim_version(&folder, &stamp, &temporary);
        let _ = fs::remove_file(&temporary);
        let version = claimed?;
        self.record_kept(workspace, &folder, &version, text);
        // The version is kept whether the note goes or not: one older than
        // the newest version is not read.
        let _ = fs::remove_file(folder.join(UNCHANGED_NOTE));
        Ok(SaveOutcome::Saved { version, shrunk })
    }

    /// Removes the versions of `host` that `retention` no longer keeps:
    /// those beyond the newest `keep_versions`, and those that stopped being
    /// the host's configuration (the next version was saved) more than
    /// `keep_days` days before now; never the newest, and nothing at all
    /// for a retention that keeps everything. The version just before the
    /// newest never goes for its age, only for the number of versions: it
    /// is what the last change is compared with (#530). Only files named
    /// like a version are considered. A backup calls it after keeping a
    /// version, with only the retention the user approved
    /// ([`crate::approvals::Approvals::allowed_retention`], #357).
    ///
    /// Deleting by age is held (nothing removed for `keep_days`, said in
    /// [`Pruned::held`]) when it would remove versions while the newest is
    /// older than `keep_days` itself (a clock ahead, or a configuration
    /// unchanged that long), or more than half of the host's versions (and
    /// more than one) in one pass ([`PruneHeld`]).
    pub fn prune(
        &self,
        workspace: &str,
        host: &HostId,
        retention: Retention,
    ) -> Result<Pruned, ConfigError> {
        if retention.keeps_everything() {
            return Ok(Pruned::default());
        }
        let folder = self.host_folder(workspace, host)?;
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let (doomed, held) = self.pass(&folder, retention, true)?;
        let removed = self.remove(workspace, &folder, retention, doomed)?;
        Ok(Pruned { removed, held })
    }

    /// Deletes the versions `doomed` in `folder`, and tells the record: those
    /// that were there. What an error stops stays for the next pass.
    fn remove(
        &self,
        workspace: &str,
        folder: &Path,
        retention: Retention,
        mut doomed: Vec<String>,
    ) -> Result<Vec<String>, ConfigError> {
        // One that somebody took away is not one the app deleted.
        doomed.retain(|id| version_path(folder, id).is_file());
        let mut all = Vec::new();
        for doomed in doomed.chunks(recorded::VERSIONS_A_LINE) {
            let before = self.before_deleting(workspace, folder, retention, doomed);
            let mut removed = Vec::new();
            let mut result = Ok(());
            for id in doomed {
                let path = version_path(folder, id);
                match fs::remove_file(&path) {
                    Ok(()) => removed.push(id.clone()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        result = Err(io_error(&path)(error));
                        break;
                    }
                }
            }
            self.record_deleted(before, &removed);
            result?;
            all.append(&mut removed);
        }
        Ok(all)
    }

    /// The versions of `host` that `retention` would remove now, newest
    /// first, deleting nothing: what a retention not yet approved asks
    /// to delete (#357). The holds of [`Self::prune`] are not applied.
    pub fn prune_preview(
        &self,
        workspace: &str,
        host: &HostId,
        retention: Retention,
    ) -> Result<Vec<String>, ConfigError> {
        if retention.keeps_everything() {
            return Ok(Vec::new());
        }
        let folder = self.host_folder(workspace, host)?;
        Ok(self.pass(&folder, retention, false)?.0)
    }

    /// Why [`Self::prune`] would hold deleting by age for `host` now, if
    /// it would; deletes nothing (#357).
    pub fn prune_held(
        &self,
        workspace: &str,
        host: &HostId,
        retention: Retention,
    ) -> Result<Option<PruneHeld>, ConfigError> {
        if retention.keeps_everything() {
            return Ok(None);
        }
        let folder = self.host_folder(workspace, host)?;
        Ok(self.pass(&folder, retention, true)?.1)
    }

    /// Removes what `retention` removes from `host`'s history now, holds
    /// ignored, once the user said yes to deleting exactly `expected`
    /// versions (#357): if the pass would remove another number (the
    /// history changed since the question), nothing is removed and the
    /// number now is the error.
    pub fn prune_confirmed(
        &self,
        workspace: &str,
        host: &HostId,
        retention: Retention,
        expected: usize,
    ) -> Result<Result<Vec<String>, usize>, ConfigError> {
        if retention.keeps_everything() {
            return Ok(if expected == 0 {
                Ok(Vec::new())
            } else {
                Err(0)
            });
        }
        let folder = self.host_folder(workspace, host)?;
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let (doomed, _) = self.pass(&folder, retention, false)?;
        if doomed.len() != expected {
            return Ok(Err(doomed.len()));
        }
        let removed = self.remove(workspace, &folder, retention, doomed)?;
        Ok(Ok(removed))
    }

    /// The versions in `folder` a pass of `retention` removes, newest
    /// first, and (with `hold`) why deleting by age was held.
    fn pass(
        &self,
        folder: &Path,
        retention: Retention,
        hold: bool,
    ) -> Result<(Vec<String>, Option<PruneHeld>), ConfigError> {
        let now = (self.clock.0)();
        let named: Vec<_> = version_entries(folder)?
            .into_iter()
            .filter(|(id, _)| split_id(id).is_some())
            .collect();
        let mut by_count = Vec::new();
        let mut by_age = Vec::new();
        for (place, pair) in (1..).zip(named.windows(2)) {
            // A version's age counts from when the next one replaced it, not
            // from when it was saved: until then it was the configuration.
            let [(_, replaced), (id, _)] = pair else {
                continue;
            };
            let too_many = retention
                .keep_versions
                .is_some_and(|keep| place >= keep.max(1) as usize);
            let too_old = place > 1
                && retention.keep_days.is_some_and(|days| {
                    now.checked_sub_signed(chrono::Duration::days(i64::from(days)))
                        .is_some_and(|cutoff| *replaced < cutoff)
                });
            if too_many {
                by_count.push(id.clone());
            } else if too_old {
                by_age.push(id.clone());
            }
        }
        let held = match (retention.keep_days, named.first()) {
            (Some(keep_days), Some((_, newest))) if hold && !by_age.is_empty() => {
                let newest_age = (now - *newest).num_days();
                if newest_age > i64::from(keep_days) {
                    Some(PruneHeld::NewestTooOld {
                        newest_days: newest_age,
                        keep_days,
                        would_remove: by_age.len(),
                    })
                } else if by_age.len() > 1 && by_age.len() * 2 > named.len() {
                    Some(PruneHeld::TooMany {
                        would_remove: by_age.len(),
                        versions: named.len(),
                        keep_days,
                    })
                } else {
                    None
                }
            }
            _ => None,
        };
        if held.is_none() {
            by_count.extend(by_age);
        }
        // Newest first, as the versions are listed.
        let order = |id: &String| named.iter().position(|(named, _)| named == id);
        by_count.sort_by_key(order);
        Ok((by_count, held))
    }

    /// Those of `hosts` (in that order) that have kept versions in
    /// `workspace`, each with its newest version and what its last backup
    /// did.
    pub fn backed_up(
        &self,
        workspace: &str,
        hosts: &[HostId],
    ) -> Result<Vec<BackedUpHost>, ConfigError> {
        let mut listed = Vec::new();
        for host in hosts {
            let folder = self.host_folder(workspace, host)?;
            let entries = version_entries(&folder)?;
            let Some((newest, newest_at)) = entries.first().cloned() else {
                continue;
            };
            let newest_time = split_id(&newest).map_or(newest.clone(), |(stamp, _)| stamp.into());
            let note = fs::read_to_string(folder.join(UNCHANGED_NOTE))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|stamp| stamp_instant(stamp, None).is_some_and(|at| at >= newest_at));
            let (last, last_backup) = match note {
                Some(stamp) => (LastBackup::Unchanged, stamp),
                None if entries.len() == 1 => (LastBackup::First, newest_time),
                None => (LastBackup::Changed, newest_time),
            };
            listed.push(BackedUpHost {
                host: host.clone(),
                versions: entries.len(),
                newest,
                last_backup,
                last,
            });
        }
        Ok(listed)
    }

    /// The version of `host`'s configuration kept before `version`, if any.
    pub fn version_before(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
    ) -> Result<Option<String>, ConfigError> {
        let mut kept = version_ids(&self.host_folder(workspace, host)?)?.into_iter();
        kept.find(|id| id == version);
        Ok(kept.next())
    }

    /// The versions of `host`'s configuration, newest first.
    pub fn versions(
        &self,
        workspace: &str,
        host: &HostId,
    ) -> Result<Vec<ConfigVersion>, ConfigError> {
        let folder = self.host_folder(workspace, host)?;
        version_ids(&folder)?
            .into_iter()
            .map(|id| {
                let path = version_path(&folder, &id);
                let bytes = fs::read(&path).map_err(io_error(&path))?;
                Ok(ConfigVersion {
                    lines: lines(&String::from_utf8_lossy(&bytes)).len(),
                    bytes: bytes.len() as u64,
                    id,
                })
            })
            .collect()
    }

    /// Searches the newest version of each of `hosts`' configurations (those
    /// with none are skipped) for `search`, off the caller's thread: the
    /// files are read on a blocking thread. Only files named like a version
    /// are read. Stops at the limit and says so (`capped`).
    pub async fn search(
        &self,
        workspace: &str,
        hosts: &[HostId],
        search: ConfigSearch,
    ) -> Result<ConfigSearchResults, ConfigError> {
        let store = self.clone();
        let workspace = workspace.to_string();
        let hosts = hosts.to_vec();
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || store.search_blocking(&workspace, &hosts, &search))
            .await
            .map_err(|error| ConfigError::Io {
                path: root,
                error: io::Error::other(error),
            })?
    }

    /// [`ConfigStore::search`] on the calling thread.
    pub fn search_blocking(
        &self,
        workspace: &str,
        hosts: &[HostId],
        search: &ConfigSearch,
    ) -> Result<ConfigSearchResults, ConfigError> {
        if search.query.is_empty() {
            return Err(ConfigError::EmptySearch);
        }
        let source = if search.regex {
            search.query.clone()
        } else {
            regex::escape(&search.query)
        };
        let pattern = regex::RegexBuilder::new(&source)
            .case_insensitive(!search.case_sensitive)
            .size_limit(1 << 20)
            .build()
            .map_err(|error| ConfigError::SearchPattern(error.to_string()))?;
        let limit = match search.limit {
            0 => SEARCH_LIMIT,
            n => n.min(SEARCH_LIMIT),
        };
        let context = search.context.min(SEARCH_CONTEXT);
        let mut results = ConfigSearchResults::default();
        for host in hosts {
            let found = self
                .host_folder(workspace, host)
                .and_then(|folder| Ok((version_ids(&folder)?, folder)));
            let (ids, folder) = match found {
                Ok(found) => found,
                Err(error) => {
                    results.unreadable.push(format!("{host}: {error}"));
                    continue;
                }
            };
            let Some(version) = newest_version(ids) else {
                continue;
            };
            let path = version_path(&folder, &version);
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    results.unreadable.push(format!("{host}: {error}"));
                    continue;
                }
            };
            results.hosts_searched += 1;
            let text = String::from_utf8_lossy(&bytes);
            let all = lines(&text);
            for (index, line) in all.iter().enumerate() {
                if !pattern.is_match(line) {
                    continue;
                }
                if results.matches.len() >= limit {
                    results.capped = true;
                    return Ok(results);
                }
                let from = index.saturating_sub(context);
                let to = (index + 1 + context).min(all.len());
                results.matches.push(ConfigMatch {
                    host: host.clone(),
                    version: version.clone(),
                    line: index + 1,
                    text: line.to_string(),
                    before: all[from..index].iter().map(ToString::to_string).collect(),
                    after: all[index + 1..to].iter().map(ToString::to_string).collect(),
                });
            }
        }
        Ok(results)
    }

    /// A line diff of the newest versions of two hosts' configurations
    /// (`first` is old, `second` new), every line included.
    pub fn compare_hosts(
        &self,
        workspace: &str,
        first: &HostId,
        second: &HostId,
    ) -> Result<HostComparison, ConfigError> {
        let newest = |host: &HostId| {
            newest_version(version_ids(&self.host_folder(workspace, host)?)?)
                .ok_or_else(|| ConfigError::NoVersions(host.clone()))
        };
        let (old_version, new_version) = (newest(first)?, newest(second)?);
        let lines = diff_lines(
            &self.read(workspace, first, &old_version)?,
            &self.read(workspace, second, &new_version)?,
        );
        Ok(HostComparison {
            old_version,
            new_version,
            lines,
        })
    }

    /// The text of the version `version` of `host`'s configuration.
    pub fn read(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
    ) -> Result<String, ConfigError> {
        let path = self.existing(workspace, host, version)?;
        let bytes = fs::read(&path).map_err(io_error(&path))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The text of a version as it leaves the app: with its secrets
    /// masked ([`mask_config`], with the host platform's rules) when
    /// `masked` is given.
    pub fn read_for_export(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
        masked: Option<&MaskRules>,
    ) -> Result<String, ConfigError> {
        let text = self.read(workspace, host, version)?;
        Ok(match masked {
            Some(rules) => mask_config(&text, rules).text,
            None => text,
        })
    }

    /// A line diff of two versions of `host`'s configuration (`old` first),
    /// every line included (ignored ones too).
    pub fn diff(
        &self,
        workspace: &str,
        host: &HostId,
        old: &str,
        new: &str,
    ) -> Result<Vec<DiffLine>, ConfigError> {
        Ok(diff_lines(
            &self.read(workspace, host, old)?,
            &self.read(workspace, host, new)?,
        ))
    }

    /// Copies the version `version` of `host`'s configuration into the
    /// folder `to`, as `<host file stem>_<version>.txt` (`_2`... if taken);
    /// the copy's path.
    pub fn export(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
        to: &Path,
    ) -> Result<PathBuf, ConfigError> {
        self.export_masked(workspace, host, version, to, None)
    }

    /// [`ConfigStore::export`], with the secrets of the copy masked
    /// ([`mask_config`], with the host platform's rules) when `masked` is
    /// given; the kept version is not changed.
    pub fn export_masked(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
        to: &Path,
        masked: Option<&MaskRules>,
    ) -> Result<PathBuf, ConfigError> {
        let path = self.existing(workspace, host, version)?;
        if !to.is_dir() {
            return Err(ConfigError::NotAFolder(to.to_path_buf()));
        }
        let base = format!("{}_{version}", stem(file_of(host)));
        for attempt in 1.. {
            let name = match attempt {
                1 => format!("{base}.{VERSION_EXTENSION}"),
                n => format!("{base}_{n}.{VERSION_EXTENSION}"),
            };
            let copy = to.join(name);
            let created = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&copy);
            match created {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_error(&copy)(error)),
                Ok(file) => {
                    drop(file);
                    if let Some(rules) = masked {
                        let bytes = fs::read(&path).map_err(io_error(&path))?;
                        let text = mask_config(&String::from_utf8_lossy(&bytes), rules).text;
                        fs::write(&copy, text).map_err(io_error(&copy))?;
                    } else {
                        fs::copy(&path, &copy).map_err(io_error(&copy))?;
                    }
                    return Ok(copy);
                }
            }
        }
        unreachable!("an unused name is found")
    }

    /// The file of an existing version.
    fn existing(
        &self,
        workspace: &str,
        host: &HostId,
        version: &str,
    ) -> Result<PathBuf, ConfigError> {
        let path = version_path(&self.host_folder(workspace, host)?, version);
        if !is_plain_name(version) || !path.is_file() {
            return Err(ConfigError::NoSuchVersion {
                host: host.clone(),
                version: version.to_string(),
            });
        }
        Ok(path)
    }
}

/// What [`ConfigStore::claim_history`] could not do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claimed {
    /// Folders two hosts or more kept versions in before #127.
    pub shared: Vec<SharedHistory>,
    /// Hosts some of whose versions stayed under their stem, and why
    /// (words to show as they are).
    pub left: Vec<(HostId, String)>,
}

/// A folder of versions that several hosts kept between them before #127
/// (their files differ only in the extension, or in case), left as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedHistory {
    pub folder: PathBuf,
    /// The hosts that kept versions there, in order.
    pub hosts: Vec<HostId>,
    /// The host whose folder it still is (a `.yaml` file's), which lists
    /// them; none when it is no host's folder now.
    pub kept_by: Option<HostId>,
    /// How many versions are there.
    pub versions: usize,
}

impl std::fmt::Display for SharedHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hosts: Vec<&str> = self.hosts.iter().map(HostId::as_str).collect();
        write!(
            f,
            "{} holds {} configuration version(s) that {} kept between them before each host had \
             a history of its own, which cannot be told apart: ",
            self.folder.display(),
            self.versions,
            hosts.join(" and ")
        )?;
        match &self.kept_by {
            Some(keeper) => write!(
                f,
                "they stay in {keeper}'s history, the others keep their own from now on"
            ),
            None => write!(
                f,
                "they stay there, in neither host's history, and each keeps its own from now on"
            ),
        }
    }
}

/// The name of a host file's folder in the store (module documentation).
fn folder_name(file: &str) -> String {
    match file.strip_suffix(".yaml") {
        Some(stem) if !stem.is_empty() && !ends_like_a_host_file(stem) => stem.to_string(),
        _ => file.to_string(),
    }
}

/// Whether `name` ends in `.yaml` or `.yml`, in any case.
fn ends_like_a_host_file(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
    })
}

/// A file name without its extension, as every host's folder was named
/// before #127.
fn stem(file: &str) -> String {
    Path::new(file)
        .file_stem()
        .map_or_else(|| file.to_string(), |s| s.to_string_lossy().into_owned())
}

/// The file name of `host`.
fn file_of(host: &HostId) -> &str {
    let path = host.as_str();
    path.rsplit_once('/').map_or(path, |(_, file)| file)
}

/// Whether `name` is a version's file (not a note or a temporary file).
fn is_version_file(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    !name.starts_with('.') && name.ends_with(&format!(".{VERSION_EXTENSION}"))
}

/// Whether the paths name one folder: the same path, or two that exist and
/// are one (names differing in case, where the system ignores it).
fn same_place(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// A version's name for the instant `at`: UTC, with a `Z`.
fn stamp_of(at: DateTime<Utc>) -> String {
    at.format(STAMP_FORMAT).to_string() + "Z"
}

const STAMP_FORMAT: &str = "%Y-%m-%d_%H-%M-%S";

fn version_path(folder: &Path, version: &str) -> PathBuf {
    folder.join(format!("{version}.{VERSION_EXTENSION}"))
}

/// The newest of `ids` (newest first) that is a version name; a stray
/// `notes.txt` in a host's folder is none.
fn newest_version(ids: Vec<String>) -> Option<String> {
    ids.into_iter().find(|id| split_id(id).is_some())
}

/// The versions kept in `folder`, newest first.
fn version_ids(folder: &Path) -> Result<Vec<String>, ConfigError> {
    Ok(version_entries(folder)?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

/// The versions kept in `folder` with the instant each names, newest
/// first: by instant, then by the counter, so that a version named in
/// local time before #163 sorts where its time was, whatever the clock did
/// since. A local time that happened twice (the clock went back) is taken
/// as the one nearer the file's modification time; a name that is no time
/// sorts first-oldest.
fn version_entries(folder: &Path) -> Result<Vec<(String, DateTime<Utc>)>, ConfigError> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(folder)(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error(folder))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(&format!(".{VERSION_EXTENSION}")) else {
            continue;
        };
        if id.starts_with('.') || !entry.path().is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(DateTime::<Utc>::from);
        let at = split_id(id).and_then(|(stamp, _)| stamp_instant(stamp, modified));
        found.push((id.to_string(), at));
    }
    found.sort_by_cached_key(|(id, at)| {
        // At the same instant a UTC name ranks above a local one.
        std::cmp::Reverse((
            *at,
            id.contains('Z'),
            split_id(id).map_or(1, |(_, n)| n),
            id.clone(),
        ))
    });
    Ok(found
        .into_iter()
        .map(|(id, at)| (id, at.unwrap_or(DateTime::<Utc>::MIN_UTC)))
        .collect())
}

/// A version's name split into its time and its counter (1 when none):
/// `None` for a name that is neither.
fn split_id(id: &str) -> Option<(&str, u32)> {
    let is_stamp = |s: &str| {
        let s = s.strip_suffix('Z').unwrap_or(s);
        NaiveDateTime::parse_from_str(s, STAMP_FORMAT).is_ok()
    };
    if is_stamp(id) {
        return Some((id, 1));
    }
    let (stamp, n) = id.rsplit_once('_')?;
    (is_stamp(stamp) && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (stamp, n.parse().unwrap_or(0)))
}

/// The instant a version's time (no counter) names: UTC with a `Z`, else
/// local time (see [`version_entries`] for a repeated local time).
fn stamp_instant(stamp: &str, modified: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    if let Some(utc) = stamp.strip_suffix('Z') {
        return NaiveDateTime::parse_from_str(utc, STAMP_FORMAT)
            .ok()
            .map(|naive| naive.and_utc());
    }
    let naive = NaiveDateTime::parse_from_str(stamp, STAMP_FORMAT).ok()?;
    Some(match chrono::Local.from_local_datetime(&naive) {
        LocalResult::Single(at) => at.with_timezone(&Utc),
        LocalResult::Ambiguous(first, second) => {
            let (first, second) = (first.with_timezone(&Utc), second.with_timezone(&Utc));
            match modified {
                Some(modified) if (modified - second).abs() < (modified - first).abs() => second,
                _ => first,
            }
        }
        // A time the clock skipped: as if it were UTC.
        LocalResult::None => naive.and_utc(),
    })
}

/// The lines of `text` that count when comparing: those `ignored` does not
/// match.
fn significant<'a>(text: &'a str, ignored: Option<&Regex>) -> Vec<&'a str> {
    lines(text)
        .into_iter()
        .filter(|line| ignored.is_none_or(|pattern| !pattern.is_match(line)))
        .collect()
}

/// Tells the temporary files of the saves of this process apart.
static TEMPORARY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Gives the written `temporary` file the first version name from `stamp`
/// (`stamp`, `stamp_2`, ...) that no file has, without ever replacing one
/// (another process may claim names at the same time): a hard link, which
/// fails on a name that exists. Where the file system has no hard links,
/// the name is claimed by creating it (`create_new`) and the text renamed
/// over the claim. The version's id.
fn claim_version(folder: &Path, stamp: &str, temporary: &Path) -> Result<String, ConfigError> {
    for n in 1.. {
        let version = match n {
            1 => stamp.to_string(),
            n => format!("{stamp}_{n}"),
        };
        let path = version_path(folder, &version);
        match fs::hard_link(temporary, &path) {
            Ok(()) => return Ok(version),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {}
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                let copy = folder.join(format!(".{version}.claimed.tmp"));
                let written = fs::copy(temporary, &copy).and_then(|_| fs::rename(&copy, &path));
                if written.is_err() {
                    // The empty claim would be read as the newest version.
                    let _ = fs::remove_file(&copy);
                    let _ = fs::remove_file(&path);
                }
                return written.map(|()| version).map_err(io_error(&path));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(&path)(error)),
        }
    }
    unreachable!("an unused name is found")
}

#[cfg(test)]
mod claiming {
    use super::*;

    /// A version that cannot be written leaves nothing of itself: an empty
    /// file would be read as the host's newest configuration.
    #[test]
    fn a_claim_that_fails_leaves_no_empty_version() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing.tmp");
        claim_version(folder.path(), "2026-01-01_10-00-00Z", &missing).unwrap_err();
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
