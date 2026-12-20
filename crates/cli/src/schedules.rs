//! `unregister-schedules --yes` (#329): removes from the system's scheduler
//! every task the app registered on this computer for its schedules: those
//! of this data folder, and every one in the product's own place (Task
//! Scheduler's folder named after it, the user's systemd units named
//! `<product>-schedule-<id>`), whichever data folder set it, and nothing
//! outside it. The uninstaller runs it; on Linux the user runs it before
//! removing the package (a system package cannot reach each user's systemd
//! units).

use std::path::PathBuf;

use enodix_core::job::script::ScriptTargets;
use enodix_core::launch::DATA_DIR_VARIABLE;
use enodix_core::schedule::{scheduling_for, SchedulingPlace};
use enodix_core::update::InstallKind;

use crate::credentials::{local_folder, PRODUCT, TEST_RUN_OPTION};
use crate::{print, unknown_option, Failure, NAME};

/// Where a test run (`--test-run`) keeps the task files it stands for the
/// system's scheduler with, in the data folder.
pub const TEST_TASKS_FOLDER: &str = "test-scheduled-tasks";

/// `unregister-schedules [--yes]`; a test run never reaches the system's
/// scheduler: it removes the files in [`TEST_TASKS_FOLDER`] instead.
pub fn unregister(args: &[String], test_run: bool) -> Result<(), Failure> {
    let confirmed = match args {
        [] => false,
        [yes] if yes == "--yes" => true,
        [yes, extra, ..] if yes == "--yes" => {
            return Err(Failure::Usage(format!("unexpected argument {extra:?}")))
        }
        [option, ..] if option.starts_with('-') => return Err(unknown_option(option)),
        [extra, ..] => return Err(Failure::Usage(format!("unexpected argument {extra:?}"))),
    };
    if ScriptTargets::from_environment().is_some() {
        return Err(Failure::Error(
            "this runs for a script job, and removes no scheduled task".into(),
        ));
    }
    let program = std::env::current_exe()
        .map_err(|error| Failure::Error(format!("cannot tell where this program is: {error}")))?;
    let local_folder = local_folder()?;
    let test_tasks = test_run.then(|| local_folder.join(TEST_TASKS_FOLDER));
    if let Some(folder) = &test_tasks {
        eprintln!(
            "{NAME}: test run ({TEST_RUN_OPTION}): the task files in {}, not the system's scheduler",
            folder.display()
        );
    }
    // Only removing: what a task would start does not matter here.
    let scheduling = scheduling_for(SchedulingPlace {
        local_folder,
        program: program.clone(),
        cli: program,
        // Removing is right for any copy: only setting is refused to a
        // portable one.
        install: InstallKind::Installed,
        data_folder: std::env::var_os(DATA_DIR_VARIABLE).map(PathBuf::from),
        product: PRODUCT.to_string(),
        smoke_folder: test_tasks,
    });
    if let Some(reason) = scheduling.refused() {
        return print(&format!("{reason}: nothing to remove\n"));
    }
    // Recorded here, of a schedule kept here, or in the product's own
    // place in the system's scheduler (set from another data folder).
    let ids = scheduling.tasks_to_unregister();
    if !confirmed {
        if ids.is_empty() {
            return print(&format!(
                "{PRODUCT} has registered no scheduled task here\n"
            ));
        }
        return Err(Failure::Error(format!(
            "this would remove {} {PRODUCT} registered for its schedules; nothing was removed: \
             run it with --yes to remove them",
            tasks(ids.len())
        )));
    }
    match scheduling.unregister_all() {
        Ok(removed) => print(&format!(
            "removed {}; the schedules stay, and {PRODUCT} registers them again when it next starts\n",
            tasks(removed.len())
        )),
        Err(failed) => Err(Failure::Error(format!(
            "could not remove {}: {}",
            tasks(failed.len()),
            failed
                .iter()
                .map(|failure| format!("{} ({})", failure.name, failure.reason))
                .collect::<Vec<_>>()
                .join("; ")
        ))),
    }
}

fn tasks(count: usize) -> String {
    if count == 1 {
        "1 scheduled task".to_string()
    } else {
        format!("{count} scheduled tasks")
    }
}
