//! Deleting job runs by age (#510): a preference of this computer
//! ([`crate::preferences::Preferences::run_keep_days`]), off as it starts.
//!
//! Whatever its age, a run stays that is
//! - still going, or whose description or times cannot be read;
//! - the newest of a saved job or of a schedule (and, if that one did not
//!   run at all, the newest that did). A run names its saved job (#602);
//!   one kept before that is matched by what it ran;
//! - what a schedule's hold on a refused password rests on
//!   ([`RunStore::held_logins`], #488): deleting it would send that
//!   password again.
//!
//! The runs of every workspace on this computer go, not only the open
//! one's. Which jobs another workspace has saved is not known here, so
//! there the newest run of everything that was run stays.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use chrono::{DateTime, FixedOffset, Local};

use super::super::gated::same_work;
use super::super::JobStep;
use super::deleting::Deletion;
use super::{is_plain_name, natural, ResultsError, RunStore, StoredRun};
use crate::names::folded;
use crate::workspace::{SavedJob, Workspace, JOBS_FILE};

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
        for aside in self.set_aside_before() {
            if let Err(error) = self.finish(&aside) {
                done.failed.push(error.to_string());
            }
        }
        for workspace in self.workspaces() {
            for run in self.older_than(&workspace, days, open) {
                match self.set_aside(&workspace, &run, Deletion::Age(days)) {
                    Ok(aside) => {
                        done.deleted += 1;
                        if let Err(error) = self.finish(&aside) {
                            done.failed.push(error.to_string());
                        }
                    }
                    // Deleted, started or copied meanwhile: the last goes the
                    // next time.
                    Err(
                        ResultsError::NoSuchRun(_)
                        | ResultsError::Running(_)
                        | ResultsError::BeingCopied(_),
                    ) => {}
                    Err(error) => done.failed.push(error.to_string()),
                }
            }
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
                other.target == run.target
                    && same_work(&other.step, &run.step)
                    && other.saved_job.as_deref().map(folded)
                        == run.saved_job.as_deref().map(folded)
            };
            if !seen.iter().any(same) {
                seen.push(run);
                keep_newest(runs, &mut kept, |other| same(&other));
            }
        }
        return kept;
    };
    for job in jobs {
        let name = folded(&job.name);
        let named = |run: &StoredRun| {
            run.saved_job
                .as_deref()
                .is_some_and(|of| folded(of) == name)
        };
        // A run that names no other job it fits as well as this one: kept
        // before runs named theirs, or its job was renamed since. One that fits several
        // is the closest one's (`own`), so that a job that asks for its
        // answers does not take the run of another that holds them. Else the
        // next best counts: a job whose folder moved since has only runs on
        // the old one, and its answers may have been changed at pre-flight.
        let work = |run: &StoredRun| {
            same_work(&run.step, &job.step)
                && !jobs.iter().any(|other| {
                    let of_other = |of: &str| folded(of) == folded(&other.name);
                    folded(&other.name) != name
                        && run.saved_job.as_deref().is_some_and(of_other)
                        && same_work(&run.step, &other.step)
                        && fit(run, other) >= fit(run, job)
                })
        };
        let target = |run: &StoredRun| work(run) && run.target == job.target;
        let own = |run: &StoredRun| {
            let fits = fit(run, job).filter(|_| work(run));
            fits.is_some() && jobs.iter().all(|other| fit(run, other) <= fits)
        };
        let answers = |run: &StoredRun| work(run) && fit(run, job).is_some();
        let best_first: [&dyn Fn(&StoredRun) -> bool; 5] = [&named, &own, &answers, &target, &work];
        let newest = |ran: bool, whole: bool, from: usize| {
            best_first[from..].iter().find_map(|is| {
                runs.iter().position(|run| {
                    is(run)
                        && !(ran && run.not_run.is_some())
                        && !(whole && run.target != job.target)
                })
            })
        };
        // A run on some of its hosts (a limit, "Go on anyway") does not stand
        // in for the newest on all of them. Nor does one that names the job
        // for the newest that did the same: the name may have been another
        // job's then, and that run may have the name this one had.
        for (whole, from) in [(false, 0), (true, 0), (false, 1), (true, 1)] {
            kept.extend(newest(false, whole, from));
            kept.extend(newest(true, whole, from));
        }
    }
    kept
}

/// Keeps the newest of `runs` that `is` holds for and, if that one did not
/// run at all, the newest that did.
fn keep_newest(runs: &[StoredRun], kept: &mut BTreeSet<usize>, is: impl Fn(&StoredRun) -> bool) {
    kept.extend(runs.iter().position(&is));
    kept.extend(runs.iter().position(|run| run.not_run.is_none() && is(run)));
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
/// without the others: a refusal with no accepted login after it that lets
/// it go, and the last such login after a refusal that is kept.
fn keep_refusals(runs: &[StoredRun], kept: &mut BTreeSet<usize>) {
    // In the order the holds are looked for in, newest first.
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|a, b| natural(&runs[*b].id).cmp(&natural(&runs[*a].id)));
    // Where in `order` each profile was last accepted, by a device or jump
    // host and by a device: only the last lets go what rests on one (#658).
    let mut accepted: [BTreeMap<String, usize>; 2] = Default::default();
    let mut refused: Vec<(String, bool, &StoredRun)> = Vec::new();
    for (place, &at) in order.iter().enumerate() {
        let run = &runs[at];
        for login in &run.logins {
            let profile = folded(&login.profile);
            let Some(why) = &login.refused else {
                if !login.by_jump_host {
                    accepted[1].entry(profile.clone()).or_insert(place);
                }
                accepted[0].entry(profile).or_insert(place);
                continue;
            };
            if !accepted[usize::from(why.by_device)].contains_key(&profile)
                // One that rests on jump hosts alone may be let go before an
                // older one that does not.
                && !refused.iter().any(|(other, by_device, seen)| {
                    *other == profile
                        && (*by_device || !why.by_device)
                        && seen.target == run.target
                        && same_work(&seen.step, &run.step)
                })
            {
                refused.push((profile, why.by_device, run));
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
            for login in &runs[at].logins {
                let Some(why) = &login.refused else {
                    continue;
                };
                // A device's refusal is let go by a jump host as well where
                // only jump hosts log in with the profile.
                let by_any = &accepted[..=usize::from(why.by_device)];
                for accepted in by_any {
                    if let Some(&later) = accepted.get(&folded(&login.profile)) {
                        if later < place {
                            kept.insert(order[later]);
                        }
                    }
                }
            }
        }
        if kept.len() == before {
            return;
        }
    }
}
