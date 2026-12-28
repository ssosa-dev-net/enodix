//! Setting, removing and checking schedules (#329): the schedules kept on
//! this computer ([`ScheduleStore`]) and what the system's scheduler has
//! registered for them ([`SystemScheduler`]) kept in step.
//!
//! - Setting one keeps it, then registers it; a registration that fails
//!   puts the schedules back as they were and says why.
//! - Removing one (or its saved job, or forgetting its workspace) takes it
//!   off the list, then removes its task; a task that could not be removed
//!   stays recorded ([`super::stored::REGISTERED_FILE`]) and the next check
//!   removes it.
//! - A schedule stays bound to the folder it was set in. Copies of a
//!   workspace (a colleague's, another clone) share its id, so the list of
//!   one id can hold schedules of several folders ([`ScheduleFolder`]):
//!   a saved job's rename or deletion changes only the schedules of the
//!   folder it was made in, and a schedule follows the workspace to
//!   another folder only when the user says so
//!   ([`Scheduling::move_here`]), only once its own folder cannot be
//!   found or holds another workspace, and only when what it runs is in
//!   the copy open now.
//! - [`Scheduling::reconcile`], at the app's start: a schedule whose task
//!   is gone is registered again, one whose task differs from what it
//!   would be now (the app moved, say) is registered over it, and a task
//!   the app recorded that no schedule has any more is removed. Each is
//!   reported. A schedules file or the record that cannot be read is
//!   reported and never written over, and no recorded task is removed
//!   while one cannot be read (it may be that file's).
//! - [`Scheduling::unregister_all`], when the app is uninstalled: every
//!   task of the current user goes, the ones recorded and every one of
//!   theirs in the app's own place in the system's scheduler (set from
//!   another data folder, say); another user's tasks there are never
//!   listed or removed ([`SystemScheduler::listed`]). The schedules stay
//!   with the data, and a later install registers them again at its first
//!   start.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::stored::{is_schedule_id, new_schedule_id, Schedule, ScheduleStore, StoreError};
use super::system::{FolderScheduler, SystemScheduler, SystemdUser, TaskScheduler};
use super::task::{system_task, Runner, RunnerSettings, SystemTask, TaskProblem};
use super::{ScheduleError, ScheduleWhen, ScheduledWork};
use crate::inventory::Limit;
use crate::names;
use crate::update::InstallKind;
use crate::workspace::{workspace_id_at, Workspace};

/// A schedule as the user sets it: a new one (`id` none) or a change to
/// the one of that id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSchedule {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub work: ScheduledWork,
    pub limit: Limit,
    pub when: ScheduleWhen,
    /// The review digest of the plan the user was shown.
    pub digest: String,
    #[serde(default)]
    pub production: bool,
    #[serde(default)]
    pub guarded: bool,
    #[serde(default)]
    pub allow_skipped: bool,
}

/// Why a schedule could not be set or removed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchedulingError {
    /// Schedules cannot be set here (macOS, the portable copy).
    #[error("{0}")]
    Unavailable(String),
    #[error(transparent)]
    Invalid(#[from] ScheduleError),
    #[error(transparent)]
    Task(#[from] TaskProblem),
    #[error("this workspace already has a schedule called {0:?}")]
    NameTaken(String),
    #[error("there is no such schedule")]
    NoSuchSchedule,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the system's scheduler did not take the schedule {name:?}: {reason}")]
    Register { name: String, reason: String },
    #[error(
        "the schedule {name:?} is removed, but its task is still registered ({reason}); the app \
         removes it again when it next starts"
    )]
    Unregister { name: String, reason: String },
    /// The schedule runs the workspace in another folder that still holds
    /// it (another copy): it is changed from there, or removed.
    #[error(
        "the schedule {name:?} runs the copy of this workspace in {folder}: open that folder to \
         change it, or remove it"
    )]
    OtherFolder { name: String, folder: String },
    /// What the schedule runs is not in the copy of the workspace it would
    /// move to (its saved job was renamed or deleted there, say).
    #[error(
        "the schedule {name:?} cannot run the workspace here: {reason}. Remove it and set it \
         again"
    )]
    NotHere { name: String, reason: String },
}

/// Where a schedule runs, seen from the folder a workspace of its id is
/// open from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleFolder {
    /// The folder open now.
    Here,
    /// Another folder that holds this workspace too (a copy or another
    /// clone): the schedule runs it there.
    Other,
    /// A folder that cannot be found (gone, or out of reach now: a
    /// network drive offline), or that holds no workspace or another one
    /// now (the workspace was moved, perhaps here): its runs fail until
    /// the folder is back, or the user moves it
    /// ([`Scheduling::move_here`]) or removes it.
    Left,
}

/// Where `schedule`, of the workspace id `workspace`, runs, seen from the
/// folder `open`.
pub fn schedule_folder(schedule: &Schedule, workspace: &str, open: &Path) -> ScheduleFolder {
    if same_folder(&schedule.workspace, open) {
        ScheduleFolder::Here
    } else if schedule.workspace.is_dir()
        && workspace_id_at(&schedule.workspace).as_deref() == Some(workspace)
    {
        ScheduleFolder::Other
    } else {
        ScheduleFolder::Left
    }
}

/// Whether `one` and `other` are the same folder: the same path, or both
/// there and the same once resolved.
fn same_folder(one: &Path, other: &Path) -> bool {
    one == other
        || matches!(
            (fs::canonicalize(one), fs::canonicalize(other)),
            (Ok(one), Ok(other)) if one == other
        )
}

/// A schedule a check or a change concerns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleNote {
    pub workspace: String,
    pub id: String,
    pub name: String,
}

/// A task the check could not put right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileFailure {
    /// The schedule's name, or its id when no schedule has it.
    pub name: String,
    pub reason: String,
}

/// What the start's check found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reconciled {
    /// Schedules whose task was gone: registered again.
    pub registered_again: Vec<ScheduleNote>,
    /// Schedules whose task was not what it would be now: registered over
    /// it.
    pub updated: Vec<ScheduleNote>,
    /// Tasks the app had registered that no schedule has: removed (ids).
    pub removed: Vec<String>,
    /// Schedules whose workspace folder cannot be found (gone, or out of
    /// reach now), left as they are: their runs fail until it is back, or
    /// they are moved or removed.
    pub workspace_gone: Vec<ScheduleNote>,
    pub failed: Vec<ReconcileFailure>,
}

impl Reconciled {
    /// Whether there is anything to tell the user.
    pub fn is_empty(&self) -> bool {
        self.registered_again.is_empty()
            && self.updated.is_empty()
            && self.removed.is_empty()
            && self.workspace_gone.is_empty()
            && self.failed.is_empty()
    }
}

struct System {
    settings: RunnerSettings,
    scheduler: Box<dyn SystemScheduler>,
}

/// This computer's schedules and the system's scheduler they are
/// registered with: see the module.
pub struct Scheduling {
    store: ScheduleStore,
    system: Result<System, String>,
    /// Held while the schedules are read, changed and written back.
    lock: Mutex<()>,
}

impl Scheduling {
    /// Schedules kept in `folder`, registered with `scheduler` to run as
    /// `settings` say.
    pub fn new(
        folder: impl Into<PathBuf>,
        settings: RunnerSettings,
        scheduler: Box<dyn SystemScheduler>,
    ) -> Self {
        Self {
            store: ScheduleStore::new(folder),
            system: Ok(System {
                settings,
                scheduler,
            }),
            lock: Mutex::new(()),
        }
    }

    /// Schedules kept in `folder` that cannot be set here, for `reason`:
    /// they are listed and can be removed from the list, nothing is
    /// registered or removed from the system.
    pub fn unavailable(folder: impl Into<PathBuf>, reason: &str) -> Self {
        Self {
            store: ScheduleStore::new(folder),
            system: Err(reason.to_string()),
            lock: Mutex::new(()),
        }
    }

    /// Why schedules cannot be set here, if they cannot.
    pub fn refused(&self) -> Option<&str> {
        self.system.as_ref().err().map(String::as_str)
    }

    pub fn store(&self) -> &ScheduleStore {
        &self.store
    }

    fn system(&self) -> Result<&System, SchedulingError> {
        self.system
            .as_ref()
            .map_err(|reason| SchedulingError::Unavailable(reason.clone()))
    }

    fn held(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The task registered for `schedule`, as it would be now.
    pub fn task(&self, schedule: &Schedule) -> Result<SystemTask, SchedulingError> {
        let system = self.system()?;
        task_for(&system.settings, schedule)
    }

    /// The schedules of the workspace `workspace` (an id).
    pub fn list(&self, workspace: &str) -> Result<Vec<Schedule>, SchedulingError> {
        Ok(self.store.list(workspace)?)
    }

    /// Sets `new` on the workspace `workspace` (an id) whose folder is
    /// `folder`, on `today`: kept, then registered. `reviewed` is when the
    /// plan was reviewed (RFC 3339).
    pub fn set(
        &self,
        workspace: &str,
        folder: &Path,
        new: NewSchedule,
        today: NaiveDate,
        reviewed: &str,
    ) -> Result<Schedule, SchedulingError> {
        let system = self.system()?;
        let _held = self.held();
        let before = self.store.list(workspace)?;
        let id = match &new.id {
            Some(id) => {
                let old = before
                    .iter()
                    .find(|schedule| &schedule.id == id)
                    .ok_or(SchedulingError::NoSuchSchedule)?;
                if schedule_folder(old, workspace, folder) == ScheduleFolder::Other {
                    return Err(other_folder(old));
                }
                id.clone()
            }
            None => loop {
                let id = new_schedule_id();
                if !before.iter().any(|schedule| schedule.id == id) {
                    break id;
                }
            },
        };
        let schedule = Schedule {
            id: id.clone(),
            name: new.name.trim().to_string(),
            workspace: folder.to_path_buf(),
            work: new.work,
            limit: new.limit,
            when: new.when,
            digest: new.digest.to_ascii_lowercase(),
            production: new.production,
            guarded: new.guarded,
            allow_skipped: new.allow_skipped,
            since: today.format("%Y-%m-%d").to_string(),
            reviewed: reviewed.to_string(),
        };
        schedule.check()?;
        let folded = names::folded(&schedule.name);
        if before
            .iter()
            .any(|other| other.id != id && names::folded(&other.name) == folded)
        {
            return Err(SchedulingError::NameTaken(schedule.name));
        }
        let task = task_for(&system.settings, &schedule)?;
        let mut after: Vec<Schedule> = before.clone();
        match after.iter_mut().find(|other| other.id == id) {
            Some(slot) => *slot = schedule.clone(),
            None => after.push(schedule.clone()),
        }
        self.store.keep(workspace, &after)?;
        if let Err(reason) = system.scheduler.register(&task) {
            // As it was: the schedule is not kept without its task.
            let _ = self.store.keep(workspace, &before);
            return Err(SchedulingError::Register {
                name: schedule.name,
                reason,
            });
        }
        self.record(|ids| ids.push(id.clone()));
        Ok(schedule)
    }

    /// [`Self::set`] today, reviewed now, on this computer's clock.
    pub fn set_now(
        &self,
        workspace: &str,
        folder: &Path,
        new: NewSchedule,
    ) -> Result<Schedule, SchedulingError> {
        let now = chrono::Local::now();
        self.set(workspace, folder, new, now.date_naive(), &now.to_rfc3339())
    }

    /// Removes the schedule `id` of the workspace `workspace`, and its
    /// task.
    pub fn remove(&self, workspace: &str, id: &str) -> Result<Schedule, SchedulingError> {
        let _held = self.held();
        let mut gone = self.take(workspace, |schedule| schedule.id == id)?;
        let schedule = gone.pop().ok_or(SchedulingError::NoSuchSchedule)?;
        self.unregister(&schedule)?;
        Ok(schedule)
    }

    /// Removes the schedules of the saved job `job` in the workspace
    /// `workspace` whose folder is `folder` (it was deleted there), and
    /// their tasks: the ones removed. Those of another copy's folder stay:
    /// the job is still there.
    pub fn remove_job(
        &self,
        workspace: &str,
        folder: &Path,
        job: &str,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let folded = names::folded(job.trim());
        let _held = self.held();
        let gone = self.take(workspace, |schedule| {
            schedule.job().map(|name| names::folded(name.trim())) == Some(folded.clone())
                && same_folder(&schedule.workspace, folder)
        })?;
        self.unregister_each(&gone)?;
        Ok(gone)
    }

    /// Removes the schedules of the workspace whose folder is `folder` (the
    /// app forgot it), and their tasks: the ones removed.
    pub fn remove_workspace(&self, folder: &Path) -> Result<Vec<Schedule>, SchedulingError> {
        let _held = self.held();
        let (all, errors) = self.store.all();
        if let Some(error) = errors.into_iter().next() {
            return Err(error.into());
        }
        let mut gone = Vec::new();
        let mut workspaces: Vec<&String> = all
            .iter()
            .filter(|(_, schedule)| same_folder(&schedule.workspace, folder))
            .map(|(workspace, _)| workspace)
            .collect();
        workspaces.dedup();
        for workspace in workspaces {
            gone.extend(self.take(workspace, |schedule| {
                same_folder(&schedule.workspace, folder)
            })?);
        }
        self.unregister_each(&gone)?;
        Ok(gone)
    }

    /// Follows a saved job's rename in the workspace `workspace` whose
    /// folder is `folder`: its schedules there run it under its new name
    /// (registered again): the ones changed. Another copy's schedules stay
    /// as they are: the job keeps its name there.
    pub fn rename_job(
        &self,
        workspace: &str,
        folder: &Path,
        from: &str,
        to: &str,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let folded = names::folded(from.trim());
        self.change_each(workspace, |schedule| {
            if !same_folder(&schedule.workspace, folder) {
                return Ok(false);
            }
            Ok(match &mut schedule.work {
                ScheduledWork::SavedJob { name } if names::folded(name.trim()) == folded => {
                    *name = to.to_string();
                    true
                }
                _ => false,
            })
        })
    }

    /// Moves the schedule `id` of the workspace `workspace` to the folder
    /// `folder` the workspace is open from now, when the user says so: it
    /// runs the workspace there (registered again). Refused while its own
    /// folder still holds the workspace ([`ScheduleFolder::Other`]: a copy,
    /// whose schedule it stays), and when what it runs is not in the
    /// workspace in `folder` ([`SchedulingError::NotHere`]: its saved job,
    /// or the hosts it runs on, are not there; renamed in the old folder,
    /// say); nothing changes when it is already there.
    pub fn move_here(
        &self,
        workspace: &str,
        id: &str,
        folder: &Path,
    ) -> Result<Schedule, SchedulingError> {
        let found = Cell::new(false);
        let mut changed = self.change_each(workspace, |schedule| {
            if schedule.id != id {
                return Ok(false);
            }
            found.set(true);
            match schedule_folder(schedule, workspace, folder) {
                ScheduleFolder::Here => Ok(false),
                ScheduleFolder::Other => Err(other_folder(schedule)),
                ScheduleFolder::Left => {
                    runs_in(schedule, folder)?;
                    schedule.workspace = folder.to_path_buf();
                    Ok(true)
                }
            }
        })?;
        if let Some(schedule) = changed.pop() {
            return Ok(schedule);
        }
        if !found.get() {
            return Err(SchedulingError::NoSuchSchedule);
        }
        self.list(workspace)?
            .into_iter()
            .find(|schedule| schedule.id == id)
            .ok_or(SchedulingError::NoSuchSchedule)
    }

    /// Changes the schedules of `workspace` that `change` changes (it says
    /// so), keeps them and registers them again; as they were if one is
    /// refused, or if `change` refuses one.
    fn change_each(
        &self,
        workspace: &str,
        change: impl Fn(&mut Schedule) -> Result<bool, SchedulingError>,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let _held = self.held();
        let before = self.store.list(workspace)?;
        let mut after = before.clone();
        let mut changed = Vec::new();
        for schedule in &mut after {
            if change(schedule)? {
                changed.push(schedule.clone());
            }
        }
        if changed.is_empty() {
            return Ok(changed);
        }
        let Ok(system) = &self.system else {
            // Not registered from here: the list follows.
            self.store.keep(workspace, &after)?;
            return Ok(changed);
        };
        let tasks = changed
            .iter()
            .map(|schedule| task_for(&system.settings, schedule))
            .collect::<Result<Vec<_>, _>>()?;
        self.store.keep(workspace, &after)?;
        for (at, (task, schedule)) in tasks.iter().zip(&changed).enumerate() {
            if let Err(reason) = system.scheduler.register(task) {
                let _ = self.store.keep(workspace, &before);
                // Those already registered go back too. One that does not is
                // put right by the next start's check.
                for done in &changed[..at] {
                    if let Some(Ok(old)) = before
                        .iter()
                        .find(|old| old.id == done.id)
                        .map(|old| task_for(&system.settings, old))
                    {
                        let _ = system.scheduler.register(&old);
                    }
                }
                return Err(SchedulingError::Register {
                    name: schedule.name.clone(),
                    reason,
                });
            }
        }
        Ok(changed)
    }

    /// Takes the schedules `which` picks off `workspace`'s list.
    fn take(
        &self,
        workspace: &str,
        which: impl Fn(&Schedule) -> bool,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let (gone, kept): (Vec<Schedule>, Vec<Schedule>) =
            self.store.list(workspace)?.into_iter().partition(&which);
        if !gone.is_empty() {
            self.store.keep(workspace, &kept)?;
        }
        Ok(gone)
    }

    fn unregister_each(&self, gone: &[Schedule]) -> Result<(), SchedulingError> {
        let mut first = None;
        for schedule in gone {
            if let Err(error) = self.unregister(schedule) {
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Removes `schedule`'s task (none when schedules are not set here:
    /// the copy that registered it removes it at its next start).
    fn unregister(&self, schedule: &Schedule) -> Result<(), SchedulingError> {
        let Ok(system) = &self.system else {
            return Ok(());
        };
        match system.scheduler.unregister(&schedule.id) {
            Ok(()) => {
                self.record(|ids| ids.retain(|id| *id != schedule.id));
                Ok(())
            }
            Err(reason) => Err(SchedulingError::Unregister {
                name: schedule.name.clone(),
                reason,
            }),
        }
    }

    /// Changes the record of the tasks registered; one that cannot be read
    /// is left as it is (the start's check says so).
    fn record(&self, change: impl FnOnce(&mut Vec<String>)) {
        let Ok(mut ids) = self.store.registered() else {
            return;
        };
        change(&mut ids);
        let _ = self.store.record_registered(&ids);
    }

    /// The start's check: see the module. Nothing when schedules are not
    /// set here.
    pub fn reconcile(&self) -> Reconciled {
        let mut found = Reconciled::default();
        let Ok(system) = &self.system else {
            return found;
        };
        let _held = self.held();
        let (all, errors) = self.store.all();
        // A schedules file that cannot be read may hold any recorded task's
        // schedule: none is then removed.
        let unreadable = !errors.is_empty();
        for error in errors {
            found.failed.push(ReconcileFailure {
                name: String::new(),
                reason: format!("{error}; its schedules' tasks are left as they are"),
            });
        }
        let recorded = match self.store.registered() {
            Ok(ids) => Some(ids),
            Err(error) => {
                found.failed.push(ReconcileFailure {
                    name: String::new(),
                    reason: format!("{error}; no task is removed, and the file is left as it is"),
                });
                None
            }
        };
        let mut registered: Vec<String> = Vec::new();
        for (workspace, schedule) in &all {
            let note = ScheduleNote {
                workspace: workspace.clone(),
                id: schedule.id.clone(),
                name: schedule.name.clone(),
            };
            let fail = |found: &mut Reconciled, reason: String| {
                found.failed.push(ReconcileFailure {
                    name: schedule.name.clone(),
                    reason,
                });
            };
            if !schedule.workspace.is_dir() {
                found.workspace_gone.push(note.clone());
            }
            let task = match task_for(&system.settings, schedule) {
                Ok(task) => task,
                Err(error) => {
                    fail(&mut found, error.to_string());
                    continue;
                }
            };
            let registration = match system.scheduler.fingerprint(&schedule.id) {
                Ok(None) => Some(&mut found.registered_again),
                Ok(Some(fingerprint)) if fingerprint != task.fingerprint => {
                    Some(&mut found.updated)
                }
                Ok(Some(_)) => None,
                Err(reason) => {
                    fail(&mut found, reason);
                    registered.push(schedule.id.clone());
                    continue;
                }
            };
            match registration {
                None => registered.push(schedule.id.clone()),
                Some(list) => match system.scheduler.register(&task) {
                    Ok(()) => {
                        list.push(note);
                        registered.push(schedule.id.clone());
                    }
                    Err(reason) => fail(&mut found, reason),
                },
            }
        }
        // The record cannot be read: what is there stays, and is not
        // written over.
        let Some(recorded) = recorded else {
            return found;
        };
        // A task recorded that no schedule has any more.
        for id in recorded {
            if all.iter().any(|(_, schedule)| schedule.id == id) {
                continue;
            }
            if unreadable {
                registered.push(id);
                continue;
            }
            match system.scheduler.unregister(&id) {
                Ok(()) => found.removed.push(id),
                Err(reason) => {
                    found.failed.push(ReconcileFailure {
                        name: id.clone(),
                        reason,
                    });
                    registered.push(id);
                }
            }
        }
        if let Err(error) = self.store.record_registered(&registered) {
            found.failed.push(ReconcileFailure {
                name: String::new(),
                reason: error.to_string(),
            });
        }
        found
    }

    /// Removes every task the app registered on this computer (it is being
    /// uninstalled); the schedules stay. The ids removed, or what failed.
    pub fn unregister_all(&self) -> Result<Vec<String>, Vec<ReconcileFailure>> {
        let Ok(system) = &self.system else {
            return Ok(Vec::new());
        };
        let _held = self.held();
        let ids = self.every_task(system);
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        for id in ids {
            match system.scheduler.unregister(&id) {
                Ok(()) => removed.push(id),
                Err(reason) => failed.push(ReconcileFailure { name: id, reason }),
            }
        }
        if failed.is_empty() {
            system.scheduler.tidy();
        }
        let left: Vec<String> = failed.iter().map(|failure| failure.name.clone()).collect();
        // An unreadable record is left as it is.
        if self.store.registered().is_ok() {
            let _ = self.store.record_registered(&left);
        }
        if failed.is_empty() {
            Ok(removed)
        } else {
            Err(failed)
        }
    }

    /// The ids of every task [`Self::unregister_all`] removes: recorded,
    /// of a schedule kept here, or the current user's in the app's own
    /// place in the system's scheduler.
    pub fn tasks_to_unregister(&self) -> Vec<String> {
        let Ok(system) = &self.system else {
            return Vec::new();
        };
        let _held = self.held();
        self.every_task(system)
    }

    fn every_task(&self, system: &System) -> Vec<String> {
        let (all, _) = self.store.all();
        let mut ids = self.store.registered().unwrap_or_default();
        ids.extend(all.into_iter().map(|(_, schedule)| schedule.id));
        ids.retain(|id| is_schedule_id(id));
        // Only those the current user has a task for (one that cannot be
        // looked at is tried, and says why): a data folder two users
        // share can name another user's.
        ids.retain(|id| !matches!(system.scheduler.fingerprint(id), Ok(None)));
        ids.extend(system.scheduler.listed().unwrap_or_default());
        ids.retain(|id| is_schedule_id(id));
        ids.sort();
        ids.dedup();
        ids
    }
}

/// Refused unless what `schedule` runs is in the workspace in `folder`,
/// as its scheduled run would open it: its saved job (and the hosts it
/// runs on within the schedule's limit), or the hosts of a backup.
fn runs_in(schedule: &Schedule, folder: &Path) -> Result<(), SchedulingError> {
    let not_here = |reason: String| SchedulingError::NotHere {
        name: schedule.name.clone(),
        reason,
    };
    let workspace = Workspace::open(folder).map_err(|error| not_here(error.to_string()))?;
    match &schedule.work {
        ScheduledWork::SavedJob { name } => {
            crate::job::saved_job_within(&workspace, name, &schedule.limit)
                .map(drop)
                .map_err(|error| not_here(error.to_string()))
        }
        ScheduledWork::Backup => crate::job::target_of(&workspace, &schedule.limit)
            .map(drop)
            .map_err(|error| not_here(error.to_string())),
    }
}

fn other_folder(schedule: &Schedule) -> SchedulingError {
    SchedulingError::OtherFolder {
        name: schedule.name.clone(),
        folder: schedule.workspace.display().to_string(),
    }
}

fn task_for(settings: &RunnerSettings, schedule: &Schedule) -> Result<SystemTask, SchedulingError> {
    schedule.check()?;
    let arguments = schedule.run().arguments()?;
    let description = format!("{}: {}", schedule.name, schedule.when);
    Ok(system_task(
        settings,
        &schedule.id,
        arguments,
        &schedule.when,
        schedule.since_date(),
        &description,
    )?)
}

/// The schedules folder in the app's local data folder.
pub const SCHEDULES_FOLDER: &str = "schedules";

/// What decides how this copy of the app sets schedules.
#[derive(Debug, Clone)]
pub struct SchedulingPlace {
    /// The app's local data folder (schedules are kept in
    /// [`SCHEDULES_FOLDER`] there).
    pub local_folder: PathBuf,
    /// The app's program (Windows: the task starts it as the relay).
    pub program: PathBuf,
    /// The headless binary beside it.
    pub cli: PathBuf,
    pub install: InstallKind,
    /// The data folder the app was given (`ENODIX_DATA_DIR`), if any.
    pub data_folder: Option<PathBuf>,
    pub product: String,
    /// A test run (`--smoke`): tasks are written to this folder instead of
    /// the system's scheduler.
    pub smoke_folder: Option<PathBuf>,
}

/// Why the portable copy cannot set a schedule.
pub const PORTABLE_REFUSED: &str =
    "this copy of the app is not installed (a portable copy or an AppImage can move, and a \
     schedule would then run nothing): install the app to set schedules";

/// Why schedules cannot be set on macOS yet.
pub const MAC_REFUSED: &str =
    "schedules are not available on macOS yet: how launchd should run them is still to be decided";

/// How schedules are set from `place`: through the system's scheduler
/// (Task Scheduler on Windows, a systemd user timer on Linux) for an
/// installed copy, a folder for a test run, refused on macOS and for a
/// portable copy.
pub fn scheduling_for(place: SchedulingPlace) -> Scheduling {
    let folder = place.local_folder.join(SCHEDULES_FOLDER);
    let runner = if cfg!(windows) {
        Runner::TaskScheduler {
            relay: place.program.clone(),
        }
    } else {
        Runner::Systemd {
            cli: place.cli.clone(),
        }
    };
    // A scheduled run starts in the scheduler's own folder: a data folder
    // given as a relative path is made whole from where the app runs, as
    // the app itself reads it (one that cannot be is refused when a task is
    // written).
    let data_folder = place
        .data_folder
        .clone()
        .map(|folder| std::path::absolute(&folder).unwrap_or(folder));
    let settings = RunnerSettings {
        runner,
        data_folder,
        product: place.product.clone(),
    };
    if let Some(smoke) = place.smoke_folder {
        return Scheduling::new(folder, settings, Box::new(FolderScheduler::new(smoke)));
    }
    if cfg!(target_os = "macos") {
        return Scheduling::unavailable(folder, MAC_REFUSED);
    }
    if place.install == InstallKind::Portable {
        return Scheduling::unavailable(folder, PORTABLE_REFUSED);
    }
    let scheduler: Box<dyn SystemScheduler> = if cfg!(windows) {
        Box::new(TaskScheduler::new(&place.product, folder.join("scratch")))
    } else {
        match SystemdUser::user_units() {
            Some(units) => Box::new(SystemdUser::new(&place.product, units)),
            None => {
                return Scheduling::unavailable(
                    folder,
                    "the user's systemd folder is not known (no HOME): schedules cannot be set",
                )
            }
        }
    };
    Scheduling::new(folder, settings, scheduler)
}
