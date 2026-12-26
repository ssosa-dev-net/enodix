//! Who ran what (#153): the record of what was sent to devices from this
//! computer, as one list for a day.
//!
//! Three kinds of thing sent are in it:
//!
//! - a **job run**, which the run store keeps already ([`StoredRun`]: its
//!   operator, step, target and each host's times and outcome); the list
//!   reads it from there, so a run is never kept twice;
//! - a **snippet's steps** run on one session ([`crate::steps::StepRuns`]);
//! - a **paste the user confirmed** into one session or several, the
//!   multi-send group's included ([`crate::paste::PasteGate::approve_noted`]).
//! - what a **script in a live session** did (#161): the sessions the user
//!   let it drive, and each send's line count and digest
//!   ([`crate::script_sessions::ScriptSessions`]).
//!
//! One more is not something sent: a **session log that could not be
//! closed** (#363), so that a log cut short is not taken for a whole one.
//!
//! The others are appended here, one JSON line each, to a file per local
//! day under the jobs folder (`.activity/YYYY-MM-DD.jsonl`, beside the
//! runs, so it moves with them and a user deletes the lot together). Only
//! what the app did is written, never the text sent: a snippet's name and
//! how many steps, a paste's line count and a digest of its lines. A line
//! that cannot be read is skipped, so a record cut short by a crash never
//! hides the rest.
//!
//! The same facts also go, when the host's `log_actions` setting is on,
//! into each session's log as a line of its own
//! ([`crate::session::SessionManager::log_note`]), and, whatever that says,
//! into the record of the log folder ([`crate::logging::ActionRecord`],
//! #495), where a change to them shows. The files here have no such record:
//! they are the list to read, not the evidence.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::job::results::{Operator, RunStore, StoredRun};
use crate::job::{HostState, JobStep, JobTarget};
use crate::logging::{ActionKind, ActionRecord, Entry};

/// The folder below the jobs folder that holds the day files.
pub const ACTIVITY_FOLDER: &str = ".activity";

/// What kind of thing was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    /// A job run on several hosts.
    Run,
    /// A snippet's steps on one session.
    Steps,
    /// A paste the user confirmed, into one session or several.
    Paste,
    /// What a script the app ran did with a live session (#161): sessions
    /// the user let it drive, lines it sent.
    Script,
    /// A session log that could not be closed: the disk or share did not
    /// finish writing it in time, or closing it failed (#363). The file
    /// may be missing its end. Or the record of the logs could not be
    /// written for now, or a copy of them made (#154).
    Log,
}

/// One thing that was done, as the day's list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    /// When it started, RFC 3339 in local time.
    pub at: String,
    pub kind: ActivityKind,
    /// Who did it; `None` for a run kept before operators were recorded.
    #[serde(default)]
    pub operator: Option<Operator>,
    /// What it was, in a sentence: "snippet Upgrade, steps 1 to 7", "paste
    /// of 12 lines to 3 sessions", "Config backup of folder Site".
    pub what: String,
    /// The names of the hosts (or sessions) it went to.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// How a run came out, so far: "3 done, 1 failed". Not kept for steps
    /// and pastes (their end is in the session logs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// A digest of the lines sent (SHA-256 in hex): of a paste's lines, of
    /// a snippet's steps as the user confirmed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// For a run: the id of its workspace and of the run itself, to open it
    /// by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// Why the activity cannot be read or kept.
#[derive(Debug, thiserror::Error)]
pub enum ActivityError {
    /// A day that is not `YYYY-MM-DD`.
    #[error("{0:?} is not a day (write it as YYYY-MM-DD)")]
    BadDay(String),
    #[error("{}: {error}", .path.display())]
    Io { path: PathBuf, error: io::Error },
    #[error(transparent)]
    Runs(#[from] crate::job::results::ResultsError),
}

/// Where the activity is kept. Clones share the file they append to.
#[derive(Debug, Clone)]
pub struct ActivityLog {
    folder: PathBuf,
    runs: RunStore,
    app_version: String,
    /// Where what is kept here is recorded too (#495).
    record: ActionRecord,
    /// One writer at a time, so that two lines never mix.
    writing: Arc<Mutex<()>>,
}

impl ActivityLog {
    /// The activity beside `runs`, whose runs it lists.
    pub fn new(runs: RunStore) -> Self {
        Self {
            folder: runs.root().join(ACTIVITY_FOLDER),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            runs,
            record: ActionRecord::default(),
            writing: Arc::default(),
        }
    }

    /// The same, telling `record` too of the steps, pastes and scripts it
    /// keeps (#495).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        self.record = record;
        self
    }

    /// The same, recording the app version `version` with what it keeps
    /// (the core's own by default).
    #[must_use]
    pub fn with_app_version(mut self, version: &str) -> Self {
        self.app_version = version.to_string();
        self
    }

    /// The local day today, `YYYY-MM-DD`.
    pub fn today() -> String {
        chrono::Local::now().format("%Y-%m-%d").to_string()
    }

    /// Keeps that a snippet's steps (`snippet`, `steps` of them) started on
    /// the session named `session`. No digest is kept: the steps' own digest
    /// covers the answers the user typed, which can be secrets, and a plain
    /// hash of them could be guessed offline.
    pub fn steps_started(
        &self,
        snippet: &str,
        steps: usize,
        session: &str,
    ) -> Result<(), ActivityError> {
        self.keep_recorded(
            ActionKind::Steps,
            ActivityEntry {
                at: now(),
                kind: ActivityKind::Steps,
                operator: Some(Operator::here(&self.app_version)),
                what: steps_text(snippet, steps),
                hosts: vec![session.to_string()],
                outcome: None,
                digest: None,
                workspace: None,
                run: None,
            },
        )
    }

    /// Keeps that the paste of `lines` the user confirmed went to the
    /// sessions named `sessions` (one, or several for a group paste of one
    /// text). The entry holds the line count and a digest of the lines: an
    /// HMAC-SHA-256 under a random key made once per install and kept in
    /// the activity folder (`.key`), so that a short or guessable paste (a
    /// password on one line) cannot be confirmed from the file by hashing
    /// guesses. The key sits beside the file, so this keeps the day files
    /// safe to share or back up without it, not from someone who has the
    /// whole folder. Without a key that can be kept, no digest.
    pub fn paste_confirmed(
        &self,
        lines: &[String],
        sessions: &[String],
    ) -> Result<(), ActivityError> {
        let digest = self.keyed_digest(lines);
        let lines = lines.len();
        self.keep_recorded(
            ActionKind::Paste,
            ActivityEntry {
                at: now(),
                kind: ActivityKind::Paste,
                operator: Some(Operator::here(&self.app_version)),
                what: match sessions.len() {
                    0 | 1 => paste_text(lines),
                    n => format!("{} to {n} sessions", paste_text(lines)),
                },
                hosts: sessions.to_vec(),
                outcome: None,
                digest,
                workspace: None,
                run: None,
            },
        )
    }

    /// Keeps that the user let the script `job` drive the sessions named
    /// `sessions` (#161).
    pub fn script_granted(&self, job: &str, sessions: &[String]) -> Result<(), ActivityError> {
        self.keep_recorded(
            ActionKind::ScriptAllowed,
            ActivityEntry {
                at: now(),
                kind: ActivityKind::Script,
                operator: Some(Operator::here(&self.app_version)),
                what: format!("script {job} may drive {}", sessions_text(sessions.len())),
                hosts: sessions.to_vec(),
                outcome: None,
                digest: None,
                workspace: None,
                run: None,
            },
        )
    }

    /// Keeps that the script `job` sent `lines` into the session named
    /// `session` (#161): the line count and a keyed digest of the lines,
    /// as for a paste ([`Self::paste_confirmed`]), never the text.
    pub fn script_sent(
        &self,
        job: &str,
        lines: &[String],
        session: &str,
    ) -> Result<(), ActivityError> {
        let digest = self.keyed_digest(lines);
        self.keep_recorded(
            ActionKind::ScriptSent,
            ActivityEntry {
                at: now(),
                kind: ActivityKind::Script,
                operator: Some(Operator::here(&self.app_version)),
                what: format!(
                    "script {job} sent {}",
                    match lines.len() {
                        1 => "1 line".to_string(),
                        n => format!("{n} lines"),
                    }
                ),
                hosts: vec![session.to_string()],
                outcome: None,
                digest,
                workspace: None,
                run: None,
            },
        )
    }

    /// Keeps that the session log `file` of the session named `session`
    /// could not be closed, for `reason` (#363).
    pub fn log_not_closed(
        &self,
        session: &str,
        file: &Path,
        reason: &str,
    ) -> Result<(), ActivityError> {
        self.keep(&ActivityEntry {
            at: now(),
            kind: ActivityKind::Log,
            operator: Some(Operator::here(&self.app_version)),
            what: format!("session log not closed: {reason}"),
            hosts: vec![session.to_string()],
            outcome: Some(file.display().to_string()),
            digest: None,
            workspace: None,
            run: None,
        })
    }

    /// Keeps that what is logged could not be entered in the record in
    /// `folder`, for `reason` (#154): the logs themselves may be whole.
    pub fn logs_not_recorded(&self, folder: &Path, reason: &str) -> Result<(), ActivityError> {
        self.keep(&ActivityEntry {
            at: now(),
            kind: ActivityKind::Log,
            operator: Some(Operator::here(&self.app_version)),
            what: format!("record of the session logs not written, tried again: {reason}"),
            hosts: Vec::new(),
            outcome: Some(folder.display().to_string()),
            digest: None,
            workspace: None,
            run: None,
        })
    }

    /// Keeps what went wrong with the copies of the session logs that go to
    /// `target`, a folder or a syslog server (#154).
    pub fn logs_not_copied(&self, target: &str, what: &str) -> Result<(), ActivityError> {
        self.keep(&ActivityEntry {
            at: now(),
            kind: ActivityKind::Log,
            operator: Some(Operator::here(&self.app_version)),
            what: format!("copy of the session logs: {what}"),
            hosts: Vec::new(),
            outcome: Some(target.to_owned()),
            digest: None,
            workspace: None,
            run: None,
        })
    }

    /// Everything done on `day` (`YYYY-MM-DD`, local time), newest first:
    /// the job runs of every workspace that started that day, and the
    /// steps and pastes kept for it.
    pub fn day(&self, day: &str) -> Result<Vec<ActivityEntry>, ActivityError> {
        let file = self.day_file(day)?;
        let mut entries: Vec<ActivityEntry> = match fs::read_to_string(&file) {
            Ok(text) => text
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(ActivityError::Io { path: file, error }),
        };
        // The file is kept in the order things happened: reversed, two
        // entries of the same millisecond stay newest first through the
        // stable sort below.
        entries.reverse();
        entries.extend(self.runs.started_on(day).iter().map(run_entry));
        // RFC 3339 in one zone sorts as text; runs and entries of another
        // zone (the clock moved) fall where their text puts them.
        entries.sort_by(|a, b| b.at.cmp(&a.at));
        Ok(entries)
    }

    fn day_file(&self, day: &str) -> Result<PathBuf, ActivityError> {
        if chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err() || day.len() != 10 {
            return Err(ActivityError::BadDay(day.to_string()));
        }
        Ok(self.folder.join(format!("{day}.jsonl")))
    }

    /// Keeps `entry`, and tells the record of it as an `action`, whether or
    /// not it can be kept here.
    fn keep_recorded(&self, action: ActionKind, entry: ActivityEntry) -> Result<(), ActivityError> {
        self.record.keep(|by| Entry::Action {
            action,
            by,
            what: entry.what.clone(),
            sessions: entry.hosts.clone(),
            digest: entry.digest.clone(),
        });
        self.keep(&entry)
    }

    fn keep(&self, entry: &ActivityEntry) -> Result<(), ActivityError> {
        let day = entry.at.get(..10).unwrap_or_default();
        let file = self.day_file(day)?;
        let mut line = serde_json::to_string(entry).expect("an entry is plain data");
        line.push('\n');
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let io_error = |path: &Path| {
            let path = path.to_path_buf();
            move |error| ActivityError::Io { path, error }
        };
        self.make_folder().map_err(io_error(&self.folder))?;
        OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&file)
            .and_then(|mut open| {
                // A last line cut short by a crash must not swallow this one.
                if open.metadata()?.len() > 0 {
                    open.seek(SeekFrom::End(-1))?;
                    let mut last = [0u8];
                    open.read_exact(&mut last)?;
                    if last[0] != b'\n' {
                        line.insert(0, '\n');
                    }
                }
                open.write_all(line.as_bytes())
            })
            .map_err(io_error(&file))
    }

    /// An HMAC-SHA-256 over `lines` under this install's key (see
    /// [`Self::paste_confirmed`]); `None` when there is no key.
    fn keyed_digest(&self, lines: &[String]) -> Option<String> {
        use hmac::{KeyInit, Mac};
        let key = self.key()?;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&key).ok()?;
        for line in lines {
            mac.update(&(line.len() as u64).to_le_bytes());
            mac.update(line.as_bytes());
        }
        Some(
            mac.finalize()
                .into_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }

    /// The install's random key, made on first use. A key that exists is
    /// never replaced: the new one is written beside it and linked into
    /// place, which fails if the key appeared meanwhile; one that reads
    /// back with the wrong length gives no key (and no digest) and is left
    /// as it is.
    fn key(&self) -> Option<Vec<u8>> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.folder.join(".key");
        let existing = |path: &Path| fs::read(path).ok().filter(|key| key.len() == 32);
        match fs::read(&path) {
            Ok(key) => return Some(key).filter(|key| key.len() == 32),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        let mut key = vec![0u8; 32];
        getrandom::fill(&mut key).ok()?;
        self.make_folder().ok()?;
        // A name of its own: another process may be making a key too.
        let mut unique = [0u8; 8];
        getrandom::fill(&mut unique).ok()?;
        let temporary = self.folder.join(format!(
            ".key.{}.{}",
            std::process::id(),
            unique
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&temporary)
            .and_then(|mut open| {
                open.write_all(&key)?;
                // On disk before it is linked as the key.
                open.sync_all()
            })
            .ok()?;
        let linked = fs::hard_link(&temporary, &path);
        let _ = fs::remove_file(&temporary);
        match linked {
            Ok(()) => Some(key),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => existing(&path),
            Err(_) => None,
        }
    }

    /// The folder of the day files; for the user alone on unix (on Windows
    /// the data folder's own permissions apply).
    fn make_folder(&self) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.folder)
    }
}

/// "snippet Upgrade, steps 1 to 7": what a snippet's steps run says of
/// itself, in the session log and the list.
pub fn steps_text(snippet: &str, steps: usize) -> String {
    let name = if snippet.is_empty() {
        "steps".to_string()
    } else {
        format!("snippet {snippet}")
    };
    match steps {
        0 | 1 => format!("{name}, step 1"),
        n => format!("{name}, steps 1 to {n}"),
    }
}

fn sessions_text(sessions: usize) -> String {
    match sessions {
        1 => "1 session".to_string(),
        n => format!("{n} sessions"),
    }
}

/// "paste of 12 lines".
pub fn paste_text(lines: usize) -> String {
    match lines {
        1 => "paste of 1 line".to_string(),
        n => format!("paste of {n} lines"),
    }
}

/// "config backup on folder Site": what a job run is, in the list and in the
/// record.
pub(crate) fn run_text(step: &JobStep, target: &JobTarget) -> String {
    let what = match step {
        JobStep::Snippet { name, .. } => format!("snippet {name}"),
        JobStep::ConfigBackup => "config backup".to_string(),
        JobStep::Script { path } => format!("script {path}"),
        JobStep::Enrich => "fill in from devices".to_string(),
        JobStep::Neighbours => "find neighbours".to_string(),
        JobStep::SendFile { file, .. } => format!("send file {file}"),
        JobStep::FetchFile { path, .. } => format!("fetch file {path}"),
        JobStep::GoneJob { name } => format!("saved job {name}"),
    };
    let target = match target {
        JobTarget::Folder { path } if path.is_empty() => "all hosts".to_string(),
        JobTarget::Folder { path } => format!("folder {path}"),
        JobTarget::Filter { name } => format!("filter {name}"),
        JobTarget::Hosts { ids } => match ids.as_slice() {
            // A saved job that is gone (#532).
            [] => "its own hosts".to_string(),
            [one] => one.to_string(),
            many => format!("{} hosts", many.len()),
        },
    };
    format!("{what} on {target}")
}

fn run_entry(run: &StoredRun) -> ActivityEntry {
    let count =
        |wanted: fn(&HostState) -> bool| run.hosts.iter().filter(|h| wanted(&h.state)).count();
    let mut outcome = Vec::new();
    for (n, word) in [
        (
            count(|s| matches!(s, HostState::Done | HostState::AlreadyThere)),
            "done",
        ),
        (count(|s| matches!(s, HostState::Failed { .. })), "failed"),
        (
            count(|s| matches!(s, HostState::NotTried { .. })),
            "not tried",
        ),
        (count(|s| matches!(s, HostState::Cancelled)), "cancelled"),
    ] {
        if n > 0 {
            outcome.push(format!("{n} {word}"));
        }
    }
    ActivityEntry {
        at: run.started.clone(),
        kind: ActivityKind::Run,
        operator: run.operator.clone(),
        what: run_text(&run.step, &run.target),
        hosts: run.hosts.iter().map(|host| host.name.clone()).collect(),
        outcome: Some(if !run.ended() {
            "not finished".to_string()
        } else if outcome.is_empty() {
            "no host ran".to_string()
        } else {
            outcome.join(", ")
        }),
        digest: None,
        workspace: Some(run.workspace.clone()),
        run: Some(run.id.clone()),
    }
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}
