//! A temporary FTP server (#137), serving one folder to old devices that
//! can only copy files over FTP (`copy ftp: flash:`), and, only if the
//! user ticks it, taking files they send.
//!
//! FTP is not encrypted: the login and every file cross the network as
//! they are. The device side is hostile, so, as the SFTP server ([`super::sftp`])
//! does:
//!
//! - it listens on one address for a limited time ([`MAX_TIME_LIMIT`] at
//!   most) and stops by itself then; only the addresses of [`Peers`] are
//!   answered, any other connection closed before a byte is sent;
//! - a device logs in with the one-time user name and password made for
//!   this start ([`FtpStatus::username`], [`FtpStatus::password`]), never
//!   stored; there is no anonymous login. Failed logins and connections
//!   not logged in are limited (`door`);
//! - whether a device is still answered is looked at again for each
//!   command: once its session closed, its connection is closed too, after
//!   the file or listing under way;
//! - a path names a plain file or folder inside the folder or is refused
//!   (`names`), and an upload only ever creates a file.
//!
//! FTP carries each file and listing over a second connection, where most
//! of its known weaknesses are (`data`):
//!
//! - passive (`PASV`, `EPSV`): the server opens a port of
//!   [`FtpOptions::passive_ports`] on the address the device's connection
//!   came to, when a logged-in device asks for one. It takes one
//!   connection, only from the address the device is connected from, and
//!   the port is closed as soon as it has it, or after [`DATA_WAIT`];
//! - active (`PORT`, `EPRT`): the server connects to the device's own
//!   address, only to a port above 1023, and only when a file or listing
//!   was asked for. Any other address or port is refused and logged: a
//!   server that connects where it is told is used to reach others (the
//!   FTP bounce attack).
//!
//! Only what fetching, listing and sending a file needs is served
//! (`control`); any other command is refused. A file is carried unchanged
//! whatever its type: `TYPE A` (ASCII) never changes a byte here, as that
//! would damage an image, and since the device may still change the line
//! ends on its side, its replies and the log say so
//! ([`FtpLogEntry::ascii`]).

mod control;
mod data;
#[cfg(any(test, fuzzing))]
pub(super) use control::fuzzed;

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use super::door::{end_connections, listen, take_connections, Door, STOP_WAIT};
use super::life::Life;
use super::log::Log;
use super::login::Login;
use super::names;
use super::quota::Quota;
use super::{AllowedPeers, Peers, ServerEnd, ServerWatch};
use crate::policy::{self, Forbidden, TemporaryServers};

pub use super::door::{
    CONNECTIONS_PER_ADDRESS, IDLE_TIMEOUT, LOGIN_WAIT, MAX_CONNECTIONS,
    MAX_CONNECTIONS_PER_ADDRESS, MAX_FAILED_LOGINS, MAX_WAITING_LOGINS,
    MAX_WAITING_LOGINS_PER_ADDRESS, RATE_WINDOW,
};
pub use super::log::{
    ServerLogEntry as FtpLogEntry, ServerOperation as FtpOperation, ServerOutcome as FtpOutcome,
};
pub use super::{
    DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD, DEFAULT_MAX_UPLOAD_FILES, DEFAULT_TIME_LIMIT,
    MAX_LOG, MAX_TIME_LIMIT, MAX_UPLOAD,
};

/// The port FTP uses.
pub const DEFAULT_PORT: u16 = 21;

/// How long a passive port waits for the device's connection, that
/// connection for the transfer it is for, and an active connection to be
/// taken by the device.
pub const DATA_WAIT: Duration = Duration::from_secs(20);

/// A transfer that carries nothing for this long is given up.
pub const DATA_STALL: Duration = Duration::from_secs(60);

/// The longest command line taken, in bytes; a longer one ends the
/// connection.
pub const MAX_COMMAND_LINE: usize = 1024;

/// The ports a server opens for passive transfers, one at a time for each
/// device: fixed and few, so that a firewall can be told of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassivePorts {
    pub first: u16,
    pub last: u16,
}

impl PassivePorts {
    /// Twice as many as there are connections. Below the ports Windows
    /// (49152 on) and Linux (32768 on) hand out by themselves, some of
    /// which Windows keeps for its virtual machines.
    pub const DEFAULT: Self = Self {
        first: 28021,
        last: 28036,
    };

    /// Whichever port the system picks (0, as for an address).
    pub const ANY: Self = Self { first: 0, last: 0 };
}

/// What to serve, where, and to whom.
#[derive(Clone)]
pub struct FtpOptions {
    /// The folder served; nothing outside it is read or written.
    pub folder: PathBuf,
    /// Where it listens (port 0: one the system picks).
    pub address: SocketAddr,
    /// The ports passive transfers use, on the same address.
    pub passive_ports: PassivePorts,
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
    /// How long a data connection is waited for; cut to [`DATA_WAIT`].
    pub data_wait: Duration,
    /// How long a logged-in connection may say nothing; cut to
    /// [`IDLE_TIMEOUT`].
    pub idle_timeout: Duration,
}

impl FtpOptions {
    /// Serving `folder` on `address`, read only, for
    /// [`DEFAULT_TIME_LIMIT`], to `peers`.
    pub fn new(folder: impl Into<PathBuf>, address: SocketAddr, peers: Peers) -> Self {
        Self {
            folder: folder.into(),
            address,
            passive_ports: PassivePorts::DEFAULT,
            time_limit: DEFAULT_TIME_LIMIT,
            allow_write: false,
            max_upload: DEFAULT_MAX_UPLOAD,
            max_total_upload: DEFAULT_MAX_TOTAL_UPLOAD,
            max_upload_files: DEFAULT_MAX_UPLOAD_FILES,
            peers,
            login_wait: LOGIN_WAIT,
            data_wait: DATA_WAIT,
            idle_timeout: IDLE_TIMEOUT,
        }
    }
}

/// Why a server could not start.
#[derive(Debug, thiserror::Error)]
pub enum FtpStartError {
    #[error("the folder cannot be served: {0}")]
    Folder(String),
    #[error("{address} cannot be listened on: {reason}")]
    Listen { address: SocketAddr, reason: String },
    #[error("the server's login could not be made: {0}")]
    Login(String),
    #[error(transparent)]
    NotAllowed(#[from] Forbidden),
}

/// A server's state, for the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FtpStatus {
    /// Where it listens (or listened).
    pub address: SocketAddr,
    /// The ports its passive transfers use.
    pub passive_ports: PassivePorts,
    pub folder: PathBuf,
    /// The one-time login of this start: shown, never stored.
    pub username: String,
    pub password: String,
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
    /// Connections open now (each device's own, not those of transfers).
    pub connections: usize,
    /// Connections from addresses not allowed, closed unanswered.
    pub not_allowed: u64,
    /// Connections closed at once for coming too fast or too many.
    pub dropped: u64,
    /// Connections to a passive port from another address than the device
    /// it was opened for, closed.
    pub strangers: u64,
    /// Logins refused.
    pub failed_logins: u64,
    /// Addresses refused for failing to log in [`MAX_FAILED_LOGINS`] times.
    pub barred: Vec<IpAddr>,
    /// The latest lines, oldest first ([`MAX_LOG`] at most).
    pub log: Vec<FtpLogEntry>,
}

/// An FTP server that listens until its time limit, [`FtpServer::stop`]
/// or its drop.
pub struct FtpServer {
    shared: Arc<Shared>,
}

struct Shared {
    /// For the ports of its passive transfers.
    allowed: TemporaryServers,
    root: PathBuf,
    address: SocketAddr,
    passive_ports: PassivePorts,
    allow_write: bool,
    max_upload: u64,
    quota: Arc<Quota>,
    partials_left: Vec<String>,
    /// The partial uploads being written now.
    partials: names::Partials,
    login: Login,
    life: Arc<Life>,
    log: Log,
    door: Arc<Door>,
    strangers: AtomicU64,
    login_wait: Duration,
    data_wait: Duration,
    idle_timeout: Duration,
    /// Why the server ends, once it does: every connection says so to its
    /// device and closes.
    closing: watch::Sender<Option<&'static str>>,
}

impl FtpServer {
    /// Starts listening. The folder must exist; the address must be one of
    /// this computer's (or `0.0.0.0`). On some systems a port below 1024
    /// (21 included) needs privileges: the error says so.
    pub async fn start(options: FtpOptions) -> Result<Self, FtpStartError> {
        let allowed = policy::in_force().temporary_servers()?;
        let root = std::fs::canonicalize(&options.folder)
            .map_err(|error| FtpStartError::Folder(error.to_string()))?;
        if !root.is_dir() {
            return Err(FtpStartError::Folder("it is not a folder".into()));
        }
        let login = Login::new().map_err(FtpStartError::Login)?;
        let listener =
            listen(options.address, &allowed).map_err(|error| FtpStartError::Listen {
                address: options.address,
                reason: super::listen_reason(
                    &error,
                    options.address.port(),
                    "an FTP server of this computer?",
                ),
            })?;
        let address = listener
            .local_addr()
            .map_err(|error| FtpStartError::Listen {
                address: options.address,
                reason: error.to_string(),
            })?;
        let looking = root.clone();
        let partials_left = tokio::task::spawn_blocking(move || {
            names::find_partials(&looking, super::MAX_PARTIALS_LISTED)
        })
        .await
        .unwrap_or_default();
        let life = Life::new(options.time_limit.min(MAX_TIME_LIMIT));
        let shared = Arc::new(Shared {
            allowed,
            root,
            address,
            passive_ports: options.passive_ports,
            allow_write: options.allow_write,
            max_upload: options.max_upload.min(MAX_UPLOAD),
            quota: Quota::new(options.max_total_upload, options.max_upload_files),
            partials_left,
            partials: names::Partials::default(),
            login,
            log: Log::new(life.clone()),
            door: Door::new(AllowedPeers::new(options.peers), life.clone()),
            life,
            strangers: AtomicU64::new(0),
            login_wait: options.login_wait.min(LOGIN_WAIT),
            data_wait: options.data_wait.min(DATA_WAIT),
            idle_timeout: options.idle_timeout.min(IDLE_TIMEOUT),
            closing: watch::channel(None).0,
        });
        shared.log.add_partials_left(address, &shared.partials_left);
        tokio::spawn(serve(listener, shared.clone()));
        Ok(Self { shared })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.shared.address
    }

    /// Its state and log now.
    pub fn status(&self) -> FtpStatus {
        let shared = &self.shared;
        let used = shared.quota.used();
        let counts = shared.door.counts();
        FtpStatus {
            address: shared.address,
            passive_ports: shared.passive_ports,
            folder: shared.root.clone(),
            username: shared.login.username.clone(),
            password: shared.login.password.to_string(),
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
            ended: shared.life.end(),
            connections: counts.connections,
            not_allowed: counts.not_allowed,
            dropped: counts.dropped,
            strangers: shared.strangers.load(Ordering::Relaxed),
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
    /// uploads going on removed, and once this returns its ports are
    /// closed.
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

impl Drop for FtpServer {
    fn drop(&mut self) {
        self.shared.life.ask_stop(ServerEnd::Stopped);
    }
}

/// The server's loop: takes connections until the time limit or a stop,
/// then ends each. A connection, its passive port and its transfer are one
/// task (`control`), which holds every socket itself: once the tasks have
/// ended, no port of the server is open.
async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let clock = shared.life.clock(shared.door.peers().clone());
    let mut connections = JoinSet::new();
    let end = take_connections(listener, clock, &mut connections, |tasks, socket, peer| {
        match shared.door.admit(peer) {
            Ok(place) => {
                tasks.spawn(control::connection(shared.clone(), socket, peer, place));
            }
            Err(told) => {
                // Closed before a byte is sent.
                drop(socket);
                if let Some(reason) = told {
                    let outcome = FtpOutcome::Refused { reason };
                    shared.log.add(peer, FtpOperation::Connect, "", outcome);
                }
            }
        }
    })
    .await;
    shared.life.ended(end);
    shared.closing.send_replace(Some(match end {
        ServerEnd::TimeUp => "the server's time limit was reached",
        ServerEnd::NotAllowed => "the server is not allowed any more",
        _ => "the server was stopped",
    }));
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    end_connections(&mut connections, deadline).await;
    // The uploads going on, which their connections remove as they end too.
    shared.partials.remove_all();
    shared.life.finish();
}
