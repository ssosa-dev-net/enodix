//! X11 forwarding (#687): the windows of programs that run on the device,
//! shown by the X server of this computer.
//!
//! The device decides what travels on an X11 connection, so a hacked one can
//! do to the X server what any program can. Hence:
//!
//! - It is off unless a workspace's `x11_forwarding` asks for it, and that
//!   only asks: the user says yes on this computer, before the session
//!   connects ([`Gate`]). "Always" is there for [`X11Kind::Limited`] alone,
//!   kept as an agent forwarding is ([`X11Approvals`]).
//! - [`X11Kind::Limited`] programs are untrusted to the X server (its
//!   SECURITY extension), which is proved for each connection
//!   ([`display::Display::open`]); where the X server cannot do that, nothing
//!   is forwarded, and never [`X11Kind::Full`] instead.
//! - The device gets a cookie made for its connection. The X server hears of
//!   nothing before a program has shown that cookie, and its own cookie never
//!   leaves this computer.
//! - Channels are taken only on a connection that asked for X11, and until
//!   the user stops it ([`Access::stop`]) or the X server hangs.

mod display;
mod wire;

use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use bytes::Bytes;
use russh::client::{ChannelOpenHandle, Msg};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelReadHalf, ChannelWriteHalf};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch, Semaphore};

use super::agent_approval::KeptKeys;
use super::forward::remote_unread;
use super::output::Flow;
use super::unread::Unread;
use super::{AgentForwardingKey, SessionEvent};
use crate::approvals::{ApprovalFile, ApprovalKind};
use crate::logging::ActionRecord;
use crate::policy;
use crate::workspace::X11Forwarding;
pub use display::X11Display;
use display::{Control, Display, Problem, Stream};
use wire::{Setup, COOKIE_BYTES, COOKIE_PROTOCOL};

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "x11_forwarding.json";

/// How many X11 connections a session carries at once, and how many all of
/// them together: an X server takes some 256, its own desktop's among them.
pub const X11_CONNECTIONS_MAX: usize = 32;
static ALL_CONNECTIONS: Semaphore = Semaphore::const_new(64);

/// How many are being set up at once: each takes three connections for that.
static SETUPS: Semaphore = Semaphore::const_new(4);

/// How long a program may take to start its connection.
const PROGRAM_STARTS_WITHIN: Duration = Duration::from_secs(30);

/// How long the X server may take over anything asked of it. One that takes
/// longer is held by a program, or hangs.
const DISPLAY_ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// How often it is asked something while a session has connections to it.
const DISPLAY_ASKED_EVERY: Duration = Duration::from_secs(3);

/// The most of what a program sends that waits until its connection stands.
const HELD_MAX: usize = 64 * 1024;

/// How often in a row it may take longer than [`DISPLAY_IS_SLOW`] over that:
/// a program may let go of it for a moment only.
const SLOW_ANSWERS_MAX: usize = 3;
const DISPLAY_IS_SLOW: Duration = Duration::from_secs(2);

/// How long the device may take to make room for what a program is told
/// before its connection stands.
const DEVICE_TAKES_WITHIN: Duration = Duration::from_secs(10);

/// How long the X server may take to end a connection its program ended.
const LAST_WORDS: Duration = Duration::from_secs(5);

/// How long the device's second answer is waited for once the first came:
/// one is about X11, one about the shell. Not at all if the first was a no:
/// a shell that starts late is worth more than an early end.
pub(super) const SECOND_ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// What programs on the device may do to the X server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum X11Kind {
    /// They are untrusted to it (`ssh -X`): kept from the pictures of other
    /// programs' windows and from typing into them. Not from the clipboard,
    /// nor from taking the keyboard over.
    Limited,
    /// All that a program of this computer may (`ssh -Y`).
    Full,
}

impl X11Kind {
    /// The kind a host's setting asks for, if any.
    pub fn of(setting: X11Forwarding) -> Option<Self> {
        match setting {
            X11Forwarding::Off => None,
            X11Forwarding::Limited => Some(Self::Limited),
            X11Forwarding::Full => Some(Self::Full),
        }
    }
}

/// The question a session asks before it forwards X11 for a host whose
/// settings ask for it; nothing is sent to the device until it is answered
/// ([`super::SessionManager::decide_x11_forwarding`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct X11Question {
    /// Which question this is, to name in the answer.
    pub id: super::QuestionId,
    /// The host's name, as the workspace names it.
    pub name: String,
    /// The address and port the session connects to.
    pub host: String,
    pub port: u16,
    /// What the connection goes through ([`super::SshTarget::through`]).
    pub through: Vec<String>,
    pub kind: X11Kind,
}

/// The user's answer to an [`X11Question`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum X11Decision {
    /// Connect without it: the default, and what closing the question means.
    /// Holds for the tab until it is closed.
    WithoutForwarding,
    /// Forward it for this tab: its reconnects too, until it is closed.
    ForwardThisSession,
    /// Forward it, and from now on to this host at this address and port
    /// without asking. For [`X11Kind::Full`] it is for this tab only.
    AlwaysForward,
}

/// The hosts whose limited X11 forwarding the user always allows, each as
/// agent forwarding keeps one ([`AgentForwardingKey`]).
#[derive(Clone)]
pub struct X11Approvals {
    kept: KeptKeys<AgentForwardingKey>,
}

impl X11Approvals {
    /// The approvals kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is remembered.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self {
            kept: KeptKeys::in_file(data_folder.join(FILE_NAME)),
        }
    }

    /// Approvals kept only as long as this value (and its clones) lives.
    pub fn in_memory() -> Self {
        Self {
            kept: KeptKeys::in_memory(),
        }
    }

    /// The same approvals, each one given through this handle (and its
    /// clones) told to `record` (#495).
    #[must_use]
    pub fn with_record(self, record: ActionRecord) -> Self {
        Self {
            kept: self.kept.with_record(record, ApprovalKind::X11Forwarding),
        }
    }

    /// Remembers to always forward limited X11 for `key`.
    pub fn remember(&self, key: AgentForwardingKey) -> io::Result<()> {
        self.kept.remember(key)
    }

    pub(crate) fn file(&self) -> &ApprovalFile {
        self.kept.file()
    }
}

/// What a tab answered, kept for its reconnects: the answer holds while the
/// key and the kind stay the same, and until X11 is stopped in the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabAnswer {
    key: AgentForwardingKey,
    kind: X11Kind,
    forward: bool,
}

impl TabAnswer {
    /// Whether a duplicate of the tab goes by it too: full X11 is asked
    /// about in every tab.
    pub(super) fn is_for_duplicates(&self) -> bool {
        self.kind == X11Kind::Limited || !self.forward
    }
}

/// What a session to a workspace host whose settings ask for X11 needs to
/// settle it before connecting.
pub(super) struct Gate {
    pub(super) key: AgentForwardingKey,
    pub(super) question: X11Question,
    pub(super) approvals: X11Approvals,
    /// The tab's answer, shared with the manager's entry.
    pub(super) answer: Arc<Mutex<Option<TabAnswer>>>,
}

impl Gate {
    /// Whether to forward X11 on this connection: as remembered, as the tab
    /// answered, or as the user answers now (asked through `link`). `None`:
    /// the session was closed while asking.
    async fn settle(self, link: &mut super::Link) -> Option<bool> {
        let kind = self.question.kind;
        let limited = kind == X11Kind::Limited;
        if limited && self.approvals.kept.contains(&self.key) {
            return Some(true);
        }
        let answered = self
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(answer) = answered.filter(|a| a.key == self.key && a.kind == kind) {
            return Some(answer.forward);
        }
        let decision = link.ask_x11_forwarding(self.question).await?;
        let forward = match decision {
            X11Decision::WithoutForwarding => false,
            X11Decision::ForwardThisSession => true,
            X11Decision::AlwaysForward => {
                if limited && self.approvals.remember(self.key.clone()).is_ok() {
                    // Looked up each time, so that it asks once taken back.
                    return Some(true);
                }
                true
            }
        };
        if forward {
            let given = GivenOnce {
                key: &self.key,
                kind,
            };
            self.approvals
                .file()
                .given_once(ApprovalKind::X11Forwarding, &given);
        }
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(TabAnswer {
            key: self.key,
            kind,
            forward,
        });
        Some(forward)
    }
}

/// What is recorded of a yes for one tab.
#[derive(Serialize)]
struct GivenOnce<'a> {
    #[serde(flatten)]
    key: &'a AgentForwardingKey,
    kind: X11Kind,
}

/// Who says that a session may forward X11.
pub(super) enum Leave {
    /// The user, asked if need be.
    Asked(Box<Gate>),
    /// The caller, who has the user's word
    /// ([`super::OpenOptions::forward_x11_without_asking`]).
    Given,
    /// Nobody.
    No,
}

/// Settles X11 forwarding for a connection about to be made: what the
/// session has to carry it, `Some(None)` when it forwards none (the terminal
/// says why, unless the user chose so), `None` when the session was closed
/// meanwhile.
pub(super) async fn settle(
    kind: Option<X11Kind>,
    leave: Leave,
    which: &X11Display,
    stopped: &Arc<AtomicBool>,
    link: &mut super::Link,
) -> Option<Option<Arc<Access>>> {
    let Some(kind) = kind.filter(|_| !matches!(leave, Leave::No)) else {
        return Some(None);
    };
    // Whatever was allowed: the device can bring a reconnect about.
    if stopped.load(Ordering::Acquire) {
        link.say("X11 is not forwarded: it was stopped in this tab. A new tab asks again.");
        return Some(None);
    }
    if let Err(forbidden) = policy::in_force().x11_forwarding(kind) {
        link.say(&format!("X11 is not forwarded: {forbidden}"));
        return Some(None);
    }
    // Before the question: there is no point in one about an X server that
    // cannot do it.
    let ready = async {
        let display = Display::find(which)?;
        tokio::time::timeout(DISPLAY_ANSWERS_WITHIN, display.can_do(kind))
            .await
            .unwrap_or_else(|_| Err(display.silent()))?;
        Ok::<_, Problem>(display)
    };
    let ready = tokio::select! {
        ready = ready => ready,
        () = link.closed_while_waiting() => return None,
    };
    let display = match ready {
        Ok(display) => display,
        Err(problem) => {
            link.say(&format!("X11 is not forwarded: {problem}."));
            return Some(None);
        }
    };
    if let Leave::Asked(gate) = leave {
        if !gate.settle(link).await? {
            return Some(None);
        }
    }
    Some(Access::new(kind, display, stopped.clone(), link))
}

/// Whether a connection's X11 channels are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// The device was not asked for X11 yet.
    NotAsked,
    Asked,
    /// Stopped, or refused by the device: for good, on this connection.
    Off,
}

/// The device's answer to being asked for X11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Yes,
    No,
    /// It answered about the shell only.
    None,
}

/// What one connection to a device needs to carry its X11 connections.
pub(super) struct Access {
    kind: X11Kind,
    display: Display,
    /// What programs must show: the device knows it.
    cookie: [u8; COOKIE_BYTES],
    standing: watch::Sender<Standing>,
    /// Kept with the tab: it was stopped there, so that a reconnect forwards
    /// nothing.
    stopped: Arc<AtomicBool>,
    /// The device said yes.
    granted: AtomicBool,
    places: Arc<Semaphore>,
    /// What waits unread over all of them.
    unread: Arc<AtomicUsize>,
    /// The app's own connection to the X server, while there are others.
    keeper: tokio::sync::Mutex<Weak<Keeper>>,
    /// Whether the terminal was told of a connection that failed here.
    told: AtomicBool,
    events: mpsc::WeakUnboundedSender<SessionEvent>,
    flow: Arc<Flow>,
}

impl Access {
    fn new(
        kind: X11Kind,
        display: Display,
        stopped: Arc<AtomicBool>,
        link: &super::Link,
    ) -> Option<Arc<Self>> {
        let mut cookie = [0; COOKIE_BYTES];
        getrandom::fill(&mut cookie).ok()?;
        Some(Arc::new(Self {
            kind,
            display,
            cookie,
            standing: watch::Sender::new(Standing::NotAsked),
            stopped,
            granted: AtomicBool::new(false),
            places: Arc::new(Semaphore::new(X11_CONNECTIONS_MAX)),
            unread: Arc::default(),
            keeper: tokio::sync::Mutex::new(Weak::new()),
            told: AtomicBool::new(false),
            events: link.events.downgrade(),
            flow: link.flow(),
        }))
    }

    /// The kind the connection forwards now, if it does.
    pub(super) fn forwards(&self) -> Option<X11Kind> {
        let on = *self.standing.borrow() == Standing::Asked && self.granted.load(Ordering::Acquire);
        on.then_some(self.kind)
    }

    /// What to ask the device with, on a shell's channel: the protocol, the
    /// cookie and the screen. From here on it may open channels.
    pub(super) fn ask(&self) -> Option<(&'static str, String, u32)> {
        policy::in_force().x11_forwarding(self.kind).ok()?;
        let on = self.standing.send_if_modified(|standing| {
            let first = *standing == Standing::NotAsked;
            if first {
                *standing = Standing::Asked;
            }
            first
        });
        (on || *self.standing.borrow() == Standing::Asked).then(|| {
            let cookie = crate::logging::hex(self.cookie);
            (COOKIE_PROTOCOL, cookie, self.display.screen)
        })
    }

    /// The device answered [`Self::ask`]. A no to a second shell takes
    /// nothing from the first.
    pub(super) fn answered(&self, answer: Answer) {
        if answer == Answer::Yes {
            if !self.granted.swap(true, Ordering::AcqRel) {
                self.report();
            }
            return;
        }
        if self.granted.load(Ordering::Acquire) {
            return;
        }
        self.standing.send_replace(Standing::Off);
        self.tell(match answer {
            Answer::No => {
                "X11 is not forwarded: the device refused it. An OpenSSH server needs \
                 \"X11Forwarding yes\" in its sshd_config, and xauth installed"
            }
            _ => "X11 is not forwarded: the device did not answer when asked for it",
        });
    }

    /// Ends the X11 connections and takes no more, in this tab for good.
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        let was_on = self.standing.send_replace(Standing::Off) == Standing::Asked;
        if was_on {
            self.report();
        }
    }

    /// The connection to the device is over, and so are its X11 connections:
    /// one that waits for the device to take something would not notice.
    pub(super) fn ends_with_session(self: Arc<Self>) -> impl Drop {
        struct Ends(Arc<Access>);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.standing.send_replace(Standing::Off);
            }
        }
        Ends(self)
    }

    /// Tells the owner whether X11 is forwarded now.
    fn report(&self) {
        if let Some(events) = self.events.upgrade() {
            let _ = events.send(SessionEvent::X11(self.forwards()));
        }
    }

    /// Says `text` in the terminal.
    fn tell(&self, text: &str) {
        if let Some(events) = self.events.upgrade() {
            let line = super::notice(text);
            self.flow.read(line.len());
            let _ = events.send(SessionEvent::Output(line));
        }
    }

    /// The device opened an X11 channel: taken if this connection asked for
    /// X11 and may still have it, and there is a place for it. The rest is a
    /// task's, so that a slow X server holds up nothing else.
    pub(super) async fn take(self: &Arc<Self>, channel: Channel<Msg>, reply: ChannelOpenHandle) {
        let allowed = policy::in_force().x11_forwarding(self.kind);
        if *self.standing.borrow() != Standing::Asked || allowed.is_err() {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return;
        }
        let places = (
            self.places.clone().try_acquire_owned(),
            ALL_CONNECTIONS.try_acquire(),
        );
        let (Ok(place), Ok(of_all)) = places else {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return;
        };
        reply.accept().await;
        let access = self.clone();
        tokio::spawn(async move {
            let _places = (place, of_all);
            let (from_device, to_device) = channel.split();
            let mut standing = access.standing.subscribe();
            tokio::select! {
                () = access.carry(from_device, &to_device) => {}
                _ = standing.wait_for(|standing| *standing == Standing::Off) => {}
            }
            let _ = to_device.close().await;
        });
    }

    /// Carries one program's connection until either side ends it.
    async fn carry(
        self: &Arc<Self>,
        mut from_device: ChannelReadHalf,
        to_device: &ChannelWriteHalf<Msg>,
    ) {
        let started =
            tokio::time::timeout(PROGRAM_STARTS_WITHIN, program_starts(&mut from_device)).await;
        let Ok(Some((setup, mut held))) = started else {
            return;
        };
        if !setup.shows(&self.cookie) {
            let answer = setup.turned_away("X11 forwarding: wrong cookie\n");
            return turn_away(answer, &mut from_device, to_device).await;
        }
        // What the program sends now waits here: the X server is given
        // nothing but the setup until the connection is what it must be.
        let opening = self.open(&setup);
        let Some(opened) = holding(&mut from_device, &mut held, opening).await else {
            return;
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(problem) => {
                if !self.told.swap(true, Ordering::AcqRel) {
                    self.tell(&format!("A program's X11 connection failed: {problem}"));
                }
                let answer = setup.turned_away("X11 forwarding: the display cannot be used\n");
                return turn_away(answer, &mut from_device, to_device).await;
            }
        };
        let answering =
            tokio::time::timeout(DEVICE_TAKES_WITHIN, to_device.data_bytes(opened.answer));
        let Some(Ok(Ok(()))) = holding(&mut from_device, &mut held, answering).await else {
            return;
        };
        let unread = Unread::new(remote_unread(), self.unread.clone());
        move_bytes(opened.stream, held.into(), from_device, to_device, &unread).await;
        drop(opened.keeper);
    }

    /// A connection to the X server for the program that sent `setup`.
    async fn open(self: &Arc<Self>, setup: &Setup) -> Result<Opened, Problem> {
        let opening = async {
            let _turn = SETUPS.acquire().await;
            let keeper = self.keeper().await?;
            let (stream, answer) = self
                .display
                .open(self.kind, setup, &mut *keeper.control().await?)
                .await?;
            Ok(Opened {
                stream,
                answer,
                keeper,
            })
        };
        tokio::time::timeout(DISPLAY_ANSWERS_WITHIN, opening)
            .await
            .unwrap_or_else(|_| Err(self.display.silent()))
    }

    /// The app's own connection to the X server, made if there is none.
    async fn keeper(self: &Arc<Self>) -> Result<Arc<Keeper>, Problem> {
        let mut kept = self.keeper.lock().await;
        if let Some(keeper) = kept.upgrade() {
            return Ok(keeper);
        }
        let keeper = Arc::new(Keeper {
            display: self.display.clone(),
            control: tokio::sync::Mutex::new(self.display.control().await?),
        });
        *kept = Arc::downgrade(&keeper);
        tokio::spawn(watch_display(Arc::downgrade(&keeper), Arc::downgrade(self)));
        Ok(keeper)
    }
}

/// A program's connection to the X server.
struct Opened {
    stream: Box<dyn Stream>,
    /// What the X server answered to its setup.
    answer: Vec<u8>,
    keeper: Arc<Keeper>,
}

/// The app's own connection to the X server: it has cookies made over it,
/// and notices by it when a program holds the X server. There while the
/// session has X11 connections.
struct Keeper {
    display: Display,
    control: tokio::sync::Mutex<Control>,
}

impl Keeper {
    /// The connection, to ask one thing after another; made anew if a wait
    /// on it was cut short.
    async fn control(&self) -> Result<tokio::sync::MutexGuard<'_, Control>, Problem> {
        let mut control = self.control.lock().await;
        if !control.is_whole() {
            *control = self.display.control().await?;
        }
        Ok(control)
    }
}

/// Asks the X server something every [`DISPLAY_ASKED_EVERY`] while the
/// session has X11 connections. A program may hold the X server, untrusted
/// or not, and on an X11 desktop that stops every window, this app's too: so
/// one that does not answer in time ends the session's X11 connections, as
/// does one that is slow again and again.
async fn watch_display(keeper: Weak<Keeper>, access: Weak<Access>) {
    let mut slow = 0;
    loop {
        tokio::time::sleep(DISPLAY_ASKED_EVERY).await;
        let Some(keeper) = keeper.upgrade() else {
            return;
        };
        let since = tokio::time::Instant::now();
        let asked = tokio::time::timeout(DISPLAY_ANSWERS_WITHIN, async {
            keeper.control().await?.answers().await
        })
        .await;
        slow = if since.elapsed() > DISPLAY_IS_SLOW {
            slow + 1
        } else {
            0
        };
        match asked {
            // An error: it ended, and the connections with it.
            Ok(_) if slow < SLOW_ANSWERS_MAX => {}
            _ => {
                if let Some(access) = access.upgrade() {
                    access.stop();
                    access.tell(&format!(
                        "X11 forwarding is stopped: {}",
                        access.display.silent()
                    ));
                }
                return;
            }
        }
    }
}

/// Waits for `what` while what the program sends goes to `held`: a channel
/// left unread would stop the terminal too. `None`: the program ended its
/// connection, or sent too much.
async fn holding<T>(
    from_device: &mut ChannelReadHalf,
    held: &mut Vec<u8>,
    what: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(what);
    loop {
        tokio::select! {
            done = &mut what => return Some(done),
            message = from_device.wait() => match message? {
                ChannelMsg::Data { data } => {
                    held.extend_from_slice(&data);
                    if held.len() > HELD_MAX {
                        return None;
                    }
                }
                ChannelMsg::Eof | ChannelMsg::Close => return None,
                _ => {}
            }
        }
    }
}

/// Tells a program with `answer` that it gets no connection.
async fn turn_away(
    answer: Vec<u8>,
    from_device: &mut ChannelReadHalf,
    to_device: &ChannelWriteHalf<Msg>,
) {
    let telling = tokio::time::timeout(DEVICE_TAKES_WITHIN, async {
        let _ = to_device.data_bytes(answer).await;
        let _ = to_device.eof().await;
    });
    holding(from_device, &mut Vec::new(), telling).await;
}

/// Reads until the program's setup is whole; gives it, and what came after
/// it. `None`: it is none, or the channel ended.
async fn program_starts(from_device: &mut ChannelReadHalf) -> Option<(Setup, Vec<u8>)> {
    let mut read = Vec::new();
    loop {
        match from_device.wait().await? {
            ChannelMsg::Data { data } => read.extend_from_slice(&data),
            ChannelMsg::Eof | ChannelMsg::Close => return None,
            _ => continue,
        }
        if let Some((setup, length)) = Setup::read(&read).ok()? {
            read.drain(..length);
            return (read.len() <= HELD_MAX).then_some((setup, read));
        }
    }
}

/// Moves bytes both ways until either side ends, `held` first. What the
/// device sends is taken at once, whatever the X server does, and waits
/// here, counted in `unread`: a channel left unread would stop the terminal
/// too. Past its limits the connection ends.
async fn move_bytes(
    stream: Box<dyn Stream>,
    held: Bytes,
    mut from_device: ChannelReadHalf,
    to_device: &ChannelWriteHalf<Msg>,
    unread: &Unread,
) {
    let (mut from_display, mut to_display) = tokio::io::split(stream);
    let (queue, mut queued) = mpsc::unbounded_channel::<Bytes>();
    unread.add(held.len());
    let _ = queue.send(held);
    let arriving = async move {
        while let Some(message) = from_device.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    unread.add(data.len() + MESSAGE_COST);
                    if unread.is_too_much() || queue.send(data).is_err() {
                        return Err(());
                    }
                }
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(())
    };
    let writing = async move {
        let mut first = true;
        while let Some(data) = queued.recv().await {
            if to_display.write_all(&data).await.is_err() || to_display.flush().await.is_err() {
                return Err(());
            }
            let cost = if std::mem::take(&mut first) {
                0
            } else {
                MESSAGE_COST
            };
            unread.take(data.len() + cost);
        }
        let _ = to_display.shutdown().await;
        Ok(())
    };
    let sending = async {
        let mut buffer = vec![0; 32 * 1024];
        while let Ok(read @ 1..) = from_display.read(&mut buffer).await {
            if to_device.data(&buffer[..read]).await.is_err() {
                return;
            }
        }
        let _ = to_device.eof().await;
    };
    let from_program = async {
        if tokio::try_join!(arriving, writing).is_ok() {
            // The X server ends its side then.
            tokio::time::sleep(LAST_WORDS).await;
        }
    };
    tokio::select! {
        () = from_program => {}
        () = sending => {}
        // Not read, and nothing more comes to notice it by.
        () = unread.stalled() => {}
    }
}

/// What a piece that waits costs beside its bytes.
const MESSAGE_COST: usize = 128;
