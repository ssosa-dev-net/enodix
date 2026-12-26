//! File connections: a login to a device, through its jump hosts, that
//! opens no terminal (see [`crate::files`]). It logs in exactly as a
//! terminal session does (the target, the jump chain, host-key checks, the
//! login flow, legacy crypto, connect timeouts, keepalives) and stops before
//! the shell.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};

use super::forward::Forwards;
pub(crate) use super::ssh::SubsystemRefusal;
use super::ssh::{self, Connected, DeviceConnection, OwnPassword};
use super::{
    HostKeyAsker, HostKeyDecision, HostKeyQuestion, JumpAccess, JumpUse, LockGate, LoginPrompt,
    NegotiatedAlgorithms, OpenError, Prompter, QuestionId, QuestionIds, Reply, SessionEvent,
    SharedJumpUse, SshTarget, UserWait,
};
use crate::known_hosts::KnownHosts;

/// A logged-in connection to a device that carries no terminal: one
/// channel at a time (SFTP, say: [`FileConnection::start_sftp`]).
///
/// It owns its connection and its jump connections: dropping it (or
/// [`FileConnection::close`]) closes the device's connection, then each
/// jump host's, the nearest first, whatever channel is still open on it.
/// Its SSH window is russh's (2 MiB), which downloads need.
pub struct FileConnection {
    connected: Connected,
    /// What it was opened with, to connect again (SCP connects for each
    /// transfer).
    target: SshTarget,
    known_hosts: KnownHosts,
    jumps: JumpUse,
    /// The one channel it may carry at a time.
    channel: Arc<Semaphore>,
}

/// Why an open file connection ended ([`FileConnection::lost`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Lost {
    /// The device ended it, saying `message` (often empty).
    #[error("the device closed the connection{}", parenthesised(.message))]
    Closed { message: String },
    /// The device stopped answering: no reply to the keepalives for about
    /// three connect timeouts.
    #[error("the device stopped answering")]
    NotAnswering,
    /// The connection broke for this reason (the network, the transport).
    #[error("the connection broke ({0})")]
    Broken(String),
    /// The connection to this jump host ended, and the device's with it.
    #[error("the connection to the jump host {name} ended")]
    JumpHost { name: String },
    /// The user closed the shared connection to this jump host it went over
    /// (#125).
    #[error("you closed the shared connection to the jump host {name}")]
    JumpHostClosed { name: String },
}

fn parenthesised(message: &str) -> String {
    // The device's words, in the app's sentence (#345).
    let message =
        crate::session::device_text(message, crate::session::MAX_DEVICE_INSTRUCTIONS, false);
    let message = message.trim();
    if message.is_empty() {
        String::new()
    } else {
        format!(" ({message})")
    }
}

/// What a file connection being opened reports ([`Opening::next`]).
#[derive(Debug)]
// A `FileConnection` is large and the event is sent once per connection.
#[allow(clippy::large_enum_variant)]
pub enum OpeningEvent {
    /// A host key that is not trusted for its host: decide with
    /// [`Opening::decide_host_key`]. Nothing goes on until then.
    HostKey(HostKeyQuestion),
    /// A login question (a one-time code, a jump host's password): answer
    /// with [`Opening::answer`]. Dropping the opening refuses it.
    Prompt(LoginPrompt),
    /// Something the login tells the user, that ends nothing (a key
    /// passphrase that could not be saved in the profile, #121). Never a
    /// secret.
    Notice(String),
    /// What the login waits for before it can go on, in plain words (a
    /// touch of the security key, #124), and `None` once that wait is over.
    Waiting(Option<String>),
    /// Logged in. The last event.
    Opened(FileConnection),
    /// It could not be opened. The last event.
    Failed(OpenError),
}

/// A file connection being opened, attended: its questions reach the
/// caller, who answers them as a terminal session's owner does. Dropping it
/// gives up (the connection, if any, is closed).
pub struct Opening {
    events: mpsc::UnboundedReceiver<OpeningEvent>,
    answers: Option<mpsc::UnboundedSender<Reply<Vec<String>>>>,
    decisions: mpsc::UnboundedSender<Reply<HostKeyDecision>>,
    task: tokio::task::JoinHandle<()>,
    password_refused: Arc<AtomicBool>,
}

/// Why a file connection opened unattended
/// ([`FileConnection::open_unattended`]) did not open.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectError {
    /// The connection failed (the device or a jump host could not be
    /// reached, refused the login, ...).
    #[error("{0}")]
    Failed(OpenError),
    /// A host key was not trusted, and nobody was there to decide: the
    /// reason names the key.
    #[error("{}", crate::job::host_key_refused(.0))]
    HostKeyRefused(Box<HostKeyQuestion>),
    /// The login asked a question nobody was there to answer: the reason
    /// names it.
    #[error("{}", crate::job::login_question_refused(.0))]
    QuestionRefused(Box<LoginPrompt>),
    /// The login kept for these connections was dropped when the vault was
    /// locked (#96): the Files tab logs in again.
    #[error("{VAULT_LOCKED_LOGIN}")]
    VaultLocked,
}

/// Why a connection whose kept login was dropped by the vault's lock does
/// not log in (#96).
pub const VAULT_LOCKED_LOGIN: &str =
    "the vault was locked, and the login kept for these transfers with it: unlock it and connect again";

impl FileConnection {
    /// Starts opening a file connection to `target`, checking host keys
    /// against `known_hosts` (a key trusted and remembered there is
    /// trusted on later connections; one trusted once, only this time).
    /// Returns at once; follow it with [`Opening::next`].
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open(target: SshTarget, known_hosts: KnownHosts) -> Opening {
        Self::open_moved(target, known_hosts, Vec::new())
    }

    /// As [`Self::open`], for a host (or jump host) that `moves` says is at
    /// a new address since its stored login last went there (#93,
    /// [`crate::credentials::Profiles::address_changes`]): a host-key
    /// question about it says so ([`HostKeyQuestion::moved`]).
    pub fn open_moved(
        target: SshTarget,
        known_hosts: KnownHosts,
        moves: Vec<crate::credentials::AddressChange>,
    ) -> Opening {
        Self::open_gated(target, known_hosts, moves, None)
    }

    /// [`Self::open_moved`], whose waits for the user end at a lock of the
    /// vault when `gate` is given (#355): the opening then fails with
    /// [`OpenError::VaultLocked`], and the stored login it holds is not
    /// sent.
    pub(crate) fn open_gated(
        target: SshTarget,
        known_hosts: KnownHosts,
        moves: Vec<crate::credentials::AddressChange>,
        gate: Option<LockGate>,
    ) -> Opening {
        Self::open_carrying(target, known_hosts, moves, gate, None, JumpUse::default())
    }

    /// [`Self::open_gated`], whose device may also open channels for the
    /// remote forwards that `remote_forwards` requested of it (#126), and
    /// which uses its jump hosts' connections as `jumps` says (#125). That
    /// also says whether its logins may ask for a touch of a security key
    /// (#124).
    pub(super) fn open_carrying(
        target: SshTarget,
        known_hosts: KnownHosts,
        moves: Vec<crate::credentials::AddressChange>,
        gate: Option<LockGate>,
        remote_forwards: Option<std::sync::Weak<Forwards>>,
        jumps: JumpUse,
    ) -> Opening {
        let access = JumpAccess::new(jumps.clone(), false, None);
        let (events_tx, events) = mpsc::unbounded_channel();
        let Askers {
            mut prompter,
            asker,
            asked,
            answers,
            decisions,
        } = Askers::new(gate.clone(), moves, access);
        let password_refused = prompter.password_refused.clone();
        let task = tokio::spawn(async move {
            let opened = asked
                .told_while(
                    ssh::open_connection(
                        &target,
                        known_hosts.clone(),
                        asker,
                        &mut prompter,
                        ssh::ServerOpens {
                            remote_forwards,
                            x11: None,
                        },
                    ),
                    |asked| {
                        let _ = events_tx.send(asked.into());
                    },
                )
                .await;
            let _ = events_tx.send(match opened {
                Ok(connected) => OpeningEvent::Opened(FileConnection {
                    connected,
                    target,
                    known_hosts,
                    jumps,
                    channel: Arc::new(Semaphore::new(1)),
                }),
                Err(_) if gate.as_ref().is_some_and(LockGate::was_hit) => {
                    OpeningEvent::Failed(OpenError::VaultLocked)
                }
                Err(error) => OpeningEvent::Failed(error),
            });
        });
        Opening {
            events,
            answers: Some(answers),
            decisions,
            task,
            password_refused,
        }
    }

    /// Opens a file connection to `target` with nobody to ask: a host key
    /// not trusted in `known_hosts` (unknown or changed) is refused, and so
    /// is any login question, each with a reason naming it, as jobs refuse
    /// them.
    pub async fn open_unattended(
        target: SshTarget,
        known_hosts: KnownHosts,
    ) -> Result<Self, ConnectError> {
        Self::open_unattended_using(target, known_hosts, JumpUse::unattended(), |_| ()).await
    }

    /// [`Self::open_unattended`], using its jump hosts' connections as
    /// `jumps` says (#125): for a job, those it holds. `waits` is told what
    /// the login waits for ([`OpeningEvent::Waiting`]).
    pub(crate) async fn open_unattended_using(
        target: SshTarget,
        known_hosts: KnownHosts,
        jumps: JumpUse,
        waits: impl Fn(Option<String>),
    ) -> Result<Self, ConnectError> {
        let mut opening = Self::open_carrying(target, known_hosts, Vec::new(), None, None, jumps);
        let mut refused = None;
        while let Some(event) = opening.next().await {
            match event {
                OpeningEvent::HostKey(question) => {
                    opening.decide_host_key(HostKeyDecision::Cancel);
                    refused.get_or_insert(ConnectError::HostKeyRefused(Box::new(question)));
                }
                OpeningEvent::Prompt(prompt) => {
                    opening.refuse_questions();
                    refused.get_or_insert(ConnectError::QuestionRefused(Box::new(prompt)));
                }
                OpeningEvent::Waiting(what) => waits(what),
                OpeningEvent::Notice(_) => {}
                OpeningEvent::Opened(connection) => return Ok(connection),
                OpeningEvent::Failed(error) => {
                    return Err(refused.unwrap_or(ConnectError::Failed(error)))
                }
            }
        }
        Err(refused.unwrap_or(ConnectError::Failed(OpenError::Protocol(
            "the connection ended while it was being opened".into(),
        ))))
    }

    /// What each connection agreed on, jump hosts first, the device last;
    /// [`NegotiatedAlgorithms::legacy`] names the outdated ones.
    pub fn algorithms(&self) -> &[NegotiatedAlgorithms] {
        &self.connected.algorithms
    }

    /// Whether the connection is still up (not lost, not closed).
    pub fn is_open(&self) -> bool {
        self.connected.ended.borrow().is_none() && self.connected.is_open()
    }

    /// Resolves once the connection has ended, with why: at once if it
    /// already has. Closing it from this side counts too.
    pub async fn lost(&self) -> Lost {
        let mut ended = self.connected.ended.clone();
        // An error means the connection is gone without a word of why.
        let _ = ended.wait_for(Option::is_some).await;
        let reason = ended.borrow().clone();
        if let Some(lost) = self.connected.lost_jump_host() {
            return lost;
        }
        reason.unwrap_or_else(|| Lost::Broken("the connection ended".into()))
    }

    /// Closes the connection, then each jump host's, the nearest first,
    /// and waits until each has been told.
    pub async fn close(mut self) {
        if let Some(closing) = self.connected.closing() {
            closing.await;
        }
    }

    /// The device's connection, for port forwards to open channels on:
    /// any number, beside the one channel it carries.
    pub(super) fn device(&self) -> DeviceConnection {
        self.connected.device()
    }

    /// Whether the password it logged in with may be sent again: not once
    /// the device refused it and took another answer (a passcode, a new
    /// password).
    pub(crate) fn password_stands(&self) -> bool {
        self.connected.own_password == OwnPassword::Stands
    }

    /// Drops the login it was opened with, wiped: it connects no more.
    pub(crate) fn forget_login(&mut self) {
        self.target.wipe();
    }

    /// The channel it may carry, unless one is open already.
    pub(crate) fn channel_permit(&self) -> Option<OwnedSemaphorePermit> {
        self.channel.clone().try_acquire_owned().ok()
    }

    /// A channel running the subsystem `name`, once the device accepts it.
    pub(crate) async fn subsystem(
        &self,
        name: &str,
    ) -> Result<russh::Channel<russh::client::Msg>, SubsystemRefusal> {
        self.connected.subsystem(name).await
    }

    /// Whether the device has ended `channel` in order; final once the
    /// connection has ended.
    pub(crate) fn channel_ended_in_order(&self, channel: russh::ChannelId) -> bool {
        self.connected.channel_ended_in_order(channel)
    }

    /// A channel running `command`.
    pub(crate) async fn exec(
        &self,
        command: &str,
    ) -> Result<russh::Channel<russh::client::Msg>, String> {
        self.connected.exec(command).await
    }

    /// A session channel with nothing asked of it yet, for a script's
    /// (#667): any number, beside the one channel it carries.
    pub(crate) async fn session_channel(
        &self,
    ) -> Result<russh::Channel<russh::client::Msg>, russh::ChannelOpenFailure> {
        let opened = self.connected.device().session().await;
        opened.map(super::unclaimed::Unclaimed::take)
    }

    /// The target and known hosts it was opened with, and how it uses its
    /// jump hosts' connections.
    pub(crate) fn opened_with(&self) -> (&SshTarget, &KnownHosts, &JumpUse) {
        (&self.target, &self.known_hosts, &self.jumps)
    }

    /// The shared connections to jump hosts it goes over (#125).
    pub fn shared_jumps(&self) -> Vec<SharedJumpUse> {
        self.connected.shared()
    }

    /// Follows why the connection ended (`Some` once it has; the sender
    /// gone, too).
    pub(crate) fn ended(&self) -> watch::Receiver<Option<Lost>> {
        self.connected.ended.clone()
    }

    /// The device's connect timeout, from which a stalled request's limit
    /// is counted.
    pub(crate) fn connect_timeout(&self) -> std::time::Duration {
        self.connected.connect_timeout
    }
}

impl Drop for FileConnection {
    fn drop(&mut self) {
        let Some(closing) = self.connected.closing() else {
            return;
        };
        // Without a runtime, dropping the handles ends the connections too,
        // in no particular order.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(closing);
        }
    }
}

impl std::fmt::Debug for FileConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileConnection")
            .field("open", &self.is_open())
            .finish_non_exhaustive()
    }
}

/// What a login asks or tells while it goes on.
pub(super) enum Asked {
    HostKey(HostKeyQuestion),
    Prompt(LoginPrompt),
    Notice(String),
    /// What it waits for ([`OpeningEvent::Waiting`]).
    Waiting(Option<String>),
}

impl From<Asked> for OpeningEvent {
    fn from(asked: Asked) -> Self {
        match asked {
            Asked::HostKey(question) => Self::HostKey(question),
            Asked::Prompt(prompt) => Self::Prompt(prompt),
            Asked::Notice(notice) => Self::Notice(notice),
            Asked::Waiting(what) => Self::Waiting(what),
        }
    }
}

/// Who asks the questions of a login that has no pane, and where its owner's
/// answers go.
pub(super) struct Askers {
    pub prompter: Prompter,
    pub asker: HostKeyAsker,
    pub asked: AskedOf,
    pub answers: mpsc::UnboundedSender<Reply<Vec<String>>>,
    pub decisions: mpsc::UnboundedSender<Reply<HostKeyDecision>>,
}

/// Where what [`Askers`] ask arrives.
pub(super) struct AskedOf {
    questions: mpsc::UnboundedReceiver<SessionEvent>,
    notices: mpsc::UnboundedReceiver<String>,
}

impl Askers {
    pub(super) fn new(
        gate: Option<LockGate>,
        moves: Vec<crate::credentials::AddressChange>,
        jumps: JumpAccess,
    ) -> Self {
        let (asked, questions) = mpsc::unbounded_channel();
        let (answers_tx, answers) = mpsc::unbounded_channel();
        let (decisions_tx, decisions) = mpsc::unbounded_channel();
        let (notices_tx, notices) = mpsc::unbounded_channel();
        let user = UserWait {
            gate,
            ..UserWait::default()
        };
        let ids = QuestionIds;
        Self {
            prompter: Prompter {
                password_refused: Arc::new(AtomicBool::new(false)),
                trying: None,
                pass: None,
                again: None,
                // Its reconnects are the user's.
                automatic: false,
                events: asked.clone(),
                answers,
                jump_host: None,
                host: String::new(),
                user: user.clone(),
                // There is no terminal to show a banner in.
                banners: None,
                notices: Some(notices_tx),
                ids,
                // Whoever answers its questions can touch a security key.
                attended: !jumps.unattended(),
                jumps: jumps.clone(),
                warned: Arc::default(),
            },
            asker: HostKeyAsker {
                events: asked,
                decisions,
                user,
                ids,
                moves: moves.into(),
                jumps,
            },
            asked: AskedOf { questions, notices },
            answers: answers_tx,
            decisions: decisions_tx,
        }
    }
}

impl AskedOf {
    /// How `login` ends; what it asks and tells meanwhile goes to `tell`,
    /// all of it before this returns.
    pub(super) async fn told_while<T>(
        mut self,
        login: impl std::future::Future<Output = T>,
        tell: impl Fn(Asked),
    ) -> T {
        tokio::pin!(login);
        let ended = loop {
            tokio::select! {
                biased;
                Some(event) = self.questions.recv() => {
                    question(event).into_iter().for_each(&tell);
                }
                Some(notice) = self.notices.recv() => tell(Asked::Notice(notice)),
                ended = &mut login => break ended,
            }
        };
        // What was asked and told as the login ended goes before its
        // outcome: with nobody there, a question ends it at once.
        while let Ok(event) = self.questions.try_recv() {
            question(event).into_iter().for_each(&tell);
        }
        while let Ok(notice) = self.notices.try_recv() {
            tell(Asked::Notice(notice));
        }
        ended
    }
}

/// The question a login's `event` is, or what it waits for.
fn question(event: SessionEvent) -> Option<Asked> {
    match event {
        SessionEvent::HostKey(question) => Some(Asked::HostKey(question)),
        SessionEvent::Prompt(prompt) => Some(Asked::Prompt(prompt)),
        SessionEvent::Waiting(what) => Some(Asked::Waiting(what)),
        _ => None,
    }
}

impl Opening {
    /// The next question, or how the opening ended ([`OpeningEvent::Opened`]
    /// or [`OpeningEvent::Failed`]); `None` after that.
    pub async fn next(&mut self) -> Option<OpeningEvent> {
        self.events.recv().await
    }

    /// Whether the device has refused the login's own password by now,
    /// though the login goes on: a question it asks after that is for
    /// another answer ([`FileConnection::password_stands`], before the
    /// outcome).
    pub(crate) fn password_refused(&self) -> bool {
        self.password_refused.load(Ordering::SeqCst)
    }

    /// Answers the waiting [`OpeningEvent::Prompt`]'s questions, in their
    /// order, whichever it is. Missing answers count as empty; extra ones
    /// are dropped.
    pub fn answer(&self, answers: Vec<String>) {
        self.reply(Reply::current(answers));
    }

    /// Answers the prompt `prompt` only ([`LoginPrompt::id`]): dropped if
    /// another question waits by the time it arrives.
    pub fn answer_prompt(&self, prompt: QuestionId, answers: Vec<String>) {
        self.reply(Reply::to(prompt, answers));
    }

    pub(crate) fn reply(&self, answers: Reply<Vec<String>>) {
        if let Some(sender) = &self.answers {
            let _ = sender.send(answers);
        }
    }

    /// Decides the waiting [`OpeningEvent::HostKey`] question, whichever it
    /// is.
    pub fn decide_host_key(&self, decision: HostKeyDecision) {
        self.decide(Reply::current(decision));
    }

    /// Decides the host-key question `question` only
    /// ([`HostKeyQuestion::id`]): dropped if another question waits by the
    /// time it arrives.
    pub fn decide_host_key_question(&self, question: QuestionId, decision: HostKeyDecision) {
        self.decide(Reply::to(question, decision));
    }

    pub(crate) fn decide(&self, decision: Reply<HostKeyDecision>) {
        let _ = self.decisions.send(decision);
    }

    /// Refuses the question asked, and any later: the login fails.
    fn refuse_questions(&mut self) {
        self.answers = None;
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.task.abort();
    }
}
