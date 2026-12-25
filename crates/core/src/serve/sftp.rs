//! A temporary SFTP server (#137), serving one folder to devices that
//! fetch files over SFTP (`copy sftp://user@host/image.bin flash:`), and,
//! only if the user ticks it, taking files they send.
//!
//! It listens on one address for a limited time ([`MAX_TIME_LIMIT`] at
//! most) and stops by itself then. The device side is hostile, so:
//!
//! - only the addresses of [`Peers`] are answered: a connection from any
//!   other is closed before a byte is sent, and counted. A device whose
//!   session closed since gets nothing new, and its connection is closed
//!   once no file is open;
//! - a device logs in with the one-time user name and password made for
//!   this start ([`SftpStatus::username`], [`SftpStatus::password`]),
//!   shown in the panel and never stored, compared in constant time; no
//!   other way (no key, no agent, no certificate). An address that fails
//!   [`MAX_FAILED_LOGINS`] times is refused until the server stops, and a
//!   connection that has not logged in [`LOGIN_WAIT`] after it was taken
//!   (its identification line included) is closed;
//! - its host keys are made for this start too, never the user's own, and
//!   their fingerprints shown, so they can be checked on the device;
//! - only the SFTP subsystem is served: a shell, a command (`scp` too), a
//!   terminal, port forwarding, agent or X11 forwarding are refused;
//! - a path names a plain file or folder inside the folder or is refused
//!   (`names`, as for TFTP): no `..` past the folder, no drive, `\\server`,
//!   stream, link or junction, or name Windows keeps for a device;
//! - it is read only unless the user allowed uploads; then a file is only
//!   ever created (`name (2)` if taken), at most
//!   [`SftpOptions::max_upload`] bytes, written as `<name>.enodix-partial`
//!   and named once closed whole; nothing is ever removed, renamed or
//!   changed (no `mkdir`, `rm`, `rename`, `chmod`, links);
//! - at most [`MAX_CONNECTIONS`] connections, [`MAX_CONNECTIONS_PER_ADDRESS`]
//!   from one address, of which [`MAX_WAITING_LOGINS`] (and
//!   [`MAX_WAITING_LOGINS_PER_ADDRESS`] from one address) not logged in
//!   yet, [`CONNECTIONS_PER_ADDRESS`] new ones per address in
//!   [`RATE_WINDOW`], [`MAX_SFTP_SESSIONS`] SFTP sessions at once,
//!   [`MAX_SESSIONS_IN_ALL`] in all and [`MAX_HANDLES`] open files or
//!   folders per connection; a connection
//!   idle for [`IDLE_TIMEOUT`] is closed, and so is one that takes no
//!   answer for [`ANSWER_WAIT`] or has too many requests waiting (`line`);
//! - its log keeps the last [`MAX_LOG`] lines.

mod files;
mod line;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use russh::keys::ssh_key::private::{KeypairData, RsaKeypair};
use russh::keys::{Algorithm, Certificate, EcdsaCurve, HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, PublicKeyOffer, Response, Session};
use russh::{
    Channel, ChannelId, ChannelOpenFailure, Disconnect, MethodKind, MethodSet, Pty, SshId,
};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use super::door::{
    end_connections, listen, take_connections, Door, Place, LOGIN_REJECTION_TIME,
    MAX_LOGIN_ATTEMPTS, MAX_REFUSALS_LOGGED, NO_LONGER_ANSWERED, STOP_WAIT,
};
use super::life::Life;
use super::log::Log;
use super::login::Login;
use super::names;
use super::quota::Quota;
use super::{AllowedPeers, Peers, ServerEnd, ServerWatch, PEERS_REFRESH};
use crate::policy::{self, Forbidden};

pub use super::door::{
    CONNECTIONS_PER_ADDRESS, IDLE_TIMEOUT, LOGIN_WAIT, MAX_CONNECTIONS,
    MAX_CONNECTIONS_PER_ADDRESS, MAX_FAILED_LOGINS, MAX_WAITING_LOGINS,
    MAX_WAITING_LOGINS_PER_ADDRESS, RATE_WINDOW,
};
pub use super::log::{
    ServerLogEntry as SftpLogEntry, ServerOperation as SftpOperation, ServerOutcome as SftpOutcome,
};
pub use super::{
    DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD, DEFAULT_MAX_UPLOAD_FILES, DEFAULT_TIME_LIMIT,
    MAX_LOG, MAX_TIME_LIMIT, MAX_UPLOAD,
};

/// The port SSH uses.
pub const DEFAULT_PORT: u16 = 22;

/// Sessions (channels) open at once on one connection.
pub const MAX_SFTP_SESSIONS: usize = 2;

/// Sessions at once on one connection, counting those closed that still
/// work through what was sent before.
const MAX_SESSIONS_WORKING: usize = 2 * MAX_SFTP_SESSIONS;

/// Sessions opened on one connection from its start to its end, however
/// they ended. russh keeps the queue of a session that the server closed
/// first (some KB) until the connection ends.
pub const MAX_SESSIONS_IN_ALL: usize = 1000;

/// Files and folders open at once on one connection.
pub const MAX_HANDLES: usize = 16;

/// How long the answers for a connection may wait without one going out
/// before it is closed.
pub const ANSWER_WAIT: Duration = Duration::from_secs(60);

/// Login requests taken on one connection, of whatever kind: a client asks
/// first how it may log in (OpenSSH does), or offers its keys. Passwords
/// are counted apart ([`MAX_LOGIN_ATTEMPTS`]).
const MAX_LOGIN_REQUESTS: usize = 10;

/// How long a connection that is closed has to be told so, and to close
/// its side.
const DISCONNECT_WAIT: Duration = Duration::from_millis(500);

/// The RSA host key's size, for devices that know no other kind.
const RSA_BITS: usize = 2048;

/// What to serve, where, and to whom.
#[derive(Clone)]
pub struct SftpOptions {
    /// The folder served; nothing outside it is read or written.
    pub folder: PathBuf,
    /// Where it listens (port 0: one the system picks).
    pub address: SocketAddr,
    /// How long it listens; cut to [`MAX_TIME_LIMIT`].
    pub time_limit: Duration,
    /// Whether devices may send files (uploads) into the folder.
    pub allow_write: bool,
    /// The largest upload taken, in bytes; cut to [`MAX_UPLOAD`].
    pub max_upload: u64,
    /// All uploads together, in bytes and in files.
    pub max_total_upload: u64,
    pub max_upload_files: u32,
    /// Which addresses are answered.
    pub peers: Peers,
    /// How long a connection may take to log in; cut to [`LOGIN_WAIT`].
    pub login_wait: Duration,
    /// How long a connection may take none of its answers; cut to
    /// [`ANSWER_WAIT`].
    pub answer_wait: Duration,
}

impl SftpOptions {
    /// Serving `folder` on `address`, read only, for
    /// [`DEFAULT_TIME_LIMIT`], to `peers`.
    pub fn new(folder: impl Into<PathBuf>, address: SocketAddr, peers: Peers) -> Self {
        Self {
            folder: folder.into(),
            address,
            time_limit: DEFAULT_TIME_LIMIT,
            allow_write: false,
            max_upload: DEFAULT_MAX_UPLOAD,
            max_total_upload: DEFAULT_MAX_TOTAL_UPLOAD,
            max_upload_files: DEFAULT_MAX_UPLOAD_FILES,
            peers,
            login_wait: LOGIN_WAIT,
            answer_wait: ANSWER_WAIT,
        }
    }
}

/// Why a server could not start.
#[derive(Debug, thiserror::Error)]
pub enum SftpStartError {
    #[error("the folder cannot be served: {0}")]
    Folder(String),
    #[error("{address} cannot be listened on: {reason}")]
    Listen { address: SocketAddr, reason: String },
    #[error("the server's keys could not be made: {0}")]
    Keys(String),
    #[error(transparent)]
    NotAllowed(#[from] Forbidden),
}

/// A host key of the server, as a device shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpHostKey {
    /// `ssh-ed25519`, `ecdsa-sha2-nistp256`, `ssh-rsa`.
    pub algorithm: String,
    /// `SHA256:...`.
    pub fingerprint: String,
}

/// A server's state, for the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpStatus {
    /// Where it listens (or listened).
    pub address: SocketAddr,
    pub folder: PathBuf,
    /// The one-time login of this start: shown, never stored.
    pub username: String,
    pub password: String,
    pub host_keys: Vec<SftpHostKey>,
    pub allow_write: bool,
    pub max_upload: u64,
    pub max_total_upload: u64,
    pub max_upload_files: u32,
    /// What the uploads that are whole or going on add up to.
    pub uploaded_bytes: u64,
    pub uploaded_files: u32,
    /// Partial uploads (`*.enodix-partial`) found in the folder at start,
    /// left by a run that was killed: listed (and logged), never removed.
    pub partials_left: Vec<String>,
    /// The addresses answered; `None`: any.
    pub peers: Option<Vec<IpAddr>>,
    /// Whether the addresses follow the open sessions.
    pub peers_follow_sessions: bool,
    /// When it started and when it stops (or stopped), in milliseconds
    /// since 1970 (UTC).
    pub started_at: u64,
    pub stops_at: u64,
    /// `None` while it listens.
    pub ended: Option<ServerEnd>,
    /// Connections open now.
    pub connections: usize,
    /// Connections from addresses not allowed, closed unanswered.
    pub not_allowed: u64,
    /// Connections closed at once for coming too fast or too many.
    pub dropped: u64,
    /// Logins refused.
    pub failed_logins: u64,
    /// Addresses refused for failing to log in [`MAX_FAILED_LOGINS`] times.
    pub barred: Vec<IpAddr>,
    /// The latest lines, oldest first ([`MAX_LOG`] at most).
    pub log: Vec<SftpLogEntry>,
}

/// An SFTP server that listens until its time limit, [`SftpServer::stop`]
/// or its drop.
pub struct SftpServer {
    shared: Arc<Shared>,
}

/// The server's host keys, made for this start: Ed25519, ECDSA P-256 and
/// RSA, for older devices that know only those.
fn host_keys() -> Result<Vec<PrivateKey>, String> {
    let mut rng = russh::keys::key::safe_rng();
    let ed25519 =
        PrivateKey::random(&mut rng, Algorithm::Ed25519).map_err(|error| error.to_string())?;
    let ecdsa = PrivateKey::random(
        &mut rng,
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
    )
    .map_err(|error| error.to_string())?;
    let rsa = RsaKeypair::random(&mut rng, RSA_BITS).map_err(|error| error.to_string())?;
    let rsa = PrivateKey::new(KeypairData::from(rsa), "").map_err(|error| error.to_string())?;
    Ok(vec![ed25519, ecdsa, rsa])
}

pub(super) struct Shared {
    pub(super) root: PathBuf,
    address: SocketAddr,
    pub(super) allow_write: bool,
    pub(super) max_upload: u64,
    pub(super) quota: Arc<Quota>,
    partials_left: Vec<String>,
    /// The partial uploads being written now.
    pub(super) partials: names::Partials,
    login: Login,
    host_keys: Vec<SftpHostKey>,
    pub(super) life: Arc<Life>,
    pub(super) log: Log,
    pub(super) door: Arc<Door>,
    login_wait: Duration,
    answer_wait: Duration,
    /// Handed to each connection's session and SFTP sessions, which run
    /// in tasks of their own ([`Task`]); taken when the server ends.
    tasks: Mutex<Option<mpsc::Sender<()>>>,
    /// The open connections, by number: what ends each from outside.
    connections: Mutex<HashMap<u64, Connection>>,
}

/// Held by what runs in a task russh or russh-sftp spawned (a
/// connection's [`Device`], an SFTP session's `Files`): the server's end
/// waits until every one is dropped, so that no session reads or writes
/// the folder once it says it stopped.
#[derive(Clone)]
pub(super) struct Task(#[allow(dead_code)] mpsc::Sender<()>);

/// An open connection: what ends it from outside.
struct Connection {
    handle: Option<russh::server::Handle>,
    /// A second handle of its socket, to close it whatever the session
    /// does.
    socket: Option<std::net::TcpStream>,
    flow: Arc<line::Flow>,
}

impl SftpServer {
    /// Starts listening. The folder must exist; the address must be one of
    /// this computer's (or `0.0.0.0`). On some systems a port below 1024
    /// (22 included) needs privileges: the error says so.
    pub async fn start(options: SftpOptions) -> Result<Self, SftpStartError> {
        let allowed = policy::in_force().temporary_servers()?;
        let root = std::fs::canonicalize(&options.folder)
            .map_err(|error| SftpStartError::Folder(error.to_string()))?;
        if !root.is_dir() {
            return Err(SftpStartError::Folder("it is not a folder".into()));
        }
        let keys = tokio::task::spawn_blocking(host_keys)
            .await
            .map_err(|error| SftpStartError::Keys(error.to_string()))?
            .map_err(SftpStartError::Keys)?;
        let login = Login::new().map_err(SftpStartError::Keys)?;
        let listener =
            listen(options.address, &allowed).map_err(|error| SftpStartError::Listen {
                address: options.address,
                reason: super::listen_reason(
                    &error,
                    options.address.port(),
                    "an SSH server of this computer?",
                ),
            })?;
        let address = listener
            .local_addr()
            .map_err(|error| SftpStartError::Listen {
                address: options.address,
                reason: error.to_string(),
            })?;
        let looking = root.clone();
        let partials_left = tokio::task::spawn_blocking(move || {
            names::find_partials(&looking, super::MAX_PARTIALS_LISTED)
        })
        .await
        .unwrap_or_default();
        let host_keys = keys
            .iter()
            .map(|key| SftpHostKey {
                algorithm: key.algorithm().as_str().to_string(),
                fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
            })
            .collect();
        let config = Arc::new(russh::server::Config {
            // Neither the library nor the app named to a device.
            server_id: SshId::Standard("SSH-2.0-SFTP".into()),
            methods: MethodSet::from(&[MethodKind::Password][..]),
            auth_rejection_time: LOGIN_REJECTION_TIME,
            auth_rejection_time_initial: Some(Duration::ZERO),
            keys,
            preferred: crate::session::for_server(),
            max_auth_attempts: MAX_LOGIN_REQUESTS,
            inactivity_timeout: Some(IDLE_TIMEOUT),
            nodelay: true,
            ..Default::default()
        });
        let life = Life::new(options.time_limit.min(MAX_TIME_LIMIT));
        let (tasks, tasks_ended) = mpsc::channel(1);
        let shared = Arc::new(Shared {
            root,
            address,
            allow_write: options.allow_write,
            max_upload: options.max_upload.min(MAX_UPLOAD),
            quota: Quota::new(options.max_total_upload, options.max_upload_files),
            partials_left,
            partials: names::Partials::default(),
            login,
            host_keys,
            log: Log::new(life.clone()),
            door: Door::new(AllowedPeers::new(options.peers), life.clone()),
            life,
            login_wait: options.login_wait.min(LOGIN_WAIT),
            answer_wait: options.answer_wait.min(ANSWER_WAIT),
            tasks: Mutex::new(Some(tasks)),
            connections: Mutex::new(HashMap::new()),
        });
        shared.log.add_partials_left(address, &shared.partials_left);
        tokio::spawn(serve(listener, shared.clone(), config, tasks_ended));
        Ok(Self { shared })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.shared.address
    }

    /// Its state and log now.
    pub fn status(&self) -> SftpStatus {
        let shared = &self.shared;
        let used = shared.quota.used();
        let ended = shared.life.end();
        let counts = shared.door.counts();
        SftpStatus {
            address: shared.address,
            folder: shared.root.clone(),
            username: shared.login.username.clone(),
            password: shared.login.password.to_string(),
            host_keys: shared.host_keys.clone(),
            allow_write: shared.allow_write,
            max_upload: shared.max_upload,
            max_total_upload: shared.quota.max_bytes,
            max_upload_files: shared.quota.max_files,
            uploaded_bytes: used.bytes,
            uploaded_files: used.files,
            partials_left: shared.partials_left.clone(),
            peers: shared.door.peers().list(),
            peers_follow_sessions: shared.door.peers().follows_sessions(),
            started_at: shared.life.started_at,
            stops_at: shared.life.stops_at,
            ended,
            connections: counts.connections,
            not_allowed: counts.not_allowed,
            dropped: counts.dropped,
            failed_logins: counts.failed_logins,
            barred: counts.barred,
            log: shared.log.lines(),
        }
    }

    /// Changes whenever its status does.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.watch().changes()
    }

    /// What the windows follow.
    pub fn watch(&self) -> ServerWatch {
        self.shared.life.watch()
    }

    /// Whether it still listens.
    pub fn listening(&self) -> bool {
        self.watch().listening()
    }

    /// Stops it: its connections are closed (the devices are told), the
    /// uploads going on removed, and once this returns the port is closed.
    pub async fn stop(&self) {
        self.shared.life.ask_stop(ServerEnd::Stopped);
        self.stopped().await;
    }

    /// Removes the partial files of the uploads going on (the app quits):
    /// only those this server made, through their folders. The number
    /// removed.
    pub fn remove_partials(&self) -> usize {
        self.shared.partials.remove_all()
    }

    /// Waits until it no longer listens (its time limit, or a stop).
    pub async fn stopped(&self) {
        self.watch().stopped().await;
    }
}

impl Drop for SftpServer {
    fn drop(&mut self) {
        self.shared.life.ask_stop(ServerEnd::Stopped);
    }
}

impl Shared {
    fn connections(&self) -> MutexGuard<'_, HashMap<u64, Connection>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// What a task of a connection holds; `None` once the server ends.
    fn task(&self) -> Option<Task> {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .map(Task)
    }

    /// Closes the connection `number`: the device is told, then its socket
    /// closed, once the device closes its side or [`DISCONNECT_WAIT`] is
    /// over. Closed at once, it would take the message with it.
    async fn close(&self, number: u64, reason: &str) {
        let (handle, socket, flow) = {
            match self.connections().get_mut(&number) {
                Some(connection) => {
                    // First: the session may wait for room in them.
                    connection.flow.end();
                    let flow = connection.flow.clone();
                    (connection.handle.take(), connection.socket.take(), flow)
                }
                None => return,
            }
        };
        if handle.is_none() && socket.is_none() {
            // Being closed already: its device may still be told.
            return;
        }
        if let Some(handle) = handle {
            let told = async {
                let told = handle.disconnect(Disconnect::ByApplication, reason.into(), "en".into());
                if told.await.is_ok() {
                    flow.socket_closed().await;
                }
            };
            let _ = tokio::time::timeout(DISCONNECT_WAIT, told).await;
        }
        if let Some(socket) = socket {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        flow.cut();
    }

    /// Closes every connection, all at once: each may take a while.
    async fn close_all(self: &Arc<Self>, reason: &'static str) {
        let numbers: Vec<u64> = self.connections().keys().copied().collect();
        let mut closing = JoinSet::new();
        for number in numbers {
            let shared = self.clone();
            closing.spawn(async move { shared.close(number, reason).await });
        }
        while closing.join_next().await.is_some() {}
    }
}

/// The server's loop: takes connections until the time limit or a stop,
/// then closes every connection and the port.
///
/// How a stop ends everything: each connection is a task of the
/// `connections` set, but russh runs its session in a task it spawns
/// (`run_stream`), and russh-sftp each SFTP session in another
/// (`russh_sftp::server::run`); neither is aborted by aborting ours. What
/// ends them is the connection's socket: `close` drops what its channels
/// hold (`line::Flow::end`: megabytes of requests may wait, and the session
/// for room among them), tells the device and gives it a moment to close
/// its side ([`DISCONNECT_WAIT`], for all connections together), then shuts
/// the socket down through the second handle every connection keeps (one
/// that cannot get it is never served) and cuts it off for the session
/// (`line::Flow::cut`),
/// so the session reads its end, and its SFTP sessions their channels'
/// end, and they return. Their handlers hold a
/// [`Task`] each: the server waits (at most [`STOP_WAIT`] in all) until
/// none is left before it removes the uploads going on and says it
/// stopped.
async fn serve(
    listener: TcpListener,
    shared: Arc<Shared>,
    config: Arc<russh::server::Config>,
    mut tasks_ended: mpsc::Receiver<()>,
) {
    let clock = shared.life.clock(shared.door.peers().clone());
    let mut connections = JoinSet::new();
    let end = take_connections(
        listener,
        clock,
        &mut connections,
        |connections, socket, peer| {
            match shared.door.admit(peer) {
                Ok(place) => {
                    let connection =
                        connection(shared.clone(), config.clone(), socket, peer, place);
                    connections.spawn(connection);
                }
                Err(told) => {
                    // Closed before a byte is sent.
                    drop(socket);
                    if let Some(reason) = told {
                        let outcome = SftpOutcome::Refused { reason };
                        shared.log.add(peer, SftpOperation::Connect, "", outcome);
                    }
                }
            }
        },
    )
    .await;
    shared.life.ended(end);
    shared
        .close_all(match end {
            ServerEnd::TimeUp => "the server's time limit was reached",
            ServerEnd::NotAllowed => "the server is not allowed any more",
            _ => "the server was stopped",
        })
        .await;
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    end_connections(&mut connections, deadline).await;
    // No new task can start now; `recv` ends once the running ones did.
    drop(
        shared
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
    );
    let _ = tokio::time::timeout_at(deadline, tasks_ended.recv()).await;
    // The uploads going on, which their sessions remove as they end too.
    shared.partials.remove_all();
    shared.life.finish();
}

/// A connection among those the server can end ([`Shared::close`]), taken
/// off when dropped.
struct OpenConnection<'a> {
    shared: &'a Shared,
    number: u64,
}

impl<'a> OpenConnection<'a> {
    fn add(
        shared: &'a Shared,
        number: u64,
        severer: std::net::TcpStream,
        flow: Arc<line::Flow>,
    ) -> Self {
        shared.connections().insert(
            number,
            Connection {
                socket: Some(severer),
                handle: None,
                flow,
            },
        );
        Self { shared, number }
    }
}

impl Drop for OpenConnection<'_> {
    fn drop(&mut self) {
        self.shared.connections().remove(&self.number);
    }
}

/// Serves one connection until it ends or the server does.
async fn connection(
    shared: Arc<Shared>,
    config: Arc<russh::server::Config>,
    socket: TcpStream,
    peer: SocketAddr,
    place: Place,
) {
    // The whole wait for a login counts from here: the device's
    // identification line, the key exchange and the login together.
    let deadline = tokio::time::Instant::now() + shared.login_wait;
    let socket = match socket.into_std() {
        Ok(socket) => socket,
        Err(_) => return,
    };
    // The second handle `close` shuts the socket through (see `serve`):
    // a connection without one could not be ended from here, so it is not
    // served.
    let severer = match socket.try_clone() {
        Ok(severer) => severer,
        Err(error) => {
            shared.log.add(
                peer,
                SftpOperation::Connect,
                "",
                SftpOutcome::Refused {
                    reason: format!("its connection could not be held: {error}"),
                },
            );
            return;
        }
    };
    let Ok(socket) = TcpStream::from_std(socket) else {
        let _ = severer.shutdown(std::net::Shutdown::Both);
        return;
    };
    let number = place.number;
    let flow = line::Flow::new();
    let _open = OpenConnection::add(&shared, number, severer, flow.clone());
    let task = shared.task();
    let Some(task) = task.filter(|_| !shared.life.ending()) else {
        shared.close(number, "the server was stopped").await;
        return;
    };
    let logged_in = Arc::new(AtomicBool::new(false));
    let limits = Arc::new(files::Limits::default());
    let socket = line::Socket::new(socket, flow.clone());
    let device = Device {
        shared: shared.clone(),
        number,
        task,
        peer,
        logged_in: logged_in.clone(),
        passwords_refused: 0,
        channels: HashMap::new(),
        sessions_opened: 0,
        limits: limits.clone(),
        flow: flow.clone(),
        refusals_logged: 0,
    };
    let no_login = || {
        shared.log.add(
            peer,
            SftpOperation::Login,
            "",
            SftpOutcome::Refused {
                reason: format!("no login within {} seconds", shared.login_wait.as_secs()),
            },
        )
    };
    // Else a device that finds no algorithm to agree on leaves no trace here,
    // and may say no more itself than that it copied 0 bytes.
    let ended_by = |error: &russh::Error| {
        if let russh::Error::NoCommonAlgo { kind, theirs, .. } = error {
            let reason = crate::session::nothing_in_common(kind, theirs);
            let outcome = SftpOutcome::Refused { reason };
            shared.log.add(peer, SftpOperation::Connect, "", outcome);
        }
    };
    let started =
        tokio::time::timeout_at(deadline, russh::server::run_stream(config, socket, device)).await;
    let mut session = match started {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            ended_by(&error);
            shared.close(number, "").await;
            return;
        }
        // Not even its identification line in time.
        Err(_) => {
            no_login();
            shared.close(number, "").await;
            return;
        }
    };
    if let Some(connection) = shared.connections().get_mut(&number) {
        connection.handle = Some(session.handle());
    }
    let log_in = async {
        tokio::time::sleep_until(deadline).await;
        if !logged_in.load(Ordering::Acquire) {
            no_login();
            shared.close(number, "no login in time").await;
        }
        std::future::pending::<()>().await
    };
    let stay_answered = async {
        no_longer_answered(&shared, peer.ip(), &limits).await;
        let reason = NO_LONGER_ANSWERED.into();
        let outcome = SftpOutcome::Refused { reason };
        shared.log.add(peer, SftpOperation::Other, "", outcome);
        shared
            .close(number, "this address is no longer answered")
            .await;
        std::future::pending::<()>().await
    };
    let keep_up = async {
        let (reason, told) = match flow.overdue(shared.answer_wait).await {
            line::Overdue::AnswersNotTaken => (
                format!(
                    "it took none of its answers for {} seconds: its connection is closed",
                    shared.answer_wait.as_secs()
                ),
                "no answer was taken in time",
            ),
            line::Overdue::TooManyRequests => (
                format!(
                    "more than {} MB of requests waited for an answer: its connection is closed",
                    line::MAX_WAITING_REQUESTS / (1024 * 1024)
                ),
                "too many requests at once",
            ),
        };
        let outcome = SftpOutcome::Refused { reason };
        shared.log.add(peer, SftpOperation::Other, "", outcome);
        shared.close(number, told).await;
        std::future::pending::<()>().await
    };
    // These only close it: its session then ends.
    tokio::select! {
        ended = &mut session => if let Err(error) = ended {
            ended_by(&error);
        },
        _ = log_in => {}
        _ = stay_answered => {}
        _ = keep_up => {}
    }
}

/// Waits until the device at `address` is no longer answered (its session
/// closed) and has nothing open: two looks in a row, so that the answer to
/// its last request reaches it. Meanwhile it can open nothing new
/// (`files`).
async fn no_longer_answered(shared: &Shared, address: IpAddr, limits: &files::Limits) {
    let mut at_rest = false;
    loop {
        shared.door.answers_no_longer(address).await;
        let nothing_open = limits.nothing_open();
        if at_rest && nothing_open {
            return;
        }
        at_rest = nothing_open;
        tokio::time::sleep(PEERS_REFRESH).await;
    }
}

/// A login refused: a password may still be tried (russh would otherwise
/// take the method off the list after one refusal), up to
/// [`MAX_LOGIN_ATTEMPTS`].
fn password_only() -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
        partial_success: false,
    }
}

/// One device's connection, as SSH sees it: it logs in with the one-time
/// password, and may then open SFTP sessions, nothing else.
struct Device {
    shared: Arc<Shared>,
    /// Its connection's number.
    number: u64,
    /// Held while its session's task runs (see `serve`).
    task: Task,
    peer: SocketAddr,
    logged_in: Arc<AtomicBool>,
    /// Passwords refused on this connection.
    passwords_refused: usize,
    /// Channels opened and not yet SFTP sessions. What comes on them is
    /// taken off already, so that it cannot hold up the connection.
    channels: HashMap<ChannelId, line::Requests>,
    /// Channels opened so far (SFTP sessions and the others).
    sessions_opened: usize,
    limits: Arc<files::Limits>,
    flow: Arc<line::Flow>,
    refusals_logged: u32,
}

impl Device {
    /// Logs what was refused, the first [`MAX_REFUSALS_LOGGED`] times.
    fn refused(&mut self, what: &str, reason: &str) {
        if self.refusals_logged >= MAX_REFUSALS_LOGGED {
            return;
        }
        self.refusals_logged += 1;
        self.shared.log.add(
            self.peer,
            SftpOperation::Other,
            what,
            SftpOutcome::Refused {
                reason: reason.into(),
            },
        );
    }

    fn only_sftp(&mut self, what: &str) {
        self.refused(what, "only SFTP is served");
    }

    /// Refuses what was asked on `channel`, and closes it: it can serve
    /// nothing else.
    fn refuse_channel(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        session.channel_failure(channel)?;
        // Dropped, it closes the channel too (`line::send_answers`), and may
        // be first to: only one close is sent.
        self.channels.remove(&channel);
        if self.flow.closed(channel) {
            session.close(channel)?;
        }
        Ok(())
    }
}

impl russh::server::Handler for Device {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if self.passwords_refused >= MAX_LOGIN_ATTEMPTS {
            // Not even looked at: the connection ends.
            return Err(russh::Error::Disconnect);
        }
        let right = self.shared.login.matches(user, password);
        let (answer, outcome) = match self.shared.door.login(self.number, self.peer.ip(), right) {
            Ok(()) => {
                self.logged_in.store(true, Ordering::Release);
                (Auth::Accept, Some(SftpOutcome::LoggedIn))
            }
            Err(told) => {
                self.passwords_refused += 1;
                (
                    password_only(),
                    told.map(|reason| SftpOutcome::Refused { reason }),
                )
            }
        };
        if let Some(outcome) = outcome {
            self.shared
                .log
                .add(self.peer, SftpOperation::Login, user, outcome);
        }
        Ok(answer)
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn auth_openssh_certificate(
        &mut self,
        _user: &str,
        _certificate: &Certificate,
    ) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        _response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        Ok(password_only())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.sessions_opened >= MAX_SESSIONS_IN_ALL {
            if self.sessions_opened == MAX_SESSIONS_IN_ALL {
                // Said once.
                self.sessions_opened += 1;
                let reason = format!(
                    "this connection had {MAX_SESSIONS_IN_ALL} already: \
                     the device has to connect again"
                );
                let outcome = SftpOutcome::Refused { reason };
                self.shared
                    .log
                    .add(self.peer, SftpOperation::Other, "a session", outcome);
            }
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        if !self.logged_in.load(Ordering::Acquire)
            || self.flow.open() >= MAX_SFTP_SESSIONS
            || self.flow.sessions() >= MAX_SESSIONS_WORKING
        {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        self.sessions_opened += 1;
        let id = channel.id();
        let requests = line::Requests::of(channel, self.flow.clone());
        self.channels.insert(id, requests);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&channel);
        self.flow.closed(channel);
        Ok(())
    }

    async fn channel_open_x11(
        &mut self,
        _channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("X11 forwarding");
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp(&format!(
            "port forwarding to {host_to_connect}:{port_to_connect}"
        ));
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }

    async fn channel_open_forwarded_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("a forwarded connection");
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }

    async fn channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("socket forwarding");
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("a terminal");
        session.channel_failure(channel)
    }

    async fn x11_request(
        &mut self,
        channel: ChannelId,
        _single_connection: bool,
        _x11_auth_protocol: &str,
        _x11_auth_cookie: &str,
        _x11_screen_number: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("X11 forwarding");
        session.channel_failure(channel)
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        variable_name: &str,
        _variable_value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let name: String = variable_name.chars().take(80).collect();
        self.only_sftp(&format!("the environment variable {name}"));
        session.channel_failure(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.only_sftp("a shell");
        self.refuse_channel(channel, session)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command: String = String::from_utf8_lossy(data).chars().take(80).collect();
        self.only_sftp(&format!("the command {command}"));
        self.refuse_channel(channel, session)
    }

    async fn agent_request(
        &mut self,
        _channel: ChannelId,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.only_sftp("agent forwarding");
        Ok(false)
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.only_sftp(&format!("a remote forward of {address}:{port}"));
        Ok(false)
    }

    async fn streamlocal_forward(
        &mut self,
        _socket_path: &str,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.only_sftp("a remote socket forward");
        Ok(false)
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let opened = (name == "sftp")
            .then(|| self.channels.remove(&channel))
            .flatten();
        let Some(opened) = opened else {
            self.only_sftp(&format!("the {name} subsystem"));
            return self.refuse_channel(channel, session);
        };
        session.channel_success(channel)?;
        let files = files::Files::new(
            self.shared.clone(),
            self.peer,
            self.limits.clone(),
            opened.start(),
            self.task.clone(),
        );
        russh_sftp::server::run(opened, files).await;
        Ok(())
    }
}
