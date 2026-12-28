//! SFTP on a file connection, with `russh-sftp`.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::{File, Metadata};
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{Close, OpenDir, OpenFlags, Packet, ReadDir, StatusCode};
use tokio::io::{AsyncRead, AsyncSeekExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::{watch, OwnedSemaphorePermit};

use super::{FileConnection, Lost};
use crate::session::connection::SubsystemRefusal;

#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;
mod router;

/// How many SFTP requests may wait for their answer at once, for reads and
/// for writes: about 2 MiB of writes in flight, which the lab's fastest
/// path needs to reach its line rate (#96; russh-sftp's 16 halves uploads).
const REQUESTS_IN_FLIGHT: usize = 64;

/// The size of each write request.
const WRITE_SIZE: u32 = 32 * 1024;

/// The bytes of writes that may be in flight, which can land out of order
/// when a transfer stops.
pub(super) const WRITE_WINDOW: u64 = REQUESTS_IN_FLIGHT as u64 * WRITE_SIZE as u64;

/// How many connect timeouts the device may send no byte for before the
/// stall rule fires (#164; the spec's rule counts bytes, not requests).
pub(super) const STALL_TIMEOUTS: u32 = 3;

/// The stall limits a single request may take in all, whatever else the
/// device sends meanwhile: a quarter of an hour with the default timeouts.
const ONE_REQUEST_STALLS: u32 = 20;

/// russh-sftp's own limit for a request's answer: a backstop only. Every
/// request is guarded by the byte-counting stall rule instead, because a
/// request queued behind 2 MiB of others on a slow link can wait longer than
/// the stall limit while bytes still arrive.
const REQUEST_BACKSTOP_SECS: u64 = 24 * 60 * 60;

/// The most entries a folder's listing may hold (#349): past it the listing
/// ends with [`FileError::TooManyEntries`], and nothing more of it is held.
pub const LIST_MAX_ENTRIES: usize = 100_000;

/// The most batches a device may send for one listing (#349): one that
/// sends empty or near empty batches without end is cut there
/// ([`FileError::EndlessListing`]).
pub const LIST_MAX_BATCHES: usize = 10_000;

/// The longest name a listing may hold, in bytes (#349): a device's packet
/// may be 256 KiB, so the entry cap alone does not bound what is held.
pub const LIST_MAX_NAME: usize = 4096;

/// The most bytes of names one listing may hold in all (#349).
pub const LIST_MAX_NAME_BYTES: usize = 32 * 1024 * 1024;

/// Why a device has no SFTP ([`StartError::NoSftp`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoSftp {
    /// It refused the `sftp` subsystem.
    #[error("it refused the SFTP subsystem")]
    Refused,
    /// It accepted the subsystem (or did not say), then closed the channel
    /// before SFTP's first reply, as IOS-XE does. A device that has SFTP
    /// but not for this account (cEOS below privilege 15) does the same.
    #[error("it closed the SFTP channel before answering")]
    ClosedBeforeReply,
}

/// Why SFTP did not start on a file connection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// The device does not offer SFTP (to this account, at least).
    #[error("the device does not offer SFTP: {0}")]
    NoSftp(NoSftp),
    /// The connection failed: it was lost, or the device did not answer.
    #[error("{0}")]
    Connection(String),
    /// The connection carries a channel already (SFTP still open).
    #[error("the connection already carries a channel; close it first")]
    Busy,
}

/// Why an SFTP operation failed, in the app's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("no such file or folder: {path}")]
    NotFound { path: String },
    #[error("permission denied: {path}")]
    PermissionDenied { path: String },
    /// A file or folder of that name is there already (making a folder,
    /// renaming onto it: nothing was replaced).
    #[error("{path} exists already")]
    AlreadyExists { path: String },
    #[error("the folder {path} is not empty")]
    NotEmpty { path: String },
    #[error("the connection was lost")]
    ConnectionLost,
    /// The device did not answer a request within the stall limit.
    #[error("the device did not answer within {} s", .after.as_secs())]
    TimedOut { after: Duration },
    /// The device ended SFTP while the connection stayed up.
    #[error("the device ended the SFTP session")]
    SessionEnded,
    /// The device refused for a reason SFTP has no word for; `message` is
    /// what it said, if it said more than its bare code.
    #[error("the device could not {action}{}", detail(.message))]
    Refused { action: String, message: String },
    /// The device has no SFTP and offers transfer only (SCP): it cannot
    /// `action` ("list a folder").
    #[error("this device offers transfer only (SCP, no SFTP), so it cannot {action}")]
    TransferOnly { action: String },
    /// The folder's listing went past [`LIST_MAX_ENTRIES`]: it was cut
    /// there, and the connection goes on (#349).
    #[error("the folder {path} holds more than {limit} entries")]
    TooManyEntries { path: String, limit: usize },
    /// The device sent more than [`LIST_MAX_BATCHES`] batches for one
    /// listing without ending it (#349).
    #[error("the device did not end the listing of {path} after {batches} batches")]
    EndlessListing { path: String, batches: usize },
    /// The listing holds a name longer than [`LIST_MAX_NAME`] bytes, or
    /// more than [`LIST_MAX_NAME_BYTES`] of names in all (#349).
    #[error("the folder {path} lists {what}, more than the app reads")]
    ListingTooLarge { path: String, what: String },
}

fn detail(message: &str) -> String {
    // The device's words, in the app's sentence (#345).
    let message =
        crate::session::device_text(message, crate::session::MAX_DEVICE_INSTRUCTIONS, false);
    let message = message.trim();
    let bare = ["", "failure", "ok", "bad message", "operation unsupported"];
    if bare.contains(&message.to_lowercase().as_str()) {
        String::new()
    } else {
        format!(" ({message})")
    }
}

/// What kind of thing a [`RemoteEntry`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    File,
    Folder,
    /// A symbolic link (listed as itself, not as what it points to).
    Link,
    /// Anything else, or a device that did not say.
    Other,
}

/// What a statvfs answer says in bytes: the fragment size is the unit of
/// the counts, the block size stands in when a server leaves it 0, and a
/// server that gives neither says nothing (`None`: never a guess).
fn space_of(info: &russh_sftp::extensions::Statvfs) -> Option<Space> {
    let unit = match (info.fragment_size, info.block_size) {
        (0, 0) => return None,
        (0, block) => block,
        (fragment, _) => fragment,
    };
    Some(Space {
        free: info.blocks_avail.saturating_mul(unit),
        total: info.blocks.saturating_mul(unit),
    })
}

/// The free and total space of a file system on the device, as the device
/// says it (#167).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Space {
    /// Bytes free to this login.
    pub free: u64,
    /// Bytes in all.
    pub total: u64,
}

/// A file or folder on the device, as a listing or [`Sftp::stat`] gives
/// it. A device may leave any of the details out.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RemoteEntry {
    /// Its name, without its folder.
    pub name: String,
    pub kind: EntryKind,
    /// In bytes.
    pub size: Option<u64>,
    /// Sent to the interface as seconds since 1970.
    #[serde(serialize_with = "unix_seconds")]
    pub modified: Option<SystemTime>,
    /// As `ls` shows them: `rwxr-xr-x`.
    pub permissions: Option<String>,
}

impl RemoteEntry {
    fn new(name: String, metadata: &Metadata) -> Self {
        let kind = match metadata.permissions.map(|mode| mode & 0o170_000) {
            Some(0o040_000) => EntryKind::Folder,
            Some(0o100_000) => EntryKind::File,
            Some(0o120_000) => EntryKind::Link,
            _ => EntryKind::Other,
        };
        Self {
            name,
            kind,
            size: metadata.size,
            modified: metadata
                .mtime
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(u64::from(seconds))),
            permissions: metadata.permissions.map(permission_text),
        }
    }
}

fn unix_seconds<S: serde::Serializer>(
    time: &Option<SystemTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let seconds = time.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    serializer.serialize_some(&seconds.map(|seconds| seconds.as_secs()))
}

/// `mode`'s permission bits as `ls` shows them.
pub(crate) fn permission_text(mode: u32) -> String {
    let mut text = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        text.push(if bits & 0o4 != 0 { 'r' } else { '-' });
        text.push(if bits & 0o2 != 0 { 'w' } else { '-' });
        text.push(if bits & 0o1 != 0 { 'x' } else { '-' });
    }
    text
}

/// The last part of `path`, for the name of what it names.
fn last_part(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => path.to_owned(),
    }
}

/// SFTP on a file connection: the device's file system. Dropping it (and
/// its streams) ends SFTP and frees the connection's channel; dropping the
/// connection ends it too, and its operations then fail with
/// [`FileError::ConnectionLost`]. Cloning gives another handle on the same
/// session (the Files tab's browser and the transfer engine share one).
#[derive(Clone)]
pub struct Sftp {
    shared: Arc<Shared>,
}

/// What an SFTP session and its streams share.
struct Shared {
    session: SftpSession,
    /// Carries the app's own listing requests beside russh-sftp's (#349).
    router: router::Router,
    ended: watch::Receiver<Option<Lost>>,
    timeout: Duration,
    /// Set once a rename of an upload's file went through on this
    /// connection: the device renames, so the next upload need not ask
    /// (#168).
    renames: AtomicBool,
    /// How many bytes the device has sent on the SFTP channel: its answers
    /// and the data it reads out. The stall rule (#164) counts these: a
    /// request that waits behind others is not stalled while the device
    /// still answers.
    received: Arc<AtomicU64>,
    /// The connection's channel, held while SFTP is open.
    _channel: OwnedSemaphorePermit,
}

impl FileConnection {
    /// Starts SFTP on the connection. Tells apart a device without SFTP
    /// (it refused the subsystem, or closed the channel before SFTP's first
    /// reply) from a connection that failed. Each request then waits at
    /// most three connect timeouts for its answer.
    pub async fn start_sftp(&self) -> Result<Sftp, StartError> {
        let permit = self.channel_permit().ok_or(StartError::Busy)?;
        let lost = || StartError::Connection(FileError::ConnectionLost.to_string());
        if !self.is_open() {
            return Err(lost());
        }
        let channel = self
            .subsystem("sftp")
            .await
            .map_err(|refusal| match refusal {
                // The device's own word, read from the channel: it stands
                // even if the device has ended the connection since.
                SubsystemRefusal::Refused => StartError::NoSftp(NoSftp::Refused),
                SubsystemRefusal::Closed => StartError::NoSftp(NoSftp::ClosedBeforeReply),
                // No word from the device: its doing only if the
                // connection is still up.
                SubsystemRefusal::Ended if self.is_open() => {
                    StartError::NoSftp(NoSftp::ClosedBeforeReply)
                }
                SubsystemRefusal::Ended => lost(),
                SubsystemRefusal::Failed(reason) => StartError::Connection(reason),
            })?;
        let channel_id = channel.id();
        let timeout = self.connect_timeout() * STALL_TIMEOUTS;
        let answered = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicU64::new(0));
        let stream = Answered {
            inner: channel.into_stream(),
            answered: answered.clone(),
            received: received.clone(),
        };
        let starting = Sftp::over(stream, received, self.ended(), timeout, permit);
        // Silence is not a no: a slow device may well have SFTP.
        let Ok(started) = tokio::time::timeout(timeout, starting).await else {
            return Err(if self.is_open() {
                StartError::Connection(FileError::TimedOut { after: timeout }.to_string())
            } else {
                lost()
            });
        };
        match started {
            Ok(sftp) => Ok(sftp),
            Err(error) => {
                // Read in this order: once the connection has ended, every
                // channel the device ended before that has been noted.
                let open = self.is_open();
                let ended_in_order = self.channel_ended_in_order(channel_id);
                let answered = answered.load(Ordering::Acquire);
                Err(match error {
                    // The device closed the channel before one byte of
                    // SFTP: it has none, even when the connection went
                    // with the channel (IOS-XE ends it there).
                    _ if !answered && (open || ended_in_order) => {
                        StartError::NoSftp(NoSftp::ClosedBeforeReply)
                    }
                    _ if !open => lost(),
                    SftpError::Timeout => {
                        StartError::Connection(FileError::TimedOut { after: timeout }.to_string())
                    }
                    error => StartError::Connection(format!("SFTP did not start ({error})")),
                })
            }
        }
    }
}

impl Shared {
    /// `operation`, failing as [`SftpError::Timeout`] when the device sends
    /// no byte for the stall limit.
    async fn guard<T>(
        &self,
        operation: impl Future<Output = Result<T, SftpError>>,
    ) -> Result<T, SftpError> {
        self.unless_stalled(operation, true, |_| SftpError::Timeout)
            .await
    }

    /// `operation`, failing with `stalled(limit)` when the device sends no
    /// byte for the stall limit. The clock restarts at every byte the
    /// device sends on the channel, so a slow link that keeps answering
    /// never stalls (#164). With `one_request` (an operation that is a
    /// single request), it also fails when the request is still unanswered
    /// the stall limit after the device answered one sent after it (#359):
    /// a request the device dropped stalls even while another transfer
    /// keeps bytes coming, and one the device answers late but within the
    /// limit does not. Answers may come out of order, so only the call's own
    /// request counts: a request lost elsewhere never fails it. However
    /// slowly its answer comes, it is given up after [`ONE_REQUEST_STALLS`]
    /// stall limits.
    async fn unless_stalled<T, E>(
        &self,
        operation: impl Future<Output = Result<T, E>>,
        one_request: bool,
        stalled: impl FnOnce(Duration) -> E,
    ) -> Result<T, E> {
        let limit = self.timeout;
        let tick = (limit / 50).clamp(Duration::from_millis(5), Duration::from_millis(100));
        let from = self.router.sent();
        let mut seen = self.received.load(Ordering::Acquire);
        let asked = tokio::time::Instant::now();
        let mut since = asked;
        let mut passed: Option<tokio::time::Instant> = None;
        tokio::pin!(operation);
        loop {
            tokio::select! {
                done = &mut operation => return done,
                () = tokio::time::sleep(tick) => {
                    let now = self.received.load(Ordering::Acquire);
                    if now != seen {
                        seen = now;
                        since = tokio::time::Instant::now();
                    } else if since.elapsed() >= limit {
                        return Err(stalled(limit));
                    }
                    if one_request && passed.is_none() && self.router.answered_since(from) {
                        passed = Some(tokio::time::Instant::now());
                    }
                    if one_request && asked.elapsed() >= limit * ONE_REQUEST_STALLS {
                        return Err(stalled(limit * ONE_REQUEST_STALLS));
                    }
                    if passed.is_some_and(|passed| passed.elapsed() >= limit) {
                        return Err(stalled(limit));
                    }
                }
            }
        }
    }

    /// Whether the connection has ended.
    fn lost(&self) -> bool {
        self.ended.borrow().is_some() || self.ended.has_changed().is_err()
    }

    /// `error` in the app's words, for an operation on `path` that `action`
    /// describes ("delete the file /x").
    fn failed(&self, error: SftpError, path: &str, action: impl FnOnce() -> String) -> FileError {
        match error {
            SftpError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => FileError::NotFound { path: path.into() },
                StatusCode::PermissionDenied => FileError::PermissionDenied { path: path.into() },
                StatusCode::NoConnection | StatusCode::ConnectionLost => FileError::ConnectionLost,
                _ => FileError::Refused {
                    action: action(),
                    message: status.error_message,
                },
            },
            _ if self.lost() => FileError::ConnectionLost,
            SftpError::Timeout => FileError::TimedOut {
                after: self.timeout,
            },
            _ => FileError::SessionEnded,
        }
    }

    /// An error of a stream (the file at `path`) in the app's words.
    fn stream_failed(&self, error: io::Error, path: &str, action: &str) -> io::Error {
        let error = match error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<SftpError>())
        {
            Some(sftp) => self.failed(sftp.clone(), path, || format!("{action} {path}")),
            None if self.lost() => FileError::ConnectionLost,
            None if error.kind() == io::ErrorKind::TimedOut => FileError::TimedOut {
                after: self.timeout,
            },
            None => FileError::Refused {
                action: format!("{action} {path}"),
                message: error.to_string(),
            },
        };
        io::Error::other(error)
    }
}

/// A stream's `io::Error` as the [`FileError`] it carries.
pub(super) fn file_error(error: io::Error) -> FileError {
    match error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<FileError>())
    {
        Some(error) => error.clone(),
        None => FileError::Refused {
            action: "finish the transfer".into(),
            message: error.to_string(),
        },
    }
}

impl Sftp {
    /// SFTP over `stream`, the channel's, once the device has answered.
    /// `received` counts what comes on it, and `ended` tells when the
    /// connection does.
    async fn over<S>(
        stream: S,
        received: Arc<AtomicU64>,
        ended: watch::Receiver<Option<Lost>>,
        timeout: Duration,
        permit: OwnedSemaphorePermit,
    ) -> Result<Self, SftpError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let config = Config {
            max_concurrent_reads: REQUESTS_IN_FLIGHT,
            max_concurrent_writes: REQUESTS_IN_FLIGHT,
            max_write_packet_len: WRITE_SIZE,
            request_timeout_secs: REQUEST_BACKSTOP_SECS,
            ..Config::default()
        };
        let (router, stream) = router::Router::start(stream);
        let session = SftpSession::new_with_config(stream, config).await?;
        Ok(Self {
            shared: Arc::new(Shared {
                session,
                router,
                ended,
                timeout,
                renames: AtomicBool::new(false),
                received,
                _channel: permit,
            }),
        })
    }

    /// Why the connection ended, once it has.
    pub(crate) fn lost_reason(&self) -> Option<Lost> {
        let ended = &self.shared.ended;
        if let Some(lost) = ended.borrow().clone() {
            return Some(lost);
        }
        ended
            .has_changed()
            .is_err()
            .then(|| Lost::Broken("the connection ended".into()))
    }

    /// Resolves once the connection has ended, with why. russh-sftp does
    /// not wake every request waiting for its answer when the session
    /// ends (a write does not), so a transfer races its requests against
    /// this.
    pub(crate) async fn ended(&self) -> Lost {
        let mut ended = self.shared.ended.clone();
        let _ = ended.wait_for(Option::is_some).await;
        self.lost_reason()
            .unwrap_or_else(|| Lost::Broken("the connection ended".into()))
    }

    /// `operation` (a stream's read, write or finish, or several requests),
    /// failing with `stalled(limit)` when the device sends no byte for the
    /// stall limit: the stall rule counts bytes, not the time a request
    /// takes (#164).
    pub(crate) async fn watching<T, E>(
        &self,
        operation: impl Future<Output = Result<T, E>>,
        stalled: impl FnOnce(Duration) -> E,
    ) -> Result<T, E> {
        self.shared.unless_stalled(operation, false, stalled).await
    }

    /// The folder the login lands in, as an absolute path.
    pub async fn home(&self) -> Result<String, FileError> {
        let shared = &self.shared;
        shared
            .guard(shared.session.canonicalize("."))
            .await
            .map_err(|error| shared.failed(error, ".", || "tell its home folder".into()))
    }

    /// `path` as the device names it (its realpath): absolute, without
    /// `.` and `..`.
    pub(crate) async fn canonical(&self, path: &str) -> Result<String, FileError> {
        let shared = &self.shared;
        shared
            .guard(shared.session.canonicalize(path))
            .await
            .map_err(|error| shared.failed(error, path, || format!("find {path}")))
    }

    /// What is in the folder `path`: files, folders and links, hidden ones
    /// included, without `.` and `..`, in the device's order. Read batch by
    /// batch, with [`LIST_MAX_ENTRIES`] and [`LIST_MAX_BATCHES`] applied as
    /// they come (#349): the one listing the tab, folder transfers,
    /// Synchronise and the fetch job use.
    pub async fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, FileError> {
        let shared = &self.shared;
        let failed = |error| self.list_failed(error, path);
        let router = &shared.router;
        let opened = shared
            .guard(router.request(Packet::OpenDir(OpenDir {
                id: router.id(),
                path: path.to_owned(),
            })))
            .await
            .map_err(failed)?;
        let handle = match opened {
            Packet::Handle(handle) => handle.handle,
            Packet::Status(status) => return Err(failed(SftpError::Status(status))),
            _ => return Err(failed(SftpError::UnexpectedPacket)),
        };
        let listed = self.read_listing(path, &handle).await;
        // Closed whatever happened, without waiting for the answer: a
        // device that never gives it delays nothing.
        router.send(Packet::Close(Close {
            id: router.id(),
            handle,
        }));
        listed
    }

    /// A failed listing request in the app's words: an answer that is not
    /// SFTP's, or not the kind asked for, is the device's doing, not the
    /// end of the session.
    fn list_failed(&self, error: SftpError, path: &str) -> FileError {
        match error {
            SftpError::UnexpectedPacket => FileError::Refused {
                action: format!("list {path}"),
                message: "its answer was not a listing".into(),
            },
            error => self.shared.failed(error, path, || format!("list {path}")),
        }
    }

    /// The entries of the open folder `handle`, batch by batch.
    async fn read_listing(&self, path: &str, handle: &str) -> Result<Vec<RemoteEntry>, FileError> {
        let shared = &self.shared;
        let failed = |error| self.list_failed(error, path);
        let router = &shared.router;
        let mut entries = Vec::new();
        let mut name_bytes = 0usize;
        let too_large = |what: String| FileError::ListingTooLarge {
            path: path.to_owned(),
            what,
        };
        for _ in 0..LIST_MAX_BATCHES {
            let batch = shared
                .guard(router.request(Packet::ReadDir(ReadDir {
                    id: router.id(),
                    handle: handle.to_owned(),
                })))
                .await
                .map_err(failed)?;
            let files = match batch {
                Packet::Name(name) => name.files,
                Packet::Status(status) if status.status_code == StatusCode::Eof => {
                    return Ok(entries)
                }
                Packet::Status(status) => return Err(failed(SftpError::Status(status))),
                _ => return Err(failed(SftpError::UnexpectedPacket)),
            };
            for file in files {
                if matches!(file.filename.as_str(), "." | "..") {
                    continue;
                }
                if entries.len() >= LIST_MAX_ENTRIES {
                    return Err(FileError::TooManyEntries {
                        path: path.to_owned(),
                        limit: LIST_MAX_ENTRIES,
                    });
                }
                if file.filename.len() > LIST_MAX_NAME {
                    return Err(too_large(format!(
                        "a name longer than {LIST_MAX_NAME} bytes"
                    )));
                }
                name_bytes += file.filename.len();
                if name_bytes > LIST_MAX_NAME_BYTES {
                    return Err(too_large(format!(
                        "more than {} MiB of names",
                        LIST_MAX_NAME_BYTES / (1024 * 1024)
                    )));
                }
                entries.push(RemoteEntry::new(file.filename, &file.attrs));
            }
        }
        Err(FileError::EndlessListing {
            path: path.to_owned(),
            batches: LIST_MAX_BATCHES,
        })
    }

    /// The file or folder `path` (what a link points to, for a link).
    pub async fn stat(&self, path: &str) -> Result<RemoteEntry, FileError> {
        let shared = &self.shared;
        let metadata = shared
            .guard(shared.session.metadata(path))
            .await
            .map_err(|error| {
                shared.failed(error, path, || format!("read the details of {path}"))
            })?;
        Ok(RemoteEntry::new(last_part(path), &metadata))
    }

    /// What the device says of `path` (what a link points to), as it says
    /// it: mode, owner and group, size and times.
    pub(crate) async fn attributes(&self, path: &str) -> Result<Metadata, FileError> {
        let shared = &self.shared;
        shared
            .guard(shared.session.metadata(path))
            .await
            .map_err(|error| shared.failed(error, path, || format!("read the details of {path}")))
    }

    /// Whether a rename went through on this connection.
    pub(crate) fn renames_known(&self) -> bool {
        self.shared.renames.load(Ordering::Relaxed)
    }

    pub(crate) fn note_renames(&self) {
        self.shared.renames.store(true, Ordering::Relaxed);
    }

    /// The bytes free to this login in the file system of `path`, where the
    /// device says (the OpenSSH statvfs extension).
    pub(crate) async fn free_bytes(&self, path: &str) -> Result<Option<u64>, FileError> {
        Ok(self.space(path).await?.map(|space| space.free))
    }

    /// The free and total space of the file system holding the folder
    /// `path`, where the device says: `Ok(None)` when it does not offer
    /// the OpenSSH `statvfs@openssh.com` extension (#167). Never a guess.
    pub async fn space(&self, path: &str) -> Result<Option<Space>, FileError> {
        let shared = &self.shared;
        let info = shared
            .guard(shared.session.fs_info(path))
            .await
            .map_err(|error| {
                shared.failed(error, path, || format!("ask the free space of {path}"))
            })?;
        Ok(info.and_then(|info| space_of(&info)))
    }

    /// Sets the permission bits of `path`.
    pub(crate) async fn set_mode(&self, path: &str, mode: u32) -> Result<(), FileError> {
        let shared = &self.shared;
        let metadata = Metadata {
            permissions: Some(mode & 0o7777),
            ..Metadata::default()
        };
        shared
            .guard(shared.session.set_metadata(path, metadata))
            .await
            .map_err(|error| {
                shared.failed(error, path, || format!("set the permissions of {path}"))
            })
    }

    /// Sets the modification time of `path` (its access time too: the
    /// protocol sets both together), to the second.
    pub(crate) async fn set_modified(&self, path: &str, time: SystemTime) -> Result<(), FileError> {
        let shared = &self.shared;
        let seconds = time
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|since| u32::try_from(since.as_secs()).ok())
            .ok_or_else(|| FileError::Refused {
                action: format!("set the time of {path}"),
                message: "that time cannot be set".into(),
            })?;
        let metadata = Metadata {
            atime: Some(seconds),
            mtime: Some(seconds),
            ..Metadata::default()
        };
        shared
            .guard(shared.session.set_metadata(path, metadata))
            .await
            .map_err(|error| shared.failed(error, path, || format!("set the time of {path}")))
    }

    /// The file, folder or link `path` itself (a link is not followed).
    pub(crate) async fn lstat(&self, path: &str) -> Result<RemoteEntry, FileError> {
        let shared = &self.shared;
        let metadata = shared
            .guard(shared.session.symlink_metadata(path))
            .await
            .map_err(|error| {
                shared.failed(error, path, || format!("read the details of {path}"))
            })?;
        Ok(RemoteEntry::new(last_part(path), &metadata))
    }

    /// Whether `path` exists (for telling what a bare failure meant).
    async fn exists(&self, path: &str) -> bool {
        self.shared
            .guard(self.shared.session.symlink_metadata(path))
            .await
            .is_ok()
    }

    /// Makes the folder `path`.
    pub async fn make_folder(&self, path: &str) -> Result<(), FileError> {
        let shared = &self.shared;
        let made = shared.guard(shared.session.create_dir(path)).await;
        match made {
            Ok(()) => Ok(()),
            Err(error) => {
                let error = shared.failed(error, path, || format!("make the folder {path}"));
                if matches!(error, FileError::Refused { .. }) && self.exists(path).await {
                    return Err(FileError::AlreadyExists { path: path.into() });
                }
                Err(error)
            }
        }
    }

    /// Renames (or moves) `from` to `to`. A file or folder already called
    /// `to` is [`FileError::AlreadyExists`], and nothing changes: SFTP has
    /// no replacing rename on every device.
    pub async fn rename(&self, from: &str, to: &str) -> Result<(), FileError> {
        let shared = &self.shared;
        match shared.guard(shared.session.rename(from, to)).await {
            Ok(()) => Ok(()),
            Err(error) => {
                let error = shared.failed(error, from, || format!("rename {from} to {to}"));
                if matches!(error, FileError::Refused { .. }) && self.exists(to).await {
                    return Err(FileError::AlreadyExists { path: to.into() });
                }
                Err(error)
            }
        }
    }

    /// Deletes the file `path`.
    pub async fn delete_file(&self, path: &str) -> Result<(), FileError> {
        let shared = &self.shared;
        shared
            .guard(shared.session.remove_file(path))
            .await
            .map_err(|error| shared.failed(error, path, || format!("delete the file {path}")))
    }

    /// Deletes the folder `path`, which must be empty
    /// ([`FileError::NotEmpty`] otherwise).
    pub async fn delete_folder(&self, path: &str) -> Result<(), FileError> {
        let shared = &self.shared;
        match shared.guard(shared.session.remove_dir(path)).await {
            Ok(()) => Ok(()),
            Err(error) => {
                let error = shared.failed(error, path, || format!("delete the folder {path}"));
                if matches!(error, FileError::Refused { .. })
                    && self
                        .list(path)
                        .await
                        .is_ok_and(|entries| !entries.is_empty())
                {
                    return Err(FileError::NotEmpty { path: path.into() });
                }
                Err(error)
            }
        }
    }

    /// Opens the file `path` for reading, as a stream.
    pub async fn open_read(&self, path: &str) -> Result<RemoteReader, FileError> {
        let shared = &self.shared;
        let file = shared
            .guard(shared.session.open(path))
            .await
            .map_err(|error| shared.failed(error, path, || format!("open {path}")))?;
        Ok(RemoteReader {
            file,
            path: path.into(),
            stall: Stall::new(shared),
            shared: shared.clone(),
        })
    }

    /// Opens the file `path` for reading from `offset`.
    pub(crate) async fn open_read_at(
        &self,
        path: &str,
        offset: u64,
    ) -> Result<RemoteReader, FileError> {
        let mut reader = self.open_read(path).await?;
        if offset > 0 {
            let shared = &self.shared;
            let seeking = async { reader.file.seek(io::SeekFrom::Start(offset)).await };
            shared
                .unless_stalled(seeking, false, |_| io::Error::from(io::ErrorKind::TimedOut))
                .await
                .map_err(|error| shared.stream_failed(error, path, "read"))
                .map_err(file_error)?;
        }
        Ok(reader)
    }

    /// Opens the file `path` for writing from `offset`, keeping what is
    /// there (a part to go on from): an error if it is not there.
    pub(crate) async fn open_write_at(
        &self,
        path: &str,
        offset: u64,
    ) -> Result<RemoteWriter, FileError> {
        let shared = &self.shared;
        let mut file = shared
            .guard(shared.session.open_with_flags(path, OpenFlags::WRITE))
            .await
            .map_err(|error| shared.failed(error, path, || format!("open {path}")))?;
        file.seek(io::SeekFrom::Start(offset))
            .await
            .map_err(|error| shared.stream_failed(error, path, "write"))
            .map_err(file_error)?;
        Ok(RemoteWriter {
            file,
            path: path.into(),
            stall: Stall::new(shared),
            shared: shared.clone(),
        })
    }

    /// Creates the file `path` (emptying one of that name), for writing, as
    /// a stream. [`RemoteWriter::finish`] waits for the device to have
    /// taken everything written.
    pub async fn create(&self, path: &str) -> Result<RemoteWriter, FileError> {
        self.create_with(path, Metadata::empty()).await
    }

    /// [`Self::create`], asking the device for the permission bits `mode`
    /// (0o777) from the start.
    pub(crate) async fn create_as(&self, path: &str, mode: u32) -> Result<RemoteWriter, FileError> {
        let attributes = Metadata {
            permissions: Some(mode & 0o777),
            ..Metadata::empty()
        };
        self.create_with(path, attributes).await
    }

    async fn create_with(
        &self,
        path: &str,
        attributes: Metadata,
    ) -> Result<RemoteWriter, FileError> {
        let shared = &self.shared;
        let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
        let opening = shared
            .session
            .open_with_flags_and_attributes(path, flags, attributes);
        let file = shared
            .guard(opening)
            .await
            .map_err(|error| shared.failed(error, path, || format!("create {path}")))?;
        Ok(RemoteWriter {
            file,
            path: path.into(),
            stall: Stall::new(shared),
            shared: shared.clone(),
        })
    }
}

/// The stall rule for a stream's own polls: while a poll waits, the clock
/// restarts at every byte the device sends; with none for the stall limit
/// the poll fails as timed out. (The request timeout of russh-sftp is only
/// a backstop, #164.)
struct Stall {
    sleep: Pin<Box<tokio::time::Sleep>>,
    seen: u64,
    /// Whether the last poll was left waiting (the clock runs).
    waiting: bool,
    /// The requests sent from the moment the stream began waiting: when
    /// the device answers one of them while the stream still waits, the
    /// stream's own request was passed over.
    from: u64,
    /// When the stream was first seen passed over in this wait.
    passed: Option<tokio::time::Instant>,
}

impl Stall {
    fn new(shared: &Shared) -> Self {
        Self {
            sleep: Box::pin(tokio::time::sleep(shared.timeout)),
            seen: shared.received.load(Ordering::Acquire),
            waiting: false,
            from: shared.router.sent(),
            passed: None,
        }
    }

    /// The operation `poll` is waiting on, or its result; `Ready(Err)` when
    /// the device has gone quiet for the stall limit, or has answered
    /// requests sent after the stream began waiting while leaving the
    /// stream's own unanswered for the stall limit (#359).
    fn watch<T>(
        &mut self,
        shared: &Shared,
        cx: &mut Context<'_>,
        poll: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let now = shared.received.load(Ordering::Acquire);
        let limit = shared.timeout;
        if poll.is_ready() {
            self.waiting = false;
            return poll;
        }
        if !self.waiting {
            self.from = shared.router.sent();
            self.passed = None;
        }
        if !self.waiting || now != self.seen {
            self.waiting = true;
            self.seen = now;
            let at = tokio::time::Instant::now() + limit;
            let at = self.passed.map_or(at, |passed| at.min(passed + limit));
            self.sleep.as_mut().reset(at);
        }
        loop {
            match self.sleep.as_mut().poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(()) => {
                    let timed_out = Poll::Ready(Err(io::Error::from(io::ErrorKind::TimedOut)));
                    let clock = tokio::time::Instant::now();
                    if self.passed.is_none() && shared.router.answered_since(self.from) {
                        self.passed = Some(clock);
                    }
                    if self.passed.is_some_and(|passed| clock >= passed + limit) {
                        return timed_out;
                    }
                    let now = shared.received.load(Ordering::Acquire);
                    if now == self.seen {
                        return timed_out;
                    }
                    self.seen = now;
                    let at = clock + limit;
                    let at = self.passed.map_or(at, |passed| at.min(passed + limit));
                    self.sleep.as_mut().reset(at);
                }
            }
        }
    }
}

/// A file on the device, being read. Its errors carry a [`FileError`]
/// (`io::Error::get_ref`).
pub struct RemoteReader {
    file: File,
    path: String,
    shared: Arc<Shared>,
    stall: Stall,
}

impl AsyncRead for RemoteReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.file).poll_read(cx, buf);
        this.stall
            .watch(&this.shared, cx, polled)
            .map_err(|error| this.shared.stream_failed(error, &this.path, "read"))
    }
}

/// A file on the device, being written. Its errors carry a [`FileError`]
/// (`io::Error::get_ref`).
pub struct RemoteWriter {
    file: File,
    path: String,
    shared: Arc<Shared>,
    stall: Stall,
}

impl RemoteWriter {
    /// Waits until the device has taken everything written, and closes
    /// the file. Dropping the writer instead closes it without waiting.
    pub async fn finish(mut self) -> Result<(), FileError> {
        self.shutdown().await.map_err(file_error)
    }
}

impl AsyncWrite for RemoteWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.file).poll_write(cx, buf);
        this.stall
            .watch(&this.shared, cx, polled)
            .map_err(|error| this.shared.stream_failed(error, &this.path, "write"))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.file).poll_flush(cx);
        this.stall
            .watch(&this.shared, cx, polled)
            .map_err(|error| this.shared.stream_failed(error, &this.path, "write"))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.file).poll_shutdown(cx);
        this.stall
            .watch(&this.shared, cx, polled)
            .map_err(|error| this.shared.stream_failed(error, &this.path, "write"))
    }
}

/// The SFTP channel's stream, noting whether the device sent anything:
/// a channel closed before a byte came back means no SFTP.
struct Answered<S> {
    inner: S,
    answered: Arc<AtomicBool>,
    /// Counts every byte read from the device ([`Shared::received`]).
    received: Arc<AtomicU64>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Answered<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(polled, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            self.answered.store(true, Ordering::Release);
            let read = (buf.filled().len() - before) as u64;
            self.received.fetch_add(read, Ordering::AcqRel);
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Answered<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod space_tests {
    use super::{space_of, Space};
    use russh_sftp::extensions::Statvfs;

    fn answer(block_size: u64, fragment_size: u64) -> Statvfs {
        Statvfs {
            block_size,
            fragment_size,
            blocks: 100,
            blocks_free: 40,
            blocks_avail: 30,
            inodes: 0,
            inodes_free: 0,
            inodes_avail: 0,
            fs_id: 0,
            flags: 0,
            name_max: 255,
        }
    }

    #[test]
    fn the_fragment_size_is_the_unit() {
        assert_eq!(
            space_of(&answer(4096, 512)),
            Some(Space {
                free: 30 * 512,
                total: 100 * 512
            })
        );
    }

    #[test]
    fn a_zero_fragment_size_falls_back_to_the_block_size() {
        assert_eq!(
            space_of(&answer(4096, 0)),
            Some(Space {
                free: 30 * 4096,
                total: 100 * 4096
            })
        );
    }

    #[test]
    fn with_neither_size_the_space_is_unknown() {
        assert_eq!(space_of(&answer(0, 0)), None);
    }
}
