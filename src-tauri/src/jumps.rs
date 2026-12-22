//! The connections to jump hosts that sessions, Files tabs, jobs and tunnels
//! share (#125): the core's [`SharedJumps`] listed and closed from the
//! window, and "Log in now" of a job's pre-flight, whose questions reach the
//! interface on a `Channel`. The rules are the core's.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use enodix_core::job::PlanId;
use enodix_core::session::{
    HostKeyDecision, HostKeyQuestion, JumpLogin, JumpLoginAnswers, JumpLoginEvent, LoginPrompt,
    QuestionId, SessionManager, SharedJump, SharedJumpUse, SharedJumps, SharedJumpsInUse,
};
use enodix_core::tunnel::{self, TunnelPlanner};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Emitter, Manager, State};
use tokio::sync::oneshot;

use super::{off_app, AppHandle, JobPlans, Shell};

/// Sent to every window when the shared connections change (made, used,
/// left, closed): they read `shared_jumps_list` again.
pub(super) const SHARED_JUMPS_CHANGED_EVENT: &str = "shared-jumps-changed";
/// Sent to every window with the shared connections a session goes over
/// ([`SessionJumps`]), as it connects.
pub(super) const SESSION_JUMPS_EVENT: &str = "session-shared-jumps";
/// How long the app waits, as it quits, for the jump hosts to be told that
/// their connections end.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// The shared connections of a session, as [`SESSION_JUMPS_EVENT`] carries
/// them.
#[derive(Clone, Serialize)]
pub(super) struct SessionJumps {
    pub(super) id: u64,
    pub(super) jumps: Vec<SharedJumpUse>,
}

/// Tells the windows of every change of `jumps`, as long as the app runs.
pub(super) fn tell_windows(app: AppHandle, jumps: SharedJumps) {
    let mut changes = jumps.changes();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            let _ = app.emit(SHARED_JUMPS_CHANGED_EVENT, ());
        }
    });
}

#[tauri::command]
pub(super) fn shared_jumps_list(shell: State<'_, Shell>) -> Vec<SharedJump> {
    shell.jumps.list()
}

/// What closing them would end, for the question asked first.
#[tauri::command]
pub(super) fn shared_jumps_in_use(shell: State<'_, Shell>) -> SharedJumpsInUse {
    shell.jumps.in_use()
}

/// "Close shared connections": the sessions over them end, and a running
/// job's remaining hosts behind them fail.
#[tauri::command]
pub(super) fn shared_jumps_close(shell: State<'_, Shell>) -> SharedJumpsInUse {
    shell.jumps.close_all()
}

/// Closes them all as the app quits, telling the jump hosts.
pub(super) fn close_on_exit(app: &AppHandle) {
    let jumps = app.state::<Shell>().jumps.clone();
    jumps.close_all();
    tauri::async_runtime::block_on(jumps.closed(CLOSE_WAIT));
}

/// How the app plans the tunnels the scripts of a job ask it for: over the
/// job's workspace (in the folder `root`) as it is then, while it is the
/// open one.
pub(super) fn tunnel_planner(app: &AppHandle, root: String) -> TunnelPlanner {
    let app = app.clone();
    TunnelPlanner::new(move |hosts, ports| {
        let shell = app.state::<Shell>();
        let known_hosts = app.state::<SessionManager>().known_hosts();
        let guard = shell.workspace();
        let workspace = guard
            .as_ref()
            .filter(|workspace| workspace.root().display().to_string() == root)
            .ok_or("the job's workspace is not open in the app any more")?;
        let profiles = shell.profiles(workspace);
        Ok(tunnel::plan(
            workspace,
            &profiles,
            &known_hosts,
            hosts,
            ports,
        ))
    })
}

/// The logins of "Log in now" under way.
#[derive(Default)]
pub(super) struct JumpLogins(Mutex<UnderWay>);

#[derive(Default)]
struct UnderWay {
    last: u64,
    logins: HashMap<u64, Login>,
}

struct Login {
    answers: JumpLoginAnswers,
    /// Dropped or told: the login is given up.
    _give_up: oneshot::Sender<()>,
}

impl JumpLogins {
    fn lock(&self) -> MutexGuard<'_, UnderWay> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives up every login: the window that showed them starts afresh.
    pub(super) fn give_up_all(&self) {
        self.lock().logins.clear();
    }

    fn answers(&self, id: u64) -> Option<JumpLoginAnswers> {
        self.lock()
            .logins
            .get(&id)
            .map(|login| login.answers.clone())
    }
}

/// What a login reports to the interface.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum JumpLoginMessage {
    HostKey {
        question: Box<HostKeyQuestion>,
    },
    Prompt {
        prompt: Box<LoginPrompt>,
    },
    Notice {
        text: String,
    },
    /// What the login waits for (a touch of the security key, #124); no
    /// `text` once that is over.
    Waiting {
        text: Option<String>,
    },
    /// Planning again counts the hosts behind it. The last one.
    LoggedIn,
    /// Not logged in; `cancelled`: given up in the window. The last one.
    Failed {
        reason: String,
        cancelled: bool,
    },
}

impl From<JumpLoginEvent> for JumpLoginMessage {
    fn from(event: JumpLoginEvent) -> Self {
        match event {
            JumpLoginEvent::HostKey(question) => Self::HostKey {
                question: Box::new(question),
            },
            JumpLoginEvent::Prompt(prompt) => Self::Prompt {
                prompt: Box::new(prompt),
            },
            JumpLoginEvent::Notice(text) => Self::Notice { text },
            JumpLoginEvent::Waiting(text) => Self::Waiting { text },
            JumpLoginEvent::LoggedIn => Self::LoggedIn,
            JumpLoginEvent::Failed(error) => Self::Failed {
                reason: error.to_string(),
                cancelled: false,
            },
        }
    }
}

/// "Log in now": logs in to the jump hosts of the way `route` of the kept
/// plan `plan`, for a job of it. Returns the login's number, by which its
/// questions are answered; what it reports arrives on `on_event`.
#[tauri::command]
pub(super) async fn job_jumps_log_in(
    app: AppHandle,
    plan: PlanId,
    route: usize,
    on_event: Channel<JumpLoginMessage>,
) -> Result<u64, String> {
    // The stored logins are read off the main thread (the keychain).
    off_app(app, move |app| {
        let manager = app.state::<SessionManager>();
        // A lock while they are read keeps nothing of them (#96).
        let as_of = manager.logins_generation();
        let shown = {
            let plans = app.state::<JobPlans>();
            let plans = plans.lock();
            let kept = plans
                .get(plan)
                .ok_or("this pre-flight is out of date: plan the job again")?;
            kept.plan.clone()
        };
        let shell = app.state::<Shell>();
        // Its tasks run on the app's runtime.
        let _entered = tauri::async_runtime::handle().inner().enter();
        let login = {
            let guard = shell.workspace();
            let workspace = guard.as_ref().ok_or("no workspace is open")?;
            let profiles = shell.profiles(workspace);
            shown
                .log_in(&manager, &profiles, route, as_of)
                .map_err(|error| error.to_string())?
        };
        Ok(follow(app, login, on_event))
    })
    .await?
}

/// Passes on what `login` reports until it ends or is given up; its number.
fn follow(app: &AppHandle, mut login: JumpLogin, on_event: Channel<JumpLoginMessage>) -> u64 {
    let (give_up, mut given_up) = oneshot::channel();
    let id = {
        let logins = app.state::<JumpLogins>();
        let mut logins = logins.lock();
        logins.last += 1;
        let id = logins.last;
        logins.logins.insert(
            id,
            Login {
                answers: login.answers(),
                _give_up: give_up,
            },
        );
        id
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let event = tokio::select! {
                event = login.next() => event,
                _ = &mut given_up => {
                    let _ = on_event.send(JumpLoginMessage::Failed {
                        reason: "you gave up logging in".into(),
                        cancelled: true,
                    });
                    None
                }
            };
            // A failed send: the window is gone, and nobody answers.
            let Some(event) = event else { break };
            if on_event.send(event.into()).is_err() {
                break;
            }
        }
        // Dropped: a login still under way ends.
        drop(login);
        app.state::<JumpLogins>().lock().logins.remove(&id);
    });
    id
}

/// Answers the prompt `question` of the login `login`: dropped in the core
/// if another question waits by then.
#[tauri::command]
pub(super) fn job_jumps_answer(
    logins: State<'_, JumpLogins>,
    login: u64,
    question: QuestionId,
    answers: Vec<String>,
) {
    if let Some(login) = logins.answers(login) {
        login.answer(question, answers);
    }
}

/// Decides the host-key question `question` of the login `login`, likewise.
#[tauri::command]
pub(super) fn job_jumps_decide_host_key(
    logins: State<'_, JumpLogins>,
    login: u64,
    question: QuestionId,
    decision: HostKeyDecision,
) {
    if let Some(login) = logins.answers(login) {
        login.decide_host_key(question, decision);
    }
}

/// Gives up the login `login`.
#[tauri::command]
pub(super) fn job_jumps_cancel(logins: State<'_, JumpLogins>, login: u64) {
    logins.lock().logins.remove(&login);
}
