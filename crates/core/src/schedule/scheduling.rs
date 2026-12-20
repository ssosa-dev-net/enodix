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
//! - [`Scheduling::reconcile`], at the app's start: a schedule whose task
//!   is gone is registered again, one whose task differs from what it
//!   would be now (the app moved, say) is registered over it, and a task
//!   the app recorded that no schedule has any more is removed. Each is
//!   reported.
//! - [`Scheduling::unregister_all`], when the app is uninstalled: every
//!   task goes; the schedules stay with the data, and a later install
//!   registers them again at its first start.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::stored::{new_schedule_id, Schedule, ScheduleStore, StoreError};
use super::system::{FolderScheduler, SystemScheduler, SystemdUser, TaskScheduler};
use super::task::{system_task, Runner, RunnerSettings, SystemTask, TaskProblem};
use super::{ScheduleError, ScheduleWhen, ScheduledWork};
use crate::inventory::Limit;
use crate::names;
use crate::update::InstallKind;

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
    /// Schedules whose workspace folder is not there any more (left as
    /// they are: their runs fail until it is back or they are removed).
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
                if !before.iter().any(|schedule| &schedule.id == id) {
                    return Err(SchedulingError::NoSuchSchedule);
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
    /// `workspace` (it was deleted), and their tasks: the ones removed.
    pub fn remove_job(&self, workspace: &str, job: &str) -> Result<Vec<Schedule>, SchedulingError> {
        let folded = names::folded(job.trim());
        let _held = self.held();
        let gone = self.take(workspace, |schedule| {
            schedule.job().map(|name| names::folded(name.trim())) == Some(folded.clone())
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
            .filter(|(_, schedule)| schedule.workspace == folder)
            .map(|(workspace, _)| workspace)
            .collect();
        workspaces.dedup();
        for workspace in workspaces {
            gone.extend(self.take(workspace, |schedule| schedule.workspace == folder)?);
        }
        self.unregister_each(&gone)?;
        Ok(gone)
    }

    /// Follows a saved job's rename in the workspace `workspace`: its
    /// schedules run it under its new name (registered again): the ones
    /// changed.
    pub fn rename_job(
        &self,
        workspace: &str,
        from: &str,
        to: &str,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let folded = names::folded(from.trim());
        self.change_each(workspace, |schedule| match &mut schedule.work {
            ScheduledWork::SavedJob { name } if names::folded(name.trim()) == folded => {
                *name = to.to_string();
                true
            }
            _ => false,
        })
    }

    /// Follows the workspace `workspace` (an id) to the folder it is open
    /// from now (it was moved, or opened from another path): its schedules
    /// run it there (registered again): the ones changed.
    pub fn follow_workspace(
        &self,
        workspace: &str,
        folder: &Path,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        self.change_each(workspace, |schedule| {
            if schedule.workspace == folder {
                return false;
            }
            schedule.workspace = folder.to_path_buf();
            true
        })
    }

    /// Changes the schedules of `workspace` that `change` changes (it says
    /// so), keeps them and registers them again; as they were if one is
    /// refused.
    fn change_each(
        &self,
        workspace: &str,
        change: impl Fn(&mut Schedule) -> bool,
    ) -> Result<Vec<Schedule>, SchedulingError> {
        let _held = self.held();
        let before = self.store.list(workspace)?;
        let mut after = before.clone();
        let mut changed = Vec::new();
        for schedule in &mut after {
            if change(schedule) {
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
        for (task, schedule) in tasks.iter().zip(&changed) {
            if let Err(reason) = system.scheduler.register(task) {
                let _ = self.store.keep(workspace, &before);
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

    /// Changes the record of the tasks registered.
    fn record(&self, change: impl FnOnce(&mut Vec<String>)) {
        let mut ids = self.store.registered().unwrap_or_default();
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
        for error in errors {
            found.failed.push(ReconcileFailure {
                name: String::new(),
                reason: error.to_string(),
            });
        }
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
        // A task recorded that no schedule has any more.
        for id in self.store.registered().unwrap_or_default() {
            if all.iter().any(|(_, schedule)| schedule.id == id) {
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
        let (all, _) = self.store.all();
        let mut ids = self.store.registered().unwrap_or_default();
        ids.extend(all.into_iter().map(|(_, schedule)| schedule.id));
        ids.sort();
        ids.dedup();
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        for id in ids {
            match system.scheduler.unregister(&id) {
                Ok(()) => removed.push(id),
                Err(reason) => failed.push(ReconcileFailure { name: id, reason }),
            }
        }
        let left: Vec<String> = failed.iter().map(|failure| failure.name.clone()).collect();
        let _ = self.store.record_registered(&left);
        if failed.is_empty() {
            Ok(removed)
        } else {
            Err(failed)
        }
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
    let settings = RunnerSettings {
        runner,
        data_folder: place.data_folder.clone(),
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
