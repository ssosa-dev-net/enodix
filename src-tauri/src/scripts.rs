//! Live sessions a script drives (#161): the core's
//! [`ScriptSessions`], given the app's state, offered over the credential
//! agent, and the commands the window answers its questions with. The
//! decisions are the core's; this only tells it what the app holds.

use std::sync::Arc;

use enodix_core::activity::ActivityLog;
use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentServer, CredentialStore, VaultStatus,
};
use enodix_core::paste::{PasteRules, SessionNow};
use enodix_core::script_sessions::{RunGrants, ScriptQuestion, ScriptSessions, ScriptSessionsHost};
use enodix_core::session::{SessionId, SessionManager, SessionRecord, SessionRecords};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::{Shell, UserPreferences, MAIN_WINDOW};

/// Sent to the main window with each question from a script (a
/// [`ScriptQuestion`]), answered by `script_session_answer`.
pub(super) const SCRIPT_QUESTION_EVENT: &str = "script-session-question";

/// Sent to the main window with a question's id when it closed unanswered.
pub(super) const SCRIPT_QUESTION_CLOSED_EVENT: &str = "script-session-question-closed";

/// Sent to every window when scripts' grants change (given, ended).
pub(super) const SCRIPT_GRANTS_EVENT: &str = "script-sessions-changed";

/// What the app holds of its sessions, for the core.
struct AppSessions<R: Runtime>(AppHandle<R>);

impl<R: Runtime> ScriptSessionsHost for AppSessions<R> {
    fn now(&self, session: SessionId) -> SessionNow {
        let manager = self.0.state::<SessionManager>();
        let records = self.0.state::<SessionRecords>();
        let shell = self.0.state::<Shell>();
        let workspace = shell.workspace();
        SessionNow::of(&manager, &records, session, workspace.as_ref())
    }

    fn rules(&self) -> PasteRules {
        self.0.state::<UserPreferences>().lock().paste_rules()
    }

    fn sessions(&self) -> Vec<(SessionId, SessionRecord)> {
        self.0.state::<SessionRecords>().all()
    }
}

/// Makes the scripts' sessions, keeps them as app state, and starts the
/// credential agent offering them (the app's `setup`, once the session
/// manager, the records, the preferences and the shell are kept). `None`
/// if the agent could not start (another instance serves already).
pub(super) fn start<R: Runtime>(
    app: &AppHandle<R>,
    data_folder: &std::path::Path,
    store: Arc<dyn CredentialStore>,
    access: Arc<AgentAccess>,
    activity: ActivityLog,
) -> Option<AgentServer> {
    let manager = app.state::<SessionManager>().inner().clone();
    let scripts =
        ScriptSessions::new(manager, Arc::new(AppSessions(app.clone()))).with_activity(activity);
    scripts.follow(&access);
    // As the agent's own questions: to the main window, if it is there to
    // be seen (shown, not minimised, the vault not locked); else the core
    // refuses at once.
    let asking = app.clone();
    scripts.on_question(move |question| {
        let Some(main) = asking.get_webview_window(MAIN_WINDOW) else {
            return false;
        };
        let seen = main.is_visible().unwrap_or(false)
            && !main.is_minimized().unwrap_or(true)
            && asking
                .try_state::<Shell>()
                .is_some_and(|shell| shell.credentials.status() != VaultStatus::Locked);
        seen && asking
            .emit_to(MAIN_WINDOW, SCRIPT_QUESTION_EVENT, question)
            .is_ok()
    });
    let closing = app.clone();
    scripts.on_question_closed(move |id| {
        let _ = closing.emit_to(MAIN_WINDOW, SCRIPT_QUESTION_CLOSED_EVENT, id);
    });
    let changing = app.clone();
    scripts.on_changed(move || {
        let _ = changing.emit(SCRIPT_GRANTS_EVENT, ());
    });
    app.manage(scripts.clone());
    AgentServer::start_with_sessions(
        AgentEndpoint::for_data_folder(data_folder),
        store,
        access,
        scripts,
    )
    .inspect_err(|error| eprintln!("scripts cannot ask for credentials: {error}"))
    .ok()
}

/// The questions from scripts waiting for the user.
#[tauri::command]
pub(super) fn script_session_questions(scripts: State<'_, ScriptSessions>) -> Vec<ScriptQuestion> {
    scripts.questions()
}

/// The user's answer to the question `id`: for a grant, the sessions the
/// script may drive for its run (`allow` false, or none: a no); for a
/// send, whether its lines go.
#[tauri::command]
pub(super) fn script_session_answer(
    scripts: State<'_, ScriptSessions>,
    id: u64,
    allow: bool,
    sessions: Vec<u64>,
) -> bool {
    let sessions: Vec<SessionId> = sessions.into_iter().map(SessionId).collect();
    scripts.answer_question(id, allow, &sessions)
}

/// What scripts may drive now, by run.
#[tauri::command]
pub(super) fn script_session_grants(scripts: State<'_, ScriptSessions>) -> Vec<RunGrants> {
    scripts.grants()
}

/// Takes back what the run `run` was granted: `session` alone, or all.
#[tauri::command]
pub(super) fn script_session_revoke(
    scripts: State<'_, ScriptSessions>,
    run: u64,
    session: Option<u64>,
) -> bool {
    scripts.revoke(run, session.map(SessionId))
}
