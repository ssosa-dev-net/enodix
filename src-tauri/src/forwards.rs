//! The Port forwards tab's commands (#126): thin over the core's
//! `enodix_core::session::ForwardConnections`, which opens a host's port
//! forwards on a connection of their own, with no terminal. A connection's
//! events reach the interface on a `Channel`; it belongs to the app, is
//! closed when its tab closes (`host_forwards_close`), and all are closed
//! with the main window, the only one that shows the tab.

use enodix_core::credentials::{AddressChange, ProfileError, Profiles};
use enodix_core::session::{
    ForwardConnectionEvent, ForwardConnectionId, ForwardConnections, ForwardStatus,
    HostKeyDecision, HostWay, QuestionId, RemoteForwardDecision, TypedLogin,
};
use enodix_core::workspace::{HostId, MadeFor};
use tauri::ipc::Channel;
use tauri::State;

use super::{
    read_of, with_profiles_of, Prompted, ReconnectFailure, Shell, WebviewWindow, MAIN_WINDOW,
};

/// The open connections of the Port forwards tabs.
pub(super) struct ForwardTabs {
    pub(super) connections: ForwardConnections,
}

/// The forwards a connection to the open workspace's host `host` would
/// open, none of them open yet: empty when it has none. Refused, saying
/// why, for a host not reached over SSH.
#[tauri::command]
pub(super) async fn host_forwards_planned(
    shell: State<'_, Shell>,
    tabs: State<'_, ForwardTabs>,
    workspace: MadeFor,
    host: HostId,
) -> Result<Vec<ForwardStatus>, String> {
    with_profiles_of(&shell, &workspace, |profiles| {
        profiles.forwards_refusal(&host)
    })?;
    read_of(&shell, &workspace, |workspace| {
        tabs.connections.planned(workspace, &host)
    })?
    .map_err(|error| error.to_string())
}

/// Connects to the open workspace's host `host` and opens its port
/// forwards: with `credentials` the user typed, else with the ones typed
/// for `before` if the core kept them (refused, as a terminal's reconnect
/// is, while they would go to a new address the user has not `confirmed`),
/// else with its stored profile. `before` is the tab's connection until
/// now, which this one replaces. Its events arrive on `on_event`.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(super) async fn host_forwards_open(
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, ForwardTabs>,
    workspace: MadeFor,
    host: HostId,
    credentials: Option<Prompted>,
    before: Option<ForwardConnectionId>,
    confirmed: Option<Vec<AddressChange>>,
    on_event: Channel<ForwardConnectionEvent>,
) -> Result<ForwardConnectionId, ReconnectFailure> {
    if window.label() != MAIN_WINDOW {
        return Err(
            String::from("port forwards without a terminal open in the main window").into(),
        );
    }
    let typed =
        credentials.map(|Prompted { username, password }| TypedLogin { username, password });
    // A lock while the login is read keeps nothing of it (#96).
    let as_of = tabs.connections.locks();
    // Held until the connection is there, so that a rename finds it, and no
    // change of its login comes in between.
    let guard = shell.hold_workspace();
    let open = workspace.among(guard.as_ref()).map_err(String::from)?;
    let profiles = shell.profiles(open);
    let worked_out = |profiles: &Profiles<'_>| {
        profiles.forwards_refusal(&host)?;
        let again = before.filter(|_| typed.is_none()).and_then(|before| {
            let confirmed = confirmed.as_deref().unwrap_or_default();
            tabs.connections.again(before, profiles, confirmed)
        });
        let session = match again {
            Some(Ok(session)) => session,
            Some(Err(refused)) => return Ok(Err(refused)),
            None => profiles.host_session(&host, HostWay::Ssh { typed })?,
        };
        let forwards = profiles
            .workspace()
            .resolve_host(&host)
            .map(|host| host.port_forwards())
            .unwrap_or_default();
        Ok(Ok((session, forwards)))
    };
    let (session, forwards) =
        worked_out(&profiles).map_err(|error: ProfileError| error.to_string())??;
    let (id, mut events) = tabs
        .connections
        .open(session, forwards, as_of, before)
        .map_err(|error| error.to_string())?;
    drop(guard);
    tauri::async_runtime::spawn(async move {
        while let Some(event) = events.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });
    Ok(id)
}

/// Answers the login prompt `question` of connection `id`: dropped in the
/// core if another question waits by then.
#[tauri::command]
pub(super) fn host_forwards_answer(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
    question: QuestionId,
    answers: Vec<String>,
) {
    tabs.connections.answer_prompt(id, question, answers);
}

/// Decides the host-key question `question` of connection `id`.
#[tauri::command]
pub(super) fn host_forwards_decide_host_key(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
    question: QuestionId,
    decision: HostKeyDecision,
) {
    tabs.connections.decide_host_key(id, question, decision);
}

/// Answers whether to open the forward the question `question` of
/// connection `id` showed as `spec` (#350): dropped in the core if another
/// question waits by then, or it showed another forward.
#[tauri::command]
pub(super) fn host_forwards_decide(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
    question: QuestionId,
    spec: String,
    decision: RemoteForwardDecision,
) {
    tabs.connections
        .decide_forward(id, question, &spec, decision);
}

/// Gives up the login of connection `id`.
#[tauri::command]
pub(super) fn host_forwards_cancel(tabs: State<'_, ForwardTabs>, id: ForwardConnectionId) {
    tabs.connections.cancel(id);
}

/// Opens the stopped or failed forward `name` over connection `id`, asking
/// first if the user has not approved it.
#[tauri::command]
pub(super) fn host_forwards_start(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
    name: String,
) {
    tabs.connections.start_forward(id, &name);
}

/// Stops the forward `name` of connection `id`; whether it was listening.
#[tauri::command]
pub(super) async fn host_forwards_stop(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
    name: String,
) -> Result<bool, String> {
    Ok(tabs.connections.stop_forward(id, &name).await)
}

/// Closes connection `id` and every port it opened.
#[tauri::command]
pub(super) async fn host_forwards_close(
    tabs: State<'_, ForwardTabs>,
    id: ForwardConnectionId,
) -> Result<(), String> {
    tabs.connections.close(id).await;
    Ok(())
}
