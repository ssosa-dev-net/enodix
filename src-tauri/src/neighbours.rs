//! The neighbour list (#684): the shell's commands over
//! `enodix_core::neighbours`, and the clock of its refresh. The search
//! itself is a job (`job_plan`, `job_start`). Nothing but `neighbours_add`,
//! which the user presses a button for, changes the workspace.

use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::job::results::RunStore;
use enodix_core::job::{self, JobOptions, JobStep, NeighbourSearch};
use enodix_core::neighbours::{
    self, AddPlan, AddReport, NeighbourList, NeighbourStore, NewHost, FOLDER, REFRESH_TITLE,
};
use enodix_core::session::SessionManager;
use enodix_core::workspace::{HostId, HostMove, MadeFor, Workspace};
use tauri::{Manager, State};

use crate::{follow_job, workspace_id, AppHandle, Edited, Runs, Shell, UserPreferences};

/// How often the clock looks whether a refresh is due.
const REFRESH_CHECK: Duration = Duration::from_secs(5 * 60);
/// The least time between two refreshes, whatever became of the first.
const REFRESH_REST: Duration = Duration::from_secs(60 * 60);

/// Where neighbours are kept: per user, outside every workspace.
pub(crate) struct Neighbours(pub(crate) NeighbourStore);

impl Neighbours {
    pub(crate) fn in_folder(local: &Path) -> Self {
        Self(NeighbourStore::new(local.join(FOLDER)))
    }
}

/// What the searched hosts of the workspace told of, beside its hosts as
/// they are now.
#[tauri::command]
pub(crate) async fn neighbours_list(
    app: AppHandle,
    workspace: MadeFor,
) -> Result<NeighbourList, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let shell = app.state::<Shell>();
        let id = workspace_id(&shell, &workspace)?;
        let searched = app
            .state::<Neighbours>()
            .0
            .searched(&id)
            .map_err(|error| error.to_string())?;
        let guard = shell.workspace();
        let workspace = workspace.among(guard.as_ref())?;
        Ok(NeighbourList::of(workspace, &searched))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Forgets the neighbours of the workspace's hosts.
#[tauri::command]
pub(crate) async fn neighbours_clear(app: AppHandle, workspace: MadeFor) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = workspace_id(&app.state::<Shell>(), &workspace)?;
        let neighbours = app.state::<Neighbours>();
        neighbours.0.clear(&id).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// What adding `devices` to `folder` would write; writes nothing.
#[tauri::command]
pub(crate) fn neighbours_add_plan(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    folder: String,
    devices: Vec<NewHost>,
) -> Result<AddPlan, String> {
    let guard = shell.workspace();
    let workspace = workspace.among(guard.as_ref())?;
    neighbours::plan_add(workspace, &folder, &devices).map_err(|error| error.to_string())
}

/// Adds `devices` as hosts, as the plan with the digest `shown` said.
#[tauri::command]
pub(crate) fn neighbours_add(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    folder: String,
    devices: Vec<NewHost>,
    shown: String,
) -> Result<Edited<AddReport>, String> {
    let mut guard = shell.hold_workspace();
    let workspace = workspace.among_mut(guard.as_mut())?;
    let report =
        neighbours::add(workspace, &folder, &devices, &shown).map_err(|error| error.to_string())?;
    // The user saw their addresses and wanted them.
    let added: Vec<HostId> = (report.hosts.iter())
        .filter_map(|host| host.id.clone())
        .collect();
    if let Err(error) = shell.places.see_hosts(workspace, &added) {
        eprintln!("cannot keep the added hosts as seen: {error}");
    }
    Ok(Edited {
        workspace: shell.view(workspace),
        result: report,
    })
}

/// Lets what is kept follow hosts that were renamed or moved. One that
/// cannot is only searched again.
pub(crate) fn follow_moves(app: &AppHandle, workspace: &Workspace, moves: &[HostMove]) {
    let Some(id) = workspace.id() else {
        return;
    };
    if let Err(error) = app.state::<Neighbours>().0.move_hosts(id, moves) {
        eprintln!("the neighbours of the moved hosts stay under their old names: {error}");
    }
}

/// Brings the neighbour list up to date by itself as long as the app runs,
/// if and as often as this computer's preferences say; off as it starts.
pub(crate) fn refresh_in_time(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last: Option<Instant> = None;
        loop {
            std::thread::sleep(REFRESH_CHECK);
            if last.is_some_and(|last| last.elapsed() < REFRESH_REST) {
                continue;
            }
            match refresh_now(&app) {
                Ok(false) => {}
                Ok(true) => last = Some(Instant::now()),
                Err(error) => {
                    eprintln!("the neighbour list is not refreshed: {error}");
                    last = Some(Instant::now());
                }
            }
        }
    });
}

/// Starts the refresh of the open workspace, if one is due; whether it did.
pub(crate) fn refresh_now(app: &AppHandle) -> Result<bool, String> {
    let hours = app
        .state::<UserPreferences>()
        .lock()
        .neighbour_refresh_hours;
    if hours == 0 {
        return Ok(false);
    }
    let shell = app.state::<Shell>();
    let manager = app.state::<SessionManager>();
    let store = app.state::<Neighbours>().0.clone();
    let runs: RunStore = app.state::<Runs>().0.clone().with_schedule(REFRESH_TITLE);
    let logins_as_of = manager.logins_generation();
    let (root, id, target, mut plan, held_logins) = {
        // Held: no change of a login comes in between.
        let guard = shell.hold_workspace();
        let Some(workspace) = guard.as_ref() else {
            return Ok(false);
        };
        let Some(id) = workspace.id().map(str::to_string) else {
            return Ok(false);
        };
        let searched = store.searched(&id).map_err(|error| error.to_string())?;
        let profiles = shell.profiles(workspace);
        let older_than = Duration::from_secs(u64::from(hours) * 60 * 60);
        let planned = job::plan_refresh(
            workspace,
            &profiles,
            &searched,
            older_than,
            &shell.approvals,
        )
        .map_err(|error| error.to_string())?;
        let Some((target, plan)) = planned else {
            return Ok(false);
        };
        // A password that a host refused is not sent again (#488).
        let held = runs.held_logins(
            &id,
            &target,
            &JobStep::Neighbours,
            &plan.login_profiles(),
            |profile| profiles.changed_at(profile),
        );
        let root = workspace.root().display().to_string();
        (root, id, target, plan, held)
    };
    let mut options = JobOptions {
        neighbours: Some(NeighbourSearch {
            store,
            by_hand: false,
        }),
        approvals: shell.approvals.clone(),
        logins_as_of: Some(logins_as_of),
        held_logins,
        ..JobOptions::default()
    };
    job::check(&plan, &options).map_err(|error| error.to_string())?;
    let recorder = runs
        .begin(&id, &target, &plan)
        .map_err(|error| error.to_string())?;
    options.recorded = recorder.recorded();
    let runtime = tauri::async_runtime::handle();
    let _runtime = runtime.inner().enter();
    let job = job::start(&manager, plan.clone(), options).map_err(|error| error.to_string())?;
    for host in &mut plan.hosts {
        host.lines.clear();
    }
    follow_job(app, job, recorder, root, target, plan, REFRESH_TITLE.into());
    Ok(true)
}
