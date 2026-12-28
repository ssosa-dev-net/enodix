//! A temporary TFTP server (#137): RFC 1350, with the block size, transfer
//! size and timeout options (RFC 2347, 2348, 2349), serving one folder to
//! devices that can only fetch files over TFTP (an image, a config), and,
//! only if the user ticks it, taking files they send (`copy run tftp:`).
//!
//! It listens on one address for a limited time ([`MAX_TIME_LIMIT`] at
//! most) and stops by itself then. The device side is hostile, so:
//!
//! - only the addresses of [`Peers`] are answered; others get no reply at
//!   all, and are logged;
//! - a requested name is a path inside the folder or is refused
//!   (`names`): no `..`, absolute path, drive, UNC path, link or junction,
//!   or name Windows keeps for a device;
//! - an upload never replaces a file (`name (2)`), is capped at
//!   [`TftpOptions::max_upload`] bytes, and is removed if it does not
//!   complete;
//! - at most [`MAX_TRANSFERS`] transfers at once, [`MAX_TRANSFERS_PER_ADDRESS`]
//!   from one address, [`REQUESTS_PER_ADDRESS`] requests per address and
//!   [`REQUESTS_PER_SECOND`] in all; more are dropped unanswered;
//! - memory is bounded: one block per transfer, at most [`MAX_BLKSIZE`]
//!   bytes, and the last [`MAX_LOG`] lines of the log.
//!
//! Every request is logged with its address, file and result.
//!
//! Text mode (`netascii`) is served as it is on disk, as many servers do:
//! no line ends are changed. `mail` is refused.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::{oneshot, watch, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use super::life::{now_millis, Life};
use super::names::{self, blocking, read_up_to, NameRefusal};
use super::quota::Quota;
use super::rates::{Rate, Rates};
use super::{AllowedPeers, Peers, ServerEnd, ServerWatch};
use crate::policy::{self, Forbidden, TemporaryServers};

#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;

pub use super::{
    CLOCK_JUMP, DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD, DEFAULT_MAX_UPLOAD_FILES,
    DEFAULT_TIME_LIMIT, FREE_SPACE_MARGIN, MAX_LOG, MAX_PARTIALS_LISTED, MAX_TIME_LIMIT,
    MAX_UPLOAD,
};

/// Why a TFTP server stopped.
pub type TftpEnd = ServerEnd;

/// The port TFTP uses.
pub const DEFAULT_PORT: u16 = 69;

/// Transfers at once, from all addresses.
pub const MAX_TRANSFERS: usize = 16;

/// Transfers at once from one address.
pub const MAX_TRANSFERS_PER_ADDRESS: usize = 4;

/// Requests one address may make in [`RATE_WINDOW`]; more are dropped.
pub const REQUESTS_PER_ADDRESS: u32 = 30;

/// The window [`REQUESTS_PER_ADDRESS`] counts in.
pub const RATE_WINDOW: Duration = Duration::from_secs(10);

/// Requests in one second, from all addresses; more are dropped.
pub const REQUESTS_PER_SECOND: u32 = 100;

/// The block size used when a request asks for none (RFC 1350).
pub const DEFAULT_BLKSIZE: usize = 512;

/// The largest block size answered: a request for more gets this
/// (RFC 2348 lets the server answer less).
pub const MAX_BLKSIZE: usize = 8192;

/// The smallest block size RFC 2348 allows.
const MIN_BLKSIZE: usize = 8;

/// The largest block size RFC 2348 allows asking for.
const RFC_MAX_BLKSIZE: usize = 65464;

/// How long a transfer waits for an answer before sending again, unless
/// the request's `timeout` option says otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);

/// The largest `timeout` option taken, in seconds; a larger one is
/// ignored (not acknowledged), so the default applies.
pub const MAX_TIMEOUT_SECONDS: u64 = 10;

/// The longest one transfer may take: a device that answers just before
/// each timeout cannot hold its slot for longer. A device that stops
/// answering is given up after `timeout` times `RETRIES + 1` (a minute
/// at most).
pub const MAX_TRANSFER_TIME: Duration = Duration::from_secs(60 * 60);

/// Before the device has answered anything, a transfer waits at most this
/// for its answer, whatever the request's `timeout`: a request with a
/// forged address, which nobody answers, holds its place no longer (#352).
pub const FIRST_ANSWER_WAIT: Duration = Duration::from_secs(3);

/// The wait before sending again while no answer came yet.
const FIRST_ANSWER_RETRY: Duration = Duration::from_secs(1);

/// How long a newer request from an address waits for the unanswered
/// transfer it replaces to end.
const REPLACED_WAIT: Duration = Duration::from_millis(500);

/// How long a transfer may go unanswered before a request that finds every
/// place taken may have its place.
const SILENT_AFTER: Duration = Duration::from_millis(500);

/// Why a transfer a newer request replaced ended.
const REPLACED: &str =
    "a newer request from the same address replaced it before the device answered";

/// How many times a packet is sent again before the transfer is given up.
pub const RETRIES: u32 = 5;

/// The longest request taken (a name of [`names::MAX_NAME`] bytes and
/// options fit well inside).
const MAX_REQUEST: usize = 1024;

const RRQ: u16 = 1;
const WRQ: u16 = 2;
const DATA: u16 = 3;
const ACK: u16 = 4;
const ERROR: u16 = 5;
const OACK: u16 = 6;

/// TFTP's error codes (RFC 1350, 2347).
const ERR_UNDEFINED: u16 = 0;
const ERR_NOT_FOUND: u16 = 1;
const ERR_ACCESS: u16 = 2;
const ERR_DISK_FULL: u16 = 3;
const ERR_ILLEGAL: u16 = 4;
const ERR_EXISTS: u16 = 6;
const ERR_OPTIONS: u16 = 8;

/// What to serve, where, and to whom.
#[derive(Clone)]
pub struct TftpOptions {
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
}

impl TftpOptions {
    /// Serving `folder` on `address`, read only, for
    /// [`DEFAULT_TIME_LIMIT`], to the open sessions' devices of `peers`.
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
        }
    }
}

/// Why a server could not start.
#[derive(Debug, thiserror::Error)]
pub enum TftpStartError {
    #[error("the folder cannot be served: {0}")]
    Folder(String),
    #[error("{address} cannot be listened on: {reason}")]
    Listen { address: SocketAddr, reason: String },
    #[error(transparent)]
    NotAllowed(#[from] Forbidden),
}

/// What a request asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TftpOperation {
    /// A device fetching a file.
    Read,
    /// A device sending one.
    Write,
    /// A packet that is no request.
    Other,
}

/// How a request ended, or that it goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum TftpOutcome {
    /// Being carried; `bytes` so far.
    #[serde(rename_all = "camelCase")]
    InProgress { bytes: u64 },
    /// The whole file was sent.
    #[serde(rename_all = "camelCase")]
    Sent { bytes: u64 },
    /// The whole file was received and saved as `saved_as` (relative to
    /// the folder: another name than asked when that one was taken).
    #[serde(rename_all = "camelCase")]
    Received { bytes: u64, saved_as: String },
    /// Refused before anything was carried.
    #[serde(rename_all = "camelCase")]
    Refused { reason: String },
    /// Started, then failed (an upload's part is removed).
    #[serde(rename_all = "camelCase")]
    Failed { reason: String, bytes: u64 },
}

/// A line of the server's log: one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TftpLogEntry {
    pub id: u64,
    /// When the request came, in milliseconds since 1970 (UTC).
    pub at: u64,
    /// Its address and port.
    pub peer: SocketAddr,
    pub operation: TftpOperation,
    /// The name asked for, control characters shown as `?`, characters
    /// that show as nothing or turn the text around left out.
    pub file: String,
    pub outcome: TftpOutcome,
}

/// A server's state, for the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TftpStatus {
    /// Where it listens (or listened).
    pub address: SocketAddr,
    pub folder: PathBuf,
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
    pub ended: Option<TftpEnd>,
    /// Transfers going on.
    pub transfers: usize,
    /// Requests dropped unanswered for coming too fast.
    pub dropped: u64,
    /// Requests from addresses not allowed (none answered; the first of
    /// each [`RATE_WINDOW`] is logged).
    pub not_allowed: u64,
    /// The latest requests, oldest first ([`MAX_LOG`] at most).
    pub log: Vec<TftpLogEntry>,
}

/// A TFTP server that listens until its time limit, [`TftpServer::stop`]
/// or its drop.
pub struct TftpServer {
    shared: Arc<Shared>,
}

struct Shared {
    root: PathBuf,
    address: SocketAddr,
    allow_write: bool,
    max_upload: u64,
    /// What the uploads together may add up to.
    quota: Arc<Quota>,
    partials_left: Vec<String>,
    /// The partial uploads being written now.
    partials: names::Partials,
    peers: Arc<AllowedPeers>,
    life: Arc<Life>,
    state: Mutex<State>,
    next_id: AtomicU64,
}

#[derive(Default)]
struct State {
    log: VecDeque<TftpLogEntry>,
    transfers: usize,
    per_address: HashMap<IpAddr, usize>,
    /// Each address's transfer the device has not answered yet: one at
    /// most (#352).
    unanswered: HashMap<IpAddr, Unanswered>,
    dropped: u64,
    not_allowed: u64,
    /// When a request from an address not allowed was last logged.
    not_allowed_logged: Option<Instant>,
}

impl TftpServer {
    /// Starts listening. The folder must exist; the address must be one of
    /// this computer's (or `0.0.0.0`). On some systems a port below 1024
    /// (69 included) needs privileges: the error says so.
    pub async fn start(options: TftpOptions) -> Result<Self, TftpStartError> {
        let allowed = policy::in_force().temporary_servers()?;
        let root = super::served_folder(&options.folder).map_err(TftpStartError::Folder)?;
        let socket = bind(options.address, &allowed).map_err(|error| TftpStartError::Listen {
            address: options.address,
            reason: super::listen_reason(&error, options.address.port(), "another TFTP server?"),
        })?;
        let partials_left = super::partials_left(&root).await;
        let address = socket
            .local_addr()
            .map_err(|error| TftpStartError::Listen {
                address: options.address,
                reason: error.to_string(),
            })?;
        let time_limit = options.time_limit.min(MAX_TIME_LIMIT);
        let peers = AllowedPeers::new(options.peers);
        let shared = Arc::new(Shared {
            root,
            address,
            allow_write: options.allow_write,
            max_upload: options.max_upload.min(MAX_UPLOAD),
            quota: Quota::new(options.max_total_upload, options.max_upload_files),
            partials_left,
            partials: names::Partials::default(),
            peers,
            life: Life::new(time_limit),
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
        });
        tokio::spawn(serve(socket, shared.clone()));
        if !shared.partials_left.is_empty() {
            shared.log(
                address,
                TftpOperation::Other,
                &shared.partials_left.join(", "),
                TftpOutcome::Refused {
                    reason: "left from an earlier run (not deleted, never served)".into(),
                },
            );
        }
        Ok(Self { shared })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.shared.address
    }

    /// Its state and log now.
    pub fn status(&self) -> TftpStatus {
        let shared = &self.shared;
        let used = shared.quota.used();
        let ended = shared.life.end();
        let state = shared.lock();
        TftpStatus {
            address: shared.address,
            folder: shared.root.clone(),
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
            transfers: state.transfers,
            dropped: state.dropped,
            not_allowed: state.not_allowed,
            log: state.log.iter().cloned().collect(),
        }
    }

    /// Changes whenever its status does (a request, a transfer's progress,
    /// the end).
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

    /// Stops it: the transfers going on end (the devices are told), and
    /// once this returns the port is closed.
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

impl Drop for TftpServer {
    fn drop(&mut self) {
        self.shared.life.ask_stop(ServerEnd::Stopped);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.life.changed();
    }

    /// Adds a line to the log; its id.
    fn log(
        &self,
        peer: SocketAddr,
        operation: TftpOperation,
        file: &str,
        outcome: TftpOutcome,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.lock();
            if state.log.len() >= MAX_LOG {
                state.log.pop_front();
            }
            state.log.push_back(TftpLogEntry {
                id,
                at: now_millis(),
                peer,
                operation,
                file: names::printable(file),
                outcome,
            });
        }
        self.changed();
        id
    }

    /// Changes the outcome of the line `id`, if it is still kept.
    fn update(&self, id: u64, outcome: TftpOutcome) {
        {
            let mut state = self.lock();
            if let Some(entry) = state.log.iter_mut().rev().find(|entry| entry.id == id) {
                entry.outcome = outcome;
            }
        }
        self.changed();
    }
}

/// A transfer the device has not answered yet.
struct Unanswered {
    /// Its log line.
    id: u64,
    /// The device's port it answers.
    port: u16,
    since: Instant,
    replace: Arc<Replace>,
    /// Resolves once it has ended and given back its places.
    ended: oneshot::Receiver<()>,
}

/// Between a transfer not answered yet and a newer request from its
/// address.
#[derive(Default)]
struct Replace {
    /// It has sent its first packet and waits for the device.
    waiting: std::sync::atomic::AtomicBool,
    /// A newer request replaces it.
    replaced: std::sync::atomic::AtomicBool,
    notify: Notify,
}

impl Replace {
    fn replace(&self) {
        self.replaced.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    fn replaced(&self) -> bool {
        self.replaced.load(Ordering::Acquire)
    }
}

/// A transfer's entry in [`State::unanswered`], removed as the device
/// first answers or the transfer ends.
struct Pending {
    shared: Arc<Shared>,
    address: IpAddr,
    id: u64,
    replace: Arc<Replace>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        if state
            .unanswered
            .get(&self.address)
            .is_some_and(|pending| pending.id == self.id)
        {
            state.unanswered.remove(&self.address);
        }
    }
}

/// The server's loop: takes requests until the time limit or a stop, then
/// ends every transfer and closes the port.
async fn serve(socket: UdpSocket, shared: Arc<Shared>) {
    let slots = Arc::new(Semaphore::new(MAX_TRANSFERS));
    let mut transfers = JoinSet::new();
    let mut rates = Rates::new(REQUESTS_PER_ADDRESS, RATE_WINDOW, REQUESTS_PER_SECOND);
    // Room for any datagram, so that one too long is read whole and
    // refused rather than failing the receive (as Windows does).
    let mut buffer = vec![0u8; 65_536];
    // The time limit, by the monotonic and the wall clock (which goes on
    // while the computer sleeps on some systems, #352), the stop, and the
    // open sessions' addresses, which the windows are told of.
    let mut clock = shared.life.clock(shared.peers.clone());
    let stop = shared.life.stop_asked();
    let mut errors_in_a_row = 0u32;
    let end = loop {
        tokio::select! {
            end = clock.next_end() => break end,
            Some(_) = transfers.join_next(), if !transfers.is_empty() => {}
            received = socket.recv_from(&mut buffer) => {
                match received {
                    Ok((length, peer)) => {
                        errors_in_a_row = 0;
                        take_request(
                            &socket, &shared, &slots, &mut transfers, &mut rates,
                            &buffer[..length], peer, &stop,
                        ).await;
                    }
                    // A reply's port that was closed, or a host that
                    // cannot be reached (ICMP, which Windows reports on
                    // the next receive): about a device, never the
                    // server's own socket failing (#352).
                    Err(error) if reported_by_icmp(&error) => {}
                    Err(_) => {
                        // A packet too large, or another failure: nothing
                        // to do but go on, a little later if it keeps
                        // happening.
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
        }
    };
    drop(socket);
    // The transfers see the end (`Link::server_ended`), tell their
    // devices and end.
    shared.life.ended(end);
    while transfers.join_next().await.is_some() {}
    shared.life.finish();
}

/// Whether a receive failed for an ICMP message about a packet sent (a
/// port closed, a host or network unreachable): about a device, not the
/// server's socket (#352).
fn reported_by_icmp(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
    )
}

/// A request read from the server's port.
#[allow(clippy::too_many_arguments)]
async fn take_request(
    socket: &UdpSocket,
    shared: &Arc<Shared>,
    slots: &Arc<Semaphore>,
    transfers: &mut JoinSet<()>,
    rates: &mut Rates,
    packet: &[u8],
    peer: SocketAddr,
    stop: &watch::Receiver<Option<ServerEnd>>,
) {
    let address = super::canonical(peer.ip());
    if !shared.peers.allows(address) {
        // No reply: the server does not show itself to them. Counted
        // apart from the rates, so that forged addresses use none of the
        // allowed ones' budget, and logged once per window, so that they
        // cannot fill the log.
        let log = {
            let mut state = shared.lock();
            state.not_allowed += 1;
            let now = Instant::now();
            let due = state
                .not_allowed_logged
                .is_none_or(|last| now.duration_since(last) >= RATE_WINDOW);
            if due {
                state.not_allowed_logged = Some(now);
            }
            due
        };
        if log {
            let (operation, file) = match parse_request(packet) {
                Ok(request) => (request.operation, request.file),
                Err(_) => (TftpOperation::Other, String::new()),
            };
            shared.log(
                peer,
                operation,
                &file,
                TftpOutcome::Refused {
                    reason: format!(
                        "address not allowed (no reply sent); the next from addresses not allowed are only counted for {} seconds",
                        RATE_WINDOW.as_secs()
                    ),
                },
            );
        } else {
            shared.changed();
        }
        return;
    }
    match rates.count(address) {
        Rate::Take => {}
        Rate::Drop { first } => {
            shared.lock().dropped += 1;
            if first {
                shared.log(
                    peer,
                    TftpOperation::Other,
                    "",
                    TftpOutcome::Refused {
                        reason: format!(
                            "too many requests from this address: the next are ignored for up to {} seconds",
                            RATE_WINDOW.as_secs()
                        ),
                    },
                );
            } else {
                shared.changed();
            }
            return;
        }
    }
    let request = parse_request(packet);
    let (operation, file) = match &request {
        Ok(request) => (request.operation, request.file.as_str()),
        Err(_) => (TftpOperation::Other, ""),
    };
    let request = match request {
        Ok(request) => request,
        Err(reason) => {
            shared.log(
                peer,
                operation,
                file,
                TftpOutcome::Refused {
                    reason: reason.into(),
                },
            );
            let _ = socket
                .send_to(&error_packet(ERR_ILLEGAL, reason), peer)
                .await;
            return;
        }
    };
    let refuse = |code: u16, reason: String| {
        let id = shared.log(
            peer,
            request.operation,
            &request.file,
            TftpOutcome::Refused {
                reason: reason.clone(),
            },
        );
        (id, error_packet(code, &reason))
    };
    if request.operation == TftpOperation::Write && !shared.allow_write {
        let (_, packet) = refuse(ERR_ACCESS, "this server takes no uploads".into());
        let _ = socket.send_to(&packet, peer).await;
        return;
    }
    // One unanswered transfer per address (#352): a request again from
    // the port a transfer waits on is the device asking again, which the
    // transfer answers; any other request replaces it (a device that gave
    // up and asked again, or a forged request the device never answers),
    // so forged requests never keep the device out.
    let replaced = {
        let mut state = shared.lock();
        match state.unanswered.get(&address) {
            Some(pending)
                if pending.port == peer.port()
                    && pending.replace.waiting.load(Ordering::Acquire) =>
            {
                return
            }
            Some(_) => state.unanswered.remove(&address),
            None => None,
        }
    };
    if let Some(replaced) = replaced {
        replaced.replace.replace();
        let _ = tokio::time::timeout(REPLACED_WAIT, replaced.ended).await;
    }
    let per_address_full = || {
        shared
            .lock()
            .per_address
            .get(&address)
            .is_some_and(|count| *count >= MAX_TRANSFERS_PER_ADDRESS)
    };
    // A device that fetches files back to back sends its last
    // acknowledgement and then its next request: both may be waiting at
    // once, and the request read first. Before it is refused busy, the
    // transfers already woken take their last acknowledgements and end.
    let mut permit = None;
    for attempt in 0..4 {
        if attempt > 0 {
            tokio::task::yield_now().await;
        }
        if !per_address_full() {
            permit = slots.clone().try_acquire_owned().ok();
            if permit.is_some() {
                break;
            }
        }
    }
    // Every place taken: the oldest transfer whose device has had time to
    // answer and did not makes room.
    if permit.is_none() && !per_address_full() {
        let silent = {
            let mut state = shared.lock();
            let oldest = state
                .unanswered
                .iter()
                .filter(|(_, pending)| pending.since.elapsed() >= SILENT_AFTER)
                .min_by_key(|(_, pending)| pending.id)
                .map(|(address, _)| *address);
            oldest.and_then(|address| state.unanswered.remove(&address))
        };
        if let Some(silent) = silent {
            silent.replace.replace();
            let _ = tokio::time::timeout(REPLACED_WAIT, silent.ended).await;
            permit = slots.clone().try_acquire_owned().ok();
        }
    }
    let Some(permit) = permit else {
        let (_, packet) = refuse(
            ERR_UNDEFINED,
            "busy: too many transfers at once, try again later".into(),
        );
        let _ = socket.send_to(&packet, peer).await;
        return;
    };
    {
        let mut state = shared.lock();
        state.transfers += 1;
        *state.per_address.entry(address).or_insert(0) += 1;
    }
    let id = shared.log(
        peer,
        request.operation,
        &request.file,
        TftpOutcome::InProgress { bytes: 0 },
    );
    let replace = Arc::new(Replace::default());
    let (ended_tx, ended_rx) = oneshot::channel();
    shared.lock().unanswered.insert(
        address,
        Unanswered {
            id,
            port: peer.port(),
            since: Instant::now(),
            replace: replace.clone(),
            ended: ended_rx,
        },
    );
    let pending = Pending {
        shared: shared.clone(),
        address,
        id,
        replace,
    };
    let shared = shared.clone();
    let stop = stop.clone();
    let local = SocketAddr::new(shared.address.ip(), 0);
    let slot = AddressSlot {
        shared: shared.clone(),
        address,
        _permit: permit,
    };
    transfers.spawn(async move {
        let outcome = transfer(&shared, local, peer, &request, id, stop, slot, pending).await;
        shared.update(id, outcome);
        shared.lock().transfers -= 1;
        shared.changed();
        // A request that replaces this one goes on now.
        drop(ended_tx);
    });
}

/// A transfer's place in [`MAX_TRANSFERS_PER_ADDRESS`] and
/// [`MAX_TRANSFERS`], given back when dropped: as the transfer ends, or as soon as the device is done with it
/// (an upload's last acknowledgement sent, see [`receive_file`]).
struct AddressSlot {
    shared: Arc<Shared>,
    address: IpAddr,
    _permit: OwnedSemaphorePermit,
}

impl Drop for AddressSlot {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        if let Some(count) = state.per_address.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                state.per_address.remove(&self.address);
            }
        }
    }
}

/// A read or write request, its options parsed.
#[derive(Debug)]
struct Request {
    operation: TftpOperation,
    file: String,
    blksize: Option<usize>,
    timeout: Option<u64>,
    tsize: Option<u64>,
}

/// Reads a request; why it is refused otherwise.
fn parse_request(packet: &[u8]) -> Result<Request, &'static str> {
    if packet.len() > MAX_REQUEST {
        return Err("request too long");
    }
    if packet.len() < 4 {
        return Err("not a TFTP request");
    }
    let operation = match u16::from_be_bytes([packet[0], packet[1]]) {
        RRQ => TftpOperation::Read,
        WRQ => TftpOperation::Write,
        _ => return Err("not a read or write request"),
    };
    let mut fields = packet[2..].split(|byte| *byte == 0);
    let file = fields.next().ok_or("no file name")?;
    let file = std::str::from_utf8(file).map_err(|_| "a file name that is not UTF-8")?;
    let mode = fields.next().ok_or("no transfer mode")?;
    let mode = std::str::from_utf8(mode)
        .map_err(|_| "unknown transfer mode")?
        .to_ascii_lowercase();
    if mode != "octet" && mode != "netascii" {
        return Err("unsupported transfer mode (octet and netascii only)");
    }
    if !packet.ends_with(&[0]) {
        return Err("a request not ended by a zero byte");
    }
    let mut request = Request {
        operation,
        file: file.to_string(),
        blksize: None,
        timeout: None,
        tsize: None,
    };
    let mut seen = Vec::new();
    while let Some(name) = fields.next() {
        if name.is_empty() {
            break;
        }
        let Some(value) = fields.next() else {
            return Err("an option without a value");
        };
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        let Some(value) = std::str::from_utf8(value)
            .ok()
            .filter(|value| !value.is_empty() && value.len() <= 20)
            .and_then(|value| value.parse::<u64>().ok())
        else {
            continue;
        };
        match name.as_str() {
            "blksize" => {
                if (MIN_BLKSIZE as u64..=RFC_MAX_BLKSIZE as u64).contains(&value) {
                    request.blksize = Some((value as usize).min(MAX_BLKSIZE));
                }
            }
            "timeout" => {
                if (1..=MAX_TIMEOUT_SECONDS).contains(&value) {
                    request.timeout = Some(value);
                }
            }
            "tsize" => request.tsize = Some(value),
            _ => {}
        }
    }
    Ok(request)
}

/// Carries one transfer on a port of its own; how it ended.
#[allow(clippy::too_many_arguments)]
async fn transfer(
    shared: &Arc<Shared>,
    local: SocketAddr,
    peer: SocketAddr,
    request: &Request,
    id: u64,
    stop: watch::Receiver<Option<ServerEnd>>,
    slot: AddressSlot,
    pending: Pending,
) -> TftpOutcome {
    let socket = match UdpSocket::bind(local).await {
        Ok(socket) => socket,
        Err(error) => {
            return TftpOutcome::Failed {
                reason: format!("no port for the transfer: {error}"),
                bytes: 0,
            }
        }
    };
    // Connected: packets from any other address or port are not seen.
    if let Err(error) = socket.connect(peer).await {
        return TftpOutcome::Failed {
            reason: format!("the device cannot be reached: {error}"),
            bytes: 0,
        };
    }
    let mut link = Link {
        socket,
        timeout: request
            .timeout
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_TIMEOUT),
        stop,
        ended: shared.clone(),
        deadline: Instant::now() + MAX_TRANSFER_TIME,
        slot: Some(slot),
        first_answer_by: Some(Instant::now() + FIRST_ANSWER_WAIT),
        pending: Some(pending),
    };
    match request.operation {
        TftpOperation::Read => send_file(shared, &mut link, request, id).await,
        TftpOperation::Write => receive_file(shared, &mut link, request, id).await,
        TftpOperation::Other => TftpOutcome::Refused {
            reason: "not a request".into(),
        },
    }
}

/// Where a transfer's packets go and come from: its own port.
trait Packets: Send + Sync {
    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<usize>> + Send;
    fn recv(&self, buffer: &mut [u8]) -> impl Future<Output = io::Result<usize>> + Send;
}

impl Packets for UdpSocket {
    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<usize>> + Send {
        self.send(packet)
    }

    fn recv(&self, buffer: &mut [u8]) -> impl Future<Output = io::Result<usize>> + Send {
        self.recv(buffer)
    }
}

/// A transfer's port, and what ends it from outside.
struct Link<P> {
    socket: P,
    timeout: Duration,
    stop: watch::Receiver<Option<ServerEnd>>,
    /// The server, whose end ends the transfer too (its time limit).
    ended: Arc<Shared>,
    /// [`MAX_TRANSFER_TIME`] after it started.
    deadline: Instant,
    /// Its place among its address's transfers, while the device has one.
    slot: Option<AddressSlot>,
    /// Until the device first answers: when it is given up (#352).
    first_answer_by: Option<Instant>,
    /// Until the device first answers: its entry among the unanswered.
    pending: Option<Pending>,
}

/// What came back while waiting.
enum Heard {
    Packet(Vec<u8>),
    TimedOut,
    /// The server stopped.
    Stopped,
    /// A newer request from the device's address replaced it before the
    /// device answered.
    Replaced,
    /// The device's port is closed, or another failure of the socket.
    Gone(String),
}

impl<P: Packets> Link<P> {
    fn server_ended(&self) -> bool {
        self.stop.borrow().is_some() || self.ended.life.ending()
    }

    async fn send(&self, packet: &[u8]) -> Result<(), String> {
        self.socket
            .send(packet)
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Waits up to `wait` for a packet.
    async fn hear(&mut self, wait: Duration, buffer: &mut [u8]) -> Heard {
        if self.server_ended() {
            return Heard::Stopped;
        }
        // Listening from the start. The first tick of a plain interval is
        // not immediate: the timer rounds it up to its next millisecond.
        // Awaiting it left the transfer deaf meanwhile, so a device's last
        // acknowledgement waited unread while its next request was taken,
        // and a device fetching files back to back was refused busy by
        // transfers already over (on Linux, where loopback is that fast).
        let period = Duration::from_millis(200);
        let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        let until = tokio::time::Instant::now() + wait;
        let replace = self.pending.as_ref().map(|pending| pending.replace.clone());
        let replaced = async {
            match &replace {
                Some(replace) => replace.notify.notified().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(replaced);
        loop {
            tokio::select! {
                () = &mut replaced => return Heard::Replaced,
                received = self.socket.recv(buffer) => {
                    return match received {
                        Ok(length) => Heard::Packet(buffer[..length].to_vec()),
                        Err(error) => Heard::Gone(error.to_string()),
                    };
                }
                _ = tokio::time::sleep_until(until) => return Heard::TimedOut,
                _ = self.stop.changed() => {
                    if self.server_ended() { return Heard::Stopped; }
                }
                _ = poll.tick() => {
                    if self.server_ended() { return Heard::Stopped; }
                }
            }
        }
    }

    /// Sends `packet` and waits for the answer `accept` takes (sending it
    /// again on each timeout, [`RETRIES`] times). Packets it does not take
    /// (a duplicate acknowledgement, say) are ignored, so a late duplicate
    /// never makes it send twice (the Sorcerer's Apprentice).
    async fn exchange<T>(
        &mut self,
        packet: &[u8],
        buffer: &mut [u8],
        mut accept: impl FnMut(&[u8]) -> Answer<T>,
    ) -> Result<T, String> {
        for _ in 0..=RETRIES {
            if Instant::now() >= self.deadline {
                let _ = self
                    .send(&error_packet(ERR_UNDEFINED, "the transfer took too long"))
                    .await;
                return Err(format!(
                    "it took longer than {} minutes",
                    MAX_TRANSFER_TIME.as_secs() / 60
                ));
            }
            let mut until = (Instant::now() + self.timeout).min(self.deadline);
            if let Some(by) = self.first_answer_by {
                // Not answered yet: sent again sooner, and given up soon.
                if Instant::now() >= by {
                    return Err(format!(
                        "no answer within {} seconds (the request may not have come from \
                         the device)",
                        FIRST_ANSWER_WAIT.as_secs()
                    ));
                }
                until = (Instant::now() + self.timeout.min(FIRST_ANSWER_RETRY)).min(by);
            }
            let pending = self.pending.as_ref().map(|pending| pending.replace.clone());
            if pending.as_ref().is_some_and(|replace| replace.replaced()) {
                return Err(REPLACED.into());
            }
            self.send(packet).await?;
            if let Some(replace) = pending {
                replace.waiting.store(true, Ordering::Release);
            }
            loop {
                let left = until.saturating_duration_since(Instant::now());
                match self.hear(left, buffer).await {
                    Heard::Packet(reply) => match accept(&reply) {
                        Answer::Take(value) => {
                            self.first_answer_by = None;
                            self.pending = None;
                            return Ok(value);
                        }
                        Answer::Ignore => continue,
                        Answer::Fail(reason) => return Err(reason),
                    },
                    Heard::TimedOut => break,
                    Heard::Stopped => {
                        let _ = self
                            .send(&error_packet(ERR_UNDEFINED, "the server was stopped"))
                            .await;
                        return Err("the server stopped".into());
                    }
                    Heard::Replaced => return Err(REPLACED.into()),
                    Heard::Gone(reason) => return Err(format!("the device went away ({reason})")),
                }
            }
        }
        Err("the device stopped answering".into())
    }
}

enum Answer<T> {
    Take(T),
    Ignore,
    Fail(String),
}

/// The device's error packet as a reason, if `packet` is one.
fn device_error(packet: &[u8]) -> Option<String> {
    if packet.len() < 4 || u16::from_be_bytes([packet[0], packet[1]]) != ERROR {
        return None;
    }
    let code = u16::from_be_bytes([packet[2], packet[3]]);
    let message = packet[4..].split(|b| *b == 0).next().unwrap_or_default();
    let message = names::printable(&String::from_utf8_lossy(message));
    Some(if code == ERR_OPTIONS {
        format!("the device declined the options ({message})")
    } else {
        format!("the device ended it: {message} (error {code})")
    })
}

/// The acknowledgement of `block`, or what else the packet is.
fn ack_of(packet: &[u8], block: u16) -> Answer<()> {
    if let Some(reason) = device_error(packet) {
        return Answer::Fail(reason);
    }
    if packet.len() >= 4
        && u16::from_be_bytes([packet[0], packet[1]]) == ACK
        && u16::from_be_bytes([packet[2], packet[3]]) == block
    {
        Answer::Take(())
    } else {
        Answer::Ignore
    }
}

/// Sends a file to the device.
async fn send_file(
    shared: &Arc<Shared>,
    link: &mut Link<impl Packets>,
    request: &Request,
    id: u64,
) -> TftpOutcome {
    let root = shared.root.clone();
    let name = request.file.clone();
    let opened = blocking("the file could not be opened", move || {
        names::open_for_reading(&root, &name)
    })
    .await;
    let (file, size) = match opened {
        Ok(opened) => opened,
        Err(refusal) => {
            let code = match refusal {
                NameRefusal::NotFound => ERR_NOT_FOUND,
                _ => ERR_ACCESS,
            };
            let reason = refusal.reason();
            let _ = link.send(&error_packet(code, &reason)).await;
            return TftpOutcome::Refused { reason };
        }
    };
    let blksize = request.blksize.unwrap_or(DEFAULT_BLKSIZE);
    let mut buffer = vec![0u8; MAX_BLKSIZE + 4];
    let mut options = Vec::new();
    if let Some(size) = request.blksize {
        options.push(("blksize", size as u64));
    }
    if let Some(seconds) = request.timeout {
        options.push(("timeout", seconds));
    }
    if request.tsize.is_some() {
        options.push(("tsize", size));
    }
    if !options.is_empty() {
        if let Err(reason) = link
            .exchange(&oack_packet(&options), &mut buffer, |reply| {
                ack_of(reply, 0)
            })
            .await
        {
            return TftpOutcome::Failed { reason, bytes: 0 };
        }
    }
    let file = Arc::new(Mutex::new(file));
    let mut sent: u64 = 0;
    let mut block: u16 = 1;
    loop {
        let reader = file.clone();
        let data = tokio::task::spawn_blocking(move || {
            let mut file = reader.lock().unwrap_or_else(PoisonError::into_inner);
            read_up_to(&mut *file, blksize)
        })
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("the read failed")));
        let data = match data {
            Ok(data) => data,
            Err(error) => {
                let _ = link
                    .send(&error_packet(ERR_UNDEFINED, "the file could not be read"))
                    .await;
                return TftpOutcome::Failed {
                    reason: format!("the file could not be read: {error}"),
                    bytes: sent,
                };
            }
        };
        let last = data.len() < blksize;
        let mut packet = Vec::with_capacity(data.len() + 4);
        packet.extend_from_slice(&DATA.to_be_bytes());
        packet.extend_from_slice(&block.to_be_bytes());
        packet.extend_from_slice(&data);
        if let Err(reason) = link
            .exchange(&packet, &mut buffer, |reply| ack_of(reply, block))
            .await
        {
            return TftpOutcome::Failed {
                reason,
                bytes: sent,
            };
        }
        sent += data.len() as u64;
        shared.update(id, TftpOutcome::InProgress { bytes: sent });
        if last {
            return TftpOutcome::Sent { bytes: sent };
        }
        // Past 65535 blocks the number starts again at 0, as most clients
        // expect.
        block = block.wrapping_add(1);
    }
}

/// Tells the device why its upload is refused, before anything was taken.
async fn refuse_upload(link: &Link<impl Packets>, code: u16, reason: String) -> TftpOutcome {
    let _ = link.send(&error_packet(code, &reason)).await;
    TftpOutcome::Refused { reason }
}

/// Takes a file from the device.
async fn receive_file(
    shared: &Arc<Shared>,
    link: &mut Link<impl Packets>,
    request: &Request,
    id: u64,
) -> TftpOutcome {
    let left = shared.quota.left();
    if let Some(size) = request.tsize {
        if size > shared.max_upload {
            let reason = format!(
                "too large: {size} bytes announced, {} at most",
                shared.max_upload
            );
            return refuse_upload(link, ERR_DISK_FULL, reason).await;
        }
        if size > left {
            let reason = format!(
                "too large: {size} bytes announced, {left} left of the server's total for uploads"
            );
            return refuse_upload(link, ERR_DISK_FULL, reason).await;
        }
    }
    let Some(mut share) = shared.quota.take() else {
        let reason = format!(
            "the server took its {} uploads already",
            shared.quota.max_files
        );
        return refuse_upload(link, ERR_DISK_FULL, reason).await;
    };
    let root = shared.root.clone();
    let name = request.file.clone();
    let needed = request
        .tsize
        .unwrap_or(shared.max_upload)
        .min(left)
        .saturating_add(FREE_SPACE_MARGIN);
    let partials = shared.partials.clone();
    let begun = blocking("the file could not be created", move || {
        names::begin_upload(&root, &name, needed, &partials)
    })
    .await;
    let mut upload = match begun {
        Ok(upload) => upload,
        Err(refusal) => {
            let code = match refusal {
                NameRefusal::NotFound => ERR_NOT_FOUND,
                NameRefusal::Taken => ERR_EXISTS,
                NameRefusal::NoSpace { .. } => ERR_DISK_FULL,
                _ => ERR_ACCESS,
            };
            return refuse_upload(link, code, refusal.reason()).await;
        }
    };
    let blksize = request.blksize.unwrap_or(DEFAULT_BLKSIZE);
    let mut buffer = vec![0u8; MAX_BLKSIZE + 5];
    let mut options = Vec::new();
    if let Some(size) = request.blksize {
        options.push(("blksize", size as u64));
    }
    if let Some(seconds) = request.timeout {
        options.push(("timeout", seconds));
    }
    if let Some(size) = request.tsize {
        options.push(("tsize", size));
    }
    let mut reply = if options.is_empty() {
        ack_packet(0)
    } else {
        oack_packet(&options)
    };
    let mut received: u64 = 0;
    let mut block: u16 = 1;
    let max_upload = shared.max_upload;
    loop {
        let expected = block;
        let data = link
            .exchange(&reply, &mut buffer, |packet| {
                if let Some(reason) = device_error(packet) {
                    return Answer::Fail(reason);
                }
                if packet.len() < 4 || u16::from_be_bytes([packet[0], packet[1]]) != DATA {
                    return Answer::Ignore;
                }
                let number = u16::from_be_bytes([packet[2], packet[3]]);
                if number == expected {
                    Answer::Take(packet[4..].to_vec())
                } else {
                    // An earlier block sent again: the timeout sends the
                    // acknowledgement again.
                    Answer::Ignore
                }
            })
            .await;
        let failed = |reason: String| TftpOutcome::Failed {
            reason,
            bytes: received,
        };
        let data = match data {
            Ok(data) => data,
            Err(reason) => return failed(reason),
        };
        if data.len() > blksize {
            let reason = "a block larger than agreed".to_string();
            let _ = link.send(&error_packet(ERR_ILLEGAL, &reason)).await;
            return failed(reason);
        }
        if received + data.len() as u64 > max_upload {
            let reason = format!("too large: more than {max_upload} bytes");
            let _ = link.send(&error_packet(ERR_DISK_FULL, &reason)).await;
            return failed(reason);
        }
        if !share.grow(data.len() as u64) {
            let reason = format!(
                "the server's total for uploads ({} bytes) is reached",
                shared.quota.max_bytes
            );
            let _ = link.send(&error_packet(ERR_DISK_FULL, &reason)).await;
            return failed(reason);
        }
        let last = data.len() < blksize;
        let length = data.len() as u64;
        let (back, written) = tokio::task::spawn_blocking(move || {
            let written = upload.write(&data);
            (upload, written)
        })
        .await
        .expect("an upload's write does not panic");
        upload = back;
        if let Err(error) = written {
            let _ = link
                .send(&error_packet(
                    ERR_DISK_FULL,
                    "the file could not be written",
                ))
                .await;
            return failed(format!("the file could not be written: {error}"));
        }
        received += length;
        shared.update(id, TftpOutcome::InProgress { bytes: received });
        reply = ack_packet(block);
        if last {
            let root = shared.root.clone();
            let finished =
                blocking("the file could not be named", move || upload.finish(&root)).await;
            let saved_as = match finished {
                Ok(saved_as) => saved_as,
                Err(refusal) => {
                    let reason = refusal.reason();
                    let _ = link.send(&error_packet(ERR_ACCESS, &reason)).await;
                    return TftpOutcome::Failed {
                        reason,
                        bytes: received,
                    };
                }
            };
            share.keep();
            let _ = link.send(&reply).await;
            // The upload is over for the device, which may send its next
            // request now: this no longer counts among its transfers.
            link.slot = None;
            // The last acknowledgement may be lost: answer a repeat of the
            // last block once more, for a moment.
            let wait = link.timeout;
            if let Heard::Packet(packet) = link.hear(wait, &mut buffer).await {
                if packet.len() >= 4
                    && u16::from_be_bytes([packet[0], packet[1]]) == DATA
                    && u16::from_be_bytes([packet[2], packet[3]]) == block
                {
                    let _ = link.send(&reply).await;
                }
            }
            return TftpOutcome::Received {
                bytes: received,
                saved_as,
            };
        }
        block = block.wrapping_add(1);
    }
}

/// The server's port: on Windows with `SO_EXCLUSIVEADDRUSE`, so that no
/// other program can bind the same address and port beside it (with
/// `SO_REUSEADDR`) and take its requests.
fn bind(address: SocketAddr, allowed: &TemporaryServers) -> std::io::Result<UdpSocket> {
    let socket = super::bind_exclusive(address, socket2::Type::DGRAM, allowed)?;
    UdpSocket::from_std(socket.into())
}

fn ack_packet(block: u16) -> Vec<u8> {
    let mut packet = ACK.to_be_bytes().to_vec();
    packet.extend_from_slice(&block.to_be_bytes());
    packet
}

fn oack_packet(options: &[(&str, u64)]) -> Vec<u8> {
    let mut packet = OACK.to_be_bytes().to_vec();
    for (name, value) in options {
        packet.extend_from_slice(name.as_bytes());
        packet.push(0);
        packet.extend_from_slice(value.to_string().as_bytes());
        packet.push(0);
    }
    packet
}

fn error_packet(code: u16, message: &str) -> Vec<u8> {
    let mut packet = ERROR.to_be_bytes().to_vec();
    packet.extend_from_slice(&code.to_be_bytes());
    packet.extend_from_slice(message.as_bytes());
    packet.push(0);
    packet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icmp_errors_are_told_apart_from_the_sockets_own() {
        use std::io::{Error, ErrorKind};
        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionRefused,
            ErrorKind::HostUnreachable,
            ErrorKind::NetworkUnreachable,
        ] {
            assert!(reported_by_icmp(&Error::from(kind)), "{kind:?}");
        }
        for kind in [
            ErrorKind::Other,
            ErrorKind::InvalidInput,
            ErrorKind::NotConnected,
        ] {
            assert!(!reported_by_icmp(&Error::from(kind)), "{kind:?}");
        }
    }
}
