//! Checking a log folder against its record (#154, [`super::integrity`]):
//! which logs are missing, changed or were added, and where the record
//! itself does not hold together. With them the job runs the record tells of
//! (#495, [`super::runs`]) and the versions in the config history (#617,
//! [`super::versions`]).
//!
//! It only reads, so it can be run on a folder that cannot be written. The
//! folder and its record may have been written by anyone:
//!
//! - what the record names is only looked up among the files found by walking
//!   the folder (links are not followed), never opened as a path;
//! - a file whose hash the record does not know is a finding, whatever its
//!   date or its name says and whatever else is there;
//! - every log of the record is one of these: there with what was written to
//!   it, named among those that cannot be checked, named as deleted, or a
//!   finding. No line makes one vanish ([`super::ledger`]);
//! - with a hash that was kept elsewhere, the lines after it are the ones
//!   anybody can have added. They can explain that a log that was there by
//!   then has another name, has an end, or is gone as the app deleted it,
//!   and the check then names that log as moved, finished or deleted since
//!   ([`SinceKept`]). For that it compares each log as the lines up to the
//!   hash have it with what all lines make of it ([`since`]), so it does not
//!   matter how they do it;
//! - that a folder is one logs are copied to ([`super::copies`]) is for the
//!   caller to say ([`check_copy`]), never for the folder. What such a check
//!   allows is listed.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::integrity::{
    self, day_of_record, hash_file, hex, record_files, Entry, Line, RecordLine, RECORD_FOLDER,
};
use super::ledger::{fold, Ledger, Log, Names, State};
use super::runs::{self, Kept, RunCheck, Runs};
use super::versions::{self, ConfigCheck, Versions};
use super::{QUICK_CONNECT, WORKSPACES};
use crate::configs::ConfigStore;
use crate::job::results::RunStore;

/// After what time the record has what the app just did.
pub(super) const SETTLED_AFTER: Duration = Duration::from_secs(1);

/// What is wrong with a log, or with the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LogFindingKind {
    /// The record itself does not hold together.
    Record,
    /// A log in the record is not in the folder.
    Missing,
    /// A log is not what was written.
    Changed,
    /// A file that is not in the record.
    Added,
    /// It could not be read, so nothing is known.
    Unreadable,
}

/// One thing the check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFinding {
    pub kind: LogFindingKind,
    /// The log, below the log folder, or the record's file; of a job run,
    /// `jobs/`, the workspace's id, the run's and the file; of a version in
    /// the config history, `configs/`, the workspace's id, the host and the
    /// version's file.
    pub file: String,
    /// What is wrong, in a sentence without its full stop.
    pub detail: String,
}

/// The last line of the record: what to keep somewhere else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastEntry {
    /// The record's file it is in.
    pub file: String,
    /// When it was written, as it says.
    pub at: Option<String>,
    /// Its SHA-256.
    pub hash: String,
}

/// A log the record says the app deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedLog {
    /// The name it had, below the log folder.
    pub file: String,
    /// When it was deleted, as the record says.
    pub at: String,
    /// The SHA-256 of what it held; `None` if the record has no end of it.
    pub sha256: Option<String>,
}

/// A log that moved with its host, as the record says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedLog {
    /// The name it had at the kept hash.
    pub from: String,
    /// The name it has, or had when it was deleted.
    pub file: String,
    /// When it got that, as the record says.
    pub at: String,
}

/// What the lines of the record after a hash that was kept elsewhere say.
/// The app may have written them, or anyone who can write the folder: the
/// hash vouches only for the lines before it. So whatever they change of a
/// log that was there by then is here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SinceKept {
    /// Logs that were deleted since, by the names they had when they were:
    /// whatever date the lines give, and whatever has the name now. What they
    /// held is in [`LogCheck::deleted`].
    pub deleted: Vec<String>,
    /// Logs that have another name since.
    pub moved: Vec<MovedLog>,
    /// Logs the record did not know the contents of by then (they were
    /// open, or from before the record) and does now.
    pub finished: Vec<String>,
    /// Logs that by then had been deleted, or that were taken for another one
    /// (one from before the record, for the one that was started at its
    /// name), and that should be there by the lines since: what is at that
    /// name now, nothing up to the kept hash speaks of.
    pub restored: Vec<String>,
    /// Logs that were started since.
    pub started: Vec<String>,
    /// Job runs that were deleted since; what they were is in
    /// [`RunCheck::deleted`].
    pub deleted_runs: Vec<String>,
    /// Job runs that had not ended by then, and of which the record says more
    /// now.
    pub finished_runs: Vec<String>,
    /// Job runs that began since.
    pub started_runs: Vec<String>,
    /// Versions of the config history that were deleted since, by the names in
    /// [`ConfigCheck::deleted`].
    pub deleted_versions: Vec<String>,
    /// Those that went to another folder with their host since.
    pub moved_versions: Vec<MovedLog>,
    /// Those that were kept since.
    pub kept_versions: Vec<String>,
}

/// What [`check_logs`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogCheck {
    pub folder: PathBuf,
    /// It was checked as a folder the app copies logs to ([`check_copy`]).
    pub copy: bool,
    /// Nothing is missing, changed, added or unreadable, the record holds
    /// together, and it has the hash that was given, if one was. A folder
    /// without a record does not pass. Job runs count too, and the versions in
    /// the config history, but for those that are kept somewhere else
    /// ([`RunCheck::elsewhere`], [`ConfigCheck::elsewhere`]).
    pub passed: bool,
    /// The record's files (one per day something was logged) and lines.
    pub days: usize,
    pub entries: usize,
    /// The logs that are as they were written.
    pub unchanged: usize,
    /// What is missing, changed or added, and what is wrong with the
    /// record: the record first, then by file.
    pub findings: Vec<LogFinding>,
    /// Logs the record has no end of: still being written, or the app
    /// stopped before it finished them. Their contents cannot be checked.
    pub unfinished: Vec<String>,
    /// In a copy, the logs the record has no end of: open when it was
    /// copied, or cut short by a crash. Only finished logs are copied.
    pub not_copied: Vec<String>,
    /// In a copy, files that hold what a log does and have a number after its
    /// name (`name (3)`) that the app would not give them by what is there:
    /// somebody named one so, or one below it moved or was taken away.
    pub numbered: Vec<String>,
    /// Every log the record says the app deleted (keep logs for days), in
    /// that order, but for one that is there as it was. One stays listed
    /// whatever its name was used for since: whoever can write the folder
    /// can add such a line for a log they take away.
    pub deleted: Vec<DeletedLog>,
    /// Logs that were there when the record began, as it says (from before
    /// this version, usually). What they held is not known, so they are not
    /// covered; in a copy, they are not there.
    pub earlier: Vec<String>,
    pub last: Option<LastEntry>,
    /// Whether the hash kept elsewhere is one of the record's lines;
    /// `None`: none was given.
    pub kept_found: Option<bool>,
    /// What came after it; `None`: none was given, or it is not there.
    pub since_kept: Option<SinceKept>,
    /// The job runs the record tells of, and what else was sent to devices.
    pub runs: RunCheck,
    /// The versions in the config history the record tells of.
    pub configs: ConfigCheck,
}

/// What this computer keeps beside its logs that a record tells of; `None`:
/// that is only counted.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeptHere<'a> {
    /// The job runs (#495).
    pub runs: Option<&'a RunStore>,
    /// The versions in the config history (#617).
    pub configs: Option<&'a ConfigStore>,
}

/// The record, read through.
struct Record {
    days: usize,
    ledger: Ledger,
    runs: Runs,
    versions: Versions,
    findings: Vec<LogFinding>,
    /// Only the line it begins with was read, and logs that were there.
    beginning: bool,
    last: Option<LastEntry>,
    /// What the lines up to the one with the kept hash say.
    kept: Option<(Ledger, Runs, Versions)>,
    /// Each file of the record, and how many lines there are before its own.
    files: Vec<(String, usize)>,
}

/// A file found in the log folder.
struct Found {
    path: PathBuf,
    size: u64,
    modified: Option<chrono::DateTime<chrono::Local>>,
    /// Its SHA-256, once it was looked at; `None` in it: it cannot be read.
    hash: Option<Option<String>>,
    /// It is told what it is.
    told: bool,
}

impl LogCheck {
    fn finding(&mut self, kind: LogFindingKind, file: &str, detail: String) {
        self.findings.push(LogFinding {
            kind,
            file: file.to_owned(),
            detail,
        });
    }
}

/// Checks the log folder `folder` against its record. `kept` is the hash of
/// a line of the record that was kept elsewhere: it must still be there.
/// Reads every recorded log through, so it can take a while.
///
/// The job runs and the versions in the config history it tells of are only
/// counted; see [`check_logs_and_kept`].
///
/// An error is one that leaves nothing to say: the folder or its record
/// cannot be read at all.
pub fn check_logs(folder: &Path, kept: Option<&str>) -> io::Result<LogCheck> {
    check(folder, kept, false, KeptHere::default())
}

/// [`check_logs`], or [`check_copy`] for a `copy`, that also checks the job
/// runs and the versions in the config history the record tells of against what
/// is kept `here`.
pub fn check_logs_and_kept(
    folder: &Path,
    kept: Option<&str>,
    copy: bool,
    here: KeptHere,
) -> io::Result<LogCheck> {
    check(folder, kept, copy, here)
}

/// [`check_logs`] for a folder the app copies logs to
/// ([`super::LogCopies`]). Only finished logs are there: the others are
/// listed as not copied. Those the app deleted by age stay there, beside
/// later ones of the same name (`name (2)` and so on).
pub fn check_copy(folder: &Path, kept: Option<&str>) -> io::Result<LogCheck> {
    check(folder, kept, true, KeptHere::default())
}

fn check(folder: &Path, kept: Option<&str>, copy: bool, here: KeptHere) -> io::Result<LogCheck> {
    let (check, gone) = check_once(folder, kept, copy, here)?;
    if gone {
        std::thread::sleep(SETTLED_AFTER);
        return Ok(check_once(folder, kept, copy, here)?.0);
    }
    Ok(check)
}

/// Also whether a file went while the folder was looked at: the app deletes
/// and moves logs whenever it wants.
fn check_once(
    folder: &Path,
    kept: Option<&str>,
    copy: bool,
    here: KeptHere,
) -> io::Result<(LogCheck, bool)> {
    if !fs::metadata(folder)?.is_dir() {
        return Err(io::Error::other("it is not a folder"));
    }
    let kept = kept.map(|kept| kept.trim().to_ascii_lowercase());
    // The files first: one started meanwhile is then in neither.
    let (mut files, mut problems) = walk(folder);
    let mut kept_runs = here.runs.map(Kept::in_store);
    let mut record = read_record(folder, kept.as_deref())?;
    let a_run_is_away = |record: &Record| {
        let away = |kept| runs::some_away(&record.runs, kept);
        kept_runs.as_ref().is_some_and(away)
    };
    if names_differ(&files, &record.ledger, copy) || a_run_is_away(&record) {
        // Sessions may be logging right now: a file made since the walk, or
        // one whose entry was not written yet. Looked at once more.
        std::thread::sleep(SETTLED_AFTER);
        record = read_record(folder, kept.as_deref())?;
        (files, problems) = walk(folder);
        kept_runs = here.runs.map(Kept::in_store);
        let again = read_record(folder, kept.as_deref())?;
        if again.ledger.lines > record.ledger.lines {
            record = again;
        }
    }
    let mut findings = std::mem::take(&mut record.findings);
    findings.append(&mut problems);
    let kept_found = kept.map(|_| record.kept.is_some());
    let since_kept = record
        .kept
        .as_ref()
        .map(|(then, runs_then, versions_then)| {
            let runs = runs::since(runs_then, &record.runs);
            let versions = versions::since(versions_then, &record.versions);
            SinceKept {
                deleted_runs: runs.deleted,
                finished_runs: runs.finished,
                started_runs: runs.started,
                deleted_versions: versions.deleted,
                moved_versions: versions.moved,
                kept_versions: versions.kept,
                ..since(then, &record.ledger)
            }
        });
    let later = || {
        // The line of a deletion comes a moment after it.
        std::thread::sleep(SETTLED_AFTER);
        read_record(folder, None).ok()
    };
    let runs_later = || Some(later()?.runs);
    let versions_later = || Some(later()?.versions);
    let (runs, run_gone) =
        runs::compare(&record.runs, kept_runs.as_ref(), &runs_later, &mut findings);
    let configs = versions::compare(
        &record.versions,
        here.configs,
        &versions_later,
        &mut findings,
    );
    let mut check = LogCheck {
        folder: folder.to_path_buf(),
        copy,
        passed: false,
        days: record.days,
        entries: record.ledger.lines,
        unchanged: 0,
        findings,
        unfinished: Vec::new(),
        not_copied: Vec::new(),
        numbered: Vec::new(),
        deleted: Vec::new(),
        earlier: Vec::new(),
        last: record.last,
        kept_found,
        since_kept,
        runs,
        configs,
    };
    compare(&record.ledger, &mut files, &mut check);
    if copy {
        check.numbered = numbered(&files, &record.ledger);
    }
    let gone = run_gone
        || files
            .iter()
            .any(|(_, file)| file.hash == Some(None) && fs::symlink_metadata(&file.path).is_err());
    check.unfinished.sort();
    check.not_copied.sort();
    check.earlier.sort();
    // The record's own first, each in the order it is read.
    check.findings.sort_by(|a, b| {
        let own = |finding: &LogFinding| finding.kind != LogFindingKind::Record;
        own(a).cmp(&own(b)).then_with(|| {
            if own(a) {
                a.file.cmp(&b.file)
            } else {
                std::cmp::Ordering::Equal
            }
        })
    });
    check.passed = check.days > 0 && check.findings.is_empty() && check.kept_found != Some(false);
    Ok((check, gone))
}

/// Compares the logs of the record with the files, each of which is one log
/// at most.
fn compare(ledger: &Ledger, files: &mut Names<Found>, check: &mut LogCheck) {
    // Those that hold what was written to them, whatever else has their
    // name.
    let mut others: Vec<&Log> = Vec::new();
    for log in ledger.living() {
        match &log.state {
            // Copying two logs of one name that hold the same can make one file.
            State::Finished { sha256, .. }
                if holds(files, ledger, log.name(), sha256, check.copy, check) =>
            {
                check.unchanged += 1;
            }
            _ => others.push(log),
        }
    }
    let deleted = compare_deleted(ledger, files, check);
    // Of the others, the last that came to a name has the file there.
    others.sort_by_key(|log| std::cmp::Reverse(log.came));
    for log in others {
        let places = places(files, ledger, log.name(), check.copy);
        let free = places
            .iter()
            .find(|place| !files.get(place).is_some_and(|file| file.told));
        match (&log.state, free) {
            // Only finished logs are copied.
            (State::Started, _) if check.copy => check.not_copied.push(log.name().to_owned()),
            (State::Earlier, _) if check.copy => check.earlier.push(log.name().to_owned()),
            (state, Some(place)) => {
                let file = files.get_mut(place).expect("it is a place");
                file.told = true;
                match state {
                    State::Started => check.unfinished.push(place.clone()),
                    State::Earlier => check.earlier.push(place.clone()),
                    // Told already.
                    State::Finished { .. } if file.hash == Some(None) => {}
                    State::Finished { size, .. } => {
                        let at = &log.at;
                        let mut detail = format!("not what was written when it was finished, {at}");
                        if file.size != *size {
                            detail.push_str(&format!(": {} bytes instead of {size}", file.size));
                        }
                        check.finding(LogFindingKind::Changed, place, detail);
                    }
                }
            }
            (state, None) => {
                let (at, mut name) = (&log.at, log.name());
                let detail = if places.is_empty() {
                    format!("in the record of {at}, but not in the folder")
                } else {
                    // Not where somebody says it went, onto another.
                    if let (true, [.., before, _]) = (log.crowded, &log.names[..]) {
                        name = &before.name;
                    }
                    let log = match state {
                        State::Finished { .. } => format!("the log finished {at}"),
                        State::Started => format!("the log started {at}"),
                        State::Earlier => "a log from before the record".to_owned(),
                    };
                    format!("{log} is gone: another one has its place")
                };
                check.finding(LogFindingKind::Missing, name, detail);
            }
        }
    }
    for (name, file) in files.iter() {
        if file.told || file.hash == Some(None) {
            continue;
        }
        let log = if check.copy {
            copied_as(ledger, name)
        } else {
            name
        };
        let living = ledger.named(log);
        let gone = deleted.key(log).and_then(|key| deleted.get(&key));
        let (kind, detail) = if living.iter().any(|log| ledger.logs[*log].is_finished()) {
            let detail = "not what was written to any log of that name";
            (LogFindingKind::Changed, detail.to_owned())
        } else if !living.is_empty() {
            let detail =
                "the record does not say what it held, so it was never copied, but it is there";
            (LogFindingKind::Added, detail.to_owned())
        } else if let Some(DeletedLog { at, sha256, .. }) = gone {
            match sha256 {
                Some(_) => (
                    LogFindingKind::Changed,
                    format!("the app deleted it on {at}, and what is there now is not what it had written"),
                ),
                None => (
                    LogFindingKind::Added,
                    format!("the app deleted it on {at}, but it is there"),
                ),
            }
        } else {
            // Whatever its date: anyone can set that.
            let detail = match file.modified {
                Some(at) => format!(
                    "not in the record; last written {}, as its date says",
                    at.format("%Y-%m-%d %H:%M:%S")
                ),
                None => "not in the record".to_owned(),
            };
            (LogFindingKind::Added, detail)
        };
        check.finding(kind, name, detail);
    }
}

/// Lists the logs the app deleted, but for those that are there as they
/// were: a copy keeps them, or someone put one back. The last of each name
/// is returned.
fn compare_deleted(
    ledger: &Ledger,
    files: &mut Names<Found>,
    check: &mut LogCheck,
) -> Names<DeletedLog> {
    let mut last = files.none();
    for deleted in ledger.deleted.iter().rev() {
        let sha256 = deleted.log.and_then(|log| match &ledger.logs[log].state {
            State::Finished { sha256, .. } => Some(sha256.clone()),
            State::Started | State::Earlier => None,
        });
        // In the log folder, another log can have the name by now.
        let its_own = check.copy || ledger.named(&deleted.file).is_empty();
        let log = DeletedLog {
            file: deleted.file.clone(),
            at: deleted.at.clone(),
            sha256,
        };
        if last.key(&log.file).is_none() {
            last.insert(log.file.clone(), log.clone());
        }
        match &log.sha256 {
            Some(sha256) if its_own && holds(files, ledger, &log.file, sha256, false, check) => {
                check.unchanged += 1;
            }
            _ => check.deleted.push(log),
        }
    }
    check.deleted.reverse();
    last
}

/// Whether a file where the log `name` can be holds what has the hash
/// `sha256`; it is told then. `again`: also one that was told.
fn holds(
    files: &mut Names<Found>,
    ledger: &Ledger,
    name: &str,
    sha256: &str,
    again: bool,
    check: &mut LogCheck,
) -> bool {
    for place in places(files, ledger, name, check.copy) {
        let file = files.get_mut(&place).expect("it is a place");
        if file.told && !again {
            continue;
        }
        if file.hash.is_none() {
            file.hash = Some(match hash_file(&file.path) {
                Ok((_, now)) => Some(now),
                Err(error) => {
                    check.finding(LogFindingKind::Unreadable, &place, error.to_string());
                    None
                }
            });
        }
        if file.hash.as_ref().and_then(Option::as_deref) == Some(sha256) {
            file.told = true;
            return true;
        }
    }
    false
}

/// The files the log `name` can be: the one of that name and, in a copy,
/// those beside it that were copied while it was taken.
fn places(files: &Names<Found>, ledger: &Ledger, name: &str, copy: bool) -> Vec<String> {
    let mut places: Vec<String> = files.key(name).into_iter().collect();
    if copy {
        let beside = files.starting(&format!("{name} ("));
        let its_own = |place: &String| fold(copied_as(ledger, place)) == fold(name);
        places.extend(beside.into_iter().filter(its_own));
    }
    places
}

/// The name of the log that the file `file` of a copy is: without the number
/// it got (`name (2)` and so on), unless the record knows it by that.
fn copied_as<'a>(ledger: &Ledger, file: &'a str) -> &'a str {
    number_of(ledger, file).map_or(file, |(name, _)| name)
}

/// That name and the number, if it got one.
fn number_of<'a>(ledger: &Ledger, file: &'a str) -> Option<(&'a str, &'a str)> {
    let numbered = file.strip_suffix(')')?.rsplit_once(" (");
    numbered.filter(|(_, n)| {
        !n.is_empty()
            && n.bytes().all(|byte| byte.is_ascii_digit())
            && ledger.named(file).is_empty()
    })
}

/// [`LogCheck::numbered`]: the app gives the first number that is free, from
/// `name (2)` on, so there is a file for each below that.
fn numbered(files: &Names<Found>, ledger: &Ledger) -> Vec<String> {
    let told = files.iter().filter(|(_, file)| file.told);
    let is_not_the_apps = |file: &&String| {
        let Some((name, n)) = number_of(ledger, file) else {
            return false;
        };
        let given = n.parse::<usize>().ok().filter(|given| *given > 1);
        let Some(given) = given.filter(|_| !n.starts_with('0')) else {
            return true;
        };
        let below = places(files, ledger, name, true);
        let below = below.iter().filter(|place| match number_of(ledger, place) {
            Some((_, n)) => n.parse::<usize>().is_ok_and(|n| n > 1 && n < given),
            None => true,
        });
        below.count() < given - 1
    };
    told.map(|(name, _)| name)
        .filter(is_not_the_apps)
        .cloned()
        .collect()
}

/// Whether a file is in the folder and not in the record, or the other way.
fn names_differ(files: &Names<Found>, ledger: &Ledger, copy: bool) -> bool {
    let deleted: BTreeSet<&str> = ledger.deleted.iter().map(|log| &*log.file).collect();
    let unknown = |name: &str| {
        let log = if copy { copied_as(ledger, name) } else { name };
        ledger.named(log).is_empty() && !deleted.contains(log)
    };
    let away = |log: &Log| {
        (log.is_finished() || !copy) && places(files, ledger, log.name(), copy).is_empty()
    };
    files.iter().any(|(name, _)| unknown(name)) || ledger.living().any(away)
}

/// What became of the logs from `then`, what the record said up to a line, to
/// `now`, what all of it says. Whatever differs for a log that was there then
/// is told.
fn since(then: &Ledger, now: &Ledger) -> SinceKept {
    let mut since = SinceKept::default();
    for (n, log) in now.logs.iter().enumerate() {
        let name = log.names.last().expect("a log has a name");
        let Some(was) = then.logs.get(n) else {
            if !log.taken_up {
                since.started.push(name.name.clone());
            }
            continue;
        };
        if was.name() != name.name {
            since.moved.push(MovedLog {
                from: was.name().to_owned(),
                file: name.name.clone(),
                at: name.at.clone(),
            });
        }
        if was.state != log.state || (log.taken_up && !was.taken_up) {
            since.finished.push(name.name.clone());
        }
        if log.deleted && !was.deleted {
            since.deleted.push(name.name.clone());
        }
        if (was.deleted || was.taken_up) && !(log.deleted || log.taken_up) {
            since.restored.push(name.name.clone());
        }
    }
    since
}

/// The names of the files below the two folders logs go to, as far as they
/// can be looked at.
pub(super) fn names(root: &Path) -> Vec<String> {
    let files = walk(root).0;
    files.iter().map(|(name, _)| name.clone()).collect()
}

/// The files below the two folders logs go to, by the name the record gives
/// them, and what could not be looked at. Links are not followed.
fn walk(root: &Path) -> (Names<Found>, Vec<LogFinding>) {
    let mut found = Names::new(integrity::ignores_case(root));
    let mut problems = Vec::new();
    let folders = [QUICK_CONNECT, WORKSPACES].map(|name| (name.to_owned(), root.join(name)));
    let mut folders = Vec::from(folders);
    // Each folder's own type is known from its parent's listing, but for the
    // first two.
    folders.retain(|(name, path)| match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => true,
        Ok(_) => {
            problems.push(LogFinding {
                kind: LogFindingKind::Unreadable,
                file: name.clone(),
                detail: "a link or a file, not a folder: not looked into".into(),
            });
            false
        }
        Err(_) => false,
    });
    while let Some((folder, path)) = folders.pop() {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                problems.push(LogFinding {
                    kind: LogFindingKind::Unreadable,
                    file: folder,
                    detail: error.to_string(),
                });
                continue;
            }
        };
        for entry in entries.flatten() {
            let name = format!("{folder}/{}", integrity::name_of(&entry.file_name()));
            let path = entry.path();
            // Not the listing's: Windows keeps there the size a file being
            // written had when it was opened.
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => folders.push((name, path)),
                Ok(metadata) if metadata.is_file() && found.get(&name).is_some() => {
                    problems.push(LogFinding {
                        kind: LogFindingKind::Added,
                        file: name,
                        detail: "another file whose name reads the same".into(),
                    });
                }
                Ok(metadata) if metadata.is_file() => {
                    let modified = metadata.modified().ok().map(Into::into);
                    found.insert(
                        name,
                        Found {
                            path,
                            size: metadata.len(),
                            modified,
                            hash: None,
                            told: false,
                        },
                    );
                }
                Ok(_) => problems.push(LogFinding {
                    kind: LogFindingKind::Added,
                    file: name,
                    detail: "a link, which the app never makes: not followed".into(),
                }),
                // Gone since the listing.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => problems.push(LogFinding {
                    kind: LogFindingKind::Unreadable,
                    file: name,
                    detail: error.to_string(),
                }),
            }
        }
    }
    (found, problems)
}

/// Reads the whole record of `root`, checking that each line follows from
/// the one before it. After a break it goes on from the line as it is, so
/// one change is told once.
fn read_record(root: &Path, kept: Option<&str>) -> io::Result<Record> {
    let folder = root.join(RECORD_FOLDER);
    let mut record = Record {
        days: 0,
        ledger: Ledger::new(integrity::ignores_case(root)),
        runs: Runs::default(),
        versions: Versions::default(),
        findings: Vec::new(),
        beginning: false,
        last: None,
        kept: None,
        files: Vec::new(),
    };
    let mut before: Option<(String, Option<String>)> = None;
    for name in record_files(&folder)? {
        if !fs::symlink_metadata(folder.join(&name))?.is_file() {
            record.wrong(&name, "a link or a folder, not a file: not read".into());
            continue;
        }
        record.days += 1;
        record.files.push((name.clone(), record.ledger.lines));
        let last = read_day(&mut record, &folder, &name, before.as_ref(), kept)?;
        before = Some((name, last));
    }
    record.ledger.end();
    if let Some((kept, ..)) = &mut record.kept {
        kept.end();
    }
    let kept = record.kept.as_ref().and_then(|(kept, ..)| kept.too_much());
    if let Some(line) = record.ledger.too_much().or(kept) {
        let files = record.files.iter();
        let day = files.rev().find(|(_, before)| *before < line);
        let (name, before) = day.expect("a line is of a file").clone();
        record.wrong(
            &name,
            format!(
                "line {} moves more logs than can be followed, so what the record says of logs that moved then or later is not known: the app writes no such line",
                line - before
            ),
        );
    }
    Ok(record)
}

/// Reads one day's file into `record`; the hash of its last whole line.
fn read_day(
    record: &mut Record,
    folder: &Path,
    name: &str,
    before: Option<&(String, Option<String>)>,
    kept: Option<&str>,
) -> io::Result<Option<String>> {
    let (mut lines, _) = integrity::whole_lines(folder, name, 0)?;
    let mut last: Option<String> = None;
    let mut number = 0;
    // A line without its end is not read: it is being written now, or was
    // cut short by a crash (the app removes it at its next entry).
    while let Some(line) = integrity::next_line(&mut lines)? {
        number += 1;
        let (hash, line) = match line {
            RecordLine::Line(bytes) => (
                hex(Sha256::digest(&bytes)),
                serde_json::from_slice::<Line>(&bytes).ok(),
            ),
            RecordLine::TooLong { hash, .. } => (hash, None),
        };
        record.last = Some(LastEntry {
            file: name.to_owned(),
            at: line.as_ref().map(|line| line.at.clone()),
            hash: hash.clone(),
        });
        match &line {
            None => record.wrong(
                name,
                format!(
                    "line {number} cannot be read: it was changed, or a newer version wrote it"
                ),
            ),
            Some(line) => {
                record.follows(name, number, line, last.as_deref(), before);
                record.look_at(name, number, line);
            }
        }
        let logs = record.ledger.take(line.as_ref());
        let runs = line.as_ref().map_or(Ok(()), |line| record.runs.take(line));
        if let Some(line) = &line {
            record.versions.take(line);
        }
        for what in [logs, runs].into_iter().filter_map(Result::err) {
            record.wrong(name, format!("line {number} {what}"));
        }
        if kept == Some(hash.as_str()) {
            record.kept = Some((
                record.ledger.clone(),
                record.runs.clone(),
                record.versions.clone(),
            ));
        }
        last = Some(hash);
    }
    if number == 0 && before.is_none() && record.last.is_none() {
        // Made and not written yet: nothing to say.
        record.days -= 1;
    }
    Ok(last)
}

impl Record {
    fn wrong(&mut self, file: &str, detail: String) {
        self.findings.push(LogFinding {
            kind: LogFindingKind::Record,
            file: file.to_owned(),
            detail,
        });
    }

    /// Checks that `line`, the `number`th of the file `name`, follows from
    /// the line before it (`last`), or, for the first, from the file before
    /// it.
    fn follows(
        &mut self,
        name: &str,
        number: usize,
        line: &Line,
        last: Option<&str>,
        before: Option<&(String, Option<String>)>,
    ) {
        let begins = matches!(line.entry, Entry::Begin { .. });
        if number > 1 {
            if begins || line.prev.as_deref() != last {
                self.wrong(
                    name,
                    format!(
                        "line {number} does not follow from the line before it: a line was changed, removed or added there"
                    ),
                );
            }
            return;
        }
        let Entry::Begin { after } = &line.entry else {
            self.wrong(name, "its first lines are missing".into());
            return;
        };
        match (after, before) {
            (None, None) => {}
            (Some(after), None) => {
                // The name is only shown, and only if it is one.
                let after = day_of_record(after).unwrap_or("an earlier day");
                self.wrong(name, format!("the record of {after} is missing"));
            }
            (None, Some((earlier, _))) => self.wrong(
                name,
                format!("it begins a new record, although there is an earlier one ({earlier})"),
            ),
            (Some(after), Some((earlier, last))) => {
                if after != earlier {
                    let after = day_of_record(after).unwrap_or("another day");
                    self.wrong(
                        name,
                        format!(
                            "it follows the record of {after}, but the one before it is {earlier}"
                        ),
                    );
                } else if line.prev != *last {
                    self.wrong(
                        name,
                        format!(
                            "it does not follow from the end of {earlier}: lines were changed, removed or added there"
                        ),
                    );
                }
            }
        }
    }

    /// Looks at what `line`, the `number`th of the file `name`, says of the
    /// record.
    fn look_at(&mut self, name: &str, number: usize, line: &Line) {
        let beginning = std::mem::take(&mut self.beginning);
        match &line.entry {
            Entry::Begin { after } => self.beginning = after.is_none(),
            Entry::Earlier { .. } => {
                self.beginning = beginning;
                if !beginning {
                    self.wrong(
                        name,
                        format!(
                            "line {number} names logs from before the record, which only its beginning does"
                        ),
                    );
                }
            }
            Entry::Lost { entries } => self.wrong(
                name,
                format!(
                    "{entries} entries could not be written ({}), so logs may be told missing or added that are not, and job runs or pastes may not be told of",
                    line.at
                ),
            ),
            _ => {}
        }
    }
}
