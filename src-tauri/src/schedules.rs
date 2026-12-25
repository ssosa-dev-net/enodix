//! Schedules (#329): the shell's commands over `enodix_core::schedule`.
//! The core keeps them (this computer's data folder, by workspace id) and
//! registers them with the system's scheduler; here they are listed for the
//! open workspace, planned for review, set, moved to the folder open now
//! when the user says so, and removed. Each command that reaches the
//! system's scheduler runs off the app's main thread.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use enodix_core::credentials::VaultStatus;
use enodix_core::inventory::Limit;
use enodix_core::job::{JobPlan, JobTarget, Unattended};
use enodix_core::schedule::{
    self, schedule_folder, NewSchedule, NextDue, Reconciled, Schedule, ScheduleFolder,
    ScheduledWork, Scheduling,
};
use enodix_core::session::SessionManager;
use enodix_core::workspace::{MadeFor, Workspace};
use serde::Serialize;
use tauri::{Manager, State};

use crate::{no_workspace_id, off_app, read, read_of, AppHandle, Shell, UserPreferences};

/// This computer's schedules, and what the start's check found.
pub(crate) struct Schedules {
    pub(crate) scheduling: Scheduling,
    checked: Mutex<Option<Reconciled>>,
}

impl Schedules {
    pub(crate) fn new(scheduling: Scheduling) -> Self {
        Self {
            scheduling,
            checked: Mutex::new(None),
        }
    }

    fn checked(&self) -> MutexGuard<'_, Option<Reconciled>> {
        self.checked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Checks the registered tasks against the schedules, off the app's start
/// (the system's scheduler may take a while to answer); what it found is
/// listed with the schedules until dismissed.
pub(crate) fn check_at_start(app: AppHandle) {
    std::thread::spawn(move || {
        let schedules = app.state::<Schedules>();
        let found = schedules.scheduling.reconcile();
        if !found.is_empty() {
            *schedules.checked() = Some(found);
        }
    });
}

/// A schedule as the Jobs view shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShownSchedule {
    #[serde(flatten)]
    schedule: Schedule,
    /// When it runs, in words.
    when_text: String,
    next_due: Option<NextDue>,
    /// Whether it runs the folder open now, another copy's, or a folder
    /// the workspace has left.
    folder: ScheduleFolder,
}

/// `schedule` of the workspace `workspace` (an id), as shown with the
/// workspace open from `open`.
fn shown(schedule: Schedule, workspace: &str, open: &Path) -> ShownSchedule {
    ShownSchedule {
        when_text: schedule.when.to_string(),
        next_due: schedule::next_due_here(&schedule.when),
        folder: schedule_folder(&schedule, workspace, open),
        schedule,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SchedulesView {
    /// Why schedules cannot be set here (macOS, a portable copy).
    refused: Option<String>,
    /// The logins are in the vault: nobody can unlock it for a scheduled
    /// run, which is then kept as not run.
    vault: bool,
    schedules: Vec<ShownSchedule>,
    /// What the start's check found, until dismissed.
    checked: Option<Reconciled>,
}

/// The id and folder of the workspace `made_for`, if it is the open one.
pub(crate) fn open_workspace(
    shell: &Shell,
    made_for: &MadeFor,
) -> Result<(String, PathBuf), String> {
    read_of(shell, made_for, id_and_folder)?
}

fn id_and_folder(workspace: &Workspace) -> Result<(String, PathBuf), String> {
    let id = workspace.id().ok_or_else(no_workspace_id)?.to_string();
    Ok((id, workspace.root().to_path_buf()))
}

fn vault_on(shell: &Shell) -> bool {
    shell.credentials.status() != VaultStatus::Off
}

/// The schedules of the open workspace's id, when each is next due, which
/// folder each runs, and whether schedules can be set here. Changes
/// nothing: a schedule set in another copy of the workspace (the same id)
/// is listed as such, never moved here.
#[tauri::command]
pub(crate) async fn schedules_list(app: AppHandle) -> Result<SchedulesView, String> {
    off_app(app, move |app| {
        schedules_list_now(&app.state::<Shell>(), &app.state::<Schedules>())
    })
    .await?
}

fn schedules_list_now(shell: &Shell, schedules: &Schedules) -> Result<SchedulesView, String> {
    let checked = schedules.checked().clone();
    let refused = schedules.scheduling.refused().map(str::to_string);
    let vault = vault_on(shell);
    let Ok(Ok((id, root))) = read(shell, id_and_folder) else {
        return Ok(SchedulesView {
            refused,
            vault,
            schedules: Vec::new(),
            checked,
        });
    };
    let list = schedules
        .scheduling
        .list(&id)
        .map_err(|error| error.to_string())?;
    Ok(SchedulesView {
        refused,
        vault,
        schedules: list
            .into_iter()
            .map(|schedule| shown(schedule, &id, &root))
            .collect(),
        checked,
    })
}

/// Moves the schedule `id` to the folder the workspace is open from now,
/// when the user says so: refused while its own folder still holds the
/// workspace (another copy's schedule).
#[tauri::command]
pub(crate) async fn schedule_move_here(
    app: AppHandle,
    workspace: MadeFor,
    id: String,
) -> Result<ShownSchedule, String> {
    off_app(app, move |app| {
        let (workspace, root) = open_workspace(&app.state::<Shell>(), &workspace)?;
        app.state::<Schedules>()
            .scheduling
            .move_here(&workspace, &id, &root)
            .map(|schedule| shown(schedule, &workspace, &root))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Forgets what the start's check found.
#[tauri::command]
pub(crate) fn schedules_check_dismiss(schedules: State<'_, Schedules>) {
    *schedules.checked() = None;
}

/// What a schedule would run, for the user to review before setting it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SchedulePlan {
    target: JobTarget,
    plan: JobPlan,
    /// The review digest the schedule is set with.
    digest: String,
    vault: bool,
}

/// Plans `work` on `limit` as its scheduled run will, with production
/// hosts and the lines the guard asks about left out unless the user said
/// yes to them, in the workspace `made_for`, if it is the open one.
#[allow(clippy::too_many_arguments)]
fn plan_now(
    shell: &Shell,
    preferences: &UserPreferences,
    manager: &SessionManager,
    made_for: &MadeFor,
    work: &ScheduledWork,
    limit: &Limit,
    production: bool,
    guarded: bool,
) -> Result<(JobTarget, JobPlan), String> {
    let allowed = Unattended {
        production,
        guarded,
        guard_outside_production: preferences.lock().guard_outside_production,
    };
    let (target, mut plan) = {
        // Held: no change of a login comes in between.
        let guard = shell.hold_workspace();
        let workspace = made_for.among(guard.as_ref())?;
        // Its run is another process's, which goes over none of the app's
        // connections (#125).
        let profiles = shell.profiles_apart(workspace);
        schedule::plan(workspace, &profiles, work, limit, &allowed)?
    };
    // Advice: a host whose key is not trusted fails in the scheduled run.
    plan.check_host_keys(&manager.known_hosts());
    Ok((target, plan))
}

#[tauri::command]
pub(crate) async fn schedule_plan(
    app: AppHandle,
    workspace: MadeFor,
    work: ScheduledWork,
    limit: Limit,
    production: bool,
    guarded: bool,
) -> Result<SchedulePlan, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let (target, plan) = plan_now(
            &shell,
            &app.state::<UserPreferences>(),
            &app.state::<SessionManager>(),
            &workspace,
            &work,
            &limit,
            production,
            guarded,
        )?;
        Ok(SchedulePlan {
            target,
            digest: plan.review_digest(),
            plan,
            vault: vault_on(&shell),
        })
    })
    .await?
}

/// Sets `schedule` on the open workspace: planned again, refused if the
/// plan is not the one the user was shown (its digest), then kept and
/// registered with the system's scheduler.
#[tauri::command]
pub(crate) async fn schedule_set(
    app: AppHandle,
    workspace: MadeFor,
    schedule: NewSchedule,
) -> Result<ShownSchedule, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let schedules = app.state::<Schedules>();
        if let Some(reason) = schedules.scheduling.refused() {
            return Err(reason.to_string());
        }
        let (id, root) = open_workspace(&shell, &workspace)?;
        let (_, plan) = plan_now(
            &shell,
            &app.state::<UserPreferences>(),
            &app.state::<SessionManager>(),
            &workspace,
            &schedule.work,
            &schedule.limit,
            schedule.production,
            schedule.guarded,
        )?;
        if !plan
            .review_digest()
            .eq_ignore_ascii_case(schedule.digest.trim())
        {
            return Err(
                "the plan changed since it was shown (the workspace or its logins changed): \
                 review it again"
                    .into(),
            );
        }
        if plan.hosts.is_empty() {
            return Err("no host would run: there is nothing to schedule".into());
        }
        schedules
            .scheduling
            .set_now(&id, &root, schedule)
            .map(|schedule| shown(schedule, &id, &root))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Removes the schedule `id` of the open workspace, and its task.
#[tauri::command]
pub(crate) async fn schedule_remove(
    app: AppHandle,
    workspace: MadeFor,
    id: String,
) -> Result<(), String> {
    off_app(app, move |app| {
        let (workspace, _) = open_workspace(&app.state::<Shell>(), &workspace)?;
        app.state::<Schedules>()
            .scheduling
            .remove(&workspace, &id)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await?
}

/// After the saved job `job` of the workspace `workspace` (its id and
/// folder) was deleted: its schedules in that folder go too. What to tell
/// the user, if anything.
pub(crate) fn job_deleted(
    schedules: &Schedules,
    workspace: Option<&(String, PathBuf)>,
    job: &str,
) -> Option<String> {
    let (workspace, folder) = workspace?;
    match schedules.scheduling.remove_job(workspace, folder, job) {
        Ok(gone) if gone.is_empty() => None,
        Ok(gone) => Some(format!(
            "its {} removed too: {}",
            if gone.len() == 1 {
                "schedule is"
            } else {
                "schedules are"
            },
            names(&gone)
        )),
        Err(error) => Some(error.to_string()),
    }
}

/// After the saved job `from` was renamed `to` in the workspace
/// `workspace` (its id and folder): its schedules in that folder run it
/// under its new name. What to tell the user, if anything.
pub(crate) fn job_renamed(
    schedules: &Schedules,
    workspace: Option<&(String, PathBuf)>,
    from: &str,
    to: &str,
) -> Option<String> {
    let (workspace, folder) = workspace?;
    match schedules.scheduling.rename_job(workspace, folder, from, to) {
        Ok(changed) if changed.is_empty() => None,
        Ok(changed) => Some(format!(
            "its schedules follow the new name: {}",
            names(&changed)
        )),
        Err(error) => Some(error.to_string()),
    }
}

/// After the workspace at `folder` was taken off the known workspaces: its
/// schedules go, the app no longer showing it.
pub(crate) fn workspace_forgotten(schedules: &Schedules, folder: &Path) {
    if let Err(error) = schedules.scheduling.remove_workspace(folder) {
        eprintln!("the schedules of {}: {error}", folder.display());
    }
}

fn names(schedules: &[Schedule]) -> String {
    schedules
        .iter()
        .map(|schedule| format!("{:?}", schedule.name))
        .collect::<Vec<_>>()
        .join(", ")
}
