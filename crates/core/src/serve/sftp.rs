//! A temporary SFTP server (#137), serving one folder to devices that
//! fetch files over SFTP (`copy sftp://user@host/image.bin flash:`), and,
//! only if the user ticks it, taking files they send.
//!
//! It listens on one address for a limited time ([`MAX_TIME_LIMIT`] at
//! most) and stops by itself then. The device side is hostile, so:
//!
//! - only the addresses of [`Peers`] are answered: a connection from any
//!   other is closed before a byte is sent, and counted;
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
//!   [`RATE_WINDOW`], [`MAX_SFTP_SESSIONS`] SFTP sessions and
//!   [`MAX_HANDLES`] open files or folders per connection; a connection
//!   idle for [`IDLE_TIMEOUT`] is closed;
//! - its log keeps the last [`MAX_LOG`] lines.

mod files;

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use russh::keys::ssh_key::private::{KeypairData, RsaKeypair};
use russh::keys::{Algorithm, Certificate, EcdsaCurve, HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, PublicKeyOffer, Response, Session};
use russh::{
    Channel, ChannelId, ChannelOpenFailure, Disconnect, MethodKind, MethodSet, Pty, SshId,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use zeroize::Zeroizing;

use super::life::{now_millis, Life};
use super::names;
use super::quota::Quota;
use super::rates::{Rate, Rates};
use super::{AllowedPeers, Peers, ServerEnd, ServerWatch};

pub use super::{
    DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD, DEFAULT_MAX_UPLOAD_FILES, DEFAULT_TIME_LIMIT,
    MAX_LOG, MAX_TIME_LIMIT, MAX_UPLOAD,
};

/// The port SSH uses.
pub const DEFAULT_PORT: u16 = 22;

/// Connections at once, from all addresses.
pub const MAX_CONNECTIONS: usize = 8;

/// Connections at once from one address.
pub const MAX_CONNECTIONS_PER_ADDRESS: usize = 4;

/// New connections one address may make in [`RATE_WINDOW`]; more are
/// closed at once.
pub const CONNECTIONS_PER_ADDRESS: u32 = 20;

/// The window [`CONNECTIONS_PER_ADDRESS`] counts in.
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

/// New connections in one second, from all addresses.
const CONNECTIONS_PER_SECOND: u32 = 50;

/// How long a connection may take to log in, from the moment it is
/// taken: its identification line, the key exchange and the login
/// together.
pub const LOGIN_WAIT: Duration = Duration::from_secs(30);

/// Connections at once that have not logged in yet, from all addresses:
/// fewer than [`MAX_CONNECTIONS`], so that those not logging in cannot
/// take the places of the devices that did.
pub const MAX_WAITING_LOGINS: usize = 4;

/// Connections at once from one address that have not logged in yet.
pub const MAX_WAITING_LOGINS_PER_ADDRESS: usize = 2;

/// Failed logins after which an address is refused until the server
/// stops.
pub const MAX_FAILED_LOGINS: u32 = 10;

/// A connection that sends nothing for this long is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Sessions (channels) open at once on one connection.
pub const MAX_SFTP_SESSIONS: usize = 2;

/// Files and folders open at once on one connection.
pub const MAX_HANDLES: usize = 16;

/// Login attempts on one connection.
const MAX_AUTH_ATTEMPTS: usize = 3;

/// Every refused login takes this long, right or wrong user name.
const AUTH_REJECTION_TIME: Duration = Duration::from_secs(1);

/// The refusals of one connection logged (a shell asked, a forward...);
/// the rest are only refused.
const MAX_REFUSALS_LOGGED: u32 = 8;

/// How long a stop waits for the connections to end before ending them.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// How long a stop waits for one connection to be told.
const DISCONNECT_WAIT: Duration = Duration::from_millis(500);

/// The one-time user name's and password's characters: lower-case letters
/// and digits that cannot be taken for one another (no `l`, `1`, `o`, `0`,
/// `i`), easy to type on a device's console and in an `sftp://` address.
const LOGIN_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const USERNAME_LENGTH: usize = 8;
/// 16 of 31 characters: about 79 bits.
const PASSWORD_LENGTH: usize = 16;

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

/// What a line of the log is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SftpOperation {
    /// A connection, refused before any login.
    Connect,
    Login,
    /// A device fetching a file.
    Fetch,
    /// A device sending one.
    Upload,
    /// A device listing a folder.
    List,
    /// Anything else refused (a shell, a forward, a removal...).
    Other,
}

/// How a line of the log ended, or that it goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum SftpOutcome {
    /// Being carried; `bytes` so far.
    #[serde(rename_all = "camelCase")]
    InProgress {
        bytes: u64,
    },
    LoggedIn,
    /// The file was closed after `bytes` were read from it.
    #[serde(rename_all = "camelCase")]
    Sent {
        bytes: u64,
    },
    /// The whole file was received and saved as `saved_as` (relative to
    /// the folder: another name than asked when that one was taken).
    #[serde(rename_all = "camelCase")]
    Received {
        bytes: u64,
        saved_as: String,
    },
    /// A folder was listed: `entries` shown, `cut` if there were more.
    #[serde(rename_all = "camelCase")]
    Listed {
        entries: usize,
        cut: bool,
    },
    /// Refused before anything was carried.
    #[serde(rename_all = "camelCase")]
    Refused {
        reason: String,
    },
    /// Started, then failed (an upload's part is removed).
    #[serde(rename_all = "camelCase")]
    Failed {
        reason: String,
        bytes: u64,
    },
}

/// A line of the server's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpLogEntry {
    pub id: u64,
    /// When, in milliseconds since 1970 (UTC).
    pub at: u64,
    /// The device's address and port.
    pub peer: SocketAddr,
    pub operation: SftpOperation,
    /// The path or user name given, control characters shown as `?`,
    /// characters that show as nothing or turn the text around left out.
    pub file: String,
    pub outcome: SftpOutcome,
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

/// The one-time login of a start.
struct Login {
    username: String,
    password: Zeroizing<String>,
    /// What a login is compared with: the user name and password hashed
    /// together, so that the comparison takes the same time whatever was
    /// typed.
    digest: [u8; 32],
}

impl Login {
    fn new() -> Result<Self, String> {
        let username = random_text(USERNAME_LENGTH)?;
        let password = Zeroizing::new(random_text(PASSWORD_LENGTH)?);
        let digest = Self::digest(&username, &password);
        Ok(Self {
            username,
            password,
            digest,
        })
    }

    /// The user name's length, then it, then the password: no two logins
    /// hash alike.
    fn digest(username: &str, password: &str) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update((username.len() as u64).to_be_bytes());
        hash.update(username.as_bytes());
        hash.update(password.as_bytes());
        hash.finalize().into()
    }

    fn matches(&self, username: &str, password: &str) -> bool {
        Self::digest(username, password).ct_eq(&self.digest).into()
    }
}

/// `length` characters of [`LOGIN_ALPHABET`], from the system's random
/// source.
fn random_text(length: usize) -> Result<String, String> {
    let mut text = String::with_capacity(length);
    let mut bytes = Zeroizing::new([0u8; 64]);
    // The largest multiple of the alphabet's size below 256: a byte above
    // it is drawn again, so every character is as likely.
    let limit = 256 - 256 % LOGIN_ALPHABET.len();
    while text.len() < length {
        getrandom::fill(&mut bytes[..]).map_err(|error| error.to_string())?;
        for byte in bytes.iter() {
            if (*byte as usize) < limit && text.len() < length {
                text.push(LOGIN_ALPHABET[*byte as usize % LOGIN_ALPHABET.len()] as char);
            }
        }
    }
    Ok(text)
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
    peers: Arc<AllowedPeers>,
    login: Login,
    host_keys: Vec<SftpHostKey>,
    pub(super) life: Arc<Life>,
    login_wait: Duration,
    /// Handed to each connection's session and SFTP sessions, which run
    /// in tasks of their own ([`Task`]); taken when the server ends.
    tasks: Mutex<Option<mpsc::Sender<()>>>,
    state: Mutex<State>,
    next_id: AtomicU64,
}

/// Held by what runs in a task russh or russh-sftp spawned (a
/// connection's [`Device`], an SFTP session's `Files`): the server's end
/// waits until every one is dropped, so that no session reads or writes
/// the folder once it says it stopped.
#[derive(Clone)]
pub(super) struct Task(#[allow(dead_code)] mpsc::Sender<()>);

#[derive(Default)]
struct State {
    log: VecDeque<SftpLogEntry>,
    /// The open connections, by number.
    connections: HashMap<u64, Connection>,
    next_connection: u64,
    per_address: HashMap<IpAddr, usize>,
    failed: HashMap<IpAddr, u32>,
    failed_logins: u64,
    not_allowed: u64,
    dropped: u64,
    /// When each kind of quiet refusal (`not allowed`, `busy`...) was last
    /// logged: the first of each [`QUIET_LOG_WINDOW`] is.
    quiet_logged: HashMap<&'static str, Instant>,
}

/// Refusals that can come fast (addresses not allowed, too many) are
/// logged once in this window; the rest are only counted.
const QUIET_LOG_WINDOW: Duration = Duration::from_secs(10);

/// An open connection: what ends it from outside.
struct Connection {
    address: IpAddr,
    /// Not logged in yet: counted against [`MAX_WAITING_LOGINS`].
    waiting: bool,
    handle: Option<russh::server::Handle>,
    /// A second handle of its socket, to close it whatever the session
    /// does.
    socket: Option<std::net::TcpStream>,
}

impl SftpServer {
    /// Starts listening. The folder must exist; the address must be one of
    /// this computer's (or `0.0.0.0`). On some systems a port below 1024
    /// (22 included) needs privileges: the error says so.
    pub async fn start(options: SftpOptions) -> Result<Self, SftpStartError> {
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
        let listener = listen(options.address).map_err(|error| SftpStartError::Listen {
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
            auth_rejection_time: AUTH_REJECTION_TIME,
            auth_rejection_time_initial: Some(Duration::ZERO),
            keys,
            max_auth_attempts: MAX_AUTH_ATTEMPTS,
            inactivity_timeout: Some(IDLE_TIMEOUT),
            nodelay: true,
            ..Default::default()
        });
        let time_limit = options.time_limit.min(MAX_TIME_LIMIT);
        let (tasks, tasks_ended) = mpsc::channel(1);
        let shared = Arc::new(Shared {
            root,
            address,
            allow_write: options.allow_write,
            max_upload: options.max_upload.min(MAX_UPLOAD),
            quota: Quota::new(options.max_total_upload, options.max_upload_files),
            partials_left,
            partials: names::Partials::default(),
            peers: AllowedPeers::new(options.peers),
            login,
            host_keys,
            life: Life::new(time_limit),
            login_wait: options.login_wait.min(LOGIN_WAIT),
            tasks: Mutex::new(Some(tasks)),
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
        });
        if !shared.partials_left.is_empty() {
            shared.log(
                address,
                SftpOperation::Other,
                &shared.partials_left.join(", "),
                SftpOutcome::Refused {
                    reason: "left from an earlier run (not deleted, never served)".into(),
                },
            );
        }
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
        let state = shared.lock();
        let mut barred: Vec<IpAddr> = state
            .failed
            .iter()
            .filter(|(_, failed)| **failed >= MAX_FAILED_LOGINS)
            .map(|(address, _)| *address)
            .collect();
        barred.sort();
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
            peers: shared.peers.list(),
            peers_follow_sessions: shared.peers.follows_sessions(),
            started_at: shared.life.started_at,
            stops_at: shared.life.stops_at,
            ended,
            connections: state.connections.len(),
            not_allowed: state.not_allowed,
            dropped: state.dropped,
            failed_logins: state.failed_logins,
            barred,
            log: state.log.iter().cloned().collect(),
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
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a line to the log; its id.
    pub(super) fn log(
        &self,
        peer: SocketAddr,
        operation: SftpOperation,
        file: &str,
        outcome: SftpOutcome,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.lock();
            if state.log.len() >= MAX_LOG {
                state.log.pop_front();
            }
            state.log.push_back(SftpLogEntry {
                id,
                at: now_millis(),
                peer,
                operation,
                file: names::printable(file),
                outcome,
            });
        }
        self.life.changed();
        id
    }

    /// Changes the outcome of the line `id`, if it is still kept.
    pub(super) fn update(&self, id: u64, outcome: SftpOutcome) {
        {
            let mut state = self.lock();
            if let Some(entry) = state.log.iter_mut().rev().find(|entry| entry.id == id) {
                entry.outcome = outcome;
            }
        }
        self.life.changed();
    }

    /// Logs a refusal that can come fast once per [`QUIET_LOG_WINDOW`];
    /// counts it with `count`.
    fn refuse_quietly(
        &self,
        peer: SocketAddr,
        kind: &'static str,
        reason: String,
        count: impl FnOnce(&mut State),
    ) {
        let due = {
            let mut state = self.lock();
            count(&mut state);
            let now = Instant::now();
            let due = state
                .quiet_logged
                .get(kind)
                .is_none_or(|last| now.duration_since(*last) >= QUIET_LOG_WINDOW);
            if due {
                state.quiet_logged.insert(kind, now);
            }
            due
        };
        if due {
            self.log(
                peer,
                SftpOperation::Connect,
                "",
                SftpOutcome::Refused {
                    reason: format!(
                        "{reason}; the next of these are only counted for {} seconds",
                        QUIET_LOG_WINDOW.as_secs()
                    ),
                },
            );
        } else {
            self.life.changed();
        }
    }

    fn barred(&self, address: IpAddr) -> bool {
        self.lock()
            .failed
            .get(&address)
            .is_some_and(|failed| *failed >= MAX_FAILED_LOGINS)
    }

    /// A place for a connection from `address`, if there is one; else why
    /// not.
    fn take_place(self: &Arc<Self>, address: IpAddr) -> Result<Place, (&'static str, String)> {
        let mut state = self.lock();
        if state.connections.len() >= MAX_CONNECTIONS
            || state.per_address.get(&address).copied().unwrap_or(0) >= MAX_CONNECTIONS_PER_ADDRESS
        {
            return Err((
                "busy",
                format!(
                    "busy: {MAX_CONNECTIONS} connections at once, {MAX_CONNECTIONS_PER_ADDRESS} from one address"
                ),
            ));
        }
        let waiting = state.connections.values().filter(|each| each.waiting);
        let (all, here) = waiting.fold((0, 0), |(all, here), each| {
            (all + 1, here + usize::from(each.address == address))
        });
        if all >= MAX_WAITING_LOGINS || here >= MAX_WAITING_LOGINS_PER_ADDRESS {
            return Err((
                "waiting",
                format!(
                    "busy: {MAX_WAITING_LOGINS} connections not logged in yet, {MAX_WAITING_LOGINS_PER_ADDRESS} from one address"
                ),
            ));
        }
        let number = state.next_connection;
        state.next_connection += 1;
        state.connections.insert(
            number,
            Connection {
                address,
                waiting: true,
                handle: None,
                socket: None,
            },
        );
        *state.per_address.entry(address).or_insert(0) += 1;
        drop(state);
        self.life.changed();
        Ok(Place {
            shared: self.clone(),
            number,
            address,
        })
    }

    /// The connection `number` logged in: its place no longer counts
    /// against [`MAX_WAITING_LOGINS`].
    fn logged_in(&self, number: u64) {
        if let Some(connection) = self.lock().connections.get_mut(&number) {
            connection.waiting = false;
        }
        self.life.changed();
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
    /// closed.
    async fn close(&self, number: u64, reason: &str) {
        let (handle, socket) = {
            let mut state = self.lock();
            match state.connections.get_mut(&number) {
                Some(connection) => (connection.handle.take(), connection.socket.take()),
                None => (None, None),
            }
        };
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(
                DISCONNECT_WAIT,
                handle.disconnect(Disconnect::ByApplication, reason.into(), "en".into()),
            )
            .await;
        }
        if let Some(socket) = socket {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Closes every connection.
    async fn close_all(&self, reason: &str) {
        let numbers: Vec<u64> = self.lock().connections.keys().copied().collect();
        for number in numbers {
            self.close(number, reason).await;
        }
    }
}

/// A connection's place among [`MAX_CONNECTIONS`], given back when
/// dropped.
struct Place {
    shared: Arc<Shared>,
    number: u64,
    address: IpAddr,
}

impl Drop for Place {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.connections.remove(&self.number);
            if let Some(count) = state.per_address.get_mut(&self.address) {
                *count -= 1;
                if *count == 0 {
                    state.per_address.remove(&self.address);
                }
            }
        }
        self.shared.life.changed();
    }
}

/// The server's port: on Windows bound exclusively.
fn listen(address: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = super::bind_exclusive(address, socket2::Type::STREAM)?;
    socket.listen(128)?;
    TcpListener::from_std(socket.into())
}

/// The server's loop: takes connections until the time limit or a stop,
/// then closes every connection and the port.
///
/// How a stop ends everything: each connection is a task of the
/// `connections` set, but russh runs its session in a task it spawns
/// (`run_stream`), and russh-sftp each SFTP session in another
/// (`russh_sftp::server::run`); neither is aborted by aborting ours. What
/// ends them is the connection's socket: `close` tells the device, then
/// shuts the socket down through the second handle every connection keeps
/// (one that cannot get it is never served), so the session reads its
/// end, and its SFTP sessions their channels' end, and they return. Their
/// handlers hold a [`Task`] each: the server waits (at most [`STOP_WAIT`]
/// in all) until none is left before it removes the uploads going on and
/// says it stopped.
async fn serve(
    listener: TcpListener,
    shared: Arc<Shared>,
    config: Arc<russh::server::Config>,
    mut tasks_ended: mpsc::Receiver<()>,
) {
    let mut clock = shared.life.clock(shared.peers.clone());
    let mut connections = JoinSet::new();
    let mut rates = Rates::new(CONNECTIONS_PER_ADDRESS, RATE_WINDOW, CONNECTIONS_PER_SECOND);
    let mut errors_in_a_row = 0u32;
    let end = loop {
        tokio::select! {
            end = clock.next_end() => break end,
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((socket, peer)) => {
                    errors_in_a_row = 0;
                    admit(&shared, &config, &mut connections, &mut rates, socket, peer);
                }
                // A connection that went before it was taken: about a
                // device, not the server's port.
                Err(error) if about_a_connection(&error) => {}
                Err(_) => {
                    errors_in_a_row += 1;
                    if errors_in_a_row > 100 {
                        break ServerEnd::Failed;
                    }
                    if errors_in_a_row > 10 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
        }
    };
    drop(listener);
    shared.life.ended(end);
    shared
        .close_all(match end {
            ServerEnd::TimeUp => "the server's time limit was reached",
            _ => "the server was stopped",
        })
        .await;
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    let ended = tokio::time::timeout_at(deadline, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if ended.is_err() {
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }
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

fn about_a_connection(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::ConnectionRefused
    )
}

/// A connection the port took: closed at once unless its address is
/// allowed, not barred, not too fast and there is room; else served.
fn admit(
    shared: &Arc<Shared>,
    config: &Arc<russh::server::Config>,
    connections: &mut JoinSet<()>,
    rates: &mut Rates,
    socket: TcpStream,
    peer: SocketAddr,
) {
    let address = super::canonical(peer.ip());
    if !shared.peers.allows(address) {
        // Closed before a byte is sent: the server does not show itself.
        drop(socket);
        shared.refuse_quietly(
            peer,
            "not allowed",
            "address not allowed (closed unanswered)".into(),
            |state| state.not_allowed += 1,
        );
        return;
    }
    if shared.barred(address) {
        drop(socket);
        shared.refuse_quietly(
            peer,
            "barred",
            format!("this address failed to log in {MAX_FAILED_LOGINS} times: refused until the server stops"),
            |state| state.dropped += 1,
        );
        return;
    }
    if let Rate::Drop { .. } = rates.count(address) {
        drop(socket);
        shared.refuse_quietly(
            peer,
            "too fast",
            format!(
                "more than {CONNECTIONS_PER_ADDRESS} connections from this address in {} seconds",
                RATE_WINDOW.as_secs()
            ),
            |state| state.dropped += 1,
        );
        return;
    }
    let place = match shared.take_place(address) {
        Ok(place) => place,
        Err((kind, reason)) => {
            drop(socket);
            shared.refuse_quietly(peer, kind, reason, |state| state.dropped += 1);
            return;
        }
    };
    connections.spawn(connection(
        shared.clone(),
        config.clone(),
        socket,
        peer,
        place,
    ));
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
            shared.log(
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
    if let Some(connection) = shared.lock().connections.get_mut(&place.number) {
        connection.socket = Some(severer);
    }
    let task = shared.task();
    let Some(task) = task.filter(|_| !shared.life.ending()) else {
        shared.close(place.number, "the server was stopped").await;
        return;
    };
    let logged_in = Arc::new(AtomicBool::new(false));
    let device = Device {
        shared: shared.clone(),
        number: place.number,
        task,
        peer,
        logged_in: logged_in.clone(),
        channels: HashMap::new(),
        open: std::collections::HashSet::new(),
        limits: Arc::new(files::Limits::default()),
        refusals_logged: 0,
    };
    let no_login = || {
        shared.log(
            peer,
            SftpOperation::Login,
            "",
            SftpOutcome::Refused {
                reason: format!("no login within {} seconds", shared.login_wait.as_secs()),
            },
        )
    };
    let started =
        tokio::time::timeout_at(deadline, russh::server::run_stream(config, socket, device)).await;
    let mut session = match started {
        Ok(Ok(session)) => session,
        Ok(Err(_)) => {
            shared.close(place.number, "").await;
            return;
        }
        // Not even its identification line in time.
        Err(_) => {
            no_login();
            shared.close(place.number, "").await;
            return;
        }
    };
    if let Some(connection) = shared.lock().connections.get_mut(&place.number) {
        connection.handle = Some(session.handle());
    }
    tokio::select! {
        _ = &mut session => return,
        _ = tokio::time::sleep_until(deadline) => {}
    }
    if !logged_in.load(Ordering::Acquire) {
        no_login();
        shared.close(place.number, "no login in time").await;
    }
    let _ = (&mut session).await;
}

/// A login refused: a password may still be tried (russh would otherwise
/// take the method off the list after one refusal), up to the attempts of
/// the connection.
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
    /// Channels opened and not yet SFTP sessions.
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// Channels open now (SFTP sessions and the others).
    open: std::collections::HashSet<ChannelId>,
    limits: Arc<files::Limits>,
    refusals_logged: u32,
}

impl Device {
    /// Logs what was refused, the first [`MAX_REFUSALS_LOGGED`] times.
    fn refused(&mut self, what: &str, reason: &str) {
        if self.refusals_logged >= MAX_REFUSALS_LOGGED {
            return;
        }
        self.refusals_logged += 1;
        self.shared.log(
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
        self.channels.remove(&channel);
        if self.open.remove(&channel) {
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
        let address = super::canonical(self.peer.ip());
        let barred = self.shared.barred(address);
        if !barred && self.shared.login.matches(user, password) {
            self.logged_in.store(true, Ordering::Release);
            self.shared.logged_in(self.number);
            self.shared
                .log(self.peer, SftpOperation::Login, user, SftpOutcome::LoggedIn);
            return Ok(Auth::Accept);
        }
        let failed = {
            let mut state = self.shared.lock();
            state.failed_logins += 1;
            let failed = state.failed.entry(address).or_insert(0);
            *failed = failed.saturating_add(1);
            *failed
        };
        let reason = if barred {
            "this address is refused until the server stops".to_string()
        } else if failed >= MAX_FAILED_LOGINS {
            format!(
                "wrong user name or password, {failed} times from this address: refused until the server stops"
            )
        } else {
            "wrong user name or password".to_string()
        };
        if failed <= MAX_FAILED_LOGINS {
            self.shared.log(
                self.peer,
                SftpOperation::Login,
                user,
                SftpOutcome::Refused { reason },
            );
        }
        Ok(password_only())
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
        if !self.logged_in.load(Ordering::Acquire) || self.open.len() >= MAX_SFTP_SESSIONS {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        self.open.insert(channel.id());
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&channel);
        self.open.remove(&channel);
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
            self.task.clone(),
        );
        russh_sftp::server::run(opened.into_stream(), files).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_random_easy_to_type_and_compared_whole() {
        let login = Login::new().unwrap();
        assert_eq!(login.username.len(), USERNAME_LENGTH);
        assert_eq!(login.password.len(), PASSWORD_LENGTH);
        assert!(login
            .password
            .bytes()
            .chain(login.username.bytes())
            .all(|byte| LOGIN_ALPHABET.contains(&byte)));
        assert_ne!(Login::new().unwrap().password, login.password);

        assert!(login.matches(&login.username, &login.password));
        assert!(!login.matches(&login.username, ""));
        assert!(!login.matches(&login.username, &login.password[1..]));
        assert!(!login.matches("", &login.password));
        // The user name's end moved into the password is another login.
        let (head, tail) = login.username.split_at(4);
        assert!(!login.matches(head, &format!("{tail}{}", login.password.as_str())));
    }
}
