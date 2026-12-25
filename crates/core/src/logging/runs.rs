//! What the record says of job runs (#495), and whether their folders still
//! hold it: the counterpart, for runs, of [`super::ledger`] and of the
//! comparing in [`super::check`].
//!
//! - **A run is known by its id**, which all its lines and its description
//!   hold. Its name (`<workspace id>/<run id>`, the second it began) is not
//!   enough: computers that log to one folder can have a run each of the same
//!   workspace that began in the same second.
//! - **The first line about a thing stands.** A host of a run ends once, and
//!   the run does; a later line that says it again is a finding and changes
//!   nothing. So no line put in after a kept hash can explain a file that is
//!   not what a line before it says; one that says a run was deleted is
//!   listed ([`super::SinceKept`]).
//! - **Runs are where they were kept**, not in the log folder: in the folder
//!   for job results of the computer that ran them. A run is looked for here
//!   if its line names this computer and this folder, or if a run here says
//!   that it is the very one (the folder was moved, the computer renamed).
//!   The others are counted by where they are, never opened.
//! - What a line names is only looked up as a run's folder in the folder for
//!   job results. A run, or those of a workspace, can be behind a link, as the
//!   app shows them too; in a run's folder none is followed.
//! - What the record has no hash of is never called unchanged.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::check::{LogFinding, LogFindingKind};
use super::integrity::{hash_file, By, Entry, KeptFile, Line, WhyDeleted};
use super::ledger::fold;
use crate::job::results::deleting::is_deleted;
use crate::job::results::{RunFolders, RunStore, RUN_FILE};

/// What a finding about a run begins its file with: the folder for job
/// results, as the app calls it.
const JOBS: &str = "jobs";

/// What the check found of the job runs the record tells of (#495).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunCheck {
    /// The folder for job results the runs were looked for in; `None`: none
    /// was given, so none was looked for.
    pub folder: Option<PathBuf>,
    /// The runs that are as they were kept.
    pub unchanged: usize,
    /// Runs the record has no end of: still going, or cut short. Only the
    /// output of the hosts that ended is checked.
    pub unfinished: Vec<String>,
    /// Runs of which a file could not be written as they ended, so the record
    /// has no hash of it. The files it has one of are as they were kept.
    pub not_whole: Vec<String>,
    /// Runs the record says the app deleted, but for one that is there.
    pub deleted: Vec<DeletedRun>,
    /// Runs that are kept somewhere else, and so were not checked.
    pub elsewhere: Vec<RunsElsewhere>,
    /// How many runs are in the folder that this record does not tell of:
    /// from before it told of runs, or recorded in another log folder.
    pub not_recorded: usize,
    /// How many other things it tells of: a snippet's steps, pastes, scripts
    /// in sessions, files changed on devices, backups on login, approvals.
    pub actions: usize,
}

/// A run the record says the app deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedRun {
    /// `<workspace id>/<run id>`.
    pub run: String,
    /// What it was ("config backup on folder Site"); `None` if the record
    /// does not tell of its start.
    pub what: Option<String>,
    /// When it was deleted, and why.
    pub at: String,
    pub why: WhyDeleted,
    /// Its description was no more the one the record tells of by then. For
    /// one deleted by its age, which is read from there, that is a finding.
    pub changed: bool,
}

/// Where runs are that were not checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunsElsewhere {
    /// The computer that ran them, and its folder for job results; both
    /// `None` if the record does not tell of their start.
    pub computer: Option<String>,
    pub folder: Option<String>,
    pub runs: usize,
}

/// The runs, as the lines read so far tell of them.
#[derive(Debug, Clone, Default)]
pub(super) struct Runs {
    all: Vec<Run>,
    ids: HashMap<String, usize>,
    /// Those of each name; it is nearly always one.
    names: HashMap<String, Vec<usize>>,
    actions: usize,
}

/// One run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Run {
    id: String,
    run: String,
    /// Who and what, by the line that starts it.
    began: Option<Began>,
    /// The hosts that ended.
    hosts: BTreeSet<String>,
    /// Its files whose contents are known, below its folder, and when that
    /// was told.
    files: BTreeMap<String, (KeptFile, String)>,
    ended: bool,
    /// A file could not be written whole, so no line says what it holds.
    not_whole: bool,
    deleted: Option<Deleted>,
}

/// That a run was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Deleted {
    at: String,
    why: WhyDeleted,
    after_days: Option<u32>,
    description: Option<KeptFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Began {
    computer: String,
    folder: String,
    what: String,
    at: String,
}

impl Began {
    fn new(by: &By, folder: &str, what: &str, at: &str) -> Self {
        Self {
            computer: by.computer.clone(),
            folder: folder.to_owned(),
            what: what.to_owned(),
            at: at.to_owned(),
        }
    }
}

impl Runs {
    /// Takes the next line of the record; an error is what is wrong with it
    /// ("ends a job run that had ended").
    pub(super) fn take(&mut self, line: &Line) -> Result<(), &'static str> {
        match &line.entry {
            Entry::JobStarted {
                id,
                run,
                by,
                folder,
                what,
                ..
            } => {
                let began = Began::new(by, folder, what, &line.at);
                self.start(id, run, began)?;
            }
            Entry::JobNotRun {
                id,
                run,
                by,
                folder,
                what,
                description,
                ..
            } => {
                let began = Began::new(by, folder, what, &line.at);
                let run = self.start(id, run, began)?;
                run.ended = true;
                run.keep(description, &line.at)?;
            }
            Entry::JobHosts { id, run, .. } => {
                self.of(id, run)?;
            }
            Entry::JobHost {
                id,
                run,
                host,
                output,
                ..
            } => {
                let run = self.of(id, run)?;
                if run.ended {
                    return Err("ends a host of a job run that had ended");
                }
                if !run.hosts.insert(host.clone()) {
                    return Err("ends a host of a job run a second time");
                }
                match output {
                    Some(output) => run.keep(output, &line.at)?,
                    None => run.not_whole = true,
                }
            }
            Entry::JobEnded {
                id,
                run,
                description,
                ..
            } => {
                let run = self.of(id, run)?;
                if std::mem::replace(&mut run.ended, true) {
                    return Err("ends a job run that had ended");
                }
                match description {
                    Some(description) => run.keep(description, &line.at)?,
                    None => run.not_whole = true,
                }
            }
            Entry::RunDeleted {
                id,
                run,
                by,
                why,
                after_days,
                description,
            } => {
                let deleted = Deleted {
                    at: line.at.clone(),
                    why: *why,
                    after_days: *after_days,
                    description: description.clone(),
                };
                let run = match id {
                    // It may be one this record does not tell of.
                    Some(id) => self.of(id, run)?,
                    None => self.unnamed(run, by, &deleted),
                };
                run.deleted.get_or_insert(deleted);
            }
            Entry::Action { .. }
            | Entry::Approval { .. }
            | Entry::LoginBackup { .. }
            | Entry::FileChange { .. } => self.actions += 1,
            _ => {}
        }
        Ok(())
    }

    fn start(&mut self, id: &str, run: &str, began: Began) -> Result<&mut Run, &'static str> {
        if self.ids.contains_key(id) {
            return Err("starts a job run that another line started");
        }
        let run = self.of(id, run)?;
        run.began = Some(began);
        Ok(run)
    }

    /// The run `id`. If no line starts it, that line is lost (the record was
    /// taken away while it ran): it is one of the runs all the same.
    fn of(&mut self, id: &str, run: &str) -> Result<&mut Run, &'static str> {
        let n = match self.ids.get(id) {
            Some(n) => *n,
            None => {
                self.ids.insert(id.to_owned(), self.all.len());
                self.add(id, run)
            }
        };
        let known = &mut self.all[n];
        if known.run != run {
            return Err("gives a job run another name");
        }
        Ok(known)
    }
}

impl Runs {
    fn add(&mut self, id: &str, run: &str) -> usize {
        let n = self.all.len();
        self.names.entry(run.to_owned()).or_default().push(n);
        self.all.push(Run {
            id: id.to_owned(),
            run: run.to_owned(),
            ..Run::default()
        });
        n
    }

    /// The run called `run` that was `deleted` by a line that has no id: its
    /// description could not be read, or it was never recorded. The last one
    /// of that name on the computer of `by` that is not deleted yet, else one
    /// of its own.
    fn unnamed(&mut self, run: &str, by: &By, deleted: &Deleted) -> &mut Run {
        let named = self.names.get(run).into_iter().flatten().rev().copied();
        let mut named = named.filter(|n| {
            let run = &self.all[*n];
            match &run.deleted {
                None => {
                    let began = run.began.as_ref();
                    began.is_some_and(|began| same(&began.computer, &by.computer))
                }
                // Told a second time.
                Some(before) => before == deleted,
            }
        });
        let n = named.next();
        let n = n.unwrap_or_else(|| self.add("", run));
        &mut self.all[n]
    }

    /// Whether the folder `folder`, called as `run` is, is another run's of
    /// that name: the clock was set back, or summer time ended.
    fn is_another(&self, run: &Run, folder: &Path) -> bool {
        if self.names.get(&run.run).is_none_or(|named| named.len() < 2) {
            return false;
        }
        let id = crate::job::results::record_id(folder);
        id.is_some_and(|id| id != run.id && self.ids.contains_key(&id))
    }
}

impl Run {
    /// `file` holds what it says, and nothing writes to it any more.
    fn keep(&mut self, file: &KeptFile, at: &str) -> Result<(), &'static str> {
        if self.files.contains_key(&file.file) {
            return Err("says again what a file of a job run holds");
        }
        self.files
            .insert(file.file.clone(), (file.clone(), at.to_owned()));
        Ok(())
    }

    /// Whether its description was another one when it was `deleted` than the
    /// record tells of.
    fn changed_before(&self, deleted: &Deleted) -> bool {
        let described = self.files.get(RUN_FILE);
        let sha256 = described.map(|(description, _)| &description.sha256);
        match (sha256, &deleted.description) {
            (Some(kept), Some(then)) => *kept != then.sha256,
            _ => false,
        }
    }

    /// What is wrong with how it was `deleted`: by its age, though that is not
    /// what the record says it was. Its age is read from its description, so
    /// who changes that has the app delete the run for them.
    fn wrongly(&self, deleted: &Deleted) -> Option<String> {
        if deleted.why != WhyDeleted::Age {
            return None;
        }
        let at = &deleted.at;
        if self.changed_before(deleted) {
            return Some(format!(
                "the description was changed before the app deleted the run by its age, {at}"
            ));
        }
        let time = |at: &str| chrono::DateTime::parse_from_rfc3339(at).ok();
        let began = &self.began.as_ref()?.at;
        let days = i64::from(deleted.after_days?);
        let age = time(at)?.signed_duration_since(time(began)?);
        (age < chrono::Duration::days(days)).then(|| {
            format!(
                "the app deleted the run as one older than {days} days on {at}, which it was not"
            )
        })
    }

    /// Lists it in `check` as `deleted`, and what is wrong with that.
    fn list_deleted(
        &self,
        deleted: &Deleted,
        check: &mut RunCheck,
        findings: &mut Vec<LogFinding>,
    ) {
        check.deleted.push(DeletedRun {
            run: self.run.clone(),
            what: self.began.as_ref().map(|began| began.what.clone()),
            at: deleted.at.clone(),
            why: deleted.why,
            changed: self.changed_before(deleted),
        });
        if let Some(wrong) = self.wrongly(deleted) {
            findings.push(LogFinding {
                kind: LogFindingKind::Changed,
                file: format!("{JOBS}/{}/{RUN_FILE}", self.run),
                detail: format!("{}: {wrong}", self.told()),
            });
        }
    }

    /// What it is, in words, for a finding.
    fn told(&self) -> String {
        match &self.began {
            Some(began) => format!("the job {}, started {}", began.what, began.at),
            None => "a job whose start is not in the record".to_owned(),
        }
    }
}

/// What the lines after a kept hash say of runs that there were by then, and
/// which they start: see [`super::SinceKept`].
#[derive(Debug, Default)]
pub(super) struct RunsSince {
    pub(super) deleted: Vec<String>,
    pub(super) finished: Vec<String>,
    pub(super) started: Vec<String>,
}

pub(super) fn since(then: &Runs, now: &Runs) -> RunsSince {
    let mut since = RunsSince::default();
    for (n, run) in now.all.iter().enumerate() {
        let name = || run.run.clone();
        match then.all.get(n) {
            None if run.began.is_none() && run.deleted.is_some() => since.deleted.push(name()),
            None => since.started.push(name()),
            Some(was) => {
                if was.files != run.files || was.ended != run.ended {
                    since.finished.push(name());
                }
                if was.deleted.is_none() && run.deleted.is_some() {
                    since.deleted.push(name());
                }
            }
        }
    }
    since
}

/// The runs that are in a store's folder.
pub(super) struct Kept {
    store: RunStore,
    /// This computer, and the folder as a line names it.
    place: (String, String),
    folders: RunFolders,
}

impl Kept {
    pub(super) fn in_store(store: &RunStore) -> Self {
        // The computer's name is the system's once it has said it.
        super::wait_for_operator_lookup(Duration::from_secs(10));
        Self {
            store: store.clone(),
            place: (super::this_machine().computer, store.full_root()),
            folders: store.folders(),
        }
    }

    /// Where `run` of `runs` is, if it is one that is kept here, there or not.
    /// `Err`: it is kept somewhere else.
    fn find(&self, runs: &Runs, run: &Run) -> Result<Option<PathBuf>, ()> {
        let there = self.folders.runs.get(&run.run).cloned();
        // One that began since the folders were looked at.
        let folder = there.filter(|folder| !is_deleted(folder));
        let folder = folder.or_else(|| self.store.folder_now(&run.run));
        let its_own = || {
            let id = crate::job::results::record_id(folder.as_deref()?)?;
            Some(id == run.id)
        };
        let here = match &run.began {
            Some(began) => {
                same(&began.computer, &self.place.0) && same(&began.folder, &self.place.1)
            }
            None => false,
        };
        if here {
            Ok(folder.filter(|folder| !runs.is_another(run, folder)))
        } else if its_own() == Some(true) {
            Ok(folder)
        } else {
            Err(())
        }
    }

    /// What of the folders that `run` is below could not be read, and why.
    fn unreadable(&self, run: &Run) -> Option<(&str, &str)> {
        let workspace = run.run.split_once('/').map(|(workspace, _)| workspace);
        let above = [Some(""), workspace, Some(&run.run)];
        above.into_iter().flatten().find_map(|name| {
            let (name, why) = self.folders.unreadable.get_key_value(name)?;
            Some((&**name, &**why))
        })
    }
}

/// Whether two names of a computer, or of a folder, are one for this system.
pub(crate) fn same(one: &str, other: &str) -> bool {
    one == other || (cfg!(windows) && fold(one) == fold(other))
}

/// Whether a run should be in the folder and is not: the app may be deleting
/// it right now, and tells the record right after.
pub(super) fn some_away(runs: &Runs, kept: &Kept) -> bool {
    runs.all
        .iter()
        .any(|run| run.deleted.is_none() && kept.find(runs, run) == Ok(None))
}

/// Compares the runs of the record with those that are `kept`; what is wrong
/// goes to `findings`. Looking takes a while, and the app may delete runs
/// meanwhile: of those that are not there, `later` reads what the record says by
/// then. Also whether a run went right now, without a line yet.
pub(super) fn compare(
    runs: &Runs,
    kept: Option<&Kept>,
    later: &dyn Fn() -> Option<Runs>,
    findings: &mut Vec<LogFinding>,
) -> (RunCheck, bool) {
    let mut check = RunCheck {
        folder: kept.map(|kept| kept.store.root().to_path_buf()),
        actions: runs.actions,
        ..RunCheck::default()
    };
    let mut elsewhere: BTreeMap<Option<(String, String)>, usize> = BTreeMap::new();
    let mut told = BTreeSet::new();
    let mut unreadable = BTreeMap::new();
    // Each with what is wrong with it, if it went while it was looked at.
    let mut away: Vec<(usize, Option<Vec<LogFinding>>)> = Vec::new();
    for (n, run) in runs.all.iter().enumerate() {
        let found = match kept {
            Some(kept) => kept.find(runs, run),
            None => Err(()),
        };
        // A folder without its description is what a deletion left.
        let is_run = |folder: &Path| folder.join(RUN_FILE).is_file();
        let is_there = matches!(&found, Ok(Some(folder)) if is_run(folder));
        if let (Some(deleted), false) = (&run.deleted, is_there) {
            run.list_deleted(deleted, &mut check, findings);
            continue;
        }
        match found {
            Err(()) => {
                let place = run.began.as_ref();
                let place = place.map(|began| (began.computer.clone(), began.folder.clone()));
                *elsewhere.entry(place).or_default() += 1;
            }
            Ok(None) => {
                if let Some((name, why)) = kept.and_then(|kept| kept.unreadable(run)) {
                    unreadable.insert(name.to_owned(), why.to_owned());
                } else {
                    away.push((n, None));
                }
            }
            Ok(Some(folder)) => {
                let wrong = compare_files(run, &folder);
                if !wrong.is_empty() && (is_deleted(&folder) || !folder.is_dir()) {
                    away.push((n, Some(wrong)));
                    continue;
                }
                told.insert(run.run.as_str());
                if !run.ended {
                    check.unfinished.push(run.run.clone());
                } else if wrong.is_empty() && run.not_whole {
                    check.not_whole.push(run.run.clone());
                } else if wrong.is_empty() {
                    check.unchanged += 1;
                }
                findings.extend(wrong);
            }
        }
    }
    let mut went = false;
    if let (Some(kept), false) = (kept, away.is_empty()) {
        let by_now = later().unwrap_or_default();
        let to_be_told = kept.store.to_be_told();
        for (n, wrong) in away {
            let run = &runs.all[n];
            let same = by_now.all.get(n).filter(|same| same.id == run.id);
            let deleted = same.and_then(|run| run.deleted.as_ref());
            if let Some(deleted) = deleted {
                run.list_deleted(deleted, &mut check, findings);
            } else if let Some(wrong) = wrong {
                went = true;
                findings.extend(wrong);
            } else {
                let why = if to_be_told.contains(&run.run) {
                    "the app deleted it, but could not tell the record yet: it tries again as you open a workspace, run a job or check the logs in the app"
                } else {
                    "not in the job results"
                };
                findings.push(LogFinding {
                    kind: LogFindingKind::Missing,
                    file: format!("{JOBS}/{}", run.run),
                    detail: format!("{}: {why}", run.told()),
                });
            }
        }
    }
    findings.extend(unreadable.into_iter().map(|(name, why)| LogFinding {
        kind: LogFindingKind::Unreadable,
        file: format!("{JOBS}/{name}").trim_end_matches('/').to_owned(),
        detail: why,
    }));
    check.elsewhere = elsewhere
        .into_iter()
        .map(|(place, runs)| {
            let (computer, folder) = place.unzip();
            RunsElsewhere {
                computer,
                folder,
                runs,
            }
        })
        .collect();
    let others = kept.into_iter().flat_map(|kept| &kept.folders.runs);
    check.not_recorded = others
        .filter(|(name, folder)| !told.contains(name.as_str()) && folder.join(RUN_FILE).is_file())
        .count();
    check.unfinished.sort();
    check.not_whole.sort();
    (check, went)
}

/// What is wrong with the files of `run`, which is in `folder`.
fn compare_files(run: &Run, folder: &Path) -> Vec<LogFinding> {
    let mut there = BTreeMap::new();
    let mut wrong = Vec::new();
    let mut finding = |kind, file: &str, detail: String| {
        wrong.push(LogFinding {
            kind,
            file: format!("{JOBS}/{}/{file}", run.run),
            detail: format!("{}: {detail}", run.told()),
        });
    };
    if let Err(error) = files_below(folder, "", &mut there) {
        finding(LogFindingKind::Unreadable, "", error.to_string());
        return wrong;
    }
    for (name, (kept, at)) in &run.files {
        let what = if name == RUN_FILE {
            "the description"
        } else {
            "the output"
        };
        let Some(path) = there.get(name) else {
            let detail = format!("{what} written by {at} is not there");
            finding(LogFindingKind::Missing, name, detail);
            continue;
        };
        match hash_file(path) {
            Err(error) => finding(LogFindingKind::Unreadable, name, error.to_string()),
            Ok((_, sha256)) if sha256 == kept.sha256 => {}
            Ok((size, _)) => {
                let mut detail = format!("{what} is not what was written by {at}");
                if size != kept.size {
                    detail.push_str(&format!(": {size} bytes instead of {}", kept.size));
                }
                finding(LogFindingKind::Changed, name, detail);
            }
        }
    }
    wrong
}

/// The plain files below `folder`, by their names below it with `before` in
/// front, joined with `/`. Links are not followed.
fn files_below(
    folder: &Path,
    before: &str,
    files: &mut BTreeMap<String, PathBuf>,
) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{before}{}", super::integrity::name_of(&entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files_below(&entry.path(), &format!("{name}/"), files)?;
        } else if kind.is_file() {
            files.insert(name, entry.path());
        }
    }
    Ok(())
}
