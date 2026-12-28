//! A snippet's steps on an open session (#23): what they will do, for the
//! confirmation, and running and stopping them. The run is the core's
//! (`enodix_core::steps`); its events go to the window over a `Channel`.

use std::collections::BTreeMap;

use enodix_core::guard::{CommandGuard, GuardHit};
use enodix_core::script_sessions::ScriptSessions;
use enodix_core::session::{SessionId, SessionManager, SessionRecords};
use enodix_core::steps::{Permission, RunEvent, StepRuns, StepsPlan};
use enodix_core::template::Variables;
use enodix_core::workspace::{Environment, ExpandError, MadeFor};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::State;

use crate::{read_of, session_windows, Shell, Tabs, UserPreferences};

/// The steps of a snippet as the confirmation shows them.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum StepsPreview {
    /// What they will do, one line each, and whether the user is asked.
    #[serde(rename_all = "camelCase")]
    Ready {
        preview: Vec<String>,
        /// How many steps there are.
        count: usize,
        /// Whether the user confirms them first (the paste rule: always on
        /// production; and a line the command guard knows, #120).
        confirm: bool,
        /// The lines sent that run a command the command guard knows
        /// (#120), for the question to name.
        guarded: Vec<GuardHit>,
        environment: Option<Environment>,
        /// What identifies these steps as shown: `steps_start` takes it
        /// back, and refuses steps that differ.
        digest: String,
        /// The characters of the lines the session's encoding cannot hold,
        /// by code (empty: none). The core refuses to run steps with any.
        unencodable_shown: String,
    },
    /// Ask the user for these variables first.
    Missing { names: Vec<String> },
}

/// A snippet's steps as planned, and the safety and command guard of the
/// session's host.
type Planned = (
    Result<StepsPlan, ExpandError>,
    enodix_core::paste::PasteSafety,
    CommandGuard,
);

/// The snippet `name`'s steps for the session `id`, filled from its host
/// (while the open workspace is its own) and `answers`, and the safety and
/// command guard of the session's host.
fn plan(
    shell: &Shell,
    records: &SessionRecords,
    workspace: &MadeFor,
    id: u64,
    name: &str,
    answers: BTreeMap<String, String>,
) -> Result<Planned, String> {
    let answers: Variables = answers.into_iter().collect();
    read_of(shell, workspace, |workspace| {
        let host = session_windows::snippet_host(records, workspace, id);
        let safety = records.paste_safety(SessionId(id), Some(workspace));
        let guard = records.command_guard(SessionId(id), Some(workspace));
        let platform = host
            .as_ref()
            .and_then(|host| workspace.host_platform_listed(host));
        (
            workspace
                .plan_snippet_steps(name, host.as_ref(), &answers)
                .map(|plan| plan.answering_pager_of(platform, &shell.approvals)),
            safety,
            guard,
        )
    })
}

/// What the steps of the snippet `name` will do on the session `id`, for
/// the user to check before they run; or the variables to ask for first.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(super) fn steps_preview(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    preferred: State<'_, UserPreferences>,
    manager: State<'_, SessionManager>,
    scripts: State<'_, ScriptSessions>,
    workspace: MadeFor,
    id: u64,
    name: String,
    answers: BTreeMap<String, String>,
) -> Result<StepsPreview, String> {
    scripts.no_line_left(SessionId(id))?;
    let (planned, safety, guard) = plan(&shell, &records, &workspace, id, &name, answers)?;
    match planned {
        Ok(plan) => Ok(StepsPreview::Ready {
            preview: plan.preview(),
            count: plan.len(),
            // The core's rule, as `steps_start` holds it to.
            confirm: permission(
                &preferred,
                safety,
                guard.clone(),
                String::new(),
                false,
                false,
            )
            .asks(&plan),
            guarded: plan.guarded(&guard),
            environment: safety.environment,
            digest: plan.digest(),
            unencodable_shown: plan
                .unencodable_shown(manager.encoding(SessionId(id)).unwrap_or(safety.encoding)),
        }),
        Err(ExpandError::Missing(missing)) => Ok(StepsPreview::Missing {
            names: missing.names,
        }),
        Err(error) => Err(error.to_string()),
    }
}

/// Runs the steps of the snippet `name` on the session `id`; their events
/// go to `on_event`, the last saying how the run ended. `previewed`: the
/// digest of the steps the user was shown; `confirmed`: the user said yes
/// to them. The core refuses steps that differ from those shown, unconfirmed
/// ones where they are confirmed, a session of the multi-send group, and a
/// session that runs steps already.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(super) async fn steps_start(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    preferred: State<'_, UserPreferences>,
    manager: State<'_, SessionManager>,
    tabs: State<'_, Tabs>,
    runs: State<'_, StepRuns>,
    scripts: State<'_, ScriptSessions>,
    workspace: MadeFor,
    id: u64,
    name: String,
    answers: BTreeMap<String, String>,
    previewed: String,
    confirmed: bool,
    on_event: Channel<RunEvent>,
) -> Result<(), String> {
    if manager.runs_here(SessionId(id)) {
        let asks = read_of(&shell, &workspace, |workspace| {
            shell.approvals.local_snippet_question(workspace, &name)
        })?;
        if asks.is_some() {
            return Err(format!(
                "{name} was not approved to run on this computer: send it again"
            ));
        }
    }
    let (planned, safety, guard) = plan(&shell, &records, &workspace, id, &name, answers)?;
    let plan = planned.map_err(|error| error.to_string())?;
    let in_group = tabs.lock().member_showing(SessionId(id)).is_some();
    let permission = permission(&preferred, safety, guard, previewed, confirmed, in_group);
    // Steps take the session back from a script that drives it (#161), but
    // not those that would not start.
    runs.may_start(&manager, SessionId(id), &plan, &permission)
        .map_err(|error| error.to_string())?;
    scripts.before_steps(SessionId(id))?;
    runs.start(&manager, SessionId(id), plan, &permission, move |event| {
        let _ = on_event.send(event);
    })
    .map_err(|error| error.to_string())?;
    // From one it was granted to meanwhile.
    scripts.steps_started(SessionId(id));
    Ok(())
}

/// What a run of steps may start on, with the user's preferences.
fn permission(
    preferred: &UserPreferences,
    safety: enodix_core::paste::PasteSafety,
    guard: CommandGuard,
    previewed: String,
    confirmed: bool,
    in_group: bool,
) -> Permission {
    let preferences = preferred.lock();
    Permission {
        safety,
        confirm_multi_line: preferences.confirm_multi_line_paste,
        previewed,
        confirmed,
        in_group,
        guard,
        guard_outside_production: preferences.guard_outside_production,
    }
}

/// Stops the steps running on the session `id`; false if none were.
#[tauri::command]
pub(super) fn steps_stop(runs: State<'_, StepRuns>, id: u64) -> bool {
    runs.stop(SessionId(id))
}

/// What is wrong with steps being written in the snippet editor, field by
/// field (#162): the core's own check, nothing else; it touches neither the
/// workspace nor a session. Empty: they can be saved.
#[tauri::command]
pub(super) fn steps_check(
    steps: enodix_core::steps::Steps,
) -> Vec<enodix_core::steps::StepProblem> {
    steps.check()
}
