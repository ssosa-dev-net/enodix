//! "Check the free space of every device first" of a file job's pre-flight
//! (#686): the core's [`job::check_space`] over the kept plan, its answers
//! passed on to the interface on a `Channel`. The rules are the core's.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use enodix_core::job::{self, GuardAnswer, JobCanceller, JobOptions, PlanId, SpaceEvent};
use enodix_core::session::SessionManager;
use enodix_core::workspace::HostId;
use tauri::ipc::Channel;
use tauri::{Manager, State};

use super::{AppHandle, JobPlans, Shell, UserPreferences};

/// The checks under way, to cancel them.
#[derive(Default)]
pub(super) struct SpaceChecks(Mutex<UnderWay>);

#[derive(Default)]
struct UnderWay {
    last: u64,
    checks: HashMap<u64, JobCanceller>,
}

impl SpaceChecks {
    fn lock(&self) -> MutexGuard<'_, UnderWay> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Cancels every check: the window that showed them starts afresh.
    pub(super) fn cancel_all(&self) {
        for (_, check) in self.lock().checks.drain() {
            check.cancel();
        }
    }
}

/// Asks every host of the kept plan `plan` how much room it has, sending no
/// file: refused as `job_start` would refuse the plan. Returns the check's
/// number, to cancel it by; what it finds arrives on `on_event`, and the
/// plan stays, to be started.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(super) async fn job_space_check(
    app: AppHandle,
    shell: State<'_, Shell>,
    preferred: State<'_, UserPreferences>,
    manager: State<'_, SessionManager>,
    plans: State<'_, JobPlans>,
    checks: State<'_, SpaceChecks>,
    plan: PlanId,
    confirmed_production: Vec<HostId>,
    confirmed_guarded: Option<bool>,
    parallel: Option<usize>,
    previewed: Option<String>,
    go_on_anyway: Option<bool>,
    on_event: Channel<SpaceEvent>,
) -> Result<u64, String> {
    let guard = GuardAnswer {
        confirmed: confirmed_guarded.unwrap_or(false),
        outside_production: preferred.lock().guard_outside_production,
    };
    let kept = plans
        .lock()
        .ready(plan, &confirmed_production, guard)
        .map_err(|refused| refused.to_string())?
        .clone();
    let options = JobOptions {
        parallel: parallel.unwrap_or(kept.plan.default_parallel),
        approvals: shell.approvals.clone(),
        previewed,
        logins_as_of: kept.logins_as_of,
        go_on_anyway: go_on_anyway.unwrap_or(false),
        ..JobOptions::default()
    };
    let mut check =
        job::check_space(&manager, &kept.plan, &options).map_err(|error| error.to_string())?;
    // The hosts' logins wait with the check now.
    drop(kept);
    let id = {
        let mut checks = checks.lock();
        checks.last += 1;
        let id = checks.last;
        checks.checks.insert(id, check.canceller());
        id
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = check.next().await {
            // The window is gone, and nobody decides on the answers.
            if on_event.send(event).is_err() {
                check.canceller().cancel();
                break;
            }
        }
        app.state::<SpaceChecks>().lock().checks.remove(&id);
    });
    Ok(id)
}

/// Cancels the check `check`; nothing happens if it has ended.
#[tauri::command]
pub(super) fn job_space_cancel(checks: State<'_, SpaceChecks>, check: u64) {
    if let Some(check) = checks.lock().checks.get(&check) {
        check.cancel();
    }
}
