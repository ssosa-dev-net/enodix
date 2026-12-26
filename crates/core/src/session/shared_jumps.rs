//! Logged-in connections to jump hosts, kept and used again (#125): a
//! second session, Files tab, job or tunnel through the same jump host goes
//! over the connection the first one logged in, so a jump host that wants a
//! one-time code asks for one, not one per tab.
//!
//! What is shared is a jump host and the whole way to it, never the session
//! to a device: a jump connection carries `direct-tcpip` channels and
//! nothing else (agent forwarding and remote forwards are refused on it), so
//! what goes over it cannot reach what else does.
//!
//! **Who may use one.** Two ways are the same when everything that decided
//! the first login is the same for every hop up to there ([`HopKey`]): the
//! workspace and its folder, the jump host, its address, port, user name,
//! credential profile, the login itself, its legacy setting, and the proxy
//! before the first. The key is an HMAC under a random key of this process,
//! so the pool holds no password. A jump host made by hand
//! ([`super::JumpHost::owner`] `None`) is never shared. At **every** use,
//! by one who holds it too, it is looked at again ([`SharedHop::check`]):
//! its host key trusted now, its proxy command approved now, the
//! certificate or key it logged in with still there and valid. A key
//! trusted once, or a proxy command allowed for one session, fails that
//! check at once, so such a connection is its session's alone.
//!
//! **How long.** Each use is a [`Lease`]; dropping it gives it back. With
//! none left, the connection closes once the grace time has passed since the
//! last session left ([`JumpSharing::grace`]). A job's plan on screen keeps
//! those it counts on for [`PLAN_HOLDS`], which is no use of them. One that
//! is *retired* takes no new sessions and closes with its last; retiring one
//! retires those beyond it. A login serves for [`LONGEST_JUMP_LOGIN`] at
//! most, however busy it is: a connection is retired by then, and with it
//! those beyond it, which go through that login. [`Retired`] says why, which decides whether a
//! running job that holds it may go on. A script's tunnels, which open
//! connections for as long as they run, ask at each ([`Lease::stands`]).
//!
//! **Two at once.** One login at a time per way; the others wait and are
//! told how it ended ([`Outcome`]). A login that asks a question where nobody
//! is there to answer never passes for one that was cancelled: every host of
//! a job would log in to be asked it. A touch of a security key (#124) is
//! such a question: one serves all who go over the connection.
//!
//! **Locks.** The pool's mutex is never held across an await, and nothing is
//! dropped while it is held: a hop holds a lease on the hop before it, whose
//! drop takes the mutex again. Leases may be dropped and connections retired
//! or closed from any thread, with a Tokio runtime or without: these change
//! what is written down and tell the pool's one task, which disconnects.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

use russh::client::Handle;
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use russh::Disconnect;
use tokio::sync::{mpsc, watch};

use super::hop_channel::HopCut;
use super::login_gate::{LoginGate, LoginRun};
use super::proxy_command::{CommandGuard, ProxyCommandKey};
use super::ssh::{self, Client};
use super::unread::UnreadLimits;
use super::{
    agent, JumpHost, NegotiatedAlgorithms, OpenError, Prompter, Proxy, SecurityKeyFailure,
    SessionEvent, SshAgent, SshAuth,
};
use crate::known_hosts::KnownHosts;

/// The longest a connection to a jump host is kept after its last use.
pub const MAX_JUMP_GRACE_MINUTES: u32 = 60;

/// How long one is kept after its last use when nothing says otherwise.
pub const DEFAULT_JUMP_GRACE_MINUTES: u32 = 5;

/// The longest one login to a jump host serves new sessions: a one-time code
/// typed in the morning lets nobody in the next day, though a tab stayed
/// open. What goes over the connection by then goes on.
pub const LONGEST_JUMP_LOGIN: Duration = Duration::from_secs(12 * 60 * 60);

/// How long a refused login is not tried again by itself (a job's other
/// hosts, an automatic reconnect, a restored tab): the same password would
/// be refused again, and accounts lock.
const REFUSED_FOR: Duration = Duration::from_secs(60);

/// A connection heard from this lately needs no ping before it is used.
const HEARD_LATELY: Duration = Duration::from_secs(3);

/// The longest a connection may take to answer the ping before it is used.
const PING_WAIT: Duration = Duration::from_secs(5);

/// How long a job's plan on screen keeps the connections it counts on: its
/// start after that may find them gone, and is refused.
const PLAN_HOLDS: Duration = Duration::from_secs(10 * 60);

/// How long closing one connection may take.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// How long after a message the pool looks again: russh tells that a
/// connection ended a moment before it counts as closed.
const LOOK_AGAIN: Duration = Duration::from_millis(300);

/// Whether, and for how long, connections to jump hosts are shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JumpSharing {
    /// Off: every session logs in to its jump hosts itself.
    pub enabled: bool,
    /// How long a connection is kept after its last use; zero closes it with
    /// its last session.
    pub grace: Duration,
    /// How long after its login it takes new sessions, however much it is
    /// used; [`LONGEST_JUMP_LOGIN`] at most.
    pub longest: Duration,
}

impl JumpSharing {
    /// Shared, and kept for `minutes` after the last use, at most
    /// [`MAX_JUMP_GRACE_MINUTES`].
    pub fn for_minutes(minutes: u32) -> Self {
        Self {
            enabled: true,
            grace: Duration::from_secs(u64::from(minutes.min(MAX_JUMP_GRACE_MINUTES)) * 60),
            longest: LONGEST_JUMP_LOGIN,
        }
    }

    /// Every session logs in to its jump hosts itself.
    pub fn never() -> Self {
        Self {
            enabled: false,
            grace: Duration::ZERO,
            longest: LONGEST_JUMP_LOGIN,
        }
    }
}

impl Default for JumpSharing {
    fn default() -> Self {
        Self::for_minutes(DEFAULT_JUMP_GRACE_MINUTES)
    }
}

/// Whose jump host a [`JumpHost`] is, and where its connection may be shared:
/// set by [`crate::credentials::Profiles`] when it was given a pool. Not part
/// of how the host is reached: it stays out of a plan's review digest, and
/// out of `Debug` (it holds a local path).
#[derive(Clone)]
pub struct HopOwner {
    pub(crate) pool: SharedJumps,
    /// The workspace's credential scope.
    pub(crate) scope: String,
    /// Its resolved root folder: a copy elsewhere does not share.
    pub(crate) folder: PathBuf,
    /// The credential profile it logs in with, if it has a usable one.
    pub(crate) profile: Option<String>,
    /// [`SharedJumps::profile_changes`], read before the profile was: a
    /// login with one that was changed since is for no one else.
    pub(crate) as_of: u64,
}

impl PartialEq for HopOwner {
    /// Whose it is, whenever that was read.
    fn eq(&self, other: &Self) -> bool {
        self.pool == other.pool
            && self.scope == other.scope
            && self.folder == other.folder
            && self.profile == other.profile
    }
}

impl Eq for HopOwner {}

impl fmt::Debug for HopOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HopOwner(..)")
    }
}

/// Names a way to a jump host: equal only for ways a connection may be
/// shared between (see the module).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct HopKey([u8; 32]);

/// What a kept connection is retired by: one hop of its way.
#[derive(Clone)]
struct HopFacts {
    scope: String,
    folder: PathBuf,
    profile: Option<String>,
    /// [`HopOwner::as_of`].
    as_of: u64,
}

/// Why a connection takes no new sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retired {
    /// The vault or the computer was locked.
    Locked,
    /// Sharing was turned off.
    Never,
    /// Its workspace was closed.
    Workspace,
    /// The jump host opens no more channels on it. Those beyond it need
    /// none, and go on.
    Full,
    /// What let it in counts no more (its host key, an approval, its
    /// profile, its certificate).
    Undone,
    /// It stopped answering.
    Silent,
    /// Its login, or one before it on its way, is too old
    /// ([`JumpSharing::longest`]).
    Old,
    /// A running job logged in with what it was started with, though the
    /// profile was changed or deleted since: it is that job's alone.
    Outdated,
}

impl Retired {
    /// Whether a running job that holds the connection may go on using it: a
    /// screen lock at lunch does not fail the hosts it had not reached.
    fn holders_go_on(self) -> bool {
        matches!(
            self,
            Self::Locked | Self::Never | Self::Workspace | Self::Full | Self::Outdated | Self::Old
        )
    }
}

/// What uses a connection, for counting ([`SharedJump`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum JumpUser {
    Session(u64),
    Job(u64),
    /// The plan of a job on screen, which counts on it.
    Plan,
}

/// How a session or file connection uses its jump hosts' connections (#125).
/// The default is one a person sits at.
#[derive(Clone, Default)]
pub struct JumpUse {
    /// Nobody answers its questions: one that comes up is refused at once,
    /// and those who wait for the same login learn that it takes a person.
    unattended: bool,
    /// It was opened by the app restoring a layout, not by hand: a login
    /// refused a moment ago is not tried again.
    restored: bool,
    job: Option<JobJumps>,
    /// When the user asked for it in one go with others (#488).
    together: Option<SystemTime>,
    /// What its logins ask before they send a stored password (#488):
    /// `None` until it is opened, and for one that a person asked for and
    /// no manager opens (a file connection, a tunnel).
    logins: Option<LoginRun>,
}

impl JumpUse {
    /// For a tab the app opens by itself as it restores a layout.
    pub fn restored() -> Self {
        Self {
            restored: true,
            ..Self::default()
        }
    }

    /// How the next connection of a session with these options uses them:
    /// only the first is the app's, what follows is asked for by hand.
    pub(super) fn take_for_opening(&mut self) -> Self {
        let now = self.clone();
        self.restored = false;
        self.together = None;
        now
    }

    /// The same, for one of many tabs that the user asked for in one go at
    /// `asked`, which is the same for all of them (#488): one finds out
    /// whether a stored password is right before the others send it.
    pub fn together(self, asked: SystemTime) -> Self {
        Self {
            together: Some(asked),
            ..self
        }
    }

    /// The same, for the host `name` that logs in with `profile` (#488).
    pub(crate) fn for_host(mut self, name: &str, profile: Option<&str>) -> Self {
        self.logins = self.logins.map(|run| run.for_host(name, profile));
        self
    }

    /// The console it was opened to let the job in: it took the password it
    /// was sent, if one was (#622).
    pub(crate) fn let_in(&self) {
        if let Some(run) = &self.logins {
            run.let_in();
        }
    }

    /// It is opened now by a manager whose gate is `gate`, to a workspace
    /// host if `origin` says which (#488).
    pub(super) fn log_in_through(
        &mut self,
        gate: &LoginGate,
        automatic: bool,
        origin: Option<&super::HostOrigin>,
    ) {
        if self.logins.is_some() {
            return;
        }
        let run = match self.together {
            _ if automatic => gate.by_itself(),
            Some(asked) => gate.together(asked),
            None => gate.by_hand(),
        };
        self.logins = Some(match origin {
            Some(origin) => run.for_host(origin.name(), None),
            None => run,
        });
    }

    /// For a connection nobody answers questions for.
    pub fn unattended() -> Self {
        Self {
            unattended: true,
            ..Self::default()
        }
    }

    /// The same, for a connection nobody answers questions for.
    pub(crate) fn with_nobody_there(self) -> Self {
        Self {
            unattended: true,
            ..self
        }
    }

    /// The same, whose logins ask `run` before they send a stored password
    /// (#488).
    pub(crate) fn with_logins(self, run: LoginRun) -> Self {
        Self {
            logins: Some(run),
            ..self
        }
    }

    /// For a host of `job`.
    pub(crate) fn of_job(job: &JobJumps) -> Self {
        Self {
            unattended: true,
            job: Some(job.clone()),
            logins: job.0.logins.get().cloned(),
            ..Self::default()
        }
    }
}

impl fmt::Debug for JumpUse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JumpUse")
            .field("unattended", &self.unattended)
            .finish_non_exhaustive()
    }
}

/// The jump connections a running job uses: it holds each until it ends, and
/// remembers the logins that its other hosts must not try again.
#[derive(Clone)]
pub(crate) struct JobJumps(Arc<JobJumpsInner>);

struct JobJumpsInner {
    id: u64,
    /// The pool's count of closes when the job started
    /// ([`State::closed`]).
    closes: OnceLock<u64>,
    held: Mutex<HashMap<HopKey, Lease>>,
    failed: Mutex<HashMap<HopKey, OpenError>>,
    /// Whose login the plan was reviewed with, by way.
    users: Mutex<HashMap<HopKey, String>>,
    /// What the job's logins ask before they send a stored password
    /// (#488), once it starts.
    logins: OnceLock<LoginRun>,
}

impl Default for JobJumps {
    fn default() -> Self {
        Self::new()
    }
}

impl JobJumps {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(Arc::new(JobJumpsInner {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            closes: OnceLock::new(),
            held: Mutex::default(),
            failed: Mutex::default(),
            users: Mutex::default(),
            logins: OnceLock::new(),
        }))
    }

    /// The job's logins go through `run` (#488).
    pub(crate) fn log_in_through(&self, run: LoginRun) {
        let _ = self.0.logins.set(run);
    }

    /// Who it is among the users of a connection.
    pub(crate) fn user(&self) -> JumpUser {
        JumpUser::Job(self.0.id)
    }

    /// The job starts: what the user closes in `pool` from now on, it does
    /// not log in to again.
    pub(crate) fn begin(&self, pool: &SharedJumps) {
        self.0.closes.get_or_init(|| pool.0.state().closes);
    }

    /// Holds `leases`, the connections the job's plan counted on: its hosts
    /// go over them, or over another login of the same user.
    pub(crate) fn hold(&self, leases: Vec<Lease>) {
        let mut let_go = Vec::new();
        for lease in leases {
            locked(&self.0.users).insert(lease.hop.key, lease.hop.user.clone());
            let_go.extend(locked(&self.0.held).insert(lease.hop.key, lease));
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A shared connection a session goes over: which jump host's, and whose
/// login it is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedJumpUse {
    /// The jump host's id in the workspace.
    pub jump_host: String,
    pub user: String,
    /// When it was logged in to, in milliseconds since 1970.
    pub since: u64,
}

impl SharedJumpUse {
    /// When it was logged in to, as a clock here shows it.
    pub fn at(&self) -> String {
        chrono::DateTime::from_timestamp_millis(i64::try_from(self.since).unwrap_or_default())
            .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default()
    }

    /// What the session's pane and log say.
    pub fn told(&self) -> String {
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!(" as {}", self.user)
        };
        format!(
            "reached through the shared connection to {}, logged in at {}{user}",
            self.jump_host,
            self.at()
        )
    }
}

/// A connection to a jump host that is kept, as the user is shown it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedJump {
    /// Which connection it is: another login to the same jump host has
    /// another number.
    pub id: u64,
    #[serde(flatten)]
    pub hop: SharedJumpUse,
    /// The sessions, Files tabs and port-forward tabs that go over it.
    pub sessions: usize,
    /// The running jobs that do.
    pub jobs: usize,
    /// It takes no new sessions and closes with its last.
    pub closing: bool,
}

/// What pressing "Close shared connections" ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedJumpsInUse {
    pub connections: usize,
    pub sessions: usize,
    pub jobs: usize,
}

/// When a connection was last heard from, and who is told when it ends.
#[derive(Clone, Default)]
pub(super) struct Heard {
    at: Arc<AtomicU64>,
    ended: Arc<OnceLock<mpsc::UnboundedSender<()>>>,
}

impl Heard {
    fn now() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        let start = START.get_or_init(Instant::now);
        // Never 0, which is "not yet".
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX) + 1
    }

    pub(super) fn note(&self) {
        self.at.store(Self::now(), Ordering::Relaxed);
    }

    /// The connection has ended (told by its handler).
    pub(super) fn ended(&self) {
        if let Some(task) = self.ended.get() {
            let _ = task.send(());
        }
    }

    fn at(&self) -> u64 {
        self.at.load(Ordering::Relaxed)
    }

    fn within(&self, time: Duration) -> bool {
        let at = self.at();
        at != 0 && u128::from(Self::now().saturating_sub(at)) < time.as_millis()
    }
}

/// What a login proved itself with, where that can be looked at again.
#[derive(Clone)]
pub(super) struct Identity {
    /// The public key the server accepted.
    pub key: PublicKey,
    /// Until when its certificate is valid, if it logged in with one
    /// (seconds since 1970).
    pub valid_until: Option<u64>,
    /// It is an RSA key that signed the login with SHA-1 (#497).
    pub signed_with_sha1: bool,
    /// The agent that holds the key, if one signed the login: this one
    /// alone, where the target may name several (#543).
    pub agent: Option<SshAgent>,
}

impl Identity {
    pub(super) fn of_key(key: PublicKey) -> Self {
        Self {
            key,
            valid_until: None,
            signed_with_sha1: false,
            agent: None,
        }
    }

    /// The same, asked to sign with `hash`: for an RSA key, none is SHA-1.
    pub(super) fn signing_with(mut self, hash: Option<HashAlg>) -> Self {
        self.signed_with_sha1 = hash.is_none() && self.key.algorithm().is_rsa();
        self
    }

    pub(super) fn of_certificate(certificate: &russh::keys::Certificate) -> Self {
        Self {
            key: PublicKey::from(certificate.public_key().clone()),
            valid_until: Some(certificate.valid_before()),
            signed_with_sha1: false,
            agent: None,
        }
    }
}

/// Where the key of an [`Identity`] is.
enum KeyPlace {
    File(PathBuf),
    Agent(SshAgent),
}

/// What a login to a jump host gave, for the pool to keep.
pub(super) struct LoggedIn {
    pub handle: Handle<Client>,
    pub algorithms: NegotiatedAlgorithms,
    pub guard: Option<CommandGuard>,
    /// Who logged in: the target's user name, or the one that was typed.
    pub user: String,
    /// The host key the server showed.
    pub shown: Option<PublicKeyOrCertificate>,
    /// The proxy command that carries it, as it was approved.
    pub command: Option<ProxyCommandKey>,
    pub identity: Option<Identity>,
    pub heard: Heard,
    /// Closes the channel it goes over, on a shared jump host's connection.
    pub cut: Option<HopCut>,
}

/// When a login was made, on both clocks: the monotonic one may stand still
/// while the computer sleeps, and the other may be set back.
#[derive(Clone, Copy)]
struct LoginTime {
    at: Instant,
    clock: SystemTime,
}

impl LoginTime {
    fn now() -> Self {
        Self {
            at: Instant::now(),
            clock: SystemTime::now(),
        }
    }

    /// Whether it was `longest` ago or more, on either clock.
    fn is_past(self, longest: Duration) -> bool {
        self.at.elapsed() >= longest || self.clock.elapsed().is_ok_and(|age| age >= longest)
    }
}

/// A logged-in connection to a jump host, over the one before it.
pub(super) struct SharedHop {
    id: u64,
    key: HopKey,
    /// The jump host's id in the workspace, its address and port.
    name: String,
    host: String,
    port: u16,
    handle: Handle<Client>,
    /// Keeps the hop before it, closes its channel there, and ends the
    /// proxy command that carries it.
    before: Option<Lease>,
    _cut: Option<HopCut>,
    _guard: Option<CommandGuard>,
    /// What retires it: every hop of its way, its own last.
    way: Vec<HopFacts>,
    algorithms: NegotiatedAlgorithms,
    user: String,
    since: SystemTime,
    /// The oldest login of its way.
    oldest: LoginTime,
    shown: Option<PublicKeyOrCertificate>,
    command: Option<ProxyCommandKey>,
    identity: Option<(Identity, KeyPlace)>,
    connect_timeout: Duration,
    heard: Heard,
    /// One ping at a time, for all who are about to use it.
    ping: tokio::sync::Mutex<()>,
    /// Somebody answered a question of its login, or touched a security key
    /// for it: another would ask again.
    asked: bool,
    /// It has opened a channel: it is not one that never opens any.
    carried: AtomicBool,
    /// The channels being opened on it.
    opening: AtomicUsize,
    /// The user closed it.
    closed_here: AtomicBool,
    /// Unread output over all connections of the pool
    /// ([`UnreadLimits::total`]).
    unread: Arc<AtomicUsize>,
}

impl SharedHop {
    /// The hops of the way, this one last.
    fn chain(self: &Arc<Self>) -> Vec<Arc<Self>> {
        let mut chain = vec![self.clone()];
        let mut at = self.clone();
        while let Some(before) = &at.before {
            let hop = before.hop.clone();
            chain.push(hop.clone());
            at = hop;
        }
        chain.reverse();
        chain
    }

    fn depth(&self) -> usize {
        self.way.len()
    }

    fn shown(&self) -> SharedJumpUse {
        SharedJumpUse {
            jump_host: self.name.clone(),
            user: self.user.clone(),
            since: self
                .since
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or_default(),
        }
    }

    /// Whether what let this one hop in still counts now (see the module).
    async fn check(&self, known_hosts: &KnownHosts, proxy: Option<&Proxy>) -> bool {
        let trusted = self
            .shown
            .as_ref()
            .is_some_and(|shown| ssh::key_stands(known_hosts, &self.host, self.port, shown));
        if !trusted {
            return false;
        }
        if let Some(command) = &self.command {
            let approved = matches!(
                proxy,
                Some(Proxy::Command(now)) if now.approvals.proxy_command_approved(command)
            );
            if !approved {
                return false;
            }
        }
        let Some((identity, place)) = &self.identity else {
            return true;
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|now| now.as_secs())
            .unwrap_or_default();
        if identity.valid_until.is_some_and(|until| now >= until) {
            return false;
        }
        match place {
            KeyPlace::File(file) => file.exists(),
            KeyPlace::Agent(which) => agent::holds(which, &identity.key).await,
        }
    }

    /// Whether the jump host answers. One heard from a moment ago does; data
    /// that arrives while the answer is awaited counts too, as the answer
    /// waits behind it on a busy link.
    async fn answers(&self) -> bool {
        if self.handle.is_closed() {
            return false;
        }
        if self.heard.within(HEARD_LATELY) {
            return true;
        }
        let _one = self.ping.lock().await;
        if self.heard.within(HEARD_LATELY) {
            return true;
        }
        let before = self.heard.at();
        let wait = PING_WAIT.min(self.connect_timeout);
        let answered = tokio::time::timeout(wait, self.handle.send_ping()).await;
        !self.handle.is_closed() && (answered.is_ok() || self.heard.at() != before)
    }
}

/// One use of a [`SharedHop`]: given back by dropping it.
pub(crate) struct Lease {
    id: u64,
    hop: Arc<SharedHop>,
    pool: Weak<Pool>,
}

impl Lease {
    pub(super) fn handle(&self) -> &Handle<Client> {
        &self.hop.handle
    }

    pub(super) fn algorithms(&self) -> &NegotiatedAlgorithms {
        &self.hop.algorithms
    }

    pub(super) fn shown(&self) -> SharedJumpUse {
        self.hop.shown()
    }

    /// Which connection it is ([`SharedJump::id`]).
    pub(super) fn connection(&self) -> u64 {
        self.hop.id
    }

    /// Whether one who holds it may go on over it, though it may take no
    /// new sessions.
    pub(super) fn goes_on(&self) -> bool {
        self.pool.upgrade().is_some_and(|pool| {
            pool.state().hops.get(&self.hop.id).is_some_and(|kept| {
                !kept.close
                    && !kept.hop.handle.is_closed()
                    && kept.retired.is_none_or(Retired::holders_go_on)
            })
        })
    }

    /// Whether one who holds it may open something new over it: looked at
    /// again as at any use ([`SharedHop::check`]).
    pub(super) async fn stands(&self, known_hosts: &KnownHosts, proxy: Option<&Proxy>) -> bool {
        if !self.goes_on() {
            return false;
        }
        let stands = self.hop.check(known_hosts, proxy).await;
        if !stands {
            if let Some(pool) = self.pool.upgrade() {
                pool.retire_hop(self.hop.id, Retired::Undone);
            }
        }
        stands
    }

    /// Whether its login is too old for a new session.
    pub(super) fn is_past(&self) -> bool {
        self.pool.upgrade().is_some_and(|pool| {
            let state = pool.state();
            let retired = state.hops.get(&self.hop.id).and_then(|kept| kept.retired);
            retired == Some(Retired::Old) || self.hop.oldest.is_past(state.sharing().longest)
        })
    }

    /// Whether the user closed the connection.
    pub(super) fn closed_here(&self) -> bool {
        self.hop.closed_here.load(Ordering::SeqCst)
    }

    /// The jump host opens no more channels on this connection: the next
    /// session logs in anew.
    pub(super) fn full(&self) {
        if let Some(pool) = self.pool.upgrade() {
            pool.retire_hop(self.hop.id, Retired::Full);
        }
    }

    /// Which connection it is, once [`Self::full`] was called on it.
    pub(super) fn is_full(&self) -> Option<FullHop> {
        let full = self.pool.upgrade().is_some_and(|pool| {
            pool.state()
                .hops
                .get(&self.hop.id)
                .is_some_and(|kept| kept.full)
        });
        full.then(|| self.refusing())
    }

    fn refusing(&self) -> FullHop {
        // In this order: one opened meanwhile is noted before it stops
        // counting as being opened.
        let more = self.hop.opening.load(Ordering::SeqCst) > 0;
        FullHop {
            connection: self.hop.id,
            carried: more || self.hop.carried.load(Ordering::SeqCst),
        }
    }

    /// The hop itself, uncounted: for a channel being opened on it, which
    /// must not keep it once nobody uses it.
    pub(super) fn hop(&self) -> Arc<SharedHop> {
        self.hop.clone()
    }

    /// What bounds the unread output of a connection over it.
    pub(super) fn unread(&self) -> (UnreadLimits, Arc<AtomicUsize>) {
        let limits = self
            .pool
            .upgrade()
            .map(|pool| pool.state().unread)
            .unwrap_or_default();
        (limits, self.hop.unread.clone())
    }
}

impl SharedHop {
    pub(super) fn connection(&self) -> &Handle<Client> {
        &self.handle
    }

    /// A channel opened on it by `open`, noted for [`FullHop`].
    pub(super) async fn opening<T, E>(
        &self,
        open: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        self.opening.fetch_add(1, Ordering::SeqCst);
        let opened = open.await;
        if opened.is_ok() {
            self.carried.store(true, Ordering::SeqCst);
        }
        self.opening.fetch_sub(1, Ordering::SeqCst);
        opened
    }
}

/// A connection that opens no more channels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FullHop {
    connection: u64,
    /// It opened some before, or may be about to: others wait for its
    /// answer.
    carried: bool,
}

/// The full connections one session met, to tell whether another login may
/// get it further.
#[derive(Default)]
pub(crate) struct FullHops(std::collections::HashSet<u64>);

impl FullHops {
    /// Whether to try again after `full` opened no channel. The next one may
    /// be full as well by then (the hosts of a job go over it all at once),
    /// so this goes on for as long as each took somebody along; a jump host
    /// that opens none at all is not logged in to again and again.
    pub(crate) fn try_again(&mut self, full: Option<FullHop>) -> bool {
        full.is_some_and(|full| {
            let first = self.0.is_empty();
            self.0.insert(full.connection) && (first || full.carried)
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        {
            let mut state = pool.state();
            let Some(kept) = state.hops.get_mut(&self.hop.id) else {
                return;
            };
            // A hop beyond it gives back what it held since its own last
            // session left; a session, now.
            let used = match kept.leases.remove(&self.id) {
                Some(Used::Hop(last)) => last,
                Some(Used::By(_)) => Instant::now(),
                Some(Used::Planned(_)) => kept.last_used,
                None => return,
            };
            kept.last_used = kept.last_used.max(used);
        }
        pool.tell();
    }
}

/// Who holds a lease.
#[derive(Clone, Copy)]
enum Used {
    By(JumpUser),
    /// The hop beyond it, whose last session left then.
    Hop(Instant),
    /// The plan of a job, since then ([`PLAN_HOLDS`]).
    Planned(Instant),
}

impl Used {
    fn of(user: JumpUser) -> Self {
        match user {
            JumpUser::Session(_) | JumpUser::Job(_) => Self::By(user),
            JumpUser::Plan => Self::Planned(Instant::now()),
        }
    }
}

/// A connection in the pool.
struct Kept {
    hop: Arc<SharedHop>,
    leases: HashMap<u64, Used>,
    /// When the last session left it.
    last_used: Instant,
    retired: Option<Retired>,
    /// It opens no more channels ([`Retired::Full`], whatever else retired
    /// it).
    full: bool,
    /// Closed whoever uses it.
    close: bool,
}

/// A login under way, for those who wait for it.
struct Login {
    id: u64,
    way: Vec<HopFacts>,
    ended: watch::Receiver<Option<Outcome>>,
    /// Whether a person is being asked.
    asking: watch::Receiver<bool>,
    /// The connection is its session's alone: something retired it before
    /// it was made.
    retired: bool,
    /// The user closed the shared connections meanwhile.
    close: watch::Sender<bool>,
}

/// How a login ended, for those who waited for it.
#[derive(Clone)]
enum Outcome {
    /// Logged in: shared, or its session's alone. Or given up by its owner:
    /// the next one logs in.
    Over,
    /// It takes a person (a question, a host key, a secret manager to
    /// unlock, a security key to touch): one who has a person asks for
    /// itself.
    NeedsAPerson(OpenError),
    /// The login was refused, and would be again.
    Refused(OpenError),
    /// The jump host was not reached.
    Failed(OpenError),
}

#[derive(Default)]
struct State {
    /// What the user chose: [`Self::sharing`] says what holds.
    chosen: JumpSharing,
    unread: UnreadLimits,
    hops: HashMap<u64, Kept>,
    logins: HashMap<HopKey, Login>,
    refused: HashMap<HopKey, (Instant, OpenError)>,
    /// How many times the user closed the shared connections, and the last
    /// of them that closed each way: what was asked for before then does
    /// not log in again.
    closes: u64,
    closed: HashMap<HopKey, u64>,
    /// How many times a credential profile was changed or deleted, and the
    /// last of them for each (its scope and name).
    profile_changes: u64,
    changed_profiles: Vec<(String, String, u64)>,
}

impl State {
    /// How connections are shared now: as the user chose, as far as the
    /// policy lets them (#176).
    fn sharing(&self) -> JumpSharing {
        crate::policy::in_force().jump_sharing(self.chosen)
    }

    /// Whether a profile that logs in on `way` was changed or deleted since
    /// it was read.
    fn outdated(&self, way: &[HopFacts]) -> bool {
        way.iter().any(|hop| {
            self.changed_profiles
                .iter()
                .any(|(scope, name, at)| *at > hop.as_of && hop.is_of(scope, name))
        })
    }
}

impl HopFacts {
    /// Whether it logs in with the profile `name` of the workspace `scope`.
    fn is_of(&self, scope: &str, name: &str) -> bool {
        self.scope == scope
            && self
                .profile
                .as_ref()
                .is_some_and(|profile| crate::credentials::same_profile_name(profile, name))
    }
}

struct Pool {
    state: Mutex<State>,
    /// What keys are made with ([`HopKey`]).
    secret: [u8; 32],
    next: AtomicU64,
    unread: Arc<AtomicUsize>,
    /// Counts the changes, for who shows them.
    changed: watch::Sender<u64>,
    /// The task that closes connections, started with the first.
    task: OnceLock<mpsc::UnboundedSender<()>>,
}

impl Pool {
    fn state(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    fn next(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Tells the task to look, and who shows the connections that they
    /// changed. From any thread; never with the state locked.
    fn tell(&self) {
        if let Some(task) = self.task.get() {
            let _ = task.send(());
        }
        self.changed.send_modify(|changes| *changes += 1);
    }

    /// Retires the hop `id`, and unless it is only full, those beyond it.
    fn retire_hop(&self, id: u64, why: Retired) {
        {
            let mut state = self.state();
            if why == Retired::Full {
                if let Some(kept) = state.hops.get_mut(&id) {
                    kept.full = true;
                    kept.retired.get_or_insert(why);
                }
            } else {
                for kept in state.hops.values_mut() {
                    if kept.hop.chain().iter().any(|hop| hop.id == id) {
                        kept.retire(why);
                    }
                }
            }
        }
        self.tell();
    }

    /// Retires what is too old, takes out what is to be closed now, farthest
    /// hops first, and says when to look again.
    fn due(&self) -> (Vec<Kept>, Option<Instant>) {
        let mut state = self.state();
        let now = Instant::now();
        let JumpSharing { grace, longest, .. } = state.sharing();
        let mut next: Option<Instant> = None;
        let mut aged = false;
        for kept in state.hops.values_mut() {
            if kept.retired.is_some() {
                continue;
            }
            if kept.hop.oldest.is_past(longest) {
                kept.retire(Retired::Old);
                aged = true;
            } else {
                let until = kept.hop.oldest.at + longest;
                next = Some(next.map_or(until, |next| next.min(until)));
            }
        }
        let mut over = Vec::new();
        for (id, kept) in &state.hops {
            let unused = !kept.used();
            let until = kept.until(grace);
            if kept.close
                || kept.hop.handle.is_closed()
                || (unused && (kept.retired.is_some() || until <= now))
            {
                over.push(*id);
            } else if unused {
                next = Some(next.map_or(until, |next: Instant| next.min(until)));
            }
        }
        let mut over: Vec<Kept> = over
            .into_iter()
            .filter_map(|id| state.hops.remove(&id))
            .collect();
        for kept in &over {
            // Its grace time is no use of the hop before it, whose own
            // counts from when the last session left.
            if let Some(before) = &kept.hop.before {
                if let Some(held) = state
                    .hops
                    .get_mut(&before.hop.id)
                    .and_then(|before_it| before_it.leases.get_mut(&before.id))
                {
                    *held = Used::Hop(kept.last_used);
                }
            }
        }
        over.sort_by_key(|kept| std::cmp::Reverse(kept.hop.depth()));
        state
            .refused
            .retain(|_, (at, _)| now.duration_since(*at) < REFUSED_FOR);
        drop(state);
        if aged {
            self.changed.send_modify(|changes| *changes += 1);
        }
        (over, next)
    }
}

impl Kept {
    /// Whether a session, a job or a hop beyond it goes over it.
    fn used(&self) -> bool {
        self.leases
            .values()
            .any(|used| !matches!(used, Used::Planned(_)))
    }

    /// Whether a new session may go over it: looked at here and not left to
    /// the pool's task, whose timer may come late after a sleep.
    fn takes_new(&self, longest: Duration) -> bool {
        self.retired.is_none() && !self.hop.oldest.is_past(longest)
    }

    /// Until when it stays with nobody using it.
    fn until(&self, grace: Duration) -> Instant {
        let planned = self.leases.values().filter_map(|used| match used {
            Used::Planned(at) => Some(*at + PLAN_HOLDS),
            Used::By(_) | Used::Hop(_) => None,
        });
        planned.fold(self.last_used + grace, Instant::max)
    }

    /// Retired for `why`; a reason that lets nobody go on is not replaced
    /// by one that does.
    fn retire(&mut self, why: Retired) {
        if self.retired.is_none_or(Retired::holders_go_on) {
            self.retired = Some(why);
        }
    }
}

/// The task of a pool: closes connections once nobody uses them.
async fn look_after(pool: Weak<Pool>, mut told: mpsc::UnboundedReceiver<()>) {
    let mut again = None;
    loop {
        let next = {
            let Some(pool) = pool.upgrade() else {
                return;
            };
            let mut next;
            loop {
                let over;
                (over, next) = pool.due();
                if over.is_empty() {
                    break;
                }
                for kept in over {
                    let _ = tokio::time::timeout(
                        CLOSE_WAIT,
                        kept.hop
                            .handle
                            .disconnect(Disconnect::ByApplication, "", "en"),
                    )
                    .await;
                    // Its lease on the hop before it goes with it.
                    drop(kept);
                }
                pool.changed.send_modify(|changes| *changes += 1);
            }
            next
        };
        let next = match (next, again) {
            (Some(next), Some(again)) => Some(next.min(again)),
            (next, again) => next.or(again),
        };
        let wait = async {
            match next {
                Some(next) => tokio::time::sleep_until(next.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            message = told.recv() => {
                if message.is_none() {
                    return;
                }
                while told.try_recv().is_ok() {}
                again = Some(Instant::now() + LOOK_AGAIN);
            }
            () = wait => {
                if again.is_some_and(|again| again <= Instant::now()) {
                    again = None;
                }
            }
        }
    }
}

/// The kept connections to jump hosts: one per [`super::SessionManager`]
/// ([`super::SessionManager::shared_jumps`]). Cloning gives another handle to
/// the same.
#[derive(Clone)]
pub struct SharedJumps(Arc<Pool>);

impl PartialEq for SharedJumps {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedJumps {}

impl fmt::Debug for SharedJumps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedJumps(..)")
    }
}

impl Default for SharedJumps {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedJumps {
    pub fn new() -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("the system gives random bytes");
        Self(Arc::new(Pool {
            state: Mutex::default(),
            secret,
            next: AtomicU64::new(1),
            unread: Arc::default(),
            changed: watch::channel(0).0,
            task: OnceLock::new(),
        }))
    }

    /// Shares as `sharing` says from now on: a shorter time closes what is
    /// unused for longer already, and off takes no new session onto any.
    pub fn set_sharing(&self, sharing: JumpSharing) {
        {
            let mut state = self.0.state();
            state.chosen = JumpSharing {
                enabled: sharing.enabled,
                grace: sharing
                    .grace
                    .min(JumpSharing::for_minutes(MAX_JUMP_GRACE_MINUTES).grace),
                longest: sharing.longest.min(LONGEST_JUMP_LOGIN),
            };
        }
        // By the choice alone: this is called as the app starts, when the
        // policy may not have been read yet.
        self.look_again(sharing.enabled);
    }

    /// Goes by the policy as it is now (#176), which may let connections be
    /// shared for a shorter time than before, or not at all: as if the user
    /// had chosen that ([`Self::set_sharing`]). To be called when it has
    /// changed; what opens a session asks it by itself.
    pub fn follow_policy(&self) {
        self.look_again(self.sharing().enabled);
    }

    fn look_again(&self, enabled: bool) {
        if enabled {
            self.0.tell();
        } else {
            self.retire(Retired::Never, |_| true);
        }
    }

    /// How connections are shared now: as chosen, as far as the policy lets
    /// them.
    pub fn sharing(&self) -> JumpSharing {
        self.0.state().sharing()
    }

    /// How much unread output a connection through one may leave waiting.
    pub fn set_unread_limits(&self, limits: UnreadLimits) {
        self.0.state().unread = limits;
    }

    /// The connections kept now, the longest kept first.
    pub fn list(&self) -> Vec<SharedJump> {
        let state = self.0.state();
        let longest = state.sharing().longest;
        let mut listed: Vec<SharedJump> = state
            .hops
            .values()
            .map(|kept| {
                let users = users(std::iter::once(kept));
                SharedJump {
                    id: kept.hop.id,
                    hop: kept.hop.shown(),
                    sessions: users.sessions,
                    jobs: users.jobs,
                    closing: !kept.takes_new(longest),
                }
            })
            .collect();
        listed.sort_by_key(|jump| jump.id);
        listed
    }

    /// What closing them all would end.
    pub fn in_use(&self) -> SharedJumpsInUse {
        users(self.0.state().hops.values())
    }

    /// Counts up at every change of [`Self::list`].
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.0.changed.subscribe()
    }

    /// Closes every one now, whoever uses it: their sessions end, and
    /// neither they nor a running job log in to those jump hosts again by
    /// themselves. A login under way ends too. From any thread.
    pub fn close_all(&self) -> SharedJumpsInUse {
        let ended = {
            let mut state = self.0.state();
            let ended = users(state.hops.values());
            state.closes += 1;
            let closes = state.closes;
            let mut closed = Vec::new();
            for kept in state.hops.values_mut() {
                kept.hop.closed_here.store(true, Ordering::SeqCst);
                kept.retire(Retired::Undone);
                kept.close = true;
                closed.push(kept.hop.key);
            }
            for (key, login) in &state.logins {
                login.close.send_replace(true);
                closed.push(*key);
            }
            for key in closed {
                state.closed.insert(key, closes);
            }
            ended
        };
        self.0.tell();
        ended
    }

    /// Resolves once none is left, or after `limit`: for the app quitting,
    /// after [`Self::close_all`].
    pub async fn closed(&self, limit: Duration) {
        let mut changes = self.changes();
        let _ = tokio::time::timeout(limit, async {
            while !self.0.state().hops.is_empty() {
                if changes.changed().await.is_err() {
                    return;
                }
            }
        })
        .await;
    }

    /// The vault or the computer was locked: no new session goes over any;
    /// those unused close now, the others with their last session. From any
    /// thread.
    pub fn lock(&self) {
        self.retire(Retired::Locked, |_| true);
    }

    /// Whether there is one that [`Self::lock`] would still retire.
    pub fn any_to_lock(&self) -> bool {
        let state = self.0.state();
        !state.logins.is_empty() || state.hops.values().any(|kept| kept.retired.is_none())
    }

    /// The workspace in `folder` was closed: as [`Self::lock`], for its own.
    pub fn workspace_closed(&self, folder: &std::path::Path) {
        let folder = crate::app_state::resolved_path(folder);
        self.retire(Retired::Workspace, |hop| hop.folder == folder);
    }

    /// The credential profile `name` of the workspace `scope` was saved,
    /// renamed or deleted: no session, nor a job that holds one, goes on
    /// over a way that logged in with it. Whoever read it before may still
    /// log in with it, as to a device, and shares that login with nobody.
    pub fn profile_changed(&self, scope: &str, name: &str) {
        {
            let mut state = self.0.state();
            state.profile_changes += 1;
            let now = state.profile_changes;
            state.changed_profiles.retain(|(of, changed, _)| {
                of != scope || !crate::credentials::same_profile_name(changed, name)
            });
            state
                .changed_profiles
                .push((scope.to_owned(), name.to_owned(), now));
        }
        self.retire(Retired::Undone, |hop| hop.is_of(scope, name));
    }

    /// How many times [`Self::profile_changed`] was told so far: read it
    /// before a profile is.
    pub(crate) fn profile_changes(&self) -> u64 {
        self.0.state().profile_changes
    }

    fn retire(&self, why: Retired, of: impl Fn(&HopFacts) -> bool) {
        {
            let mut state = self.0.state();
            for kept in state.hops.values_mut() {
                if kept.hop.way.iter().any(&of) {
                    kept.retire(why);
                }
            }
            for login in state.logins.values_mut() {
                login.retired |= login.way.iter().any(&of);
            }
        }
        self.0.tell();
    }

    /// The keys of `jump_hosts`, each for the way up to it, as far as they
    /// may be shared.
    fn keys(&self, jump_hosts: &[JumpHost], proxy: Option<&Proxy>) -> Vec<HopKey> {
        use hmac::{KeyInit, Mac};
        let policy = crate::policy::in_force();
        let mut keys: Vec<HopKey> = Vec::with_capacity(jump_hosts.len());
        for jump in jump_hosts {
            let Some(owner) = jump.owner.as_ref().filter(|owner| owner.pool == *self) else {
                break;
            };
            let mut mac =
                hmac::Hmac::<sha2::Sha256>::new_from_slice(&self.0.secret).expect("any key length");
            let mut field = |bytes: &[u8]| {
                mac.update(&(bytes.len() as u64).to_le_bytes());
                mac.update(bytes);
            };
            match keys.last() {
                Some(before) => field(&before.0),
                None => match proxy {
                    None => field(b"direct"),
                    Some(proxy @ Proxy::Server { login, .. }) => {
                        field(b"proxy");
                        field(proxy.to_string().as_bytes());
                        if let Some(login) = login {
                            field(login.secret.as_bytes());
                            field(login.username.as_bytes());
                            // Dropped by a lock: such a proxy lets nobody in.
                            field(login.password().unwrap_or_default().as_bytes());
                        }
                    }
                    Some(Proxy::Command(command)) => {
                        field(b"proxy command");
                        field(command.spec.program.as_bytes());
                        for arg in &command.spec.args {
                            field(arg.as_bytes());
                        }
                    }
                },
            }
            field(owner.scope.as_bytes());
            field(owner.folder.to_string_lossy().as_bytes());
            field(jump.name.as_bytes());
            field(jump.host.trim().to_lowercase().as_bytes());
            field(&jump.port.to_le_bytes());
            field(jump.username.as_bytes());
            field(owner.profile.as_deref().unwrap_or("\0none").as_bytes());
            // As it holds now: once a policy forbids outdated algorithms, a
            // connection logged in to with them is not used by anybody new
            // (#176).
            field(&[u8::from(policy.legacy_crypto(jump.legacy_crypto).is_on())]);
            match &jump.auth {
                SshAuth::Password(password) => {
                    field(b"password");
                    field(password.as_bytes());
                }
                SshAuth::PrivateKey {
                    key_file,
                    passphrase,
                    ..
                } => {
                    field(b"key");
                    field(key_file.to_string_lossy().as_bytes());
                    field(passphrase.as_deref().unwrap_or("\0none").as_bytes());
                }
                SshAuth::Agent(which) => {
                    field(b"agent");
                    field(format!("{which:?}").as_bytes());
                }
                SshAuth::AgentKey(which, choice) => {
                    field(b"agent key");
                    field(format!("{which:?}").as_bytes());
                    field(choice.key.as_bytes());
                    field(&[u8::from(choice.only)]);
                }
                SshAuth::Prompt => field(b"asked"),
                // Compared by where the secret is: using the connection
                // again asks the secret manager for nothing.
                SshAuth::Managed(managed) => {
                    field(b"managed");
                    field(format!("{:?}", managed.secret.reference()).as_bytes());
                    field(
                        managed
                            .key_file
                            .as_ref()
                            .map(|file| file.to_string_lossy().into_owned())
                            .unwrap_or_default()
                            .as_bytes(),
                    );
                }
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&mac.finalize().into_bytes());
            keys.push(HopKey(key));
        }
        keys
    }

    /// How many of `jump_hosts` need no login now: the way to the deepest one
    /// that may be used again, with nobody asked and nothing sent. `job`: as
    /// that job may. Looks only at what is known here (the known hosts and
    /// approvals are looked at when it is used).
    fn open_as_far(&self, jump_hosts: &[JumpHost], proxy: Option<&Proxy>) -> Option<OpenWay> {
        let keys = self.keys(jump_hosts, proxy);
        let state = self.0.state();
        if !state.sharing().enabled {
            return None;
        }
        keys.iter().enumerate().rev().find_map(|(index, key)| {
            let hop = find(&state, key, None)?;
            Some(OpenWay {
                hops: index + 1,
                connection: hop.id,
                shown: hop.shown(),
            })
        })
    }

    /// Leases for a job or its plan (`user`) on the way to the connection
    /// numbered `connection`; `None` once it is gone or takes nobody new.
    pub(crate) fn lease(&self, connection: u64, user: JumpUser) -> Option<Vec<Lease>> {
        let mut state = self.0.state();
        let kept = state.hops.get(&connection)?;
        if !kept.takes_new(state.sharing().longest) || kept.close || kept.hop.handle.is_closed() {
            return None;
        }
        let hop = kept.hop.clone();
        let leases = self.leases(&mut state, &hop, user);
        drop(state);
        self.0.tell();
        leases
    }

    /// A lease on each hop of the way to `hop`; `None` if one is gone.
    fn leases(
        &self,
        state: &mut State,
        hop: &Arc<SharedHop>,
        user: JumpUser,
    ) -> Option<Vec<Lease>> {
        let chain = hop.chain();
        if !chain.iter().all(|hop| state.hops.contains_key(&hop.id)) {
            return None;
        }
        Some(
            chain
                .into_iter()
                .map(|hop| self.take(state, hop, Used::of(user)))
                .collect(),
        )
    }

    fn take(&self, state: &mut State, hop: Arc<SharedHop>, by: Used) -> Lease {
        let id = self.0.next();
        if let Some(kept) = state.hops.get_mut(&hop.id) {
            kept.leases.insert(id, by);
            if let Used::By(_) = by {
                kept.last_used = Instant::now();
            }
        }
        Lease {
            id,
            hop,
            pool: Arc::downgrade(&self.0),
        }
    }

    /// The task that closes connections, on the runtime of whoever logs in
    /// first (the app's).
    fn start(&self) {
        self.0.task.get_or_init(|| {
            let (tell, told) = mpsc::unbounded_channel();
            tokio::spawn(look_after(Arc::downgrade(&self.0), told));
            tell
        });
    }
}

/// How far the way through `jump_hosts` is open, in the pool they are shared
/// in.
pub(crate) fn open_way(jump_hosts: &[JumpHost], proxy: Option<&Proxy>) -> Option<OpenWay> {
    let owner = jump_hosts.first()?.owner.as_ref()?;
    owner.pool.open_as_far(jump_hosts, proxy)
}

/// The pool a login to `jump_hosts` is shared in now, if it is.
pub(crate) fn sharing_pool(jump_hosts: &[JumpHost]) -> Option<SharedJumps> {
    let owner = jump_hosts.first()?.owner.as_ref()?;
    owner.pool.sharing().enabled.then(|| owner.pool.clone())
}

/// How far a way is open ([`SharedJumps::open_as_far`]).
#[derive(Debug, Clone)]
pub(crate) struct OpenWay {
    /// How many of its jump hosts.
    pub hops: usize,
    /// Which connection goes there ([`SharedJump::id`]).
    pub connection: u64,
    pub shown: SharedJumpUse,
}

fn users<'a>(kept: impl Iterator<Item = &'a Kept>) -> SharedJumpsInUse {
    let mut found = std::collections::HashSet::new();
    let mut connections = 0;
    for kept in kept {
        connections += 1;
        found.extend(kept.leases.values().filter_map(|used| match used {
            Used::By(user) => Some(*user),
            Used::Hop(_) | Used::Planned(_) => None,
        }));
    }
    SharedJumpsInUse {
        connections,
        sessions: found
            .iter()
            .filter(|user| matches!(user, JumpUser::Session(_)))
            .count(),
        jobs: found
            .iter()
            .filter(|user| matches!(user, JumpUser::Job(_)))
            .count(),
    }
}

/// The connection for `key` that takes a new session; for a job (`job`), one
/// it holds goes on too, if its reason allows, and only a login of the user
/// its plan was reviewed with counts.
fn find(state: &State, key: &HopKey, job: Option<&JobJumps>) -> Option<Arc<SharedHop>> {
    let wanted = job.and_then(|job| locked(&job.0.users).get(key).cloned());
    let usable = |kept: &&Kept| {
        kept.hop.key == *key
            && !kept.close
            && !kept.hop.handle.is_closed()
            && wanted.as_ref().is_none_or(|user| *user == kept.hop.user)
    };
    let longest = state.sharing().longest;
    let current = state
        .hops
        .values()
        .filter(usable)
        .find(|kept| kept.takes_new(longest))
        .map(|kept| kept.hop.clone());
    current.or_else(|| {
        let held = locked(&job?.0.held).get(key).map(|lease| lease.hop.id)?;
        state
            .hops
            .get(&held)
            .filter(usable)
            // One that is full is tried again only where another login would
            // ask what nobody is there to answer.
            .filter(|kept| {
                kept.retired.is_none_or(Retired::holders_go_on) && (!kept.full || kept.hop.asked)
            })
            .map(|kept| kept.hop.clone())
    })
}

/// How a connection being opened uses the pool: carried by its
/// [`Prompter`].
#[derive(Clone)]
pub(super) struct JumpAccess {
    how: JumpUse,
    user: JumpUser,
    /// It reconnects by itself.
    automatic: bool,
    /// The pool's count of closes when it was asked for ([`State::closed`]).
    closes: Option<u64>,
    /// What it asked while nobody was there.
    asked: Arc<Mutex<Asked>>,
    /// The shared connection that opened no channel for it just now, and
    /// those it met before.
    full: Arc<Mutex<(Option<FullHop>, FullHops)>>,
}

#[derive(Default)]
struct Asked {
    /// A login question was asked, of a person or of nobody.
    login: bool,
    /// A security key was asked to sign (#124).
    touch: bool,
    /// Why it stopped, when nobody was there: what was asked, in words.
    unanswered: Option<String>,
}

impl JumpAccess {
    /// For a connection opened now, as `how` says. `closes`: for an automatic
    /// reconnect, [`Self::closes_now`] when the session was last opened by
    /// hand.
    pub(super) fn new(how: JumpUse, automatic: bool, closes: Option<u64>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let user = match &how.job {
            Some(job) => JumpUser::Job(job.0.id),
            None => JumpUser::Session(NEXT.fetch_add(1, Ordering::Relaxed)),
        };
        Self {
            how,
            user,
            automatic,
            closes,
            asked: Arc::default(),
            full: Arc::default(),
        }
    }

    /// The shared connection of `lease` opens no channel for it
    /// ([`Lease::full`]).
    pub(super) fn full(&self, lease: &Lease) {
        locked(&self.full).0 = Some(lease.refusing());
    }

    /// Whether what was being opened, and failed, is worth trying again:
    /// [`Self::full`] was called since this was last asked, and another
    /// login may do ([`FullHops::try_again`]).
    pub(super) fn try_again(&self) -> bool {
        let mut full = locked(&self.full);
        let now = full.0.take();
        full.1.try_again(now)
    }

    /// As [`Self::new`], for a login made ahead of the job of a plan.
    pub(super) fn for_plan() -> Self {
        Self {
            user: JumpUser::Plan,
            ..Self::new(JumpUse::default(), false, None)
        }
    }

    /// The count of closes of the pool `jump_hosts` are shared in.
    pub(super) fn closes_now(jump_hosts: &[JumpHost]) -> Option<u64> {
        let owner = jump_hosts.first()?.owner.as_ref()?;
        Some(owner.pool.0.state().closes)
    }

    pub(super) fn unattended(&self) -> bool {
        self.how.unattended
    }

    /// Whether it is a job's, which goes on over what the job holds.
    pub(super) fn of_job(&self) -> bool {
        self.how.job.is_some()
    }

    /// What its logins ask before they send a stored password (#488).
    pub(super) fn logins(&self) -> Option<&LoginRun> {
        self.how.logins.as_ref()
    }

    /// Whether it says in a pane what it goes over: a person looks at it.
    pub(super) fn has_a_reader(&self) -> bool {
        !self.how.unattended
    }

    /// A login question is asked. `why`: what it asked, in words, for one
    /// nobody is there to answer.
    pub(super) fn login_asked(&self, why: impl FnOnce() -> String) {
        let mut asked = locked(&self.asked);
        asked.login = true;
        if self.how.unattended {
            asked.unanswered.get_or_insert_with(why);
        }
    }

    /// Somebody is asked to touch a security key; where nobody is there to,
    /// it is not asked for ([`super::SecurityKeyFailure::NobodyToTouch`]).
    pub(super) fn touch_asked(&self) {
        locked(&self.asked).touch = true;
    }

    /// A question about a host key (or a proxy command) is asked.
    pub(super) fn trust_asked(&self, why: impl FnOnce() -> String) {
        if self.how.unattended {
            locked(&self.asked).unanswered.get_or_insert_with(why);
        }
    }
}

/// The jump hosts of a connection being opened, as the pool sees them.
pub(super) struct Way<'a> {
    pool: SharedJumps,
    keys: Vec<HopKey>,
    jump_hosts: &'a [JumpHost],
    proxy: Option<&'a Proxy>,
    access: JumpAccess,
    /// Whether new connections are shared; off, only what a job holds is
    /// used.
    shares: bool,
}

/// What a session that needs a login to a jump host is to do.
pub(super) enum Turn {
    /// Look again: someone else logged in, or gave up.
    Again,
    /// Log in.
    Login(Box<Leading>),
}

impl<'a> Way<'a> {
    /// `None` when nothing of `jump_hosts` may be shared.
    pub(super) fn of(
        jump_hosts: &'a [JumpHost],
        proxy: Option<&'a Proxy>,
        access: &JumpAccess,
    ) -> Option<Self> {
        let pool = jump_hosts.first()?.owner.as_ref()?.pool.clone();
        let keys = pool.keys(jump_hosts, proxy);
        let mut access = access.clone();
        let shares = {
            let state = pool.0.state();
            let closes = match &access.how.job {
                Some(job) => *job.0.closes.get_or_init(|| state.closes),
                None => access.closes.unwrap_or(state.closes),
            };
            access.closes = Some(closes);
            state.sharing().enabled
        };
        (shares || access.how.job.is_some()).then_some(Self {
            pool,
            keys,
            jump_hosts,
            proxy,
            access,
            shares,
        })
    }

    /// Whether the jump host `index` may be shared.
    pub(super) fn shares(&self, index: usize) -> bool {
        self.shares && index < self.keys.len()
    }

    /// The error of a way the user closed since this was asked for.
    fn closed(&self) -> Option<OpenError> {
        let state = self.pool.0.state();
        let asked = self.access.closes?;
        self.keys
            .iter()
            .zip(self.jump_hosts)
            .find(|(key, _)| state.closed.get(key).is_some_and(|closed| *closed > asked))
            .map(|(_, jump)| OpenError::JumpHostClosed {
                name: jump.name.clone(),
            })
    }

    /// Leases on the way to the deepest jump host whose connection may be
    /// used now, each looked at again and found answering; empty when none
    /// may.
    pub(super) async fn ride(&self, known_hosts: &KnownHosts) -> Result<Vec<Lease>, OpenError> {
        if let Some(closed) = self.closed() {
            return Err(closed);
        }
        let job = self.access.how.job.as_ref();
        for key in self.keys.iter().rev() {
            loop {
                let Some(hop) = find(&self.pool.0.state(), key, job) else {
                    break;
                };
                let mut stands = true;
                for hop in hop.chain() {
                    if !hop.check(known_hosts, self.proxy).await {
                        self.pool.0.retire_hop(hop.id, Retired::Undone);
                        stands = false;
                        break;
                    }
                }
                if !stands {
                    continue;
                }
                if !hop.answers().await {
                    self.pool.0.retire_hop(hop.id, Retired::Silent);
                    continue;
                }
                let leases = {
                    let mut state = self.pool.0.state();
                    // Unless it was retired meanwhile.
                    match find(&state, key, job) {
                        Some(now) if now.id == hop.id => {
                            let leases = self.pool.leases(&mut state, &hop, self.access.user);
                            let held = job
                                .and_then(|_| self.pool.leases(&mut state, &hop, self.access.user));
                            leases.map(|leases| (leases, held))
                        }
                        _ => continue,
                    }
                };
                let Some((leases, held)) = leases else {
                    // A hop before it is gone, and it goes with it.
                    self.pool.0.retire_hop(hop.id, Retired::Silent);
                    continue;
                };
                self.hold(held);
                self.pool.0.tell();
                return Ok(leases);
            }
        }
        Ok(Vec::new())
    }

    /// A job keeps what its hosts use until it ends.
    fn hold(&self, leases: Option<Vec<Lease>>) {
        let (Some(job), Some(leases)) = (&self.access.how.job, leases) else {
            return;
        };
        // Dropped with the job's lock let go.
        let mut let_go = Vec::new();
        for lease in leases {
            let_go.extend(locked(&job.0.held).insert(lease.hop.key, lease));
        }
    }

    /// The turn to log in to the jump host `index`, after waiting for
    /// whoever does so now.
    pub(super) async fn turn(&self, index: usize, prompter: &Prompter) -> Result<Turn, OpenError> {
        let key = self.keys[index];
        let jump = &self.jump_hosts[index];
        if let Some(closed) = self.closed() {
            return Err(closed);
        }
        if let Some(job) = &self.access.how.job {
            if let Some(failed) = locked(&job.0.failed).get(&key) {
                return Err(failed.clone());
            }
        }
        let how = &self.access.how;
        let (ended, asking) = {
            let mut state = self.pool.0.state();
            let by_itself = how.unattended || how.restored || self.access.automatic;
            if let Some((at, refused)) = state.refused.get(&key).filter(|_| by_itself) {
                if at.elapsed() < REFUSED_FOR {
                    return Err(refused.clone());
                }
            }
            match state.logins.get(&key) {
                Some(login) => (login.ended.clone(), login.asking.clone()),
                None => {
                    let id = self.pool.0.next();
                    let (tell, ended) = watch::channel(None);
                    let (close, closed) = watch::channel(false);
                    let way = self.facts(index);
                    state.logins.insert(
                        key,
                        Login {
                            id,
                            way: way.clone(),
                            ended,
                            asking: prompter.person_asked(),
                            retired: false,
                            close,
                        },
                    );
                    *locked(&self.access.asked) = Asked::default();
                    return Ok(Turn::Login(Box::new(Leading {
                        pool: self.pool.clone(),
                        id,
                        key,
                        way,
                        name: jump.name.clone(),
                        ended: tell,
                        closed,
                        access: self.access.clone(),
                        over: false,
                    })));
                }
            }
        };
        self.wait(key, jump, ended, asking, prompter).await?;
        Ok(Turn::Again)
    }

    fn facts(&self, index: usize) -> Vec<HopFacts> {
        self.jump_hosts[..=index]
            .iter()
            .filter_map(|jump| {
                let owner = jump.owner.as_ref()?;
                Some(HopFacts {
                    scope: owner.scope.clone(),
                    folder: owner.folder.clone(),
                    profile: owner.profile.clone(),
                    as_of: owner.as_of,
                })
            })
            .collect()
    }

    /// Waits for the login of another to end: an error when this one ends
    /// with it.
    async fn wait(
        &self,
        key: HopKey,
        jump: &JumpHost,
        mut ended: watch::Receiver<Option<Outcome>>,
        mut asking: watch::Receiver<bool>,
        prompter: &Prompter,
    ) -> Result<(), OpenError> {
        let unattended = self.access.how.unattended;
        if self.access.of_job() {
            prompter.job_waits_for(Some(&jump.name));
        } else if !unattended {
            prompter.waits_for(Some(&jump.name));
        }
        // Nobody is there to hurry whoever is asked: a job waits for a
        // person no longer than it would for the jump host.
        let asked = asking.clone();
        let kept_waiting = async {
            loop {
                if !unattended || asking.wait_for(|asked| *asked).await.is_err() {
                    std::future::pending::<()>().await;
                }
                let answered =
                    tokio::time::timeout(jump.connect_timeout, asking.wait_for(|asked| !*asked));
                if answered.await.is_err() {
                    return;
                }
            }
        };
        let outcome = async {
            match ended.wait_for(Option::is_some).await {
                Ok(outcome) => outcome.clone().unwrap_or(Outcome::Over),
                Err(_) => Outcome::Over,
            }
        };
        let waiting = async {
            tokio::select! {
                outcome = outcome => Some(Ok(outcome)),
                () = kept_waiting => Some(Err(OpenError::JumpHost {
                    name: jump.name.clone(),
                    error: Box::new(OpenError::NeedsAnswer {
                        reason: "its login is being answered in another tab".into(),
                    }),
                })),
            }
        };
        // Ends at a lock too, as any wait of a stored login does.
        let waited = prompter.user.during_anothers(asked, waiting).await;
        if self.access.of_job() {
            prompter.job_waits_for(None);
        } else if !unattended {
            prompter.waits_for(None);
        }
        let failed = match waited.ok_or(OpenError::VaultLocked)?? {
            Outcome::Over => return Ok(()),
            Outcome::NeedsAPerson(error) => {
                let manager = matches!(
                    innermost(&error),
                    OpenError::SecretManagerUnanswered(_) | OpenError::SecretManager(_)
                );
                // Nor is one that the app opened by itself: the person asked
                // gave no touch, and every tab of a layout would open the
                // system's window again.
                let untouched = matches!(
                    innermost(&error),
                    OpenError::SecurityKey { failure, .. }
                        if *failure != SecurityKeyFailure::NobodyToTouch
                );
                let by_itself = self.access.automatic || self.access.how.restored;
                if !unattended && !(manager && self.access.automatic) && !(untouched && by_itself) {
                    return Ok(());
                }
                self.remember(key, &error);
                error
            }
            Outcome::Refused(error) => {
                self.remember(key, &error);
                error
            }
            Outcome::Failed(error) => error,
        };
        Err(failed)
    }

    /// The job's other hosts do not try that login again.
    fn remember(&self, key: HopKey, error: &OpenError) {
        self.access.remember(key, error);
    }
}

impl JumpAccess {
    fn remember(&self, key: HopKey, error: &OpenError) {
        if let Some(job) = &self.how.job {
            locked(&job.0.failed).insert(key, error.clone());
        }
    }
}

/// The one that logs in, while the others wait. However it is dropped, they
/// are told.
pub(super) struct Leading {
    pool: SharedJumps,
    id: u64,
    key: HopKey,
    way: Vec<HopFacts>,
    name: String,
    ended: watch::Sender<Option<Outcome>>,
    closed: watch::Receiver<bool>,
    access: JumpAccess,
    over: bool,
}

impl Leading {
    /// `login`, ended if the user closes the shared connections meanwhile.
    pub(super) async fn unless_closed<T>(
        &self,
        login: impl std::future::Future<Output = Result<T, OpenError>>,
    ) -> Result<T, OpenError> {
        let mut closed = self.closed.clone();
        let closed = async {
            if closed.wait_for(|closed| *closed).await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            done = login => done,
            () = closed => Err(OpenError::JumpHostClosed { name: self.name.clone() }),
        }
    }

    /// Logged in to `jump`, over `before`: kept for others, unless something
    /// speaks against it, when it is given back for this session alone.
    #[allow(clippy::result_large_err)]
    pub(super) async fn logged_in(
        mut self,
        jump: &JumpHost,
        logged_in: LoggedIn,
        before: Option<&Lease>,
        known_hosts: &KnownHosts,
        proxy: Option<&Proxy>,
    ) -> Result<Lease, LoggedIn> {
        let place = match &jump.auth {
            SshAuth::PrivateKey { key_file, .. } => Some(KeyPlace::File(key_file.clone())),
            SshAuth::Agent(which) | SshAuth::AgentKey(which, _) => {
                Some(KeyPlace::Agent(which.clone()))
            }
            SshAuth::Managed(managed) => managed.key_file.clone().map(KeyPlace::File),
            SshAuth::Password(_) | SshAuth::Prompt => None,
        };
        // Trusted once only, or a command allowed for one session: nothing
        // says so but the known hosts and the approvals, looked at as every
        // later use will. (Its key was there a moment ago.)
        let stands = logged_in
            .shown
            .as_ref()
            .is_some_and(|shown| ssh::key_stands(known_hosts, &jump.host, jump.port, shown))
            && logged_in.command.as_ref().is_none_or(|command| {
                matches!(proxy, Some(Proxy::Command(now)) if now.approvals.proxy_command_approved(command))
            });
        self.pool.start();
        if let Some(task) = self.pool.0.task.get() {
            let _ = logged_in.heard.ended.set(task.clone());
        }
        let kept = {
            let mut state = self.pool.0.state();
            let login = state
                .logins
                .get(&self.key)
                .filter(|login| login.id == self.id);
            let retired = login.is_none_or(|login| login.retired || *login.close.borrow());
            // The other hosts of a job were started with the same login.
            let outdated = state.outdated(&self.way);
            let nobodys = outdated && self.access.how.job.is_none();
            let before_goes_on = before.is_none_or(|before| {
                state.hops.get(&before.hop.id).is_some_and(|kept| {
                    kept.retired.is_none_or(|why| {
                        matches!(why, Retired::Full | Retired::Outdated | Retired::Old)
                    })
                })
            });
            if !stands || retired || nobodys || !before_goes_on || !state.sharing().enabled {
                Err(logged_in)
            } else {
                let now = Instant::now();
                let login = LoginTime::now();
                let oldest = before.map_or(login, |before| before.hop.oldest);
                let before = before.map(|before| {
                    self.pool
                        .take(&mut state, before.hop.clone(), Used::Hop(now))
                });
                let hop = Arc::new(SharedHop {
                    id: self.id,
                    key: self.key,
                    name: jump.name.clone(),
                    host: jump.host.clone(),
                    port: jump.port,
                    handle: logged_in.handle,
                    before,
                    _cut: logged_in.cut,
                    _guard: logged_in.guard,
                    way: self.way.clone(),
                    algorithms: logged_in.algorithms,
                    user: logged_in.user,
                    since: login.clock,
                    oldest,
                    shown: logged_in.shown,
                    command: logged_in.command,
                    identity: logged_in.identity.zip(place),
                    connect_timeout: jump.connect_timeout,
                    heard: logged_in.heard,
                    ping: tokio::sync::Mutex::new(()),
                    asked: {
                        let asked = locked(&self.access.asked);
                        asked.login || asked.touch
                    },
                    carried: AtomicBool::new(false),
                    opening: AtomicUsize::new(0),
                    closed_here: AtomicBool::new(false),
                    unread: self.pool.0.unread.clone(),
                });
                state.hops.insert(
                    hop.id,
                    Kept {
                        hop: hop.clone(),
                        leases: HashMap::new(),
                        last_used: now,
                        retired: outdated.then_some(Retired::Outdated),
                        full: false,
                        close: false,
                    },
                );
                state.refused.remove(&self.key);
                let user = Used::of(self.access.user);
                let held = self
                    .access
                    .how
                    .job
                    .is_some()
                    .then(|| self.pool.take(&mut state, hop.clone(), user));
                Ok((self.pool.take(&mut state, hop, user), held))
            }
        };
        // Held before those who wait are told: the job's other hosts find an
        // outdated one nowhere else, and would log in again.
        let kept = kept.map(|(lease, held)| {
            if let (Some(job), Some(held)) = (&self.access.how.job, held) {
                let before = locked(&job.0.held).insert(self.key, held);
                drop(before);
            }
            lease
        });
        self.end(Outcome::Over);
        let lease = kept?;
        self.pool.0.tell();
        Ok(lease)
    }

    /// The login failed with `error` (already naming the jump host).
    pub(super) fn failed(mut self, error: &OpenError) {
        let outcome = self.outcome(error);
        if let Outcome::Refused(error) = &outcome {
            self.pool
                .0
                .state()
                .refused
                .insert(self.key, (Instant::now(), error.clone()));
        }
        self.end(outcome);
    }

    /// What `error` means for those who wait.
    fn outcome(&self, error: &OpenError) -> Outcome {
        let asked = locked(&self.access.asked);
        if let Some(reason) = &asked.unanswered {
            return Outcome::NeedsAPerson(self.unanswered(reason));
        }
        // The jump host before it opens no more channels: they look again,
        // over another login to that one.
        if locked(&self.access.full).0.is_some() {
            return Outcome::Over;
        }
        let error = error.clone();
        match innermost(&error) {
            OpenError::VaultLocked | OpenError::JumpHostClosed { .. } => Outcome::Over,
            OpenError::NeedsAnswer { .. }
            | OpenError::HostKeyNotTrusted
            | OpenError::HostKeyChanged
            | OpenError::SecretManagerUnanswered(_)
            | OpenError::Proxy {
                failure:
                    super::ProxyFailure::CommandNotApproved | super::ProxyFailure::CommandDenied,
                ..
            } => Outcome::NeedsAPerson(error),
            OpenError::SecretManager(failure) if failure.reason.nobody_answered() => {
                Outcome::NeedsAPerson(error)
            }
            OpenError::SecurityKey { failure, .. } if failure.takes_a_person() => {
                Outcome::NeedsAPerson(error)
            }
            // Refused what a person typed: the next one asks for itself.
            OpenError::PrivateKey { .. } if asked.login => Outcome::NeedsAPerson(error),
            _ if error_is_a_refusal(&error) && asked.login => Outcome::NeedsAPerson(error),
            // It hung up on one who took long to touch the key; a signature
            // it refuses, it refuses again.
            OpenError::EndedDuringLogin(_) | OpenError::TimedOut { .. }
                if error_is_a_refusal(&error) && asked.touch =>
            {
                Outcome::NeedsAPerson(error)
            }
            _ if error_is_a_refusal(&error) => Outcome::Refused(error),
            _ => Outcome::Failed(error),
        }
    }

    /// What was asked where nobody could answer, as the error of those who
    /// wait.
    fn unanswered(&self, reason: &str) -> OpenError {
        OpenError::JumpHost {
            name: self.name.clone(),
            error: Box::new(OpenError::NeedsAnswer {
                reason: reason.to_owned(),
            }),
        }
    }

    fn end(&mut self, outcome: Outcome) {
        self.over = true;
        if let Outcome::NeedsAPerson(error) | Outcome::Refused(error) = &outcome {
            self.access.remember(self.key, error);
        }
        {
            let mut state = self.pool.0.state();
            if state
                .logins
                .get(&self.key)
                .is_some_and(|login| login.id == self.id)
            {
                state.logins.remove(&self.key);
            }
        }
        self.ended.send_replace(Some(outcome));
    }
}

impl Drop for Leading {
    /// Given up: closed by its owner, unless a question nobody was there for
    /// is what ended it.
    fn drop(&mut self) {
        if self.over {
            return;
        }
        let asked = locked(&self.access.asked).unanswered.clone();
        let outcome = match asked {
            Some(reason) => Outcome::NeedsAPerson(self.unanswered(&reason)),
            None => Outcome::Over,
        };
        self.end(outcome);
    }
}

/// The error of the hop itself.
fn innermost(error: &OpenError) -> &OpenError {
    match error {
        OpenError::JumpHost { error, .. } => innermost(error),
        error => error,
    }
}

/// Whether the jump host refused the login, or may have: another try could
/// count against the account.
fn error_is_a_refusal(error: &OpenError) -> bool {
    match innermost(error) {
        OpenError::AuthenticationFailed
        | OpenError::EndedDuringLogin(_)
        | OpenError::Agent(super::AgentError::KeysRefused { .. }) => true,
        OpenError::TimedOut { stage, .. } => matches!(stage, super::ConnectStage::Login),
        _ => false,
    }
}

impl Prompter {
    /// Says what the session waits for: the login to the jump host `name`
    /// that another tab makes; `None` once it is over.
    fn waits_for(&self, name: Option<&str>) {
        let text = name.map(|name| format!("the login to the jump host {name} in another tab"));
        match (&self.notices, &text) {
            (Some(_), Some(text)) => self.notice(&format!("waiting for {text}")),
            (Some(_), None) => {}
            (None, _) => {
                let _ = self.events.send(SessionEvent::Waiting(text));
            }
        }
    }

    /// [`Self::waits_for`] for a host of a job, whose window says it (#622):
    /// another host of it or a tab logs in there.
    fn job_waits_for(&self, name: Option<&str>) {
        let text = name.map(|name| format!("the login to the jump host {name}"));
        let _ = self.events.send(SessionEvent::Waiting(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ConnectStage;

    /// One that logs in to `bastion`, opened as `how` says.
    fn leading(how: JumpUse) -> Leading {
        Leading {
            pool: SharedJumps::new(),
            id: 1,
            key: HopKey([0; 32]),
            way: Vec::new(),
            name: "bastion".into(),
            ended: watch::channel(None).0,
            closed: watch::channel(false).1,
            access: JumpAccess::new(how, false, None),
            over: false,
        }
    }

    fn at_the_bastion(error: OpenError) -> OpenError {
        OpenError::JumpHost {
            name: "bastion".into(),
            error: Box::new(error),
        }
    }

    fn unsigned(failure: SecurityKeyFailure) -> OpenError {
        at_the_bastion(OpenError::SecurityKey {
            file: "id_sk".into(),
            failure,
        })
    }

    /// One that nobody sits at fails before it connects, so a test cannot
    /// make a tab wait for it in time: what the tab is told is looked at
    /// here.
    #[test]
    fn a_login_nobody_could_touch_the_key_for_takes_a_person() {
        let outcome =
            leading(JumpUse::unattended()).outcome(&unsigned(SecurityKeyFailure::NobodyToTouch));
        assert!(matches!(outcome, Outcome::NeedsAPerson(_)));
    }

    #[test]
    fn a_touch_that_was_not_given_is_no_refused_login() {
        for failure in [
            SecurityKeyFailure::NotFound,
            SecurityKeyFailure::PinRefused,
            SecurityKeyFailure::Cancelled,
            SecurityKeyFailure::TimedOut,
        ] {
            let outcome = leading(JumpUse::default()).outcome(&unsigned(failure));
            assert!(matches!(outcome, Outcome::NeedsAPerson(_)));
        }
        // What every try would end with.
        let outcome = leading(JumpUse::default())
            .outcome(&unsigned(SecurityKeyFailure::Unavailable("none".into())));
        assert!(matches!(outcome, Outcome::Failed(_)));
    }

    /// The jump host hung up while the user reached for the key; a signature
    /// it did not take it would not take from the next one either.
    #[test]
    fn a_jump_host_that_hung_up_during_the_touch_did_not_refuse_the_login() {
        let gone = || at_the_bastion(OpenError::EndedDuringLogin("closed".into()));
        let late = || {
            at_the_bastion(OpenError::TimedOut {
                after: Duration::from_secs(1),
                stage: ConnectStage::Login,
            })
        };
        let refused = || at_the_bastion(OpenError::AuthenticationFailed);
        let untouched = leading(JumpUse::default());
        for error in [gone(), late(), refused()] {
            assert!(matches!(untouched.outcome(&error), Outcome::Refused(_)));
        }
        let touched = leading(JumpUse::default());
        touched.access.touch_asked();
        for error in [gone(), late()] {
            assert!(matches!(touched.outcome(&error), Outcome::NeedsAPerson(_)));
        }
        assert!(matches!(touched.outcome(&refused()), Outcome::Refused(_)));
    }
}
