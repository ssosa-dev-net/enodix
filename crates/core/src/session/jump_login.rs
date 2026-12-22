//! Logging in to jump hosts ahead of a job (#125): "Log in now" in a job's
//! pre-flight. It opens no session and sends nothing to a device; the
//! connections it makes are the pool's ([`super::SharedJumps`]), held for the
//! job's plan until its job starts, the plan is forgotten, or ten minutes
//! have passed.

use tokio::sync::mpsc;

use super::connection::{Asked, Askers};
use super::{
    ssh, HostKeyDecision, HostKeyQuestion, JumpAccess, JumpHost, JumpLease, LoginPrompt, OpenError,
    Proxy, QuestionId, Reply, SessionManager,
};

/// What a login to jump hosts reports ([`JumpLogin::next`]).
#[derive(Debug)]
pub enum JumpLoginEvent {
    /// A host key that is not trusted for its jump host: decide with
    /// [`JumpLoginAnswers::decide_host_key`].
    HostKey(HostKeyQuestion),
    /// A login question (a one-time code): answer with
    /// [`JumpLoginAnswers::answer`].
    Prompt(LoginPrompt),
    /// Something the login tells the user. Never a secret.
    Notice(String),
    /// What the login waits for, in plain words (a touch of the security
    /// key, #124); `None` once that is over.
    Waiting(Option<String>),
    /// Logged in: jobs may go over it. The last event.
    LoggedIn,
    /// Not logged in. The last event.
    Failed(JumpLoginError),
}

/// Why a login ahead of a job is of no use to it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JumpLoginError {
    #[error(transparent)]
    Open(#[from] OpenError),
    /// Logged in, and not kept for others: its host key was trusted for
    /// this once, or sharing was turned off or locked meanwhile.
    #[error("the login to {jump_host} worked, but this connection cannot be shared: trust its host key for good (a key or proxy command allowed only once is good for one connection), or log in again if the app was locked meanwhile")]
    NotShared { jump_host: String },
}

/// Answers the questions of a [`JumpLogin`]. Cloning gives another handle.
#[derive(Clone)]
pub struct JumpLoginAnswers {
    answers: mpsc::UnboundedSender<Reply<Vec<String>>>,
    decisions: mpsc::UnboundedSender<Reply<HostKeyDecision>>,
}

impl JumpLoginAnswers {
    /// Answers the prompt `prompt` only: dropped if another question waits
    /// by the time it arrives.
    pub fn answer(&self, prompt: QuestionId, answers: Vec<String>) {
        let _ = self.answers.send(Reply::to(prompt, answers));
    }

    /// Decides the host-key question `question` only, likewise.
    pub fn decide_host_key(&self, question: QuestionId, decision: HostKeyDecision) {
        let _ = self.decisions.send(Reply::to(question, decision));
    }
}

/// A login to jump hosts under way. Dropping it gives it up.
pub struct JumpLogin {
    events: mpsc::UnboundedReceiver<JumpLoginEvent>,
    answers: JumpLoginAnswers,
    task: tokio::task::JoinHandle<()>,
}

impl JumpLogin {
    /// The next question, or how it ended; `None` after that.
    pub async fn next(&mut self) -> Option<JumpLoginEvent> {
        self.events.recv().await
    }

    pub fn answers(&self) -> JumpLoginAnswers {
        self.answers.clone()
    }
}

impl Drop for JumpLogin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SessionManager {
    /// Logs in to `jump_hosts` (at least one; the first through `proxy`),
    /// going over what is open already, and gives what holds the
    /// connections to `hold`. A lock of the vault since `as_of`
    /// ([`Self::logins_generation`], read before the logins were) ends it.
    ///
    /// Must be called from within a Tokio runtime.
    pub(crate) fn log_in_to_jumps(
        &self,
        jump_hosts: Vec<JumpHost>,
        proxy: Option<Proxy>,
        as_of: u64,
        hold: impl FnOnce(Vec<JumpLease>) + Send + 'static,
    ) -> JumpLogin {
        let gate = self.lock_gate(as_of);
        let known_hosts = self.known_hosts();
        let Askers {
            prompter,
            asker,
            asked,
            answers,
            decisions,
        } = Askers::new(Some(gate.clone()), Vec::new(), JumpAccess::for_plan());
        let (events_tx, events) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let asker = std::sync::Arc::new(tokio::sync::Mutex::new(asker));
            let login =
                ssh::open_jump_chain(&jump_hosts, proxy.as_ref(), &known_hosts, &asker, prompter);
            let opened = asked
                .told_while(login, |asked| {
                    let _ = events_tx.send(match asked {
                        Asked::HostKey(question) => JumpLoginEvent::HostKey(question),
                        Asked::Prompt(prompt) => JumpLoginEvent::Prompt(prompt),
                        Asked::Notice(notice) => JumpLoginEvent::Notice(notice),
                        Asked::Waiting(what) => JumpLoginEvent::Waiting(what),
                    });
                })
                .await;
            let ended = match opened {
                _ if gate.locked() => JumpLoginEvent::Failed(OpenError::VaultLocked.into()),
                Ok(chain) => match chain.into_leases().await {
                    Ok(leases) => {
                        hold(leases);
                        JumpLoginEvent::LoggedIn
                    }
                    Err(jump_host) => {
                        JumpLoginEvent::Failed(JumpLoginError::NotShared { jump_host })
                    }
                },
                Err(error) => JumpLoginEvent::Failed(error.into()),
            };
            let _ = events_tx.send(ended);
        });
        JumpLogin {
            events,
            answers: JumpLoginAnswers { answers, decisions },
            task,
        }
    }
}
