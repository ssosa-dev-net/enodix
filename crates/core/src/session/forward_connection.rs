//! Port forwards without a terminal (#126): the forwards a terminal session
//! of a host would open, on a connection of their own that opens no shell,
//! as `ssh -N` does. [`ForwardConnections`] holds every open one by id, so
//! the shell only passes commands and events through, as
//! [`crate::files::FileBrowsers`] does for the Files tab.
//!
//! It is the terminal session's path with the shell left out, never one
//! that asks less:
//!
//! - the target comes from [`crate::credentials::Profiles::host_session`],
//!   as a session's does, and the login is a file connection's
//!   ([`FileConnection`]): the same jump hosts, proxy, host-key and login
//!   questions. The SSH agent is never forwarded on it;
//! - the forwards are the workspace's and the user's own
//!   ([`super::OwnForwards`]), and each is settled before anything is sent
//!   to the device by the session's own gate: remembered, answered in this
//!   tab, or asked ([`ForwardConnectionEvent::Forward`]);
//! - they run in the session's own code (`forward.rs`), with its limits.
//!
//! One the user chose not to open is listed as stopped. If that is all of
//! them, nothing connects. [`ForwardConnections::start_forward`] opens a
//! stopped or failed one while the connection is up, through the same gate:
//! a remote one's service is looked up again, and an approval that no
//! longer covers it is asked for again.
//!
//! A connection lost ends its forwards, then says why
//! ([`ForwardConnectionEvent::Lost`]). It never connects again by itself:
//! the tab opens another ([`ForwardConnections::open`], naming the one
//! before, whose answers go on counting). Nobody types on it, so nobody
//! would see it hang: keepalives are always sent, also for a host whose
//! settings turn them off.
//!
//! A login the user typed is kept beside it until it is closed, so that
//! connecting again need not ask for it: worked out as a terminal's
//! reconnect by hand is ([`Reconnection::work_out_confirmed`]), so it goes
//! to another address only once the user says yes
//! ([`ForwardConnections::again`]). It is dropped, and asked for again, once
//! a device may have refused it: also when that device then took another
//! answer (a passcode, a new password for an expired one).
//!
//! Locking the vault does to it what it does to a Files tab: one waiting
//! for the user with a stored login ends, one logging in does not go on,
//! and an open one stays open, holding no login. The typed one kept is
//! wiped too.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use super::connection::{FileConnection, Lost, OpeningEvent};
use super::forward::{self, ForwardState, ForwardStatus, Forwards, PortForward};
use super::origin::{HostOrigin, HostSession, ReconnectRefused, Reconnection};
use super::own_forward::{with_own, HostForward, OwnForwardError, OwnForwards};
use super::remote_approval::{
    settle_all, AskForward, Gate, HostForwards, RemoteForwardApprovals, RemoteForwardDecision,
    RemoteForwardQuestion, Settled, TabAnswers,
};
use super::{
    HostKeyDecision, HostKeyQuestion, Keepalive, LockGate, LoginPrompt, OpenError, QuestionId,
    QuestionIds, RemoteAnswer, Reply, SessionManager, SessionTarget, SshTarget,
};
use crate::credentials::{AddressChange, Profiles};
use crate::known_hosts::KnownHosts;
use crate::workspace::{HostId, HostMove, Workspace};

/// Which connection a command is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ForwardConnectionId(pub u64);

/// What a connection reports, in order: its questions, then `Forwards` as
/// each opens and `Connected`, or `Failed`; while connected, `Forwards` on
/// every change. `Lost` when it ends once logged in (not when it is closed).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ForwardConnectionEvent {
    /// Whether to open one of the workspace's forwards: decide with
    /// [`ForwardConnections::decide_forward`]. Nothing listens, and before
    /// `Connected` nothing is sent to the device, until then.
    Forward { question: RemoteForwardQuestion },
    /// An untrusted host key: [`ForwardConnections::decide_host_key`].
    HostKey { question: HostKeyQuestion },
    /// A login question: [`ForwardConnections::answer_prompt`] or
    /// [`ForwardConnections::cancel`].
    Prompt { prompt: LoginPrompt },
    /// Something the login tells the user, that ends nothing. Never a
    /// secret.
    Notice { text: String },
    /// Every forward as it is now, those not open included.
    Forwards { forwards: Vec<ForwardStatus> },
    /// Logged in, and each forward to open was started (its state says how
    /// that went). `kept`: the login the user typed got in, and is kept to
    /// connect again ([`ForwardConnections::again`]).
    Connected { kept: bool },
    /// It could not be opened (given up included): why. `kept`: the login
    /// the user typed is kept to connect again, as nothing of it was sent;
    /// otherwise it is dropped, as another try could lock the account.
    Failed { reason: String, kept: bool },
    /// The connection ended: why, and the forwards, none of which listens
    /// any more. `kept`: as for `Connected`, which may not have come: a
    /// connection can end while its forwards open.
    Lost {
        reason: String,
        forwards: Vec<ForwardStatus>,
        kept: bool,
    },
}

/// Why the forwards of a host were not started on a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpenForwardsError {
    /// Neither the workspace nor the user has a forward for the host.
    #[error("the host has no port forwards")]
    NoForwards,
    /// The session is not an SSH one.
    #[error("port forwards go over SSH, and this is not an SSH connection")]
    NotSsh,
}

/// Why no connection was made when the user opened none of the forwards.
const NONE_OPENED: &str = "you opened none of its forwards, so there is nothing to connect for";

/// Why a login going on at a lock of the vault was not used (#96).
const LOCKED_MEANWHILE: &str =
    "the vault was locked while this tab was logging in: unlock it and connect again";

const GIVEN_UP: &str = "the login was cancelled";

enum Command {
    Answer(Reply<Vec<String>>),
    HostKey(Reply<HostKeyDecision>),
    Forward(RemoteAnswer),
    Cancel,
    Start(String),
}

struct Slot {
    commands: mpsc::UnboundedSender<Command>,
    /// Dropped: the connection ends.
    open: oneshot::Sender<()>,
    task: JoinHandle<()>,
    forwards: Arc<Forwards>,
    answers: TabAnswers,
    typed: KeptLogin,
}

/// How a connection with a login the user typed was asked for, the login
/// included (wiped when dropped); `None` with a stored profile, or once
/// the login was let go.
type KeptLogin = Arc<Mutex<Option<HostOrigin>>>;

fn kept(typed: &KeptLogin) -> MutexGuard<'_, Option<HostOrigin>> {
    typed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets go of the login `typed` once the vault locks; never ends.
async fn forget_at_lock(locks: LockGate, typed: KeptLogin) -> Infallible {
    locks.lock().await;
    kept(&typed).take();
    std::future::pending().await
}

impl Slot {
    /// Ends the connection. Its task is done once its ports are closed.
    fn end(self) -> JoinHandle<()> {
        drop(self.open);
        self.task
    }
}

/// The open connections that carry forwards and no terminal, by id.
/// Closing one, or dropping this, ends its connection and every listener
/// on it.
pub struct ForwardConnections {
    slots: Mutex<HashMap<ForwardConnectionId, Slot>>,
    next: AtomicU64,
    known_hosts: KnownHosts,
    approvals: RemoteForwardApprovals,
    own: OwnForwards,
    /// The manager's count of vault locks, as it changes.
    locks: watch::Receiver<u64>,
}

impl ForwardConnections {
    /// Connections that check the host keys, keep the approvals and open
    /// the user's own forwards that `manager`'s sessions do, and follow its
    /// vault locks ([`SessionManager::forget_logins`]).
    pub fn new(manager: &SessionManager) -> Self {
        Self {
            slots: Mutex::default(),
            next: AtomicU64::new(1),
            known_hosts: manager.inner.known_hosts.clone(),
            approvals: manager.inner.remote_approvals.clone(),
            own: manager.inner.own_forwards.clone(),
            locks: manager.inner.locks.subscribe(),
        }
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<ForwardConnectionId, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The forwards a connection to `host` would open, none of them open
    /// yet: what the tab shows first (empty: there are none to open).
    pub fn planned(
        &self,
        workspace: &Workspace,
        host: &HostId,
    ) -> Result<Vec<ForwardStatus>, OwnForwardError> {
        let resolved = workspace
            .resolve_host(host)
            .ok_or_else(|| OwnForwardError::NoHost(host.clone()))?;
        let own = self.own.planned(workspace, host)?;
        Ok(with_own(resolved.port_forwards(), own)
            .into_iter()
            .map(|HostForward { forward, own }| ForwardStatus {
                spec: forward.spec(),
                name: forward.name,
                state: ForwardState::Stopped,
                last_failure: None,
                connections: None,
                own: own.is_some(),
            })
            .collect())
    }

    /// The session that connects again as `id` did, with the login the user
    /// typed for it, by the rule of a terminal's reconnect by hand
    /// ([`Reconnection::work_out_confirmed`], `confirmed` as there): refused
    /// with [`ReconnectRefused::AddressToConfirm`] while the host is at
    /// another address than the login was typed for, and `id` stays as it
    /// is. Give it to [`Self::open`]. `None`: no typed login is kept.
    pub fn again(
        &self,
        id: ForwardConnectionId,
        profiles: &Profiles<'_>,
        confirmed: &[AddressChange],
    ) -> Option<Result<HostSession, ReconnectRefused>> {
        let origin = kept(&self.slots().get(&id)?.typed).clone()?;
        let worked_out = Reconnection::work_out_confirmed(&origin, Some(profiles), confirmed);
        Some(worked_out.and_then(|reconnection| match reconnection {
            Reconnection::Again(session) => Ok(session),
            // Of a workspace no longer open, whose tabs are closed.
            Reconnection::AsMade { .. } => Err(ReconnectRefused::Gone {
                name: origin.name().to_owned(),
            }),
        }))
    }

    /// The hosts of `moves` in the workspace at `root` have new ids: the
    /// connections to them connect again to the new ones, as sessions do
    /// ([`SessionManager::move_hosts`]).
    pub fn move_hosts(&self, root: &Path, moves: &[HostMove]) {
        for slot in self.slots().values() {
            if let Some(origin) = kept(&slot.typed).as_mut() {
                origin.follow(root, moves);
            }
        }
    }

    /// How many times the vault was locked so far: read it before working
    /// the session out, and give it to [`Self::open`].
    pub fn locks(&self) -> u64 {
        *self.locks.borrow()
    }

    /// Connects to the host of `session` (from
    /// [`Profiles::host_session`] or [`Self::again`], worked out when
    /// [`Self::locks`] was `as_of`) and opens `forwards`, the workspace's
    /// for it ([`crate::workspace::ResolvedHost::port_forwards`]), and the
    /// user's own. `before`: the tab's connection until now, which this one
    /// replaces: it is closed first, and what the user answered about its
    /// forwards goes on counting. Returns at once; follow the events. Must
    /// be called from within a Tokio runtime.
    pub fn open(
        &self,
        session: HostSession,
        forwards: Vec<PortForward>,
        as_of: u64,
        before: Option<ForwardConnectionId>,
    ) -> Result<
        (
            ForwardConnectionId,
            mpsc::UnboundedReceiver<ForwardConnectionEvent>,
        ),
        OpenForwardsError,
    > {
        let before = before.and_then(|id| self.slots().remove(&id));
        let SessionTarget::Ssh(mut target) = session.target else {
            return Err(OpenForwardsError::NotSsh);
        };
        // Nobody types here to find out that the device has gone.
        if target.keepalive == Keepalive::Off {
            target.keepalive = Keepalive::PerConnectTimeout;
        }
        let answers = before
            .as_ref()
            .map_or_else(TabAnswers::default, |slot| slot.answers.clone());
        let host = HostForwards::of(
            &session.origin,
            &target.host,
            target.port,
            forwards,
            Some(&self.own),
            &self.approvals,
            &answers,
        );
        if host.forwards.is_empty() {
            return Err(OpenForwardsError::NoForwards);
        }
        let id = ForwardConnectionId(self.next.fetch_add(1, Ordering::Relaxed));
        let (events_tx, events) = mpsc::unbounded_channel();
        let (commands_tx, commands) = mpsc::unbounded_channel();
        let (open, mut closed) = oneshot::channel::<()>();
        let running = Arc::new(Forwards::counting());
        // A question with a stored login behind it ends at a lock (#355).
        let locks = LockGate::new(self.locks.clone(), as_of);
        if let Some(text) = session.note {
            let _ = events_tx.send(ForwardConnectionEvent::Notice { text });
        }
        let moves = session.origin.address_moves().to_vec();
        let typed: KeptLogin = Arc::new(Mutex::new(
            session.origin.is_typed().then_some(session.origin),
        ));
        let mut forgetting = Box::pin(forget_at_lock(locks.clone(), typed.clone()));
        let run = Run {
            moves,
            known_hosts: self.known_hosts.clone(),
            timeout: target.connect_timeout,
            lock_gate: target.holds_stored_login().then(|| locks.clone()),
            locks,
            target: Some(target),
            host,
            answers: answers.clone(),
            typed: typed.clone(),
            forwards: running.clone(),
            asker: Asker {
                events: events_tx.clone(),
                commands,
                waiting: VecDeque::new(),
                lock_gate: None,
            },
        };
        let before = before.map(Slot::end);
        let forwards = running.clone();
        let login = typed.clone();
        let task = tokio::spawn(async move {
            // The ports of the connection before are free by then.
            if let Some(before) = before {
                let _ = before.await;
            }
            let ended = tokio::select! {
                biased;
                _ = &mut closed => None,
                // Nobody follows it: a port nobody sees open is closed.
                () = events_tx.closed() => None,
                never = &mut forgetting => match never {},
                ended = run.run() => Some(ended),
            };
            // Before anybody hears that it ended, nothing listens.
            let listed = forwards.status();
            forwards.end().await;
            let event = match ended {
                None => {
                    kept(&login).take();
                    return;
                }
                Some(Ended::Failed { reason, unsent }) => {
                    let mut login = kept(&login);
                    if !unsent {
                        login.take();
                    }
                    let kept = login.is_some();
                    ForwardConnectionEvent::Failed { reason, kept }
                }
                Some(Ended::Lost(lost)) => ForwardConnectionEvent::Lost {
                    reason: lost.to_string(),
                    forwards: listed.into_iter().map(not_listening).collect(),
                    kept: kept(&login).is_some(),
                },
            };
            let _ = events_tx.send(event);
            drop(events_tx);
            // What is kept to connect again goes at a lock, or once closed.
            if kept(&login).is_some() {
                tokio::select! {
                    _ = &mut closed => {}
                    never = &mut forgetting => match never {},
                }
            }
        });
        self.slots().insert(
            id,
            Slot {
                commands: commands_tx,
                open,
                task,
                forwards: running,
                answers,
                typed,
            },
        );
        Ok((id, events))
    }

    fn command(&self, id: ForwardConnectionId, command: Command) {
        if let Some(slot) = self.slots().get(&id) {
            let _ = slot.commands.send(command);
        }
    }

    /// Answers the prompt `prompt` ([`LoginPrompt::id`]) only: dropped if
    /// another question waits by the time it arrives.
    pub fn answer_prompt(&self, id: ForwardConnectionId, prompt: QuestionId, answers: Vec<String>) {
        self.command(id, Command::Answer(Reply::to(prompt, answers)));
    }

    /// Decides the host-key question `question` ([`HostKeyQuestion::id`])
    /// only: dropped if another question waits by the time it arrives.
    pub fn decide_host_key(
        &self,
        id: ForwardConnectionId,
        question: QuestionId,
        decision: HostKeyDecision,
    ) {
        self.command(id, Command::HostKey(Reply::to(question, decision)));
    }

    /// Answers the forward question `question`
    /// ([`RemoteForwardQuestion::id`]), which showed the forward `spec`,
    /// only: an answer to another question, or about another forward, is
    /// dropped and the question waiting stays asked (#350).
    pub fn decide_forward(
        &self,
        id: ForwardConnectionId,
        question: QuestionId,
        spec: &str,
        decision: RemoteForwardDecision,
    ) {
        self.command(
            id,
            Command::Forward(RemoteAnswer {
                shown: Some(spec.into()),
                reply: Reply::to(question, decision),
            }),
        );
    }

    /// Gives up a connection being opened: it ends `Failed`.
    pub fn cancel(&self, id: ForwardConnectionId) {
        self.command(id, Command::Cancel);
    }

    /// Opens the forward `name`, stopped or failed, over the open
    /// connection, asking first if the user has not approved it. Its state
    /// comes as [`ForwardConnectionEvent::Forwards`].
    pub fn start_forward(&self, id: ForwardConnectionId, name: &str) {
        self.command(id, Command::Start(name.to_owned()));
    }

    /// Stops the forward `name`: once this returns, its port is closed and
    /// the connections it carried have ended. `false` if it was not
    /// listening.
    pub async fn stop_forward(&self, id: ForwardConnectionId, name: &str) -> bool {
        let Some(forwards) = self.slots().get(&id).map(|slot| slot.forwards.clone()) else {
            return false;
        };
        forwards.stop(name).await
    }

    /// Closes the connection and ends its forwards; nothing more is
    /// reported. Once this returns, none of its ports is open.
    pub async fn close(&self, id: ForwardConnectionId) {
        let slot = self.slots().remove(&id);
        if let Some(slot) = slot {
            let _ = slot.end().await;
        }
    }

    /// Closes every connection (the window that showed them is gone, or
    /// starts afresh), without waiting for it.
    pub fn close_all(&self) {
        self.slots().clear();
    }
}

/// `status` of a connection that has ended.
fn not_listening(status: ForwardStatus) -> ForwardStatus {
    ForwardStatus {
        state: match status.state {
            ForwardState::Listening { .. } => ForwardState::Stopped,
            other => other,
        },
        connections: None,
        ..status
    }
}

/// How a connection ended by itself.
enum Ended {
    /// Why it was not opened. `unsent`: nothing of the login was sent, so
    /// trying it again is safe.
    Failed {
        reason: String,
        unsent: bool,
    },
    Lost(Lost),
}

impl Ended {
    /// Not opened, and the login is not to be tried again unasked.
    fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
            unsent: false,
        }
    }
}

/// Asks the tab, and takes what it says.
struct Asker {
    events: mpsc::UnboundedSender<ForwardConnectionEvent>,
    commands: mpsc::UnboundedReceiver<Command>,
    /// Forwards to start, asked for while a question was open.
    waiting: VecDeque<String>,
    /// Ends the wait for an answer when the vault locks.
    lock_gate: Option<LockGate>,
}

impl Asker {
    fn send(&self, event: ForwardConnectionEvent) {
        let _ = self.events.send(event);
    }

    /// The next forward to start. Anything else said now answers nothing.
    async fn start(&mut self) -> String {
        if let Some(name) = self.waiting.pop_front() {
            return name;
        }
        loop {
            match self.commands.recv().await {
                Some(Command::Start(name)) => return name,
                Some(_) => {}
                // Closed: the task ends for that by itself.
                None => std::future::pending().await,
            }
        }
    }
}

impl AskForward for Asker {
    async fn ask_forward(
        &mut self,
        mut question: RemoteForwardQuestion,
    ) -> Option<RemoteForwardDecision> {
        // Answers sent before this question was asked were not about it.
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Cancel => return None,
                Command::Start(name) => self.waiting.push_back(name),
                _ => {}
            }
        }
        question.id = QuestionIds.next();
        let asked = question.clone();
        self.send(ForwardConnectionEvent::Forward { question });
        let gate = self.lock_gate.clone();
        let answered = async {
            loop {
                match self.commands.recv().await? {
                    Command::Forward(answer) if answer.answers(&asked) => {
                        return Some(*answer.reply.value())
                    }
                    Command::Cancel => return None,
                    Command::Start(name) => self.waiting.push_back(name),
                    _ => {}
                }
            }
        };
        match gate {
            Some(gate) => gate.until_lock(answered).await,
            None => answered.await,
        }
    }
}

/// One connection's life.
struct Run {
    /// Taken by the login.
    target: Option<SshTarget>,
    known_hosts: KnownHosts,
    moves: Vec<AddressChange>,
    timeout: Duration,
    host: HostForwards,
    answers: TabAnswers,
    typed: KeptLogin,
    forwards: Arc<Forwards>,
    asker: Asker,
    /// Whether the vault was locked since the login was read; and the same
    /// for the waits for the user, if a stored login is behind them.
    locks: LockGate,
    lock_gate: Option<LockGate>,
}

impl Run {
    async fn run(mut self) -> Ended {
        // Each forward is settled before anything is sent to the device,
        // as a terminal session does.
        self.asker.lock_gate = self.lock_gate.clone();
        let gates = self.host.gates.clone();
        let Some(settled) = settle_all(gates, &mut self.asker, self.timeout).await else {
            return Ended::failed(self.given_up());
        };
        // From here on the login has its own gate, and once logged in no
        // login waits behind a question.
        self.asker.lock_gate = None;
        if settled.denied.len() == self.host.forwards.len() {
            // Connecting again asks again.
            self.lock_answers().clear();
            return Ended::Failed {
                reason: NONE_OPENED.into(),
                unsent: true,
            };
        }
        let connection = match self.log_in().await {
            Ok(connection) => connection,
            Err(ended) => return ended,
        };
        let opening = forward::Opening {
            forwards: &self.host.forwards,
            own: &self.host.own,
            closed: &settled.denied,
            targets: &settled.targets,
        };
        let events = self.asker.events.clone();
        let report = Box::new(move |forwards: Vec<ForwardStatus>| {
            // None left: the connection has ended, which is told apart.
            if !forwards.is_empty() {
                let _ = events.send(ForwardConnectionEvent::Forwards { forwards });
            }
        });
        // Listed first: a connection lost while they open says them all.
        self.forwards.list(&opening, connection.device(), report);
        tokio::select! {
            biased;
            lost = connection.lost() => return Ended::Lost(lost),
            () = self.forwards.start(opening) => {}
        }
        let kept = kept(&self.typed).is_some();
        self.asker.send(ForwardConnectionEvent::Connected { kept });
        tokio::select! {
            lost = connection.lost() => Ended::Lost(lost),
            () = async {
                loop {
                    let name = self.asker.start().await;
                    self.start(&name).await;
                }
            } => unreachable!("starts forwards until it is dropped"),
        }
    }

    fn lock_answers(&self) -> MutexGuard<'_, Vec<(super::RemoteForwardKey, bool)>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn given_up(&self) -> String {
        if self.lock_gate.as_ref().is_some_and(LockGate::was_hit) {
            OpenError::VaultLocked.to_string()
        } else {
            GIVEN_UP.into()
        }
    }

    /// Logs in as a file connection does, passing its questions out and
    /// the answers in; or why it did not.
    async fn log_in(&mut self) -> Result<FileConnection, Ended> {
        let target = self
            .target
            .take()
            .ok_or_else(|| Ended::failed("it has logged in already"))?;
        let mut opening = FileConnection::open_carrying(
            target,
            self.known_hosts.clone(),
            std::mem::take(&mut self.moves),
            self.lock_gate.clone(),
            Some(Arc::downgrade(&self.forwards)),
        );
        let mut connection = loop {
            tokio::select! {
                event = opening.next() => match event {
                    Some(OpeningEvent::HostKey(question)) => {
                        self.asker.send(ForwardConnectionEvent::HostKey { question });
                    }
                    Some(OpeningEvent::Prompt(prompt)) => {
                        self.asker.send(ForwardConnectionEvent::Prompt { prompt });
                    }
                    Some(OpeningEvent::Notice(text)) => {
                        self.asker.send(ForwardConnectionEvent::Notice { text });
                    }
                    Some(OpeningEvent::Opened(connection)) => break connection,
                    Some(OpeningEvent::Failed(error)) => return Err(Ended::Failed {
                        reason: error.to_string(),
                        unsent: error.allows_auto_reconnect(),
                    }),
                    None => return Err(Ended::failed("the connection ended while it was being opened")),
                },
                command = self.asker.commands.recv() => match command {
                    Some(Command::Answer(answers)) => opening.reply(answers),
                    Some(Command::HostKey(decision)) => opening.decide(decision),
                    Some(Command::Cancel) | None => return Err(Ended::failed(GIVEN_UP)),
                    // Answers no question of the login; nothing is listed
                    // to start yet.
                    Some(Command::Forward(_) | Command::Start(_)) => {}
                },
            }
        };
        if self.locks.locked() {
            connection.close().await;
            return Err(Ended::failed(LOCKED_MEANWHILE));
        }
        if !connection.password_stands() {
            kept(&self.typed).take();
        }
        connection.forget_login();
        Ok(connection)
    }

    /// Opens the forward `name` again, asking first unless it is approved.
    async fn start(&mut self, name: &str) {
        let listening = self
            .forwards
            .status()
            .iter()
            .any(|status| status.name == name && status.is_listening());
        let gate = self
            .host
            .gates
            .iter()
            .find(|gate| gate.forward.name == name);
        let Some(gate) = gate.filter(|_| !listening).cloned() else {
            return;
        };
        // Asked for by the user now: a "no" from before does not stand.
        let spec = gate.forward.spec();
        self.lock_answers()
            .retain(|(key, open)| *open || key.forward != spec);
        self.settle_and_open(name, gate).await;
    }

    async fn settle_and_open(&mut self, name: &str, gate: Gate) {
        let target = match gate.settle(&mut self.asker, self.timeout).await {
            Some(Settled::Open(at)) => Ok(at),
            Some(Settled::Unresolved(reason)) => Err(reason),
            Some(Settled::Denied) | None => return,
        };
        self.forwards.open(name, Some(target)).await;
    }
}
