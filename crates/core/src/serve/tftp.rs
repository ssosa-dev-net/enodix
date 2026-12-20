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
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::{oneshot, watch, Notify, Semaphore};
use tokio::task::JoinSet;

use super::names::{self, NameRefusal};
use super::{AllowedPeers, Peers, PEERS_REFRESH};

/// The port TFTP uses.
pub const DEFAULT_PORT: u16 = 69;

/// How long a server listens when the user does not say.
pub const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(30 * 60);

/// The longest a server may listen; a longer limit is cut to this.
pub const MAX_TIME_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// The largest upload taken when the user does not say.
pub const DEFAULT_MAX_UPLOAD: u64 = 64 * 1024 * 1024;

/// The largest upload that can be allowed at all.
pub const MAX_UPLOAD: u64 = 1024 * 1024 * 1024;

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

/// All the uploads of one server may add up to this many bytes, unless
/// the user says otherwise ([`TftpOptions::max_total_upload`]).
pub const DEFAULT_MAX_TOTAL_UPLOAD: u64 = 1024 * 1024 * 1024;

/// And to this many files ([`TftpOptions::max_upload_files`]).
pub const DEFAULT_MAX_UPLOAD_FILES: u32 = 200;

/// The room kept free on the disk beside an upload's size: an upload is
/// refused before its file is made if the disk has less than its size
/// (announced, or the largest allowed) and this.
pub const FREE_SPACE_MARGIN: u64 = 16 * 1024 * 1024;

/// How often the server looks at the wall clock: its time limit ends by
/// it too, and a jump of it (the computer slept) stops the server (#352).
const CLOCK_CHECK: Duration = Duration::from_secs(1);

/// How far the clocks may drift apart between two looks before the
/// computer counts as having slept (or its clock as changed).
pub const CLOCK_JUMP: Duration = Duration::from_secs(15);

/// Before the device has answered anything, a transfer waits at most this
/// for its answer, whatever the request's `timeout`: a request with a
/// forged address, which nobody answers, holds its place no longer (#352).
pub const FIRST_ANSWER_WAIT: Duration = Duration::from_secs(3);

/// The wait before sending again while no answer came yet.
const FIRST_ANSWER_RETRY: Duration = Duration::from_secs(1);

/// How long a newer request from an address waits for the unanswered
/// transfer it replaces to end.
const REPLACED_WAIT: Duration = Duration::from_millis(500);

/// Why a transfer a newer request replaced ended.
const REPLACED: &str =
    "a newer request from the same address replaced it before the device answered";

/// How many times a packet is sent again before the transfer is given up.
pub const RETRIES: u32 = 5;

/// The most partial uploads of an earlier run listed at start.
pub const MAX_PARTIALS_LISTED: usize = 20;

/// The lines the log keeps: the oldest go first.
pub const MAX_LOG: usize = 500;

/// The longest request taken (a name of [`names::MAX_NAME`] bytes and
/// options fit well inside).
const MAX_REQUEST: usize = 1024;

/// How many addresses the request counts keep; past this the oldest are
/// let go, and while all are recent new addresses are dropped.
const MAX_TRACKED_ADDRESSES: usize = 4096;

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

/// Why a server stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TftpEnd {
    /// Its time limit was reached.
    TimeUp,
    /// It was stopped ([`TftpServer::stop`]).
    Stopped,
    /// Its socket failed.
    Failed,
    /// The computer slept (or its clock jumped): it does not listen on
    /// after a resume, maybe on another network (#352).
    Slept,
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
    stop: watch::Sender<Option<TftpEnd>>,
    ended: watch::Receiver<bool>,
}

struct Shared {
    root: PathBuf,
    address: SocketAddr,
    allow_write: bool,
    max_upload: u64,
    max_total_upload: u64,
    max_upload_files: u32,
    partials_left: Vec<String>,
    /// The partial uploads being written now.
    partials: names::Partials,
    peers: Arc<AllowedPeers>,
    started_at: u64,
    stops_at: u64,
    state: Mutex<State>,
    next_id: AtomicU64,
    revision: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    log: VecDeque<TftpLogEntry>,
    ended: Option<TftpEnd>,
    transfers: usize,
    per_address: HashMap<IpAddr, usize>,
    /// Each address's transfer the device has not answered yet: one at
    /// most (#352).
    unanswered: HashMap<IpAddr, Unanswered>,
    dropped: u64,
    not_allowed: u64,
    /// When a request from an address not allowed was last logged.
    not_allowed_logged: Option<Instant>,
    uploaded_bytes: u64,
    uploaded_files: u32,
}

impl TftpServer {
    /// Starts listening. The folder must exist; the address must be one of
    /// this computer's (or `0.0.0.0`). On some systems a port below 1024
    /// (69 included) needs privileges: the error says so.
    pub async fn start(options: TftpOptions) -> Result<Self, TftpStartError> {
        let root = std::fs::canonicalize(&options.folder)
            .map_err(|error| TftpStartError::Folder(error.to_string()))?;
        if !root.is_dir() {
            return Err(TftpStartError::Folder("it is not a folder".into()));
        }
        let socket = bind(options.address).map_err(|error| TftpStartError::Listen {
            address: options.address,
            reason: listen_reason(&error, options.address.port()),
        })?;
        // Partial uploads left by a run that was killed: only said, as a
        // file of the user's may end the same way.
        let looking = root.clone();
        let partials_left = tokio::task::spawn_blocking(move || {
            names::find_partials(&looking, MAX_PARTIALS_LISTED)
        })
        .await
        .unwrap_or_default();
        let address = socket
            .local_addr()
            .map_err(|error| TftpStartError::Listen {
                address: options.address,
                reason: error.to_string(),
            })?;
        let time_limit = options.time_limit.min(MAX_TIME_LIMIT);
        let peers = AllowedPeers::new(options.peers);
        let started_at = now_millis();
        let shared = Arc::new(Shared {
            root,
            address,
            allow_write: options.allow_write,
            max_upload: options.max_upload.min(MAX_UPLOAD),
            max_total_upload: options.max_total_upload,
            max_upload_files: options.max_upload_files,
            partials_left,
            partials: names::Partials::default(),
            peers,
            started_at,
            stops_at: started_at + time_limit.as_millis() as u64,
            state: Mutex::new(State::default()),
            next_id: AtomicU64::new(1),
            revision: watch::channel(0).0,
        });
        let (stop, stop_rx) = watch::channel(None);
        let (ended_tx, ended) = watch::channel(false);
        tokio::spawn(serve(
            socket,
            shared.clone(),
            stop_rx,
            ended_tx,
            Instant::now() + time_limit,
        ));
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
        Ok(Self {
            shared,
            stop,
            ended,
        })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.shared.address
    }

    /// Its state and log now.
    pub fn status(&self) -> TftpStatus {
        let shared = &self.shared;
        let state = shared.lock();
        TftpStatus {
            address: shared.address,
            folder: shared.root.clone(),
            allow_write: shared.allow_write,
            max_upload: shared.max_upload,
            max_total_upload: shared.max_total_upload,
            max_upload_files: shared.max_upload_files,
            uploaded_bytes: state.uploaded_bytes,
            uploaded_files: state.uploaded_files,
            partials_left: shared.partials_left.clone(),
            peers: shared.peers.list(),
            peers_follow_sessions: shared.peers.follows_sessions(),
            started_at: shared.started_at,
            stops_at: shared.stops_at,
            ended: state.ended,
            transfers: state.transfers,
            dropped: state.dropped,
            not_allowed: state.not_allowed,
            log: state.log.iter().cloned().collect(),
        }
    }

    /// Changes whenever its status does (a request, a transfer's progress,
    /// the end).
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.revision.subscribe()
    }

    /// Whether it still listens.
    pub fn listening(&self) -> bool {
        !*self.ended.borrow()
    }

    /// Stops it: the transfers going on end (the devices are told), and
    /// once this returns the port is closed.
    pub async fn stop(&self) {
        self.stop.send_if_modified(|end| {
            let first = end.is_none();
            end.get_or_insert(TftpEnd::Stopped);
            first
        });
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
        let mut ended = self.ended.clone();
        let _ = ended.wait_for(|ended| *ended).await;
    }
}

impl Drop for TftpServer {
    fn drop(&mut self) {
        self.stop.send_if_modified(|end| {
            let first = end.is_none();
            end.get_or_insert(TftpEnd::Stopped);
            first
        });
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.revision.send_modify(|revision| *revision += 1);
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

/// Counts requests, for the limits on how fast they may come.
struct Rates {
    per_address: HashMap<IpAddr, (Instant, u32)>,
    second: (Instant, u32),
}

/// What to do with a request, as its rate goes.
#[derive(PartialEq)]
enum Rate {
    Take,
    /// Dropped; the first dropped of its address in a window is logged.
    Drop {
        first: bool,
    },
}

impl Rates {
    fn new() -> Self {
        Self {
            per_address: HashMap::new(),
            second: (Instant::now(), 0),
        }
    }

    fn count(&mut self, address: IpAddr) -> Rate {
        let now = Instant::now();
        if now.duration_since(self.second.0) >= Duration::from_secs(1) {
            self.second = (now, 0);
        }
        self.second.1 += 1;
        let over_all = self.second.1 > REQUESTS_PER_SECOND;
        if !self.per_address.contains_key(&address)
            && self.per_address.len() >= MAX_TRACKED_ADDRESSES
        {
            self.per_address
                .retain(|_, (start, _)| now.duration_since(*start) < RATE_WINDOW);
            if self.per_address.len() >= MAX_TRACKED_ADDRESSES {
                return Rate::Drop { first: false };
            }
        }
        let entry = self.per_address.entry(address).or_insert((now, 0));
        if now.duration_since(entry.0) >= RATE_WINDOW {
            *entry = (now, 0);
        }
        entry.1 = entry.1.saturating_add(1);
        if entry.1 > REQUESTS_PER_ADDRESS {
            return Rate::Drop {
                first: entry.1 == REQUESTS_PER_ADDRESS + 1,
            };
        }
        if over_all {
            return Rate::Drop { first: false };
        }
        Rate::Take
    }
}

/// The server's loop: takes requests until the time limit or a stop, then
/// ends every transfer and closes the port.
async fn serve(
    socket: UdpSocket,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<Option<TftpEnd>>,
    ended: watch::Sender<bool>,
    deadline: Instant,
) {
    let slots = Arc::new(Semaphore::new(MAX_TRANSFERS));
    let mut transfers = JoinSet::new();
    let mut rates = Rates::new();
    // Room for any datagram, so that one too long is read whole and
    // refused rather than failing the receive (as Windows does).
    let mut buffer = vec![0u8; 65_536];
    // The windows are told when the open sessions' addresses change.
    let mut peers_refresh = tokio::time::interval(PEERS_REFRESH);
    peers_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let follows_sessions = shared.peers.follows_sessions();
    let time_up = tokio::time::sleep_until(deadline.into());
    tokio::pin!(time_up);
    // The wall clock too: the monotonic one stands still while the
    // computer sleeps on some systems (#352).
    let mut clock = tokio::time::interval(CLOCK_CHECK);
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_check = (Instant::now(), SystemTime::now());
    let mut errors_in_a_row = 0u32;
    let end = loop {
        tokio::select! {
            _ = &mut time_up => break TftpEnd::TimeUp,
            _ = clock.tick() => {
                let now = (Instant::now(), SystemTime::now());
                let slept = clock_jumped(
                    now.0.duration_since(last_check.0),
                    now.1
                        .duration_since(last_check.1)
                        .map_err(|back| back.duration()),
                );
                last_check = now;
                if slept {
                    break TftpEnd::Slept;
                }
                if now_millis() >= shared.stops_at {
                    break TftpEnd::TimeUp;
                }
            }
            _ = peers_refresh.tick(), if follows_sessions => {
                if shared.peers.refresh() {
                    shared.changed();
                }
            }
            changed = stop.changed() => {
                let asked = *stop.borrow();
                if changed.is_err() || asked.is_some() {
                    break asked.unwrap_or(TftpEnd::Stopped);
                }
            }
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
                            break TftpEnd::Failed;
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
    {
        let mut state = shared.lock();
        state.ended = Some(end);
    }
    // The transfers see the end (`Link::server_ended`), tell their
    // devices and end.
    shared.changed();
    while transfers.join_next().await.is_some() {}
    shared.changed();
    let _ = ended.send(true);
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

/// Whether, between two looks [`CLOCK_CHECK`] apart, the computer slept or
/// its clock jumped: the monotonic clock went on much longer than the
/// check (the timer could not fire: asleep, where it counts sleep), or
/// the wall clock moved much further than it, or back (where the
/// monotonic one stands still during sleep). `wall`: how far the wall
/// clock went on, or `Err` how far back.
fn clock_jumped(monotonic: Duration, wall: Result<Duration, Duration>) -> bool {
    let late = monotonic > CLOCK_CHECK + CLOCK_JUMP;
    match wall {
        Ok(wall) => late || wall > monotonic + CLOCK_JUMP,
        Err(back) => late || back > CLOCK_JUMP,
    }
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
    stop: &watch::Receiver<Option<TftpEnd>>,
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
    };
    transfers.spawn(async move {
        let outcome = transfer(&shared, local, peer, &request, id, stop, slot, pending).await;
        shared.update(id, outcome);
        shared.lock().transfers -= 1;
        drop(permit);
        shared.changed();
        // A request that replaces this one goes on now.
        drop(ended_tx);
    });
}

/// A transfer's place in [`MAX_TRANSFERS_PER_ADDRESS`], given back when
/// dropped: as the transfer ends, or as soon as the device is done with it
/// (an upload's last acknowledgement sent, see [`receive_file`]).
struct AddressSlot {
    shared: Arc<Shared>,
    address: IpAddr,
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
    stop: watch::Receiver<Option<TftpEnd>>,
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

/// A transfer's port, and what ends it from outside.
struct Link {
    socket: UdpSocket,
    timeout: Duration,
    stop: watch::Receiver<Option<TftpEnd>>,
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

impl Link {
    fn server_ended(&self) -> bool {
        self.stop.borrow().is_some() || self.ended.lock().ended.is_some()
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
    link: &mut Link,
    request: &Request,
    id: u64,
) -> TftpOutcome {
    let root = shared.root.clone();
    let name = request.file.clone();
    let opened = tokio::task::spawn_blocking(move || names::open_for_reading(&root, &name))
        .await
        .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be opened".into())));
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
            read_block(&mut *file, blksize)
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

/// Reads up to `size` bytes (fewer only at the end of the file).
fn read_block(file: &mut impl Read, size: usize) -> std::io::Result<Vec<u8>> {
    let mut data = vec![0u8; size];
    let mut filled = 0;
    while filled < size {
        match file.read(&mut data[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    data.truncate(filled);
    Ok(data)
}

/// An upload's share of the server's totals: given back when dropped,
/// unless it was kept (the file is whole).
struct Share {
    shared: Arc<Shared>,
    bytes: u64,
    kept: bool,
}

impl Share {
    /// Takes one file of the total, if there is one left.
    fn take(shared: &Arc<Shared>) -> Option<Self> {
        let mut state = shared.lock();
        if state.uploaded_files >= shared.max_upload_files {
            return None;
        }
        state.uploaded_files += 1;
        Some(Self {
            shared: shared.clone(),
            bytes: 0,
            kept: false,
        })
    }

    /// Takes `length` more bytes of the total, if they are left.
    fn grow(&mut self, length: u64) -> bool {
        let mut state = self.shared.lock();
        if state.uploaded_bytes + length > self.shared.max_total_upload {
            return false;
        }
        state.uploaded_bytes += length;
        self.bytes += length;
        true
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if !self.kept {
            let mut state = self.shared.lock();
            state.uploaded_files = state.uploaded_files.saturating_sub(1);
            state.uploaded_bytes = state.uploaded_bytes.saturating_sub(self.bytes);
        }
    }
}

/// Tells the device why its upload is refused, before anything was taken.
async fn refuse_upload(link: &Link, code: u16, reason: String) -> TftpOutcome {
    let _ = link.send(&error_packet(code, &reason)).await;
    TftpOutcome::Refused { reason }
}

/// Takes a file from the device.
async fn receive_file(
    shared: &Arc<Shared>,
    link: &mut Link,
    request: &Request,
    id: u64,
) -> TftpOutcome {
    let left = {
        let state = shared.lock();
        shared.max_total_upload.saturating_sub(state.uploaded_bytes)
    };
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
    let Some(mut share) = Share::take(shared) else {
        let reason = format!(
            "the server took its {} uploads already",
            shared.max_upload_files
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
    let begun =
        tokio::task::spawn_blocking(move || names::begin_upload(&root, &name, needed, &partials))
            .await
            .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be created".into())));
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
                shared.max_total_upload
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
            let finished = tokio::task::spawn_blocking(move || upload.finish(&root))
                .await
                .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be named".into())));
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
            share.kept = true;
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
fn bind(address: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Socket, Type};

    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, None)?;
    #[cfg(windows)]
    crate::session::exclusive_address_use(&socket)?;
    socket.bind(&address.into())?;
    socket.set_nonblocking(true)?;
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

/// Why a port could not be listened on, in words.
fn listen_reason(error: &std::io::Error, port: u16) -> String {
    match error.kind() {
        std::io::ErrorKind::AddrInUse => {
            format!("port {port} is in use by another program (another TFTP server?)")
        }
        std::io::ErrorKind::AddrNotAvailable => {
            "that address is not one of this computer's".to_string()
        }
        std::io::ErrorKind::PermissionDenied if port < 1024 => format!(
            "port {port} needs privileges on this system: choose a port above 1023, or let the program bind low ports"
        ),
        _ => error.to_string(),
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_suspend_or_a_clock_change_counts_as_a_jump() {
        // Clocks in step, a timer a little late: no jump.
        assert!(!clock_jumped(SECOND, Ok(SECOND)));
        assert!(!clock_jumped(3 * SECOND, Ok(3 * SECOND)));
        assert!(!clock_jumped(SECOND, Err(Duration::from_millis(5))));
        // Linux and macOS: the monotonic clock stood still while the wall
        // clock went on (20 minutes asleep).
        assert!(clock_jumped(SECOND, Ok(20 * 60 * SECOND)));
        // Where the monotonic clock counts the sleep: the timer fired that
        // much late.
        assert!(clock_jumped(20 * 60 * SECOND, Ok(20 * 60 * SECOND)));
        // The wall clock set back.
        assert!(clock_jumped(SECOND, Err(60 * SECOND)));
    }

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
