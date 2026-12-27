//! The kept runs of jobs: listed, read, searched, compared, copied out and
//! deleted. Thin over the core's `enodix_core::job::results`. Each command
//! works off the window's thread (#494).

use std::path::PathBuf;

use enodix_core::activity::{ActivityEntry, ActivityLog};
use enodix_core::diff::DiffLine;
use enodix_core::job::results::by_age::KnownJobs;
use enodix_core::job::results::{OutputRef, RunList, RunStore, SearchHit};
use enodix_core::tables::{table_csv, RunTables, TablePlan};
use enodix_core::workspace::MadeFor;
use serde::Serialize;
use tauri::{Emitter, Manager};

use super::{
    edit_off_main, off_app, read_of, workspace_id, AppHandle, Runs, Shell, UserPreferences,
};

/// The event that tells every window how many job runs were deleted by age
/// (#510): the lists of runs are read again.
const RUNS_DELETED_EVENT: &str = "runs-deleted";

/// The open workspace's kept runs, and which of them still run.
#[derive(Serialize)]
pub(super) struct RunsView {
    #[serde(flatten)]
    list: RunList,
    running: Vec<String>,
    /// As of before they were read ([`RunStore::mark`]).
    mark: String,
}

/// The open workspace's kept runs, newest first (none without an id).
#[tauri::command]
pub(super) async fn job_runs(app: AppHandle) -> Result<RunsView, String> {
    // Off the window's thread: read again every few seconds while a
    // schedule's run goes on (#602).
    off_app(app, move |app| {
        job_runs_now(&app.state::<Shell>(), &app.state::<Runs>())
    })
    .await?
}

/// The id of the open workspace, if it has one.
fn open_workspace_id(shell: &Shell) -> Result<Option<String>, String> {
    let guard = shell.workspace();
    let workspace = guard.as_ref().ok_or("no workspace is open")?;
    Ok(workspace.id().map(str::to_string))
}

fn job_runs_now(shell: &Shell, runs: &Runs) -> Result<RunsView, String> {
    let Some(id) = open_workspace_id(shell)? else {
        return Ok(RunsView {
            list: RunList {
                runs: Vec::new(),
                damaged: Vec::new(),
            },
            running: Vec::new(),
            mark: String::new(),
        });
    };
    Ok(RunsView {
        mark: runs.0.mark(&id).map_err(|error| error.to_string())?,
        list: runs.0.list(&id).map_err(|error| error.to_string())?,
        running: runs.0.running(&id),
    })
}

/// The mark of the open workspace's kept runs as they are now (#602): once it
/// is not the one the runs were listed with, another program (a schedule's)
/// added one, or one it keeps went on or ended.
#[tauri::command]
pub(super) async fn job_runs_mark(app: AppHandle) -> Result<String, String> {
    off_app(app, move |app| {
        open_workspace_id(&app.state::<Shell>())?.map_or(Ok(String::new()), |id| {
            let runs = app.state::<Runs>();
            runs.0.mark(&id).map_err(|error| error.to_string())
        })
    })
    .await?
}

/// What was done on `day` (`YYYY-MM-DD`; none: today) from this computer,
/// newest first: job runs, snippet steps and confirmed pastes (#153).
#[tauri::command]
pub(super) async fn activity_day(
    app: AppHandle,
    day: Option<String>,
) -> Result<Vec<ActivityEntry>, String> {
    off_app(app, move |app| {
        app.state::<ActivityLog>()
            .day(&day.unwrap_or_else(ActivityLog::today))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Asks the kept runs of the workspace `made_for`, if it is the open one,
/// off the window's thread: what a run kept can be large, and a copy of it
/// can go to a slow disk.
async fn ask_runs<T: Send + 'static, E: ToString>(
    app: AppHandle,
    made_for: MadeFor,
    ask: impl FnOnce(&RunStore, &str) -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    off_app(app, move |app| asked_of_runs(app, &made_for, ask)).await?
}

fn asked_of_runs<T, E: ToString>(
    app: &AppHandle,
    made_for: &MadeFor,
    ask: impl FnOnce(&RunStore, &str) -> Result<T, E>,
) -> Result<T, String> {
    let id = workspace_id(&app.state::<Shell>(), made_for)?;
    ask(&app.state::<Runs>().0, &id).map_err(|error| error.to_string())
}

/// One host's output in a kept run of the open workspace.
#[tauri::command]
pub(super) async fn job_run_output(
    app: AppHandle,
    workspace: MadeFor,
    output: OutputRef,
) -> Result<String, String> {
    ask_runs(app, workspace, move |runs, id| runs.output(id, &output)).await
}

/// The hosts of a kept run whose output holds `text`, ignoring case.
#[tauri::command]
pub(super) async fn job_run_search(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
    text: String,
) -> Result<Vec<SearchHit>, String> {
    ask_runs(app, workspace, move |runs, id| runs.search(id, &run, &text)).await
}

/// A line diff of two hosts' output (of one run, or of two).
#[tauri::command]
pub(super) async fn job_compare(
    app: AppHandle,
    workspace: MadeFor,
    old: OutputRef,
    new: OutputRef,
) -> Result<Vec<DiffLine>, String> {
    ask_runs(app, workspace, move |runs, id| runs.compare(id, &old, &new)).await
}

/// The most rows of a table the window is given: it can draw no more, and
/// the CSV file has all.
const TABLE_ROWS: usize = 20_000;

/// A kept run's answers to `command` (its first when none) as a table (#712).
/// The files are read with nothing held.
fn tables(
    app: &AppHandle,
    made_for: &MadeFor,
    run: &str,
    command: Option<&str>,
    most: usize,
) -> Result<RunTables, String> {
    let run = asked_of_runs(app, made_for, |runs, id| runs.run(id, run))?;
    let plan = read_of(&app.state::<Shell>(), made_for, |workspace| {
        TablePlan::new(workspace, run)
    })?;
    plan.read(&app.state::<Runs>().0, command, most)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn job_run_table(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
    command: Option<String>,
) -> Result<RunTables, String> {
    off_app(app, move |app| {
        tables(app, &workspace, &run, command.as_deref(), TABLE_ROWS)
    })
    .await?
}

/// Writes all of the table of `command` to the file the user picked, as CSV.
#[tauri::command]
pub(super) async fn job_run_table_export(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
    command: String,
    path: PathBuf,
) -> Result<(), String> {
    edit_off_main(app, move |app| {
        let found = tables(app, &workspace, &run, Some(&command), usize::MAX)?;
        let table = found.table.ok_or("the run has no such table any more")?;
        enodix_core::scrollback::save_text(&path, &table_csv(&table))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Copies a kept run into `folder`; the copy's path.
#[tauri::command]
pub(super) async fn job_run_export(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
    folder: PathBuf,
) -> Result<String, String> {
    // The app quits once the copy is whole.
    let copy = edit_off_main(app, move |app| {
        asked_of_runs(app, &workspace, |runs, id| runs.export(id, &run, &folder))
    })
    .await??;
    Ok(copy.display().to_string())
}

/// Deletes a kept run from disk; refused while it runs or is copied.
#[tauri::command]
pub(super) async fn job_run_delete(
    app: AppHandle,
    workspace: MadeFor,
    run: String,
) -> Result<(), String> {
    // The log folder that is told (#495) can be on another computer.
    ask_runs(app, workspace, move |runs, id| runs.delete(id, &run)).await
}

/// The saved jobs of the open workspace, whose newest runs stay whatever
/// their age.
fn known_jobs(app: &AppHandle) -> Option<KnownJobs> {
    let shell = app.state::<Shell>();
    let guard = shell.workspace();
    guard.as_ref().and_then(KnownJobs::of)
}

/// Deletes the job runs older than the preference keeps (#510), on a thread
/// of its own, and tells every window if any went.
pub(super) fn delete_old_runs(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (Some(preferred), Some(runs)) =
            (app.try_state::<UserPreferences>(), app.try_state::<Runs>())
        else {
            return;
        };
        let days = preferred.lock().run_keep_days;
        let old = runs.0.delete_older_than(days, known_jobs(&app).as_ref());
        for error in &old.failed {
            eprintln!("an old job run could not be deleted: {error}");
        }
        if old.deleted > 0 {
            let _ = app.emit(RUNS_DELETED_EVENT, old.deleted);
        }
    });
}

/// How many job runs keeping them for `days` days would delete now (#510):
/// asked before the preference is saved.
#[tauri::command]
pub(super) async fn job_runs_older_than(app: AppHandle, days: u32) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Runs>()
            .0
            .count_older_than(days, known_jobs(&app).as_ref())
    })
    .await
    .map_err(|error| error.to_string())
}
