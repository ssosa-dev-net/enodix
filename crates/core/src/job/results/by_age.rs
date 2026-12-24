//! Deleting job runs by age (#510): a preference of this computer
//! ([`crate::preferences::Preferences::run_keep_days`]), off as it starts.
//!
//! Whatever its age, a run stays that is
//! - still going, or whose description or times cannot be read;
//! - the newest of a saved job or of a schedule (and, if that one did not
//!   run at all, the newest that did);
//! - what a schedule's hold on a refused password rests on
//!   ([`RunStore::held_logins`], #488): deleting it would send that
//!   password again.
//!
//! The runs of every workspace on this computer go, not only the open
//! one's. Which jobs another workspace has saved is not known here, so
//! there the newest run of everything that was run stays.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local};

use super::super::gated::same_work;
use super::super::JobStep;
use super::{held, io_error, is_plain_name, natural, read_run, ResultsError, RunStore, StoredRun};
use crate::logging::{wait_for_operator_lookup, WhyDeleted};
use crate::names::folded;
use crate::workspace::{SavedJob, Workspace, JOBS_FILE};

/// How the folder of a run being deleted is named first, before its id:
/// from then on it is no run any more, so a deletion cut short never
/// leaves half of one, and the next deletion by age finishes it.
const DELETED: &str = ".deleted-";

/// The saved jobs of a workspace, as deleting its runs by age needs them.
#[derive(Debug, Clone)]
pub struct KnownJobs {
    workspace: String,
    jobs: Vec<SavedJob>,
}

impl KnownJobs {
    /// Those of `workspace`; `None` when they are not known: it has no id,
    /// or its jobs file could not be loaded whole.
    pub fn of(workspace: &Workspace) -> Option<Self> {
        if workspace.problems().iter().any(|p| p.file == JOBS_FILE) {
            return None;
        }
        Some(Self {
            workspace: workspace.id()?.to_string(),
            jobs: workspace.saved_jobs().to_vec(),
        })
    }
}

/// What [`RunStore::delete_older_than`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletedRuns {
    /// How many runs were deleted.
    pub deleted: usize,
    /// The runs that should have gone but could not be deleted, with why.
    pub failed: Vec<String>,
}

impl RunStore {
    /// How many runs [`Self::delete_older_than`] would delete now.
    pub fn count_older_than(&self, days: u32, open: Option<&KnownJobs>) -> usize {
        self.workspaces()
            .iter()
            .map(|workspace| self.older_than(workspace, days, open).len())
            .sum()
    }

    /// Deletes the runs, of every workspace, that ended more than `days`
    /// days ago (0: none), but for those that stay whatever their age (see
    /// the module). `open` are the saved jobs of the open workspace. What
    /// an earlier deletion could not finish is finished whatever `days` is.
    pub fn delete_older_than(&self, days: u32, open: Option<&KnownJobs>) -> DeletedRuns {
        let mut done = DeletedRuns::default();
        for workspace in self.workspaces() {
            for run in self.older_than(&workspace, days, open) {
                match self.set_aside(&workspace, &run, WhyDeleted::Age) {
                    Ok(_) => done.deleted += 1,
                    // Deleted or started meanwhile.
                    Err(ResultsError::NoSuchRun(_) | ResultsError::Running(_)) => {}
                    Err(error) => done.failed.push(error.to_string()),
                }
            }
            self.finish_deleting(&workspace, &mut done.failed);
        }
        done
    }

    /// The ids of the workspaces that have runs here.
    fn workspaces(&self) -> Vec<String> {
        fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| is_plain_name(name))
            .collect()
    }

    /// The runs of `workspace` to delete, oldest first.
    fn older_than(&self, workspace: &str, days: u32, open: Option<&KnownJobs>) -> Vec<String> {
        let cutoff = Local::now()
            .fixed_offset()
            .checked_sub_signed(chrono::Duration::days(i64::from(days)));
        let (Some(cutoff), true) = (cutoff, days > 0) else {
            return Vec::new();
        };
        // Asked before the list is read: a run that ends in between is
        // listed without its end, as old as its start.
        let running: BTreeSet<String> = self.running(workspace).into_iter().collect();
        let Ok(list) = self.list(workspace) else {
            return Vec::new();
        };
        let runs = list.runs;
        let old = |run: &StoredRun| ended(run).is_some_and(|ended| ended < cutoff);
        if !runs.iter().any(old) {
            return Vec::new();
        }
        let mut kept = newest_of_each(
            &runs,
            open.filter(|open| open.workspace == workspace)
                .map(|open| open.jobs.as_slice()),
        );
        kept.extend((0..runs.len()).filter(|&at| !old(&runs[at])));
        keep_refusals(&runs, &mut kept);
        (0..runs.len())
            .rev()
            .filter(|at| !kept.contains(at))
            .map(|at| runs[at].id.clone())
            .filter(|id| !running.contains(id))
            .collect()
    }

    /// Makes `run` no run any more, for `why`, and tells the record so
    /// (#495): its folder, given back, is only left to delete. It may wait a
    /// moment, right after the start, for who the system says does it.
    pub(super) fn set_aside(
        &self,
        workspace: &str,
        run: &str,
        why: WhyDeleted,
    ) -> Result<PathBuf, ResultsError> {
        let folder = self.run_folder(workspace, run)?;
        let was = read_run(&folder, run).ok();
        wait_for_operator_lookup(Duration::from_secs(10));
        let aside = folder.with_file_name(format!("{DELETED}{run}"));
        {
            let active = held(&self.active);
            self.refuse_running(&active, workspace, run)?;
            match fs::rename(&folder, &aside) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(ResultsError::NoSuchRun(run.to_string()))
                }
                result => result.map_err(io_error(&folder))?,
            }
        }
        self.tell_deleted(workspace, run, was, why);
        Ok(aside)
    }

    /// Deletes the folders of `workspace` that [`Self::set_aside`] left.
    /// One that cannot be deleted now is said in `failed` and tried again
    /// the next time.
    fn finish_deleting(&self, workspace: &str, failed: &mut Vec<String>) {
        for entry in fs::read_dir(self.root.join(workspace))
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.file_name().to_string_lossy().starts_with(DELETED) {
                match fs::remove_dir_all(entry.path()) {
                    // Another process finishes it.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => failed.push(io_error(&entry.path())(error).to_string()),
                    Ok(()) => {}
                }
            }
        }
    }
}

/// When `run` ended, or started if it was cut short.
fn ended(run: &StoredRun) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(run.ended.as_ref().unwrap_or(&run.started)).ok()
}

/// The places in `runs` (newest first) of the newest run of each schedule
/// and of each of `jobs`; where the saved jobs are not known, of each
/// thing that was run on each target.
fn newest_of_each(runs: &[StoredRun], jobs: Option<&[SavedJob]>) -> BTreeSet<usize> {
    let mut kept = BTreeSet::new();
    let schedules: BTreeSet<String> = runs
        .iter()
        .filter_map(|run| run.schedule.as_deref().map(folded))
        .collect();
    for name in &schedules {
        keep_newest(runs, &mut kept, |run| {
            run.schedule
                .as_deref()
                .is_some_and(|schedule| folded(schedule) == *name)
        });
    }
    let Some(jobs) = jobs else {
        let mut seen: Vec<&StoredRun> = Vec::new();
        for run in runs {
            let same = |other: &&StoredRun| {
                other.target == run.target && same_work(&other.step, &run.step)
            };
            if !seen.iter().any(same) {
                seen.push(run);
                keep_newest(runs, &mut kept, |other| same(&other));
            }
        }
        return kept;
    };
    for job in jobs {
        // A run does not say which saved job it was. One that fits several
        // is the closest one's (`own`), so that a job that asks for its
        // answers does not take the run of another that holds them. Else the
        // next best counts: a job whose folder moved since has only runs on
        // the old one, and its answers may have been changed at pre-flight.
        let work = |run: &StoredRun| same_work(&run.step, &job.step);
        let target = |run: &StoredRun| work(run) && run.target == job.target;
        let own = |run: &StoredRun| {
            let fits = fit(run, job);
            fits.is_some() && jobs.iter().all(|other| fit(run, other) <= fits)
        };
        let answers = |run: &StoredRun| fit(run, job).is_some();
        let _ = keep_newest(runs, &mut kept, own)
            || keep_newest(runs, &mut kept, answers)
            || keep_newest(runs, &mut kept, target)
            || keep_newest(runs, &mut kept, work);
    }
    kept
}

/// Keeps the newest of `runs` that `is` holds for and, if that one did not
/// run at all, the newest that did. Whether there is one.
fn keep_newest(
    runs: &[StoredRun],
    kept: &mut BTreeSet<usize>,
    is: impl Fn(&StoredRun) -> bool,
) -> bool {
    let newest = runs.iter().position(&is);
    let that_ran = runs.iter().position(|run| run.not_run.is_none() && is(run));
    kept.extend(newest);
    kept.extend(that_ran);
    newest.is_some()
}

/// How closely `run` fits the saved job `job`: with its step, its target and
/// every answer it holds, how many those are, and whether the run carried on
/// after errors as the job says. `None`: it is not a run of it as saved.
/// (Neither holds a secret answer.)
fn fit(run: &StoredRun, job: &SavedJob) -> Option<(usize, bool)> {
    if run.target != job.target || !same_work(&run.step, &job.step) {
        return None;
    }
    let (
        JobStep::Snippet {
            answers, carry_on, ..
        },
        JobStep::Snippet {
            answers: wanted,
            carry_on: wanted_carry_on,
            ..
        },
    ) = (&run.step, &job.step)
    else {
        return Some((0, true));
    };
    wanted
        .iter()
        .all(|(name, value)| answers.get(name) == Some(value))
        .then_some((wanted.len(), carry_on == wanted_carry_on))
}

/// Adds to `kept` the runs that say whether a schedule is held for a
/// refused password, so that [`RunStore::held_logins`] answers the same
/// without the others: a refusal with no accepted login after it, and the
/// last accepted login after a refusal that is kept.
fn keep_refusals(runs: &[StoredRun], kept: &mut BTreeSet<usize>) {
    // In the order the holds are looked for in, newest first.
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|a, b| natural(&runs[*b].id).cmp(&natural(&runs[*a].id)));
    // Where in `order` each profile was last accepted.
    let mut accepted: BTreeMap<String, usize> = BTreeMap::new();
    let mut refused: Vec<(String, &StoredRun)> = Vec::new();
    for (place, &at) in order.iter().enumerate() {
        let run = &runs[at];
        for login in &run.logins {
            let profile = folded(&login.profile);
            if login.refused.is_none() {
                accepted.entry(profile).or_insert(place);
            } else if !accepted.contains_key(&profile)
                && !refused.iter().any(|(other, seen)| {
                    *other == profile
                        && seen.target == run.target
                        && same_work(&seen.step, &run.step)
                })
            {
                refused.push((profile, run));
                kept.insert(at);
            }
        }
    }
    // An accepted login kept can bring another refusal with it.
    loop {
        let before = kept.len();
        for (place, &at) in order.iter().enumerate() {
            if !kept.contains(&at) {
                continue;
            }
            for login in runs[at].logins.iter().filter(|l| l.refused.is_some()) {
                if let Some(&later) = accepted.get(&folded(&login.profile)) {
                    if later < place {
                        kept.insert(order[later]);
                    }
                }
            }
        }
        if kept.len() == before {
            return;
        }
    }
}
