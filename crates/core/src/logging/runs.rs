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
//! - What a line names is only looked up among what is found in the folder
//!   for job results; links are not followed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::check::{LogFinding, LogFindingKind};
use super::integrity::{hash_file, By, Entry, KeptFile, Line, WhyDeleted};
use super::ledger::fold;
use crate::job::results::{RunStore, RUN_FILE};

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
    /// Runs the record says the app deleted, but for one that is there.
    pub deleted: Vec<DeletedRun>,
    /// Runs that are kept somewhere else, and so were not checked.
    pub elsewhere: Vec<RunsElsewhere>,
    /// How many runs are in the folder that this record does not tell of:
    /// from before it told of runs, or recorded in another log folder.
    pub not_recorded: usize,
    /// How many other things it tells of: a snippet's steps, pastes, scripts
    /// in sessions, approvals.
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
    deleted: Option<(String, WhyDeleted)>,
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
                if let Some(output) = output {
                    run.keep(output, &line.at)?;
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
                if let Some(description) = description {
                    run.keep(description, &line.at)?;
                }
            }
            Entry::RunDeleted { id, run, why, .. } => {
                let known = id.as_ref().and_then(|id| self.ids.get(id)).copied();
                let deleted = (line.at.clone(), *why);
                match known {
                    Some(n) => {
                        self.of(&self.all[n].id.clone(), run)?;
                        self.all[n].deleted.get_or_insert(deleted);
                    }
                    // Recorded somewhere else, or not at all.
                    None => self.all.push(Run {
                        run: run.clone(),
                        deleted: Some(deleted),
                        ..Run::default()
                    }),
                }
            }
            Entry::Action { .. } | Entry::Approval { .. } => self.actions += 1,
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
        let n = *self.ids.entry(id.to_owned()).or_insert_with(|| {
            self.all.push(Run {
                id: id.to_owned(),
                run: run.to_owned(),
                ..Run::default()
            });
            self.all.len() - 1
        });
        let known = &mut self.all[n];
        if known.run != run {
            return Err("gives a job run another name");
        }
        Ok(known)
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
            None if run.id.is_empty() => since.deleted.push(name()),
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
    folder: PathBuf,
    /// The folder, as a line names it, and this computer.
    place: (String, String),
    /// By name, each with its folder.
    runs: BTreeMap<String, PathBuf>,
}

impl Kept {
    pub(super) fn in_store(store: &RunStore) -> Self {
        // The computer's name is the system's once it has said it.
        super::wait_for_operator_lookup(Duration::from_secs(10));
        Self {
            folder: store.root().to_path_buf(),
            place: (super::this_machine().computer, store.full_root()),
            runs: store.folders(),
        }
    }

    /// Where `run` is, if it is one that is kept here, there or not. `Err`:
    /// it is kept somewhere else.
    fn find(&self, run: &Run) -> Result<Option<&Path>, ()> {
        let folder = self.runs.get(&run.run).map(PathBuf::as_path);
        let its_own = || {
            let id = folder.and_then(crate::job::results::record_id)?;
            Some(id == run.id)
        };
        let here = match &run.began {
            Some(began) => {
                same(&began.computer, &self.place.0) && same(&began.folder, &self.place.1)
            }
            None => false,
        };
        if here || its_own() == Some(true) {
            Ok(folder)
        } else {
            Err(())
        }
    }
}

/// Whether two names of a computer, or of a folder, are one for this system.
fn same(one: &str, other: &str) -> bool {
    one == other || (cfg!(windows) && fold(one) == fold(other))
}

/// Whether a run should be in the folder and is not: the app may be deleting
/// it right now, and tells the record right after.
pub(super) fn some_away(runs: &Runs, kept: &Kept) -> bool {
    runs.all
        .iter()
        .any(|run| run.deleted.is_none() && kept.find(run) == Ok(None))
}

/// Compares the runs of the record with those that are `kept`; what is wrong
/// goes to `findings`. Also whether a run went while it was looked at.
pub(super) fn compare(
    runs: &Runs,
    kept: Option<&Kept>,
    findings: &mut Vec<LogFinding>,
) -> (RunCheck, bool) {
    let mut check = RunCheck {
        folder: kept.map(|kept| kept.folder.clone()),
        actions: runs.actions,
        ..RunCheck::default()
    };
    let mut elsewhere: BTreeMap<Option<(String, String)>, usize> = BTreeMap::new();
    let mut told = BTreeSet::new();
    let mut gone = false;
    for run in &runs.all {
        let found = match kept {
            Some(kept) => kept.find(run),
            None => Err(()),
        };
        let away = !matches!(found, Ok(Some(_)));
        if let (Some((at, why)), true) = (&run.deleted, away) {
            check.deleted.push(DeletedRun {
                run: run.run.clone(),
                what: run.began.as_ref().map(|began| began.what.clone()),
                at: at.clone(),
                why: *why,
            });
            continue;
        }
        match found {
            Err(()) => {
                let place = run.began.as_ref();
                let place = place.map(|began| (began.computer.clone(), began.folder.clone()));
                *elsewhere.entry(place).or_default() += 1;
            }
            Ok(None) => findings.push(LogFinding {
                kind: LogFindingKind::Missing,
                file: format!("{JOBS}/{}", run.run),
                detail: format!("{}: not in the job results", run.told()),
            }),
            Ok(Some(folder)) => {
                told.insert(run.run.as_str());
                let wrong = compare_files(run, folder);
                gone |= !wrong.is_empty() && fs::symlink_metadata(folder).is_err();
                if !run.ended {
                    check.unfinished.push(run.run.clone());
                } else if wrong.is_empty() {
                    check.unchanged += 1;
                }
                findings.extend(wrong);
            }
        }
    }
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
    let others = kept.into_iter().flat_map(|kept| &kept.runs);
    check.not_recorded = others
        .filter(|(name, folder)| !told.contains(name.as_str()) && folder.join(RUN_FILE).is_file())
        .count();
    check.unfinished.sort();
    (check, gone)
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
