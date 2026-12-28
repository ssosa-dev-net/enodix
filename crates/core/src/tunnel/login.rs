//! Tunnels that log in to the device for the script (#667).
//!
//! The SSH libraries of Python no longer have the algorithms that a very old
//! device speaks. For a host with legacy crypto on, the tunnel therefore ends
//! the script's SSH connection itself: a small SSH server on `127.0.0.1`, for
//! this one host, which logs in to the device as a job does (the core's own
//! SSH client, the stored login, the known host keys, the jump hosts and
//! proxy) and passes the script's session channels on, message by message.
//!
//! - **Who may use it.** It takes one login only, made for this host and this
//!   run ([`Login::for_a_program`]). The device hears of nobody who has not
//!   shown it. Its host key is made for this run too, for the script's
//!   library to check: whoever takes the port once the tunnel is gone has
//!   neither.
//! - **One for one.** Each connection of the script is one login to the
//!   device, and ends with it, as if the library had connected by itself. A
//!   login that the device refused is not tried again.
//! - **Session channels only**: a terminal, a shell, a command, a subsystem,
//!   and what goes with them. No port forwarding, X11, agent or environment.
//! - **Nothing is kept** of what passes, and nobody is asked anything.
//!
//! What the device sends is taken at once and waits here for the script,
//! counted as a tunnel's is ([`Unread`]): neither connection ever waits for
//! the other, which could stop both for good.
//!
//! Whichever side ends first, what it sent before still goes: to a script that
//! is slow to read, as long as it reads; to a device that is slow to take it,
//! as long as it does not stop for [`LAST_SENT`].
//!
//! russh runs the server's side of a connection in a task of its own, which
//! aborting ours does not end. [`connection`] holds the socket itself, and all
//! that waits on its behalf looks at `gone`.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{
    client, Channel, ChannelId, ChannelMsg, ChannelOpenFailure, ChannelReadHalf, ChannelWriteHalf,
    Disconnect, MethodKind, MethodSet, Pty, Sig, SshId,
};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, Interest};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use super::{Report, TunnelEvent, LAST_SENT, LOGIN_FORGOTTEN, MESSAGE_COST};
use crate::known_hosts::KnownHosts;
use crate::policy;
use crate::serve::login::Login;
use crate::session::connection::{ConnectError, FileConnection, Lost};
use crate::session::{
    ConnectStage, HeldLogins, JumpUse, LockGate, LoginGate, LoginMethods, LoginRun,
    NegotiatedAlgorithms, OpenError, SessionManager, SshTarget, Unread, UnreadLimits,
};
use crate::workspace::HostId;

/// How long a connection may take to show the login, so that one that says
/// nothing does not keep its place.
const LOGIN_WAIT: Duration = Duration::from_secs(30);
/// The connections to one host that have not shown it yet; more are closed.
const MOST_WAITING: usize = 32;
/// How often one connection may show a wrong one.
const MOST_WRONG: usize = 3;
/// The channels one connection may have open.
const MOST_CHANNELS: usize = 16;
/// How long the device may take to answer a request on a channel. Some never
/// answer one: the script then hears nothing either, and goes on.
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// How long the script's side is given to hear that its connection is cut.
const FAREWELL: Duration = Duration::from_secs(1);
/// How much may be on its way between a script's socket and russh.
const CARRIED_AT_ONCE: usize = 256 * 1024;
/// How much is given to the device at once: small, so that a slow one is seen
/// to take something.
const TAKEN_AT_ONCE: usize = 4 * 1024;
/// How often a script that sends more than is taken is looked at, for whether
/// it has gone. That shows only once its last bytes have room here.
const LOOK_AFTER: Duration = Duration::from_millis(250);
/// How many times [`UnreadLimits::stalled`] a device may take nothing while
/// more than there is room for waits for it. Whether the script is still there
/// does not show meanwhile.
const HUNG: u32 = 5;

/// The login that a tunnel takes from the script: made for it, worth nothing
/// elsewhere, and nothing once the tunnel is closed.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TunnelLogin {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for TunnelLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TunnelLogin").finish_non_exhaustive()
    }
}

impl Drop for TunnelLogin {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
    }
}

/// How the device of a host is logged in to for the script, as planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLogin {
    /// The host's own target, with its stored login and its way.
    pub target: SshTarget,
    /// The credential profile's name.
    pub profile: Option<String>,
}

/// What the device logins of one run share: a password that one device
/// refuses is not sent to the others (#488), and a host that refused its
/// login is not asked again.
#[derive(Clone)]
pub(crate) struct DeviceLogins {
    run: LoginRun,
    refused: Arc<StdMutex<HashMap<HostId, String>>>,
}

impl DeviceLogins {
    /// For the scripts of a job of `manager`.
    pub(crate) fn of(manager: &SessionManager) -> Self {
        Self::through(manager.login_gate())
    }

    /// For a process that has no manager.
    pub(super) fn alone() -> Self {
        Self::through(&LoginGate::new(LoginMethods::in_memory()))
    }

    fn through(gate: &LoginGate) -> Self {
        // A lock of the vault ends a login here ([`Device::connect`]).
        let never = LockGate::new(watch::channel(0).1, 0);
        Self {
            run: gate.job(false, never),
            refused: Arc::default(),
        }
    }

    pub(super) fn run(&self) -> LoginRun {
        self.run.clone()
    }

    fn refusals(&self) -> MutexGuard<'_, HashMap<HostId, String>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The server's side of one host's tunnel.
pub(super) struct Device {
    host: HostId,
    /// Until a lock of the vault takes it.
    target: StdMutex<Option<SshTarget>>,
    gate: Option<LockGate>,
    known_hosts: KnownHosts,
    jumps: JumpUse,
    logins: DeviceLogins,
    login: Login,
    config: Arc<server::Config>,
    /// `<type> <base64>`, as in a known-hosts file.
    host_key: String,
    unread: (UnreadLimits, Arc<AtomicUsize>),
    /// Its outdated algorithms were told of.
    told: AtomicBool,
    report: Report,
}

/// What a tunnel that logs in uses besides the device's login.
pub(super) struct Using<'a> {
    pub known_hosts: KnownHosts,
    pub jumps: JumpUse,
    pub logins: DeviceLogins,
    pub unread: UnreadLimits,
    /// The manager at whose next lock the login is dropped, and its count of
    /// them before the login was read.
    pub vault: Option<(&'a SessionManager, u64)>,
    pub report: Report,
}

/// Why the device was not logged in to.
enum NotLoggedIn {
    /// It, or a jump host, did not take the login: not tried again.
    Refused(String),
    Failed(String),
}

/// What the tunnel's own end offers a script: what [`crate::session::for_server`]
/// does, without the key exchanges that take long to work out. Every SSH
/// library of a script has one of the others.
fn for_a_script() -> russh::Preferred {
    use russh::kex;
    let mut offered = crate::session::for_server();
    let slow = [kex::DH_GEX_SHA256, kex::DH_G16_SHA512];
    offered.kex.to_mut().retain(|name| !slow.contains(name));
    offered
}

impl Device {
    pub(super) fn new(
        host: HostId,
        login: DeviceLogin,
        using: Using<'_>,
    ) -> Result<Arc<Self>, String> {
        let mut rng = russh::keys::key::safe_rng();
        let key =
            PrivateKey::random(&mut rng, Algorithm::Ed25519).map_err(|error| error.to_string())?;
        let host_key = super::key_text(key.public_key()).ok_or("its host key cannot be written")?;
        let run = using.logins.run.clone();
        let run = run.for_host(host.as_str(), login.profile.as_deref());
        let device = Arc::new(Self {
            host,
            target: StdMutex::new(Some(login.target)),
            gate: using.vault.map(|(manager, as_of)| manager.lock_gate(as_of)),
            known_hosts: using.known_hosts,
            jumps: using.jumps.with_logins(run),
            logins: using.logins,
            login: Login::for_a_program()?,
            config: Arc::new(server::Config {
                server_id: SshId::Standard("SSH-2.0-Tunnel".into()),
                methods: MethodSet::from(&[MethodKind::Password][..]),
                auth_rejection_time_initial: Some(Duration::ZERO),
                keys: vec![key],
                preferred: for_a_script(),
                // A script may keep a session open and say nothing.
                inactivity_timeout: None,
                nodelay: true,
                ..server::Config::default()
            }),
            host_key,
            unread: (using.unread, Arc::default()),
            told: AtomicBool::new(false),
            report: using.report,
        });
        if let Some((manager, as_of)) = using.vault {
            let held: Arc<dyn HeldLogins> = device.clone();
            if manager.hold_logins(Arc::downgrade(&held), as_of) {
                device.forget_logins();
            }
        }
        Ok(device)
    }

    pub(super) fn login(&self) -> TunnelLogin {
        TunnelLogin {
            username: self.login.username.clone(),
            password: self.login.password.to_string(),
        }
    }

    pub(super) fn host_key(&self) -> &str {
        &self.host_key
    }

    fn failed(&self, reason: String) {
        (self.report)(TunnelEvent::Failed {
            host: self.host.clone(),
            reason,
        });
    }

    /// Logs in to the device, unless it refused that before.
    async fn connect(&self) -> Result<FileConnection, NotLoggedIn> {
        if let Some(reason) = self.logins.refusals().get(&self.host) {
            return Err(NotLoggedIn::Refused(format!(
                "not tried again, as its login was refused before ({reason})"
            )));
        }
        let forgotten = || NotLoggedIn::Failed(LOGIN_FORGOTTEN.to_owned());
        let target = self.target().clone().ok_or_else(forgotten)?;
        let opening = FileConnection::open_unattended_using(
            target,
            self.known_hosts.clone(),
            self.jumps.clone(),
            |_| (),
        );
        let locked = async {
            match &self.gate {
                Some(gate) => gate.lock().await,
                None => std::future::pending().await,
            }
        };
        let opened = tokio::select! {
            biased;
            () = locked => return Err(forgotten()),
            opened = opening => opened,
        };
        match opened {
            Ok(mut connection) => {
                // It connects once.
                connection.forget_login();
                self.tell_algorithms(connection.algorithms());
                Ok(connection)
            }
            Err(error) if refuses_the_login(&error) => {
                let reason = error.to_string();
                self.logins
                    .refusals()
                    .insert(self.host.clone(), reason.clone());
                Err(NotLoggedIn::Refused(reason))
            }
            Err(error) => Err(NotLoggedIn::Failed(error.to_string())),
        }
    }

    fn target(&self) -> MutexGuard<'_, Option<SshTarget>> {
        self.target.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says once with which outdated algorithms the device is reached, and
    /// what of the login a coming release refuses (#497).
    fn tell_algorithms(&self, hops: &[NegotiatedAlgorithms]) {
        if self.told.swap(true, Ordering::Relaxed) {
            return;
        }
        for warning in NegotiatedAlgorithms::login_warnings(hops) {
            (self.report)(TunnelEvent::LoginWarning { warning });
        }
        let algorithms = hops.last().map(|device| device.legacy.clone());
        if let Some(algorithms) = algorithms.filter(|names| !names.is_empty()) {
            (self.report)(TunnelEvent::Outdated {
                host: self.host.clone(),
                algorithms,
            });
        }
    }
}

impl HeldLogins for Device {
    fn forget_logins(&self) {
        *self.target() = None;
    }
}

/// Whether trying `error`'s login again could lock the account, or would only
/// ask again what nobody answers.
fn refuses_the_login(error: &ConnectError) -> bool {
    fn refuses(error: &OpenError) -> bool {
        match error {
            // One that hangs up or says nothing may have counted it too.
            OpenError::AuthenticationFailed
            | OpenError::EndedDuringLogin(_)
            | OpenError::TimedOut {
                stage: ConnectStage::Login,
                ..
            }
            | OpenError::Agent(_)
            | OpenError::NotTried(_) => true,
            OpenError::JumpHost { error, .. } => refuses(error),
            _ => false,
        }
    }
    match error {
        ConnectError::QuestionRefused(_) => true,
        ConnectError::Failed(error) => refuses(error),
        _ => false,
    }
}

/// Takes the script's connections to one host until aborted, which ends them.
pub(super) async fn serve(listener: TcpListener, device: Arc<Device>) {
    let waiting = Arc::new(Semaphore::new(MOST_WAITING));
    let mut said = false;
    let mut said_full = false;
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, _)) => {
                    match waiting.clone().try_acquire_owned() {
                        Ok(place) => {
                            connections.spawn(connection(socket, device.clone(), place));
                        }
                        // Closed unanswered.
                        Err(_) if !said => {
                            said = true;
                            device.failed(format!(
                                "{MOST_WAITING} connections to its port had not shown the login, \
                                 so another one was closed"
                            ));
                        }
                        Err(_) => {}
                    }
                }
                // Out of sockets, say: try again shortly.
                Err(error) => {
                    if !std::mem::replace(&mut said_full, true) {
                        device.failed(format!("a connection to its port waits: {error}"));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

/// How a connection is over before the script has closed it.
enum Over {
    /// The device ended it: the script gets what came before.
    Ended,
    /// The script's side of it ended, though its socket is still open.
    Left,
    /// It is to be cut.
    Cut,
}

/// What one connection has carried, for whether it still moves.
#[derive(Default)]
struct Flow {
    to_script: AtomicUsize,
    to_device: AtomicUsize,
    /// The channels on which something of the script's may still wait.
    unsent: AtomicUsize,
}

/// One of [`Flow::unsent`], as long as it is there.
struct Unsent(Arc<Flow>);

impl Unsent {
    fn on(flow: Arc<Flow>) -> Self {
        flow.unsent.fetch_add(1, Ordering::Relaxed);
        Self(flow)
    }
}

impl Drop for Unsent {
    fn drop(&mut self) {
        self.0.unsent.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Returns once `count` has stood still for `limit`.
async fn stands_still(count: &AtomicUsize, limit: Duration) {
    let mut before = count.load(Ordering::Relaxed);
    loop {
        tokio::time::sleep(limit).await;
        let now = count.load(Ordering::Relaxed);
        if now == before {
            return;
        }
        before = now;
    }
}

/// One connection of the script, from its first byte to its end. russh reads
/// nothing while it waits for the device, so what it talks over is carried
/// here: a script that goes away meanwhile is seen to, and gives up the login
/// under way. Dropped, it closes the socket, whatever russh's task does.
async fn connection(mut socket: TcpStream, device: Arc<Device>, place: OwnedSemaphorePermit) {
    // A tunnel that is open stays so, but carries no more (#176).
    if let Err(forbidden) = policy::in_force().script_tunnels() {
        return device.failed(forbidden.to_string());
    }
    let _ = socket.set_nodelay(true);
    let (here, there) = tokio::io::duplex(CARRIED_AT_ONCE);
    let (mut from_script, mut to_script) = socket.split();
    let (mut from_russh, mut to_russh) = tokio::io::split(here);
    // Closed once the script has gone.
    let (stays, left) = watch::channel(());
    let (over, mut is_over) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());
    // Kept to the end by one that never shows the login.
    let mut place = Some(place);
    let all_moved = AtomicBool::new(false);

    let (sent, cut) = (flow.clone(), over.clone());
    let hanging = &device;
    let leaving = async move {
        let mut stays = Some(stays);
        let mut buffer = vec![0; 32 * 1024];
        let mut taken = true;
        while let Ok(read @ 1..) = from_script.read(&mut buffer).await {
            // Still read once russh takes no more: a socket closed with
            // something unread is reset, and what the script has not received
            // yet is lost.
            if !taken {
                continue;
            }
            let writing = to_russh.write_all(&buffer[..read]);
            let hung = stands_still(&sent.to_device, hanging.unread.0.stalled * HUNG);
            tokio::pin!(writing, hung);
            let mut said = false;
            taken = loop {
                let look = async {
                    tokio::time::sleep(LOOK_AFTER).await;
                    from_script.ready(Interest::READABLE).await
                };
                tokio::select! {
                    written = &mut writing => break written.is_ok(),
                    ready = look, if stays.is_some() => {
                        if ready.map_or(true, |ready| ready.is_read_closed()) {
                            stays = None;
                        }
                    }
                    // Once the script has gone, `last_sent` sees to it.
                    () = &mut hung, if !said && stays.is_some() => {
                        said = true;
                        hanging.failed(
                            "the device took nothing more of what the script sent, so the \
                             script's connection was cut"
                                .into(),
                        );
                        let _ = cut.send(Over::Cut);
                    }
                }
            };
        }
        drop(stays);
        let _ = to_russh.shutdown().await;
    };
    let writing = async {
        let mut buffer = vec![0; 32 * 1024];
        let mut taken = true;
        while let Ok(read @ 1..) = from_russh.read(&mut buffer).await {
            // Still taken from russh once the script has gone: it reads what
            // the script sent last only when it can write.
            taken = taken && to_script.write_all(&buffer[..read]).await.is_ok();
            flow.to_script.fetch_add(read, Ordering::Relaxed);
        }
        all_moved.store(true, Ordering::Relaxed);
        let _ = to_script.shutdown().await;
        let _ = over.send(Over::Left);
    };
    let talking = async {
        let device = device.clone();
        talk(there, device, &mut place, left.clone(), &over, flow.clone()).await;
        let _ = over.send(Over::Cut);
    };
    // The device still gets what the script sent last.
    let last_sent = async {
        stands_still(&flow.to_device, LAST_SENT).await;
        if flow.unsent.load(Ordering::Relaxed) > 0 {
            device
                .failed("the script left, and the device did not take all that it had sent".into());
        }
    };
    let long_enough = async {
        let over = tokio::select! {
            biased;
            () = dropped(&left) => Over::Left,
            Some(over) = is_over.recv() => over,
        };
        match over {
            Over::Left => last_sent.await,
            Over::Cut => tokio::time::sleep(FAREWELL).await,
            Over::Ended => {
                stands_still(&flow.to_script, device.unread.0.stalled).await;
                if !all_moved.load(Ordering::Relaxed) {
                    device.failed(
                        "the script did not read the end of its output in time, so it did not \
                         get all of it"
                            .into(),
                    );
                }
            }
        }
    };
    tokio::select! {
        _ = async { tokio::join!(leaving, writing, talking) } => {}
        () = long_enough => {}
    }
}

/// What russh does with one connection of the script, over `stream`.
/// `left` is closed once the script has gone, and `over` told once the
/// connection is, before the script hears of it. `place` is given up once the
/// login is shown.
async fn talk(
    stream: DuplexStream,
    device: Arc<Device>,
    place: &mut Option<OwnedSemaphorePermit>,
    left: watch::Receiver<()>,
    over: &mpsc::UnboundedSender<Over>,
    flow: Arc<Flow>,
) {
    let (_here, gone) = watch::channel(());
    let (shown, login_shown) = oneshot::channel();
    let (up, device_up) = oneshot::channel();
    let (broken, mut broke) = mpsc::unbounded_channel();
    let carried = Arc::new(watch::channel(0).0);
    let script = Script {
        device: device.clone(),
        wrong: 0,
        shown: Some(shown),
        up: Some(up),
        connection: None,
        links: HashMap::new(),
        carried: carried.clone(),
        flow,
        broken,
        left,
        gone,
    };
    let too_long = tokio::time::sleep(LOGIN_WAIT);
    tokio::pin!(too_long);
    let running = tokio::select! {
        started = server::run_stream(device.config.clone(), stream, script) => match started {
            Ok(running) => running,
            Err(_) => return,
        },
        () = &mut too_long => return,
    };
    let handle = running.handle();
    tokio::pin!(running);
    tokio::select! {
        _ = &mut running => return,
        () = &mut too_long => return,
        Ok(()) = login_shown => {}
    }
    drop(place.take());
    let ended = async {
        let Ok(ended) = device_up.await else {
            // Never logged in: the script is told so, and ends it.
            return std::future::pending().await;
        };
        let mut ended: watch::Receiver<Option<Lost>> = ended;
        let _ = ended.wait_for(Option::is_some).await;
        // What the device sent before is on its way to the script.
        let _ = carried.subscribe().wait_for(|carried| *carried == 0).await;
    };
    let reason = tokio::select! {
        // russh is done with the script; its channels still pass on what it
        // sent last.
        _ = &mut running => {
            let _ = carried.subscribe().wait_for(|carried| *carried == 0).await;
            return;
        }
        Some(reason) = broke.recv() => Some(reason),
        () = ended => broke.try_recv().ok(),
    };
    let _ = over.send(match reason {
        Some(reason) => {
            device.failed(reason);
            Over::Cut
        }
        None => Over::Ended,
    });
    // It goes after all that waits for the script.
    let told = handle.disconnect(
        Disconnect::ConnectionLost,
        "the connection to the device ended".into(),
        "en".into(),
    );
    if told.await.is_ok() {
        let _ = running.await;
    }
}

/// russh's handler of one connection of the script.
struct Script {
    device: Arc<Device>,
    /// The wrong logins it showed.
    wrong: usize,
    /// Told once it has shown the right one.
    shown: Option<oneshot::Sender<()>>,
    /// Told once the device is logged in to: how to see its end.
    up: Option<oneshot::Sender<watch::Receiver<Option<Lost>>>>,
    /// The device's connection, which ends with this and the channels.
    connection: Option<Arc<FileConnection>>,
    links: HashMap<ChannelId, Link>,
    /// How many channels are being carried.
    carried: Arc<watch::Sender<usize>>,
    flow: Arc<Flow>,
    /// Told why the connection is to be cut.
    broken: mpsc::UnboundedSender<String>,
    /// Closed once the script has gone.
    left: watch::Receiver<()>,
    /// Closed once nobody waits for this connection any more.
    gone: watch::Receiver<()>,
}

/// The device's side of one of the script's channels.
struct Link {
    to_device: Arc<ChannelWriteHalf<client::Msg>>,
    /// What the device answers to requests, in order.
    answers: mpsc::UnboundedReceiver<bool>,
}

fn password_only() -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
        partial_success: false,
    }
}

/// Returns once `gone`'s other end is.
async fn dropped(gone: &watch::Receiver<()>) {
    let mut gone = gone.clone();
    while gone.changed().await.is_ok() {}
}

impl Script {
    /// Passes a request of the script on to the device with `send`, and its
    /// answer back.
    async fn request<F>(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
        send: impl FnOnce(Arc<ChannelWriteHalf<client::Msg>>) -> F,
    ) -> Result<(), russh::Error>
    where
        F: std::future::Future<Output = Result<(), russh::Error>>,
    {
        let Some(link) = self.links.get_mut(&channel) else {
            return session.channel_failure(channel);
        };
        // To an earlier one that was not waited for.
        while link.answers.try_recv().is_ok() {}
        let asking = async {
            send(link.to_device.clone()).await.ok()?;
            link.answers.recv().await
        };
        let answer = tokio::select! {
            answer = asking => answer,
            () = tokio::time::sleep(ANSWER_WAIT) => return Ok(()),
            () = dropped(&self.gone) => None,
        };
        if answer == Some(true) {
            session.channel_success(channel)
        } else {
            session.channel_failure(channel)
        }
    }
}

impl server::Handler for Script {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if !self.device.login.matches(user, password) {
            self.wrong += 1;
            if self.wrong >= MOST_WRONG {
                return Err(russh::Error::Disconnect);
            }
            return Ok(password_only());
        }
        if let Some(shown) = self.shown.take() {
            let _ = shown.send(());
        }
        let connected = tokio::select! {
            biased;
            () = dropped(&self.left) => return Err(russh::Error::Disconnect),
            connected = self.device.connect() => connected,
        };
        match connected {
            Ok(connection) => {
                if let Some(up) = self.up.take() {
                    let _ = up.send(connection.ended());
                }
                self.connection = Some(Arc::new(connection));
                Ok(Auth::Accept)
            }
            // As the device would have answered the script.
            Err(NotLoggedIn::Refused(reason)) => {
                self.device.failed(reason);
                self.wrong += 1;
                if self.wrong >= MOST_WRONG {
                    return Err(russh::Error::Disconnect);
                }
                Ok(password_only())
            }
            // Not to look like a wrong password: its channels are refused.
            Err(NotLoggedIn::Failed(reason)) => {
                self.device.failed(reason);
                Ok(Auth::Accept)
            }
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(connection) = self.connection.clone() else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        if *self.carried.borrow() >= MOST_CHANNELS {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        let opened = tokio::select! {
            opened = connection.session_channel() => opened,
            () = dropped(&self.gone) => return Err(russh::Error::Disconnect),
        };
        let to = match opened {
            Ok(to) => to,
            Err(reason) => {
                reply.reject(reason).await;
                return Ok(());
            }
        };
        let id = channel.id();
        let (from_device, to_device) = to.split();
        let to_device = Arc::new(to_device);
        let (answered, answers) = mpsc::unbounded_channel();
        self.links.insert(
            id,
            Link {
                to_device: to_device.clone(),
                answers,
            },
        );
        reply.accept().await;
        self.carried.send_modify(|carried| *carried += 1);
        let (limits, total) = self.device.unread.clone();
        let carrying = Carrying {
            script: channel,
            handle: session.handle(),
            from_device,
            to_device,
            answered,
            unread: Unread::new(limits, total),
            flow: self.flow.clone(),
            _connection: connection,
        };
        let (carried, broken) = (self.carried.clone(), self.broken.clone());
        let gone = self.gone.clone();
        tokio::spawn(async move {
            if let Some(reason) = carrying.run(&gone).await {
                let _ = broken.send(reason);
            }
            carried.send_modify(|carried| *carried -= 1);
        });
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.links.remove(&channel);
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        columns: u32,
        rows: u32,
        width: u32,
        height: u32,
        modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.request(channel, session, |device| async move {
            device
                .request_pty(true, term, columns, rows, width, height, modes)
                .await
        })
        .await
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let ask =
            |device: Arc<ChannelWriteHalf<_>>| async move { device.request_shell(true).await };
        self.request(channel, session, ask).await
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let ask =
            |device: Arc<ChannelWriteHalf<_>>| async move { device.exec(true, command).await };
        self.request(channel, session, ask).await
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let ask = |device: Arc<ChannelWriteHalf<_>>| async move {
            device.request_subsystem(true, name).await
        };
        self.request(channel, session, ask).await
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        _value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn x11_request(
        &mut self,
        channel: ChannelId,
        _single_connection: bool,
        _protocol: &str,
        _cookie: &str,
        _screen: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn agent_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        session.channel_failure(channel)?;
        Ok(false)
    }
}

/// What the device sent, on its way to the script.
enum ToScript {
    Data(Bytes),
    Extended(Bytes, u32),
    ExitStatus(u32),
    ExitSignal {
        signal: Sig,
        core_dumped: bool,
        message: String,
        language: String,
    },
    Eof,
}

impl ToScript {
    fn cost(&self) -> usize {
        MESSAGE_COST
            + match self {
                Self::Data(data) | Self::Extended(data, _) => data.len(),
                _ => 0,
            }
    }
}

/// One channel of the script and the device's for it. The script's requests
/// go through [`Script::request`], everything else here.
struct Carrying {
    script: Channel<Msg>,
    handle: server::Handle,
    from_device: ChannelReadHalf,
    to_device: Arc<ChannelWriteHalf<client::Msg>>,
    /// The device's answers to requests.
    answered: mpsc::UnboundedSender<bool>,
    unread: Unread,
    flow: Arc<Flow>,
    /// Kept until the device has what the script sent last.
    _connection: Arc<FileConnection>,
}

/// How what the device sends on a channel ended.
enum Arrived {
    Whole,
    /// The connection went before the device had ended it.
    Lost,
    NotRead,
}

impl Carrying {
    /// Until either side closes it; a reason if the script must not take it
    /// for an ordinary end, and its connection has to be cut.
    async fn run(self, gone: &watch::Receiver<()>) -> Option<String> {
        let Self {
            script,
            handle,
            mut from_device,
            to_device,
            answered,
            unread,
            flow,
            _connection,
        } = self;
        let unsent = Unsent::on(flow.clone());
        let id = script.id();
        let unread = &unread;
        let (mut from_script, to_script) = script.split();
        let (queue, mut queued) = mpsc::unbounded_channel::<ToScript>();
        // Closed once the device has closed the channel.
        let (open, closed) = watch::channel(());
        // Nothing here waits for the script.
        let arriving = async move {
            let _open = open;
            let mut ended = false;
            loop {
                let item = match from_device.wait().await {
                    Some(ChannelMsg::Data { data }) => ToScript::Data(data),
                    Some(ChannelMsg::ExtendedData { data, ext }) => ToScript::Extended(data, ext),
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        ToScript::ExitStatus(exit_status)
                    }
                    Some(ChannelMsg::ExitSignal {
                        signal_name,
                        core_dumped,
                        error_message,
                        lang_tag,
                    }) => ToScript::ExitSignal {
                        signal: signal_name,
                        core_dumped,
                        message: error_message,
                        language: lang_tag,
                    },
                    Some(ChannelMsg::Eof) => {
                        ended = true;
                        ToScript::Eof
                    }
                    Some(ChannelMsg::Success) => {
                        let _ = answered.send(true);
                        continue;
                    }
                    Some(ChannelMsg::Failure) => {
                        let _ = answered.send(false);
                        continue;
                    }
                    Some(ChannelMsg::Close) => return Arrived::Whole,
                    None if ended => return Arrived::Whole,
                    None => return Arrived::Lost,
                    Some(_) => continue,
                };
                unread.add(item.cost());
                // Its other end is there as long as this runs.
                let _ = queue.send(item);
                if unread.is_too_much() {
                    return Arrived::NotRead;
                }
            }
        };
        let write = async |item| match item {
            ToScript::Data(data) => to_script.data_bytes(data).await,
            ToScript::Extended(data, ext) => to_script.extended_data_bytes(ext, data).await,
            ToScript::ExitStatus(status) => to_script.exit_status(status).await,
            ToScript::ExitSignal {
                signal,
                core_dumped,
                message,
                language,
            } => {
                let _ = handle
                    .exit_signal_request(id, signal, core_dumped, message, language)
                    .await;
                Ok(())
            }
            ToScript::Eof => to_script.eof().await,
        };
        // Until all of it is there; `false` once the script takes no more.
        let writing = async {
            let mut takes = true;
            while let Some(item) = queued.recv().await {
                let cost = item.cost();
                takes = takes && write(item).await.is_ok();
                unread.take(cost);
            }
            takes
        };
        // Until the script closes the channel, or the device takes no more.
        let sending = async {
            loop {
                match from_script.wait().await {
                    Some(ChannelMsg::Data { mut data }) => {
                        while !data.is_empty() {
                            let some = data.split_to(data.len().min(TAKEN_AT_ONCE));
                            to_device.data_bytes(some).await?;
                            flow.to_device.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        to_device.extended_data_bytes(ext, data).await?;
                    }
                    Some(ChannelMsg::Eof) => to_device.eof().await?,
                    Some(ChannelMsg::Signal { signal }) => to_device.signal(signal).await?,
                    Some(ChannelMsg::WindowChange {
                        col_width,
                        row_height,
                        pix_width,
                        pix_height,
                    }) => {
                        to_device
                            .window_change(col_width, row_height, pix_width, pix_height)
                            .await?;
                    }
                    Some(ChannelMsg::Close) | None => return Ok::<_, russh::Error>(()),
                    Some(_) => {}
                }
            }
        };
        let to_the_script = async {
            let (arrived, written) = {
                tokio::pin!(arriving, writing);
                let mut arrived = None;
                loop {
                    tokio::select! {
                        how = &mut arriving, if arrived.is_none() => {
                            if matches!(how, Arrived::NotRead) {
                                break (Arrived::NotRead, true);
                            }
                            arrived = Some(how);
                        }
                        written = &mut writing => break (arrived.unwrap_or(Arrived::Whole), written),
                        () = unread.stalled() => break (Arrived::NotRead, true),
                    }
                }
            };
            match arrived {
                // The script has gone, or takes no more: nothing to report.
                _ if !written => None,
                Arrived::Whole => {
                    let _ = to_script.close().await;
                    None
                }
                Arrived::Lost => Some(
                    "the connection to the device was lost before it had sent everything, so the \
                     script's was cut"
                        .to_owned(),
                ),
                Arrived::NotRead => Some(format!(
                    "the script did not read its output in time: more than {} KiB waited, so its \
                     connection was cut",
                    unread.passed() / 1024
                )),
            }
        };
        let reason = {
            tokio::pin!(to_the_script);
            tokio::select! {
                reason = &mut to_the_script => reason,
                sent = sending => match sent {
                    // The device has it all once it closes the channel too.
                    Ok(()) => {
                        drop(unsent);
                        let _ = to_device.close().await;
                        tokio::select! {
                            _ = to_the_script => {}
                            () = dropped(&closed) => {}
                            () = tokio::time::sleep(LAST_SENT) => {}
                            () = dropped(gone) => {}
                        }
                        return None;
                    }
                    // The device takes no more: what it said last still goes.
                    Err(_) => tokio::select! {
                        reason = to_the_script => reason,
                        () = dropped(gone) => None,
                    },
                },
                () = dropped(gone) => None,
            }
        };
        let _ = to_device.close().await;
        reason
    }
}
