//! Job results: every run kept on disk until the user deletes it, or until
//! it is older than the user chose to keep runs ([`by_age`], #510).
//!
//! A [`RunStore`] lives under the app's data area, never in a workspace,
//! and keeps each workspace's runs apart by its id:
//! `<root>/<workspace id>/<run id>/`, the run id being its local start time
//! (`YYYY-MM-DD_HH-MM-SS`, `_2`... when several start in one second). A run
//! folder holds its description, [`RUN_FILE`] (step, target, start and end,
//! each host's state and reason, the skipped hosts), and one plain-text
//! file per host under [`OUTPUT_FOLDER`], at the host's tree path with
//! `.txt` for its extension. [`RunStore::begin`] writes them before the job
//! starts and the [`RunRecorder`] it returns keeps them up to date from the
//! job's events, so a run interrupted by the app closing is still listed
//! (without an end). Nothing is encrypted: device output can hold secrets
//! the device shows.
//!
//! A script run has one output instead of one per host: its `hosts` hold
//! the script alone (id [`super::SCRIPT_OUTPUT`], its output in
//! `output/script.txt`, its exit status), and its `targets` the hosts it
//! ran for.
//!
//! **The record** (#495). A run folder is plain files the user can change, so
//! what a run did is also told, as it happens, to the record of the log
//! folder ([`crate::logging::ActionRecord`], [`RunStore::with_record`]): that
//! it began, each host's end with the hash of its output file, the run's end
//! with the hash of its description, and that it was deleted.
//! [`crate::logging::check_logs`] then names a run that was changed or is
//! missing. A run's description says where its record is ([`RunRecord`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    FetchedFile, FoundNeighbours, HostState, JobEvent, JobPlan, JobRecorded, JobStep, JobTarget,
    ProfileLogin, ScriptRun, SentFile, SCRIPT_OUTPUT,
};
use crate::activity::run_text;
use crate::configs::{GitOutcome, SaveOutcome};
use crate::diff::{diff_lines, DiffLine};
use crate::enrich::{CollectedFacts, ENRICH_TITLE};
use crate::logging::{hex, ActionRecord, By, Chain, Entry, JobHostName, JobResult, KeptFile};
use crate::names::is_plain_name;
use crate::workspace::HostId;

pub mod by_age;
pub(crate) mod deleting;

/// The description file of a run.
pub const RUN_FILE: &str = "run.yaml";
/// In a run's folder while it is being recorded: a file its recorder holds
/// locked (#159), so that a run another process records (the headless
/// binary's, the app's for the binary) counts as running too. Removed when
/// the run ends; one left by a process that was killed is not locked, and
/// the run counts as interrupted.
pub const RUNNING_FILE: &str = ".running.lock";
/// The folder of a run holding the hosts' output.
pub const OUTPUT_FOLDER: &str = "output";
/// How many matching lines a search shows per host (it counts them all).
pub const MAX_FOUND_LINES: usize = 100;
/// How many bytes of hosts one line of the record names: few enough that the
/// line is one message at a syslog server (but over UDP, where a message is
/// smaller).
const HOSTS_A_LINE: usize = 4_000;

/// A kept run, as its description says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRun {
    /// The run's id: its folder's name.
    #[serde(default)]
    pub id: String,
    /// The id of the workspace it ran in.
    pub workspace: String,
    pub target: JobTarget,
    pub step: JobStep,
    /// The saved job it was started from, by the name it had then (#602).
    /// `None` for a run started any other way, or kept before that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_job: Option<String>,
    /// When it started, RFC 3339 in local time.
    pub started: String,
    /// When it ended; `None` while it runs, or if the app closed first.
    #[serde(default)]
    pub ended: Option<String>,
    /// The hosts that ran, in plan order.
    pub hosts: Vec<RunHost>,
    /// The hosts pre-flight skipped.
    #[serde(default)]
    pub skipped: Vec<RunSkipped>,
    /// For a script run: the hosts it ran for (its `hosts` holding the
    /// script's one output).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<RunTarget>,
    /// For filling in from devices, once it ended: what the script
    /// reported for each target (see [`crate::enrich`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<CollectedFacts>,
    /// For sending a file: its name and size, and its hashes once the run
    /// ended (the destination and the overwrite choice are the step's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<SentFile>,
    /// Why it was cancelled, when the user did not cancel it: the app was
    /// closed while it ran ([`super::APP_CLOSED`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    /// Who ran it, on which computer and with which version of the app
    /// (#153). `None` for a run kept before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<Operator>,
    /// The schedule that started it (#329), as the headless binary was
    /// told (`--scheduled`); `None` for a run started any other way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Why a scheduled run did not run at all (#329): nobody can unlock the
    /// vault its logins are in, its plan is no longer the one reviewed, or
    /// it could not be planned or started (its saved job is gone, say:
    /// [`JobStep::GoneJob`]).
    /// Such a run has no hosts and ended when it started
    /// ([`RunStore::keep_not_run`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_run: Option<String>,
    /// Once it ended, what its logins with each credential profile came to
    /// (#488): a schedule whose last run was refused is held by it
    /// ([`RunStore::held_logins`]). Empty for a run kept before that.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<ProfileLogin>,
    /// For a config backup with a git store: what was committed, or why
    /// nothing could be (#532). `None` for a run kept before it was
    /// recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_store: Option<GitOutcome>,
    /// Where the record tells of it (#495). `None` for a run kept before
    /// that, or by a store that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<RunRecord>,
}

/// The folders in a store.
#[derive(Debug, Default)]
pub(crate) struct RunFolders {
    /// By `<workspace id>/<run id>`.
    pub(crate) runs: BTreeMap<String, PathBuf>,
    /// What could not be read, and why, named likewise: the store (`""`), the
    /// runs of a workspace (`<workspace id>`) or a run.
    pub(crate) unreadable: BTreeMap<String, String>,
}

impl RunFolders {
    /// The folders in `folder`, by their names with `before` in front.
    fn below(&mut self, folder: &Path, before: &str) -> Vec<(String, PathBuf)> {
        let entries = fs::read_dir(folder).and_then(Iterator::collect::<Result<Vec<_>, _>>);
        let entries = match entries {
            Ok(entries) => entries,
            // Nothing was kept yet, or all of it is gone.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                let name = before.trim_end_matches('/').to_owned();
                self.unreadable.insert(name, error.to_string());
                return Vec::new();
            }
        };
        let mut folders = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_plain_name(&name) {
                continue;
            }
            let name = format!("{before}{name}");
            let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            match fs::metadata(entry.path()) {
                Ok(there) if there.is_dir() => folders.push((name, entry.path())),
                Ok(_) => {}
                // It went right now.
                Err(error) if error.kind() == io::ErrorKind::NotFound && !is_link => {}
                Err(error) => {
                    self.unreadable.insert(name, error.to_string());
                }
            }
        }
        folders
    }
}

/// Which lines of which record are about a run (#495).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    /// The log folder the record is in. That the run was deleted is told
    /// there too, wherever logs go by then.
    pub log_folder: String,
    /// The run's own id there: two computers that log to one folder can each
    /// have a run of the same workspace that began in the same second.
    pub id: String,
}

/// Who ran something, as the operating system and the app say (#153): what
/// a record of a run, a snippet's steps or a group paste holds so that it
/// can be told apart from another operator's on a shared workspace. In those
/// files it is attribution, not evidence: they can be changed by the user and
/// by any script job (#363). The record of the log folder has it too (#495).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operator {
    /// The operating system account the app runs as, asked of the system
    /// (`DOMAIN\user` on Windows, #363).
    pub user: String,
    /// The computer's name.
    pub computer: String,
    /// The app's version.
    pub app_version: String,
    /// The system did not say who the user is, so `user` is what the
    /// environment said, which whoever starts the app can set (#363).
    /// Written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user_from_environment: bool,
}

impl Operator {
    /// This operating system user on this computer, running the app
    /// `app_version`. Never waits for the system: until it has answered
    /// ([`crate::logging::start_operator_lookup`]), the environment's
    /// answer, marked `user_from_environment`.
    pub fn here(app_version: &str) -> Self {
        let machine = crate::logging::this_machine();
        Self {
            user: machine.user,
            computer: machine.computer,
            app_version: app_version.to_string(),
            user_from_environment: machine.user_from_environment,
        }
    }
}

/// A host a script run ran for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTarget {
    pub id: HostId,
    pub name: String,
    pub address: String,
}

impl StoredRun {
    /// Whether the run got to its end.
    pub fn ended(&self) -> bool {
        self.ended.is_some()
    }

    /// The hosts that were not tried, since another one refused the password
    /// (#488): what "Go on anyway" runs. `None`: every host was tried.
    pub fn not_tried(&self) -> Option<JobTarget> {
        let ids: Vec<HostId> = self
            .hosts
            .iter()
            .filter(|host| matches!(host.state, HostState::NotTried { .. }))
            .map(|host| host.id.clone())
            .collect();
        (!ids.is_empty()).then_some(JobTarget::Hosts { ids })
    }

    /// The host `id` of the run.
    pub fn host(&self, id: &HostId) -> Option<&RunHost> {
        self.hosts.iter().find(|host| &host.id == id)
    }
}

/// A host of a kept run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunHost {
    pub id: HostId,
    pub name: String,
    pub address: String,
    /// Its last state: final once the run has ended.
    pub state: HostState,
    /// Its output file, relative to the run folder, `/`-separated.
    pub file: String,
    /// For a config backup: the version that holds its configuration
    /// (saved by this run, or found unchanged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<SaveOutcome>,
    /// For a search for neighbours: how many it told of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbours: Option<FoundNeighbours>,
    /// For a script: its exit status, once it exited with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
    /// For sending a file: the path the file gets on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// For sending a file: the bytes sent, once it went through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// For fetching a file: what was fetched, where it was saved, with its
    /// size and checksums.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<FetchedFile>,
    /// When the host started (left waiting), RFC 3339 in local time (#153).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// When the host ended, the same way (#153).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// A digest of the lines the host was sent, as pre-flight showed them
    /// (secrets hidden): SHA-256 in hex. For a snippet or config backup
    /// run (#153).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_digest: Option<String>,
    /// What the user has to know of the logins to it and to its jump hosts,
    /// though they worked (#497): [`HostResult::login_warnings`].
    ///
    /// [`HostResult::login_warnings`]: super::HostResult::login_warnings
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_warnings: Vec<String>,
}

/// A host pre-flight skipped, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSkipped {
    pub id: HostId,
    pub name: String,
    pub reason: String,
}

/// The file in the store's root that says the runs were cleaned of secret
/// answers (see [`RunStore::clean_secret_answers_once`]).
const CLEANED_MARKER: &str = ".secret-answers-cleaned";

/// What [`RunStore::clean_secret_answers`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CleanedRuns {
    /// How many runs had answers removed.
    pub runs: usize,
    /// How many answers were removed in all.
    pub answers: usize,
    /// The descriptions that could not be cleaned, with why (left as they
    /// were).
    pub failed: Vec<String>,
    /// The reasons left as they were though they may quote a removed
    /// answer, because it is too short, or inside a longer word, to tell
    /// from ordinary text: "<workspace>/<run>: the failure reason of <host>".
    pub left: Vec<String>,
}

/// A workspace's kept runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunList {
    /// Newest first.
    pub runs: Vec<StoredRun>,
    /// Run folders whose description cannot be read, by id.
    pub damaged: Vec<DamagedRun>,
}

/// A run folder whose description cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DamagedRun {
    pub id: String,
    pub reason: String,
}

/// The hosts of a run whose output holds a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub host: HostId,
    pub name: String,
    /// How many of its lines hold the text.
    pub count: usize,
    /// The first [`MAX_FOUND_LINES`] of them.
    pub lines: Vec<FoundLine>,
}

/// A line that holds the text searched for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FoundLine {
    /// 1-based.
    pub number: usize,
    pub text: String,
}

/// One host's output in a kept run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputRef {
    pub run: String,
    pub host: HostId,
}

/// Why kept results cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ResultsError {
    /// A workspace id that cannot name a folder.
    #[error("job results cannot be kept for the workspace id {0:?}")]
    BadWorkspaceId(String),
    #[error("there is no job run {0}")]
    NoSuchRun(String),
    #[error("the job run {run} has no host {host}")]
    NoSuchHost { run: String, host: HostId },
    #[error("the job run {run} cannot be read: {reason}")]
    Damaged { run: String, reason: String },
    #[error("{0} is not a folder")]
    NotAFolder(PathBuf),
    /// The run is still being kept by its job: cancel it first.
    #[error("the job run {0} is still running: cancel it first")]
    Running(String),
    /// The run is being copied to a folder ([`RunStore::export`]).
    #[error("the job run {0} is still being copied to a folder: delete it once that is done")]
    BeingCopied(String),
    #[error("{}: {error}", .path.display())]
    Io { path: PathBuf, error: io::Error },
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ResultsError + '_ {
    move |error| ResultsError::Io {
        path: path.to_path_buf(),
        error,
    }
}

/// Where job runs are kept. Clones share which runs are being recorded
/// (running), so that those are never deleted or exported half written.
#[derive(Debug, Clone)]
pub struct RunStore {
    root: PathBuf,
    /// The app's version a run is recorded with (#153).
    app_version: String,
    /// The schedule every run begun here names (#329).
    schedule: Option<String>,
    /// Where the runs are recorded (#495).
    record: ActionRecord,
    active: Active,
    copied: Copied,
    listed: Listed,
}

/// The runs being recorded: (workspace id, run id).
type Active = Arc<Mutex<BTreeSet<(String, String)>>>;

/// The runs being copied ([`RunStore::export`]), as [`Active`], and how often
/// each: those are not deleted. One starts being copied, and is deleted, with
/// [`Active`] held. Shared by clones.
type Copied = Arc<Mutex<BTreeMap<(String, String), usize>>>;

/// One copy of a run being made, until this is dropped.
struct Copying {
    copied: Copied,
    run: (String, String),
}

impl Copying {
    fn of(copied: &Copied, run: (String, String)) -> Self {
        *lock(copied).entry(run.clone()).or_default() += 1;
        Self {
            copied: copied.clone(),
            run,
        }
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        let mut copied = lock(&self.copied);
        if let Some(left) = copied.get_mut(&self.run) {
            *left -= 1;
            if *left == 0 {
                copied.remove(&self.run);
            }
        }
    }
}

/// What [`RunStore::list`] last read of each run's description, by its
/// file, with the file's size and time then (#137): a later list reads
/// again only the descriptions whose file changed. Shared by clones.
type Listed = Arc<Mutex<HashMap<PathBuf, (Stamp, StoredRun)>>>;

/// A description file's size and modification time, as listing saw it.
#[derive(Debug, Clone, Copy)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// Whether the file had lain unchanged for [`STAMP_SETTLES`] when it
    /// was looked at. A file written a moment ago can be written again
    /// with the same size and, the clock of a file system being coarse
    /// (milliseconds on Linux, two seconds on FAT), the same time: a
    /// host's state going from `waiting` to `running` did, on Linux. What
    /// was read of such a file is never taken for what it holds now.
    settled: bool,
}

/// How long a description must have lain unchanged before what a list read
/// of it is used again while its size and time stay the same: longer than
/// the coarsest file time in use.
const STAMP_SETTLES: Duration = Duration::from_secs(3);

impl Stamp {
    fn of(metadata: &fs::Metadata) -> Self {
        let modified = metadata.modified().ok();
        Self {
            len: metadata.len(),
            modified,
            // A time ahead of this computer's clock (a server's) never
            // settles: the file is read at every list.
            settled: modified.is_some_and(|modified| {
                SystemTime::now()
                    .duration_since(modified)
                    .is_ok_and(|age| age >= STAMP_SETTLES)
            }),
        }
    }

    /// Whether what was read at this stamp is still what the file holds,
    /// going by the stamp it has `now`.
    fn holds(&self, now: &Stamp) -> bool {
        self.settled && self.len == now.len && self.modified == now.modified
    }
}

fn held(active: &Active) -> MutexGuard<'_, BTreeSet<(String, String)>> {
    lock(active)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RunStore {
    /// A store in `root` (created when the first run is kept).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            schedule: None,
            record: ActionRecord::default(),
            active: Active::default(),
            copied: Copied::default(),
            listed: Listed::default(),
        }
    }

    /// The same store, recording runs as made by the app version
    /// `version` (the core's own version by default).
    #[must_use]
    pub fn with_app_version(mut self, version: &str) -> Self {
        self.app_version = version.to_string();
        self
    }

    /// The same store, recording every run as started by the schedule
    /// `name` (#329): the headless binary's `--scheduled`.
    #[must_use]
    pub fn with_schedule(mut self, name: &str) -> Self {
        self.schedule = Some(name.to_string());
        self
    }

    /// The same store, telling `record` of the runs it keeps and deletes
    /// (#495).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        self.record = record;
        self
    }

    /// The record to tell of a run that begins now, and what the run keeps of
    /// it.
    fn record_now(&self) -> Option<(Chain, RunRecord)> {
        let chain = self.record.now()?;
        let record = RunRecord {
            log_folder: chain.folder().to_string_lossy().into_owned(),
            id: uuid::Uuid::new_v4().simple().to_string(),
        };
        Some((chain, record))
    }

    /// The store's folder, as the record names it.
    pub(crate) fn full_root(&self) -> String {
        std::path::absolute(&self.root)
            .unwrap_or_else(|_| self.root.clone())
            .to_string_lossy()
            .into_owned()
    }

    /// The folders of the runs of every workspace, a link to one too.
    pub(crate) fn folders(&self) -> RunFolders {
        let mut found = RunFolders::default();
        let workspaces = found.below(&self.root, "");
        for (workspace, folder) in workspaces {
            let runs = found.below(&folder, &format!("{workspace}/"));
            found.runs.extend(runs);
        }
        found
    }

    /// The folder of the run `name`, `<workspace id>/<run id>`, if there is
    /// one right now.
    pub(crate) fn folder_now(&self, name: &str) -> Option<PathBuf> {
        let (workspace, run) = name.split_once('/')?;
        let folder = self.root.join(workspace).join(run);
        let is_plain = is_plain_name(workspace) && is_plain_name(run);
        (is_plain && folder.is_dir() && !deleting::is_deleted(&folder)).then_some(folder)
    }

    /// Keeps a run that did not run at all (#329), for `reason`: a
    /// scheduled run whose logins nobody can unlock, or whose plan is no
    /// longer the one reviewed. It is listed like any other run, ended when
    /// it started, with no hosts, the step (without secret-looking
    /// answers) and the target it would have run, the name of the saved job
    /// it is of (`saved_job`), and `reason` as its [`StoredRun::not_run`]. Its
    /// id.
    pub fn keep_not_run(
        &self,
        workspace: &str,
        target: &JobTarget,
        step: &JobStep,
        saved_job: Option<&str>,
        reason: &str,
    ) -> Result<String, ResultsError> {
        let parent = self.workspace_folder(workspace)?;
        crate::private::make_folders(&parent).map_err(io_error(&parent))?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let (id, folder) = create_unused(&parent, &stamp).map_err(io_error(&parent))?;
        let at = now();
        let recorded = self.record_now();
        let run = StoredRun {
            id: id.clone(),
            workspace: workspace.to_string(),
            target: target.clone(),
            step: crate::workspace::without_secret_answers(step),
            saved_job: saved_job.map(str::to_string),
            started: at.clone(),
            ended: Some(at),
            hosts: Vec::new(),
            skipped: Vec::new(),
            targets: Vec::new(),
            facts: None,
            file: None,
            cancel_reason: None,
            operator: Some(Operator::here(&self.app_version)),
            schedule: self.schedule.clone(),
            not_run: Some(reason.to_string()),
            logins: Vec::new(),
            git_store: None,
            record: recorded.as_ref().map(|(_, record)| record.clone()),
        };
        let description = write_description(&folder, &run).inspect_err(|_| {
            let _ = fs::remove_dir_all(&folder);
        })?;
        if let Some((chain, record)) = recorded {
            chain.keep([Entry::JobNotRun {
                id: record.id,
                run: name_of(&run),
                by: by(&run, &chain),
                folder: self.full_root(),
                what: run_text(&run.step, &run.target),
                schedule: run.schedule,
                description,
            }]);
        }
        Ok(id)
    }

    /// The runs of `workspace` still being recorded (their jobs run), in
    /// this process or another one (#159).
    pub fn running(&self, workspace: &str) -> Vec<String> {
        let mut running: Vec<String> = held(&self.active)
            .iter()
            .filter(|(ws, _)| ws == workspace)
            .map(|(_, run)| run.clone())
            .collect();
        let Ok(parent) = self.workspace_folder(workspace) else {
            return running;
        };
        for entry in fs::read_dir(&parent).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !running.contains(&name) && recorded_elsewhere(&entry.path()) {
                running.push(name);
            }
        }
        running
    }

    /// A mark that changes when a run of `workspace` comes or goes, and as
    /// one that another process records goes on and ends (#602): for a view
    /// left open, to know that its list is out of date without reading the
    /// runs. What this process records does not count, as its events tell of
    /// it. Take it before [`Self::list`], so that nothing falls between.
    pub fn mark(&self, workspace: &str) -> Result<String, ResultsError> {
        let parent = self.workspace_folder(workspace)?;
        let mut folders: Vec<(String, PathBuf)> = match fs::read_dir(&parent) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| {
                    let id = entry.file_name().to_string_lossy().into_owned();
                    (id, entry.path())
                })
                .filter(|(id, _)| is_plain_name(id))
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(io_error(&parent)(error)),
        };
        folders.sort();
        // A run listed with its end is not looked at again.
        let ended: HashSet<PathBuf> = held_listed(&self.listed)
            .iter()
            .filter(|(_, (_, run))| run.ended())
            .map(|(file, _)| file.clone())
            .collect();
        let active: BTreeSet<String> = held(&self.active)
            .iter()
            .filter(|(of, _)| of == workspace)
            .map(|(_, run)| run.clone())
            .collect();
        let mut mark = DefaultHasher::new();
        workspace.hash(&mut mark);
        for (id, folder) in &folders {
            id.hash(&mut mark);
            let file = folder.join(RUN_FILE);
            let known = ended.contains(&file) || active.contains(id);
            // One just made has no description yet, and is listed as damaged.
            (known || file.is_file()).hash(&mut mark);
            if known || !recorded_elsewhere(folder) {
                continue;
            }
            let state = fs::metadata(&file).ok();
            state
                .map(|state| (state.len(), state.modified().ok()))
                .hash(&mut mark);
        }
        Ok(format!("{:016x}", mark.finish()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Starts keeping a run of `plan` (made for `target`) in the workspace
    /// `workspace`: writes its folder, its description and an empty output
    /// file per host. Feed the job's events to the recorder.
    pub fn begin(
        &self,
        workspace: &str,
        target: &JobTarget,
        plan: &JobPlan,
    ) -> Result<RunRecorder, ResultsError> {
        let parent = self.workspace_folder(workspace)?;
        crate::private::make_folders(&parent).map_err(io_error(&parent))?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        // Held until the run is marked active, so that no delete comes
        // between.
        let mut active = held(&self.active);
        // Another run may have started in the same second.
        let (id, folder) = create_unused(&parent, &stamp).map_err(io_error(&parent))?;
        active.insert((workspace.to_string(), id.clone()));
        drop(active);
        // What tells other processes it runs (#159): without it, the run
        // could be deleted under them, so it does not start.
        let running = match hold_running(&folder) {
            Ok(running) => Some(running),
            Err(error) => {
                held(&self.active).remove(&(workspace.to_string(), id.clone()));
                let _ = fs::remove_dir_all(&folder);
                return Err(io_error(&folder.join(RUNNING_FILE))(error));
            }
        };

        let run_host = |id: &HostId, name: &str, address: &str| RunHost {
            id: id.clone(),
            name: name.to_string(),
            address: address.to_string(),
            state: HostState::Waiting,
            file: output_file(id),
            backup: None,
            neighbours: None,
            exit_status: None,
            destination: None,
            bytes: None,
            fetched: None,
            started: None,
            ended: None,
            sent_digest: None,
            login_warnings: Vec::new(),
        };
        let missing = !plan.missing_variables.is_empty();
        let (hosts, targets) = match &plan.step {
            step @ (JobStep::Script { .. } | JobStep::Enrich) => (
                vec![run_host(
                    &HostId::new(SCRIPT_OUTPUT),
                    match step {
                        JobStep::Script { path } => path,
                        _ => ENRICH_TITLE,
                    },
                    "",
                )],
                plan.hosts
                    .iter()
                    .map(|host| RunTarget {
                        id: host.id.clone(),
                        name: host.name.clone(),
                        address: host.address.clone(),
                    })
                    .collect(),
            ),
            _ => (
                plan.hosts
                    .iter()
                    .map(|host| RunHost {
                        destination: host.destination.clone().or_else(|| host.fetch_from.clone()),
                        sent_digest: host.sent_digest(missing),
                        ..run_host(&host.id, &host.name, &host.address)
                    })
                    .collect(),
                Vec::new(),
            ),
        };
        let recorded = self.record_now();
        let run = StoredRun {
            id,
            workspace: workspace.to_string(),
            target: target.clone(),
            // The answers to secret-looking variables are never kept (#94).
            step: crate::workspace::without_secret_answers(&plan.step),
            saved_job: plan.saved_job.clone(),
            started: now(),
            ended: None,
            hosts: with_files_of_their_own(hosts),
            skipped: plan
                .skipped
                .iter()
                .map(|host| RunSkipped {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    reason: host.message.clone(),
                })
                .collect(),
            targets,
            facts: None,
            file: plan.file.as_ref().map(|file| SentFile {
                name: file.name.clone(),
                size: file.size,
                hashes: None,
            }),
            cancel_reason: None,
            operator: Some(Operator::here(&self.app_version)),
            schedule: self.schedule.clone(),
            not_run: None,
            logins: Vec::new(),
            git_store: None,
            record: recorded.as_ref().map(|(_, record)| record.clone()),
        };
        let mut places = HashMap::with_capacity(run.hosts.len());
        for (place, host) in run.hosts.iter().enumerate() {
            places.entry(host.id.clone()).or_insert(place);
        }
        let mut recorder = RunRecorder {
            folder,
            run,
            active: Some(self.active.clone()),
            running,
            reason: None,
            saved: Instant::now(),
            unsaved: false,
            pending: BTreeMap::new(),
            pending_bytes: 0,
            files: BTreeMap::new(),
            chain: None,
            settled: HashSet::new(),
            reached: HashMap::new(),
            places,
        };
        for host in &recorder.run.hosts {
            let path = recorder.folder.join(&host.file);
            if let Some(parent) = path.parent() {
                crate::private::make_folders(parent).map_err(io_error(parent))?;
            }
            crate::private::write(&path, "").map_err(io_error(&path))?;
        }
        recorder.save()?;
        if let Some((chain, record)) = recorded {
            chain.keep(began(
                &recorder.run,
                plan,
                record.id,
                self.full_root(),
                &chain,
            ));
            recorder.chain = Some(chain);
        }
        Ok(recorder)
    }

    /// The runs kept for `workspace`, newest first.
    pub fn list(&self, workspace: &str) -> Result<RunList, ResultsError> {
        let parent = self.workspace_folder(workspace)?;
        let mut list = RunList {
            runs: Vec::new(),
            damaged: Vec::new(),
        };
        let entries = match fs::read_dir(&parent) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(list),
            Err(error) => return Err(io_error(&parent)(error)),
        };
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error(&parent))?;
            let id = entry.file_name().to_string_lossy().into_owned();
            let folder = entry.path();
            // The kind comes with the folder's listing (a symbolic link
            // is followed).
            let is_dir = match entry.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                _ => folder.is_dir(),
            };
            if !id.starts_with('.') && is_dir {
                folders.push((id, folder));
            }
        }
        // Each run's description is read again only if its file changed
        // since the last list (#137), on several threads when there are
        // many.
        let mut known = held_listed(&self.listed);
        let mut seen = HashMap::new();
        for (id, file, read) in look_at_runs(folders, &known) {
            match read {
                Ok((stamp, run)) => {
                    list.runs.push(run.clone());
                    seen.insert(file, (stamp, run));
                }
                // Deleted, by now or but for its folder.
                Err(_)
                    if file
                        .parent()
                        .is_some_and(|f| !f.is_dir() || deleting::is_deleted(f)) => {}
                Err(error) => list.damaged.push(DamagedRun {
                    reason: match error {
                        ResultsError::Damaged { reason, .. } => reason,
                        other => other.to_string(),
                    },
                    id,
                }),
            }
        }
        // This workspace's runs gone since are forgotten; other
        // workspaces' are kept.
        known.retain(|file, _| !file.starts_with(&parent));
        known.extend(seen);
        drop(known);
        list.runs.sort_by(|a, b| {
            let started = |run: &StoredRun| chrono::DateTime::parse_from_rfc3339(&run.started).ok();
            started(b)
                .cmp(&started(a))
                .then_with(|| natural(&b.id).cmp(&natural(&a.id)))
        });
        list.damaged.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(list)
    }

    /// Shows `look` the runs kept for `workspace`, newest first (by their
    /// ids, which are their local start times), until it has seen enough
    /// (`false`) or `most` of them. A run that cannot be read is left out.
    pub(super) fn newest_first(
        &self,
        workspace: &str,
        most: usize,
        look: &mut dyn FnMut(&StoredRun) -> bool,
    ) {
        let Ok(parent) = self.workspace_folder(workspace) else {
            return;
        };
        let mut ids: Vec<String> = fs::read_dir(&parent)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|id| is_plain_name(id))
            .collect();
        ids.sort_by(|a, b| natural(b).cmp(&natural(a)));
        for id in ids.iter().take(most) {
            if let Ok(run) = read_run(&parent.join(id), id) {
                if !look(&run) {
                    return;
                }
            }
        }
    }

    /// The runs of every workspace that started on `day` (`YYYY-MM-DD`,
    /// local time), newest first (#153). Only the folders whose id starts
    /// with the day are read (a run id is its local start time); a
    /// workspace or run that cannot be read is left out, so one damaged
    /// folder never hides the day.
    pub fn started_on(&self, day: &str) -> Vec<StoredRun> {
        let Ok(workspaces) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut runs = Vec::new();
        for workspace in workspaces.flatten() {
            let id = workspace.file_name().to_string_lossy().into_owned();
            if !is_plain_name(&id) {
                continue;
            }
            let Ok(entries) = fs::read_dir(workspace.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(day) && entry.path().is_dir() {
                    if let Ok(run) = read_run(&entry.path(), &name) {
                        if run.started.starts_with(day) {
                            runs.push(run);
                        }
                    }
                }
            }
        }
        runs.sort_by(|a, b| b.started.cmp(&a.started));
        runs
    }

    /// The run `run` of `workspace`.
    pub fn run(&self, workspace: &str, run: &str) -> Result<StoredRun, ResultsError> {
        read_run(&self.run_folder(workspace, run)?, run)
    }

    /// One host's output in a run of `workspace`.
    pub fn output(&self, workspace: &str, output: &OutputRef) -> Result<String, ResultsError> {
        let folder = self.run_folder(workspace, &output.run)?;
        let run = read_run(&folder, &output.run)?;
        let host = run
            .host(&output.host)
            .ok_or_else(|| ResultsError::NoSuchHost {
                run: output.run.clone(),
                host: output.host.clone(),
            })?;
        read_output(&folder, &run, host)
    }

    /// The hosts of a run whose output holds `text` (ignoring case), in
    /// run order, with the lines that hold it. Nothing for a blank text.
    pub fn search(
        &self,
        workspace: &str,
        run: &str,
        text: &str,
    ) -> Result<Vec<SearchHit>, ResultsError> {
        let folder = self.run_folder(workspace, run)?;
        let stored = read_run(&folder, run)?;
        let wanted = text.trim().to_lowercase();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        for host in &stored.hosts {
            let output = read_output(&folder, &stored, host)?;
            let mut hit = SearchHit {
                host: host.id.clone(),
                name: host.name.clone(),
                count: 0,
                lines: Vec::new(),
            };
            for (index, line) in crate::diff::lines(&output).into_iter().enumerate() {
                if line.to_lowercase().contains(&wanted) {
                    hit.count += 1;
                    if hit.lines.len() < MAX_FOUND_LINES {
                        hit.lines.push(FoundLine {
                            number: index + 1,
                            text: line.to_string(),
                        });
                    }
                }
            }
            if hit.count > 0 {
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    /// A line diff of two hosts' output: two hosts of one run, or one host
    /// in two runs (`old` first).
    pub fn compare(
        &self,
        workspace: &str,
        old: &OutputRef,
        new: &OutputRef,
    ) -> Result<Vec<DiffLine>, ResultsError> {
        Ok(diff_lines(
            &self.output(workspace, old)?,
            &self.output(workspace, new)?,
        ))
    }

    /// Copies the run `run` (its description and output files) into the
    /// folder `to`, as a folder named after the run (`_2`... if taken);
    /// the copy's path. The run is not deleted meanwhile, and nothing else
    /// waits for the copy: `to` can be on a slow disk (#494).
    pub fn export(&self, workspace: &str, run: &str, to: &Path) -> Result<PathBuf, ResultsError> {
        let folder = self.run_folder(workspace, run)?;
        let _copying = {
            let active = held(&self.active);
            self.refuse_running(&active, workspace, run)?;
            Copying::of(&self.copied, (workspace.to_string(), run.to_string()))
        };
        read_run(&folder, run)?;
        if !to.is_dir() {
            return Err(ResultsError::NotAFolder(to.to_path_buf()));
        }
        let (_, copy) = create_unused(to, run).map_err(io_error(to))?;
        // A run not cleaned yet is not handed out with its secrets.
        let copied = copy_folder(&folder, &copy)
            .and_then(|()| clean_run_file(&copy.join(RUN_FILE)).map_err(io_error(&copy)));
        if let Err(error) = copied {
            let _ = fs::remove_dir_all(&copy);
            return Err(error);
        }
        Ok(copy)
    }

    /// Refuses to delete a run while it is copied; asked with [`Active`]
    /// held.
    fn refuse_copied(&self, workspace: &str, run: &str) -> Result<(), ResultsError> {
        if lock(&self.copied).contains_key(&(workspace.to_string(), run.to_string())) {
            return Err(ResultsError::BeingCopied(run.to_string()));
        }
        Ok(())
    }

    fn refuse_running(
        &self,
        active: &BTreeSet<(String, String)>,
        workspace: &str,
        run: &str,
    ) -> Result<(), ResultsError> {
        if active.contains(&(workspace.to_string(), run.to_string()))
            || self
                .workspace_folder(workspace)
                .is_ok_and(|parent| recorded_elsewhere(&parent.join(run)))
        {
            return Err(ResultsError::Running(run.to_string()));
        }
        Ok(())
    }

    /// Takes the answers to secret-looking variables out of every kept run
    /// of every workspace (#94): the one-time clean-up of runs kept before
    /// they were left out. Only `run.yaml` changes, and only the entries
    /// of `step.answers` whose names look like secrets (by
    /// [`crate::import::is_secret_name`]); the output files, every other
    /// field and the order of the file are as they were. A file is
    /// replaced whole (written beside it, then renamed over it), so an
    /// interruption leaves the old file or the new one, and a second call
    /// finds nothing more to do. A run still recording is left alone.
    pub fn clean_secret_answers(&self) -> CleanedRuns {
        let mut cleaned = CleanedRuns::default();
        let Ok(workspaces) = fs::read_dir(&self.root) else {
            return cleaned;
        };
        for workspace in workspaces.flatten() {
            let id = workspace.file_name().to_string_lossy().into_owned();
            if id.starts_with('.') || !workspace.path().is_dir() {
                continue;
            }
            let Ok(runs) = fs::read_dir(workspace.path()) else {
                continue;
            };
            for run in runs.flatten() {
                let name = run.file_name().to_string_lossy().into_owned();
                let file = run.path().join(RUN_FILE);
                if name.starts_with('.')
                    || !file.is_file()
                    || held(&self.active).contains(&(id.clone(), name.clone()))
                    || recorded_elsewhere(&run.path())
                {
                    continue;
                }
                match clean_run_file(&file) {
                    Ok((0, _)) => {}
                    Ok((answers, left)) => {
                        cleaned.runs += 1;
                        cleaned.answers += answers;
                        cleaned
                            .left
                            .extend(left.into_iter().map(|what| format!("{id}/{name}: {what}")));
                    }
                    Err(error) => cleaned.failed.push(format!("{}: {error}", file.display())),
                }
            }
        }
        cleaned
    }

    /// [`Self::clean_secret_answers`], the first time only: `None` when
    /// this store was cleaned before (a marker file in its root says so;
    /// it is written only when no run failed, so the next start tries
    /// again).
    pub fn clean_secret_answers_once(&self) -> Option<CleanedRuns> {
        let marker = self.root.join(CLEANED_MARKER);
        if marker.exists() {
            return None;
        }
        let cleaned = self.clean_secret_answers();
        if cleaned.failed.is_empty() && crate::private::make_folders(&self.root).is_ok() {
            let _ = crate::private::write(
                &marker,
                "answers to secret-looking variables removed (#94)
",
            );
        }
        Some(cleaned)
    }

    /// The folder of `workspace`'s runs.
    fn workspace_folder(&self, workspace: &str) -> Result<PathBuf, ResultsError> {
        if !is_plain_name(workspace) {
            return Err(ResultsError::BadWorkspaceId(workspace.to_string()));
        }
        Ok(self.root.join(workspace))
    }

    /// The folder of an existing run.
    fn run_folder(&self, workspace: &str, run: &str) -> Result<PathBuf, ResultsError> {
        let folder = self.workspace_folder(workspace)?.join(run);
        if !is_plain_name(run) || !folder.join(RUN_FILE).is_file() {
            return Err(ResultsError::NoSuchRun(run.to_string()));
        }
        Ok(folder)
    }
}

/// Keeps a run's files up to date while its job runs. The run counts as
/// running until the job's report is recorded or the recorder is dropped.
#[derive(Debug)]
pub struct RunRecorder {
    folder: PathBuf,
    run: StoredRun,
    /// The store's running runs, until this one has ended.
    active: Option<Active>,
    /// [`RUNNING_FILE`], held locked until this one has ended.
    running: Option<(fs::File, PathBuf)>,
    /// Why it is being cancelled, if not by the user.
    reason: Option<String>,
    /// When the description was last written, and whether it has changed
    /// since: it is written at most every [`SAVE_EVERY`] while the run
    /// goes on.
    saved: Instant,
    unsaved: bool,
    /// Output not written yet, by output file, and how much of it.
    pending: BTreeMap<String, String>,
    pending_bytes: usize,
    /// The output files of the hosts still running, kept open while they
    /// run (at most as many as run at once), and how much each was given.
    files: BTreeMap<String, OutputFile>,
    /// The record the run is told to (#495); one, whatever is chosen while it
    /// runs.
    chain: Option<Chain>,
    /// The hosts that ended with their whole output in their files.
    settled: HashSet<HostId>,
    /// How far the hosts came that did not only wait.
    reached: HashMap<HostId, Reached>,
    /// Where each host is in the run's `hosts`, which keep their order.
    places: HashMap<HostId, usize>,
}

/// How far a host came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reached {
    /// Its session began to be opened.
    Opening,
    /// It was logged in to, and its lines were being sent.
    Sending,
}

impl Reached {
    fn by(state: &HostState) -> Option<Self> {
        match state {
            HostState::Connecting => Some(Self::Opening),
            HostState::Running | HostState::Done | HostState::AlreadyThere => Some(Self::Sending),
            HostState::Waiting
            | HostState::WaitingForPort { .. }
            | HostState::Failed { .. }
            | HostState::NotTried { .. }
            | HostState::Cancelled => None,
        }
    }
}

/// A host's output file while its run is recorded.
#[derive(Debug, Default)]
struct OutputFile {
    /// Open for appending while the host runs.
    open: Option<fs::File>,
    /// The bytes appended to it, and their SHA-256 so far.
    written: usize,
    hash: Sha256,
    /// A write failed: the file is written whole at the end.
    failed: bool,
}

/// How often a running run's files are written at most: its description
/// (the hosts' states) and the output that came meanwhile. Written for
/// every event, a run of 500 hosts spent most of its time on it (#119):
/// 2 000 rewrites of a description that grows with the hosts, and a file
/// opened for every piece of output. A crash loses at most this much of
/// what happened; the end is always written.
pub const SAVE_EVERY: Duration = Duration::from_millis(250);
/// How much output may wait to be written before it is, whatever the
/// time.
pub const PENDING_OUTPUT: usize = 1024 * 1024;

impl Drop for RunRecorder {
    fn drop(&mut self) {
        // The latest states, for a run that will not be recorded further.
        let _ = self.flush();
        self.release();
    }
}

impl RunRecorder {
    /// The run's id.
    pub fn id(&self) -> &str {
        &self.run.id
    }

    /// The run as kept so far.
    pub fn run(&self) -> &StoredRun {
        &self.run
    }

    /// For [`super::JobOptions::recorded`]: that the run was handed in to the
    /// record beside the logs; `None` if this store tells no record.
    pub fn recorded(&self) -> Option<JobRecorded> {
        Some(JobRecorded(self.chain.as_ref()?.handed_in()))
    }

    /// Keeps `reason` as why the run was cancelled, if it ends with a host
    /// cancelled (a job that finished meanwhile keeps none). Written with
    /// the end.
    pub(super) fn cancelled_because(&mut self, reason: &str) {
        self.reason = Some(reason.to_string());
    }

    /// Keeps what `event` says: a host's state in the description, its
    /// output in its file; at the end, every host's final state and whole
    /// output, and when the run ended.
    pub fn record(&mut self, event: &JobEvent) -> Result<(), ResultsError> {
        match event {
            JobEvent::State { host, state } => {
                let mut ended = None;
                if let Some(&place) = self.places.get(host) {
                    let entry = &mut self.run.hosts[place];
                    entry.state = state.clone();
                    let reached = Reached::by(state).max(self.reached.get(host).copied());
                    self.reached
                        .extend(reached.map(|reached| (host.clone(), reached)));
                    self.unsaved = true;
                    if *state != HostState::Waiting && entry.started.is_none() {
                        entry.started = Some(now());
                    }
                    if state.is_final() {
                        entry.ended.get_or_insert_with(now);
                        ended = Some(entry.file.clone());
                    }
                }
                // A host that has ended writes its last output and lets
                // its file go: no more of it comes.
                let written = match ended {
                    Some(file) => {
                        let written = self.write_pending(&file);
                        if let Some(output) = self.files.get_mut(&file) {
                            output.open = None;
                        }
                        self.settle(host);
                        written
                    }
                    None => Ok(()),
                };
                written.and(self.save_now_and_then())
            }
            JobEvent::Backup { host, outcome, .. } => {
                if let Some(&place) = self.places.get(host) {
                    let entry = &mut self.run.hosts[place];
                    entry.backup = Some(outcome.clone());
                    self.unsaved = true;
                }
                self.save_now_and_then()
            }
            JobEvent::Neighbours { host, found } => {
                if let Some(&place) = self.places.get(host) {
                    let entry = &mut self.run.hosts[place];
                    entry.neighbours = Some(found.clone());
                    self.unsaved = true;
                }
                self.save_now_and_then()
            }
            JobEvent::GitStore { outcome } => {
                self.run.git_store = Some(outcome.clone());
                self.unsaved = true;
                self.save_now_and_then()
            }
            // Both are live only.
            JobEvent::Progress { .. } | JobEvent::WaitsFor { .. } => self.save_now_and_then(),
            JobEvent::Output { host, text } => {
                let Some(&place) = self.places.get(host) else {
                    return Ok(());
                };
                let entry = &self.run.hosts[place];
                self.pending_bytes += text.len();
                self.pending
                    .entry(entry.file.clone())
                    .or_default()
                    .push_str(text);
                self.save_now_and_then()
            }
            JobEvent::Finished(report) => {
                // What came in pieces first; a file that missed one is
                // written whole below.
                let pending: Vec<String> = self.pending.keys().cloned().collect();
                for file in pending {
                    let _ = self.write_pending(&file);
                }
                let files = std::mem::take(&mut self.files);
                let mut first_error = None;
                for result in &report.hosts {
                    let Some(&place) = self.places.get(&result.id) else {
                        continue;
                    };
                    let entry = &mut self.run.hosts[place];
                    entry.state = result.state.clone();
                    if entry.state != HostState::Waiting && entry.started.is_none() {
                        entry.started = Some(now());
                    }
                    if entry.state.is_final() {
                        entry.ended.get_or_insert_with(now);
                    }
                    entry.backup.clone_from(&result.backup);
                    entry.exit_status = result.exit_status;
                    entry.bytes = result.bytes;
                    entry.fetched.clone_from(&result.fetched);
                    entry.login_warnings.clone_from(&result.login_warnings);
                    if result.facts.is_some() {
                        self.run.facts.clone_from(&result.facts);
                    }
                    // The record has the hash of what it holds.
                    if self.settled.contains(&result.id) {
                        continue;
                    }
                    let whole = files
                        .get(&entry.file)
                        .is_some_and(|file| !file.failed && file.written == result.output.len())
                        || (result.output.is_empty() && !files.contains_key(&entry.file));
                    let mut kept = true;
                    if !whole {
                        // The whole output again: a piece was not kept.
                        let path = self.folder.join(&entry.file);
                        if let Err(error) = crate::private::write(&path, &result.output) {
                            first_error.get_or_insert(io_error(&path)(error));
                            kept = false;
                        }
                    }
                    let output = kept.then(|| KeptFile {
                        file: entry.file.clone(),
                        size: result.output.len() as u64,
                        sha256: hex(Sha256::digest(&result.output)),
                    });
                    let reached = self.reached.get(&result.id).copied();
                    let reached = reached.max(Reached::by(&result.state));
                    let chain = self.chain.as_ref();
                    tell_ended(chain, &self.run, &self.run.hosts[place], reached, output);
                }
                drop(files);
                if report.file.is_some() {
                    self.run.file.clone_from(&report.file);
                }
                self.run.logins.clone_from(&report.logins);
                if report
                    .hosts
                    .iter()
                    .any(|host| host.state == HostState::Cancelled)
                {
                    self.run.cancel_reason = self.reason.take();
                }
                self.run.ended = Some(now());
                let saved = self.save();
                self.release();
                let (description, saved) = match saved {
                    Ok(description) => (Some(description), Ok(())),
                    Err(error) => (None, Err(error)),
                };
                if let (Some(chain), Some(record)) = (&self.chain, &self.run.record) {
                    chain.keep([ended_as(&self.run, record.id.clone(), description)]);
                }
                match first_error {
                    Some(error) => Err(error),
                    None => saved,
                }
            }
        }
    }

    /// The host `id` has ended: tells the record, with the hash of its output
    /// file. Not yet if a piece of that could not be written, as it is written
    /// whole at the run's end; nor for a script, whose exit status comes with
    /// that.
    fn settle(&mut self, id: &HostId) {
        let Some(&place) = self.places.get(id) else {
            return;
        };
        let host = &self.run.hosts[place];
        let nothing = OutputFile::default();
        let output = self.files.get(&host.file).unwrap_or(&nothing);
        if output.failed || self.run.step.runs_script() || self.settled.contains(id) {
            return;
        }
        let kept = KeptFile {
            file: host.file.clone(),
            size: output.written as u64,
            sha256: hex(output.hash.clone().finalize()),
        };
        self.settled.insert(id.clone());
        let reached = self.reached.get(id).copied();
        tell_ended(self.chain.as_ref(), &self.run, host, reached, Some(kept));
    }

    /// Writes what changed if nothing was written for [`SAVE_EVERY`] (or
    /// [`PENDING_OUTPUT`] bytes of output wait).
    fn save_now_and_then(&mut self) -> Result<(), ResultsError> {
        if self.saved.elapsed() < SAVE_EVERY && self.pending_bytes < PENDING_OUTPUT {
            return Ok(());
        }
        self.flush()
    }

    /// Writes at once what is not written yet: the output that came since,
    /// and the description if a host's state changed. For a caller that
    /// has no event to record for a while.
    pub fn flush(&mut self) -> Result<(), ResultsError> {
        let mut first_error = None;
        let pending: Vec<String> = self.pending.keys().cloned().collect();
        for file in pending {
            if let Err(error) = self.write_pending(&file) {
                first_error.get_or_insert(error);
            }
        }
        self.pending_bytes = 0;
        self.saved = Instant::now();
        if self.unsaved {
            self.save()?;
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Appends the output waiting for `file` to it.
    fn write_pending(&mut self, file: &str) -> Result<(), ResultsError> {
        let Some(text) = self.pending.remove(file) else {
            return Ok(());
        };
        self.pending_bytes = self.pending_bytes.saturating_sub(text.len());
        let path = self.folder.join(file);
        let output = self.files.entry(file.to_string()).or_default();
        let written = match &mut output.open {
            Some(open) => open.write_all(text.as_bytes()),
            None => crate::private::new_file(OpenOptions::new().append(true).create(true))
                .open(&path)
                .and_then(|mut open| {
                    open.write_all(text.as_bytes())?;
                    output.open = Some(open);
                    Ok(())
                }),
        };
        match written {
            Ok(()) => {
                output.written += text.len();
                output.hash.update(&text);
                Ok(())
            }
            Err(error) => {
                output.failed = true;
                output.open = None;
                Err(io_error(&path)(error))
            }
        }
    }

    /// No longer running.
    fn release(&mut self) {
        if let Some(active) = self.active.take() {
            held(&active).remove(&(self.run.workspace.clone(), self.run.id.clone()));
        }
        if let Some((file, path)) = self.running.take() {
            drop(file);
            let _ = fs::remove_file(path);
        }
    }

    /// Writes the description (whole, so that it is never read half
    /// written); what was written.
    fn save(&mut self) -> Result<KeptFile, ResultsError> {
        self.saved = Instant::now();
        self.unsaved = false;
        write_description(&self.folder, &self.run)
    }
}

/// `run` as the record names it.
fn name_of(run: &StoredRun) -> String {
    format!("{}/{}", run.workspace, run.id)
}

/// Who runs `run`, as its description says.
fn by(run: &StoredRun, chain: &Chain) -> By {
    run.operator
        .clone()
        .map_or_else(|| chain.by(), Operator::into)
}

/// What the record is told as `run` of `plan` begins, kept in the store's
/// `folder`: the run and its hosts, as many lines as they take.
fn began(run: &StoredRun, plan: &JobPlan, id: String, folder: String, chain: &Chain) -> Vec<Entry> {
    let mut lines: Vec<Vec<JobHostName>> = vec![Vec::new()];
    let mut bytes = 0;
    for host in &plan.hosts {
        let host = JobHostName {
            id: host.id.to_string(),
            name: host.name.clone(),
            address: host.address.clone(),
        };
        // With the names of the fields.
        let size = host.id.len() + host.name.len() + host.address.len() + 40;
        if bytes > 0 && bytes + size > HOSTS_A_LINE {
            lines.push(Vec::new());
            bytes = 0;
        }
        bytes += size;
        lines.last_mut().expect("there is one").push(host);
    }
    let mut hosts = lines.into_iter();
    let script = plan.script.as_ref().and_then(|script| match &script.run {
        ScriptRun::File(file) => fs::read(file).ok(),
        ScriptRun::Module(_) => None,
    });
    let first = Entry::JobStarted {
        id: id.clone(),
        run: name_of(run),
        by: by(run, chain),
        folder,
        what: run_text(&run.step, &run.target),
        digest: plan.review_digest(),
        schedule: run.schedule.clone(),
        script_sha256: script.map(|script| hex(Sha256::digest(script))),
        count: plan.hosts.len(),
        skipped: plan.skipped.len(),
        hosts: hosts.next().unwrap_or_default(),
    };
    let more = hosts.map(|hosts| Entry::JobHosts {
        id: id.clone(),
        run: name_of(run),
        hosts,
    });
    std::iter::once(first).chain(more).collect()
}

/// Tells the record in `chain`, if there is one, that `host` of `run`
/// came to its last state after it had `reached` something, with its `output`
/// as it is kept.
fn tell_ended(
    chain: Option<&Chain>,
    run: &StoredRun,
    host: &RunHost,
    reached: Option<Reached>,
    output: Option<KeptFile>,
) {
    let (Some(chain), Some(record)) = (chain, &run.record) else {
        return;
    };
    let Some(result) = result_of(&host.state) else {
        return;
    };
    chain.keep([Entry::JobHost {
        id: record.id.clone(),
        run: name_of(run),
        host: host.id.to_string(),
        name: host.name.clone(),
        address: host.address.clone(),
        result,
        started: host.started.clone().filter(|_| reached.is_some()),
        ended: host.ended.clone(),
        // A console's login can still ask for what nobody has.
        sent_digest: (host.sent_digest.clone())
            .filter(|_| reached == Some(Reached::Sending) && result != JobResult::NotTried),
        exit_status: host.exit_status,
        output,
    }]);
}

/// What a host in `state` came to; `None` while it has not ended.
pub(super) fn result_of(state: &HostState) -> Option<JobResult> {
    Some(match state {
        HostState::Done => JobResult::Done,
        HostState::AlreadyThere => JobResult::AlreadyThere,
        HostState::Failed { .. } => JobResult::Failed,
        HostState::NotTried { .. } => JobResult::NotTried,
        HostState::Cancelled => JobResult::Cancelled,
        HostState::Waiting
        | HostState::WaitingForPort { .. }
        | HostState::Connecting
        | HostState::Running => return None,
    })
}

/// What the record is told of the end of `run`, whose `description` is not
/// written any more.
fn ended_as(run: &StoredRun, id: String, description: Option<KeptFile>) -> Entry {
    let count = |wanted: &[JobResult]| {
        let ended = run.hosts.iter().filter_map(|host| result_of(&host.state));
        ended.filter(|result| wanted.contains(result)).count()
    };
    let sent_file = run.file.as_ref().and_then(|file| {
        Some(KeptFile {
            file: file.name.clone(),
            size: file.size,
            sha256: file.hashes.as_ref()?.sha256.clone(),
        })
    });
    Entry::JobEnded {
        id,
        run: name_of(run),
        done: count(&[JobResult::Done, JobResult::AlreadyThere]),
        failed: count(&[JobResult::Failed]),
        not_tried: count(&[JobResult::NotTried]),
        cancelled: count(&[JobResult::Cancelled]),
        sent_file,
        description,
    }
}

/// Writes `run`'s description into its `folder`, whole (a temporary file
/// renamed), so that it is never read half written; what was written.
fn write_description(folder: &Path, run: &StoredRun) -> Result<KeptFile, ResultsError> {
    let text = serde_norway::to_string(run).map_err(|error| ResultsError::Damaged {
        run: run.id.clone(),
        reason: error.to_string(),
    })?;
    let path = folder.join(RUN_FILE);
    let temporary = folder.join(format!(".{RUN_FILE}.tmp"));
    crate::private::write(&temporary, &text)
        .and_then(|()| fs::rename(&temporary, &path))
        .map_err(io_error(&path))?;
    Ok(KeptFile {
        file: RUN_FILE.to_owned(),
        size: text.len() as u64,
        sha256: hex(Sha256::digest(&text)),
    })
}

fn held_listed(listed: &Listed) -> MutexGuard<'_, HashMap<PathBuf, (Stamp, StoredRun)>> {
    listed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many run folders one listing thread looks at at least.
const RUNS_PER_THREAD: usize = 64;

/// What a listing found of one run: its id, its description file, and the
/// run with the file's stamp, or why it cannot be read.
type Looked = (String, PathBuf, Result<(Stamp, StoredRun), ResultsError>);

/// The runs in `folders` (id, folder): each description file looked at,
/// and read only if it is not in `known` with the same stamp; on several
/// threads when there are many. In no particular order.
fn look_at_runs(
    folders: Vec<(String, PathBuf)>,
    known: &HashMap<PathBuf, (Stamp, StoredRun)>,
) -> Vec<Looked> {
    let look = |(id, folder): (String, PathBuf)| -> Looked {
        let file = folder.join(RUN_FILE);
        let found = match fs::metadata(&file) {
            Err(error) => Err(description_error(&file, &id, error)),
            Ok(metadata) => {
                let stamp = Stamp::of(&metadata);
                match known.get(&file) {
                    Some((was, run)) if was.holds(&stamp) => Ok((*was, run.clone())),
                    // Stamped before it is read: a change in between is
                    // read again next time.
                    _ => read_run(&folder, &id).map(|run| (stamp, run)),
                }
            }
        };
        (id, file, found)
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(folders.len() / RUNS_PER_THREAD)
        .max(1);
    if threads == 1 {
        return folders.into_iter().map(look).collect();
    }
    let per_thread = folders.len().div_ceil(threads);
    let mut folders = folders.into_iter();
    let chunks: Vec<Vec<_>> = (0..threads)
        .map(|_| folders.by_ref().take(per_thread).collect())
        .collect();
    let look = &look;
    std::thread::scope(|scope| {
        let looking: Vec<_> = chunks
            .into_iter()
            .map(|chunk| scope.spawn(move || chunk.into_iter().map(look).collect::<Vec<_>>()))
            .collect();
        looking
            .into_iter()
            .flat_map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

/// Why the description `path` of the run `id` cannot be read.
fn description_error(path: &Path, id: &str, error: io::Error) -> ResultsError {
    if error.kind() == io::ErrorKind::NotFound {
        ResultsError::Damaged {
            run: id.to_string(),
            reason: format!("it has no {RUN_FILE}"),
        }
    } else {
        io_error(path)(error)
    }
}

/// The answers shorter than this are not looked for in the text of a
/// failure reason: a one-character answer would match half the text, and a
/// run is a record to read (#94).
const SAFE_ANSWER_LENGTH: usize = 4;

/// `reason` with the `values` hidden where a failure reason quotes the line
/// that got no answer: inside its double quotes, as a whole word. Never
/// anywhere else, so the rest of the text is as it was. The second result
/// says that some value occurs inside the quotes and was left (a short
/// one, or one inside a longer word): the text cannot be told from
/// ordinary text.
fn hide_in_reason(reason: &str, values: &[String]) -> (String, bool) {
    let mut out = String::with_capacity(reason.len());
    let mut left = false;
    let mut chars = reason.char_indices().peekable();
    let mut plain_from = 0;
    while let Some((start, c)) = chars.next() {
        if c != '"' {
            continue;
        }
        // The quoted text ends at the next quote that is not escaped.
        let mut end = None;
        let mut escaped = false;
        for (at, d) in chars.by_ref() {
            match d {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => {
                    end = Some(at);
                    break;
                }
                _ => escaped = false,
            }
        }
        let Some(end) = end else {
            // Never closed: not the app's own text, so nothing is sure.
            left |= values.iter().any(|value| {
                let debug = format!("{value:?}");
                !value.is_empty()
                    && (reason[start..].contains(value.as_str())
                        || reason[start..].contains(&debug[1..debug.len() - 1]))
            });
            break;
        };
        out.push_str(&reason[plain_from..=start]);
        let (hidden, kept) = hide_in_quoted(&reason[start + 1..end], values);
        left |= kept;
        out.push_str(&hidden);
        plain_from = end;
    }
    out.push_str(&reason[plain_from..]);
    (out, left)
}

/// `quoted` (Debug-quoted text) with each of `values`, plain or escaped
/// the way Debug does, hidden as a whole word; and whether one was found
/// and left.
fn hide_in_quoted(quoted: &str, values: &[String]) -> (String, bool) {
    let mut texts: Vec<(String, bool)> = Vec::new();
    for value in values.iter().filter(|v| !v.is_empty()) {
        let debug = format!("{value:?}");
        for text in [value.clone(), debug[1..debug.len() - 1].to_string()] {
            if !texts.iter().any(|(seen, _)| *seen == text) {
                texts.push((text, value.chars().count() >= SAFE_ANSWER_LENGTH));
            }
        }
    }
    // The longest first, so one that holds another is hidden whole.
    texts.sort_by_key(|(text, _)| std::cmp::Reverse(text.len()));
    let mut text = quoted.to_string();
    let mut left = false;
    for (needle, long_enough) in texts {
        let mut hidden = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find(&needle) {
            let before = rest[..at].chars().next_back();
            let after = rest[at + needle.len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let edge_is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let inside = (edge_is_word(needle.chars().next()) && word(before))
                || (edge_is_word(needle.chars().next_back()) && word(after));
            hidden.push_str(&rest[..at]);
            if long_enough && !inside {
                hidden.push_str(super::run::HIDDEN_SECRET);
            } else {
                hidden.push_str(&needle);
                left = true;
            }
            rest = &rest[at + needle.len()..];
        }
        hidden.push_str(rest);
        text = hidden;
    }
    (text, left)
}

/// Removes the secret-looking answers from the step in the description
/// `file`, and hides their values in the failure reasons and the
/// cancellation reason of the same file where they are quoted (see
/// [`hide_in_reason`]); returns how many answers it removed and where it
/// left a reason that may still quote one. A file with none removed is not
/// touched; one with some is replaced whole.
fn clean_run_file(file: &Path) -> io::Result<(usize, Vec<String>)> {
    let text = fs::read_to_string(file)?;
    // Edited as a value, so every other field stays as it is.
    let mut document: serde_norway::Value = serde_norway::from_str(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let Some(answers) = document
        .get_mut("step")
        .filter(|step| step.get("kind").and_then(|kind| kind.as_str()) == Some("snippet"))
        .and_then(|step| step.get_mut("answers"))
        .and_then(|answers| answers.as_mapping_mut())
    else {
        return Ok((0, Vec::new()));
    };
    let secret: Vec<serde_norway::Value> = answers
        .keys()
        .filter(|name| name.as_str().is_some_and(crate::import::is_secret_name))
        .cloned()
        .collect();
    if secret.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut values = Vec::new();
    for name in &secret {
        if let Some(value) = answers.remove(name) {
            if let Some(value) = value.as_str().filter(|v| !v.trim().is_empty()) {
                values.push(value.to_string());
            }
        }
    }
    let mut left = Vec::new();
    let mut hide = |reason: &mut serde_norway::Value, what: String| {
        if let Some(text) = reason.as_str() {
            let (hidden, kept) = hide_in_reason(text, &values);
            if hidden != text {
                *reason = hidden.into();
            }
            if kept {
                left.push(what);
            }
        }
    };
    if let Some(reason) = document.get_mut("cancel_reason") {
        hide(reason, "the reason it was cancelled".to_string());
    }
    if let Some(hosts) = document.get_mut("hosts").and_then(|h| h.as_sequence_mut()) {
        for host in hosts {
            let name = host
                .get("id")
                .and_then(|id| id.as_str())
                .unwrap_or("a host")
                .to_string();
            if let Some(reason) = host.get_mut("state").and_then(|s| s.get_mut("reason")) {
                hide(reason, format!("the failure reason of {name}"));
            }
        }
    }
    let cleaned = serde_norway::to_string(&document)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let beside = file.with_extension("yaml.cleaning");
    {
        let mut out = crate::private::new_file(
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true),
        )
        .open(&beside)?;
        out.write_all(cleaned.as_bytes())?;
        out.sync_all()?;
    }
    fs::rename(&beside, file).inspect_err(|_| {
        let _ = fs::remove_file(&beside);
    })?;
    Ok((secret.len(), left))
}

/// The id the record knows the run in `folder` by, as its description says.
pub(crate) fn record_id(folder: &Path) -> Option<String> {
    Some(read_run(folder, "").ok()?.record?.id)
}

/// The run described in `folder`, called `id`.
fn read_run(folder: &Path, id: &str) -> Result<StoredRun, ResultsError> {
    let path = folder.join(RUN_FILE);
    let text = fs::read_to_string(&path).map_err(|error| description_error(&path, id, error))?;
    let mut run: StoredRun =
        serde_norway::from_str(&text).map_err(|error| ResultsError::Damaged {
            run: id.to_string(),
            reason: error.to_string(),
        })?;
    run.id = id.to_string();
    // A run kept before #94 and not cleaned yet: its secrets stay unread,
    // in the step and in the reasons that quoted them (where that is sure).
    let values = crate::workspace::secret_answer_values(&run.step);
    if !values.is_empty() {
        for host in &mut run.hosts {
            if let HostState::Failed { reason } = &host.state {
                host.state = HostState::Failed {
                    reason: hide_in_reason(reason, &values).0,
                };
            }
        }
        run.cancel_reason = run
            .cancel_reason
            .map(|reason| hide_in_reason(&reason, &values).0);
    }
    run.step = crate::workspace::without_secret_answers(&run.step);
    Ok(run)
}

/// The output of `host` in `run`, kept in `folder`.
fn read_output(folder: &Path, run: &StoredRun, host: &RunHost) -> Result<String, ResultsError> {
    let relative = Path::new(&host.file);
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(ResultsError::Damaged {
            run: run.id.clone(),
            reason: format!("the output file of {} is outside the run", host.id),
        });
    }
    let path = folder.join(relative);
    match fs::read(&path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        // Not written yet, or lost: nothing collected.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(io_error(&path)(error)),
    }
}

/// Where the output of host `id` goes in its run folder:
/// `output/<tree path>/<file stem>.txt`.
fn output_file(id: &HostId) -> String {
    let path = id.as_str();
    let (parents, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = Path::new(file)
        .file_stem()
        .map_or_else(|| file.to_string(), |s| s.to_string_lossy().into_owned());
    let mut out = String::from(OUTPUT_FOLDER);
    for part in parents.split('/').filter(|part| !part.is_empty()) {
        out.push('/');
        out.push_str(part);
    }
    out.push('/');
    out.push_str(&stem);
    out.push_str(".txt");
    out
}

/// `hosts` with an output file each: two hosts whose ids differ only in
/// their extension (`r1.yaml`, `r1.yml`) or in case would share one, so
/// the later gets `<stem>_2.txt` (`_3`...).
fn with_files_of_their_own(mut hosts: Vec<RunHost>) -> Vec<RunHost> {
    let mut taken = BTreeSet::new();
    for host in &mut hosts {
        let base = host
            .file
            .strip_suffix(".txt")
            .unwrap_or(&host.file)
            .to_string();
        let mut file = host.file.clone();
        let mut n = 1;
        while !taken.insert(file.to_lowercase()) {
            n += 1;
            file = format!("{base}_{n}.txt");
        }
        host.file = file;
    }
    hosts
}

/// Creates the folder `<parent>/<base>`, or `<base>_2`, `_3`... if taken;
/// its name and path.
fn create_unused(parent: &Path, base: &str) -> io::Result<(String, PathBuf)> {
    for attempt in 1.. {
        let name = match attempt {
            1 => base.to_string(),
            n => format!("{base}_{n}"),
        };
        let folder = parent.join(&name);
        match crate::private::make_folder(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result.map(|()| (name, folder)),
        }
    }
    unreachable!("an unused name is found")
}

/// A run id's sort key, so that `_10` comes after `_9`.
fn natural(id: &str) -> (&str, u32) {
    match id.rsplit_once('_') {
        Some((stamp, n)) if stamp.len() >= 19 => (stamp, n.parse().unwrap_or(0)),
        _ => (id, 1),
    }
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}

fn copy_folder(from: &Path, to: &Path) -> Result<(), ResultsError> {
    for entry in fs::read_dir(from).map_err(io_error(from))? {
        let entry = entry.map_err(io_error(from))?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let source = entry.path();
        let target = to.join(&name);
        if source.is_dir() {
            fs::create_dir(&target).map_err(io_error(&target))?;
            copy_folder(&source, &target)?;
        } else {
            fs::copy(&source, &target).map_err(io_error(&target))?;
        }
    }
    Ok(())
}

/// For how long a new run's [`RUNNING_FILE`] may be held by another process
/// that looks at it: it does for an instant.
const LOOKED_AT: Duration = Duration::from_secs(2);

/// Creates [`RUNNING_FILE`] in the run `folder` and holds it locked.
fn hold_running(folder: &Path) -> io::Result<(fs::File, PathBuf)> {
    let path = folder.join(RUNNING_FILE);
    let file = crate::private::new_file(OpenOptions::new().write(true).create(true)).open(&path)?;
    // Another process that looks whether it is held ([`recorded_elsewhere`])
    // holds it itself for that moment.
    let end = Instant::now() + LOOKED_AT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok((file, path)),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Whether the run `folder` is being recorded by another recorder than
/// this process's (whose runs [`RunStore`] knows): its [`RUNNING_FILE`] is
/// there and locked.
fn recorded_elsewhere(folder: &Path) -> bool {
    let path = folder.join(RUNNING_FILE);
    let Ok(file) = OpenOptions::new().read(true).open(&path) else {
        return false;
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(_)) => false,
    }
}
