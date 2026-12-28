//! Browsing a device's files, as the Files tab does (#103): a file
//! connection opened attended, SFTP on it, the listing of one folder at a
//! time, and the few changes made on the device (rename, delete, new
//! folder). [`FileBrowsers`] holds every open browser by id, so the shell
//! only passes commands and events through.
//!
//! Each browser belongs to a host (the tab's): its transfers (#106) go
//! through the transfer engine under that host, so they outlive a browser
//! lost and opened again, and end when the host is closed
//! ([`FileBrowsers::close_host`]). A device without SFTP gives a browser
//! that only sends and fetches by path, over SCP, holding no connection
//! between transfers ([`BrowserEvent::TransferOnly`]). Each of those
//! transfers connects attended (#109): what its login asks comes out as the
//! browser's `HostKey` and `Prompt` events and is answered with the same
//! commands as the browser's own login.
//!
//! A login the user typed ([`FileBrowsers::open_session`]) is kept beside
//! the browser until it is closed, so that connecting again need not ask
//! for it (#453), by the rule of the Port forwards tab (`kept_login.rs`):
//! it goes to another address only once the user says yes
//! ([`FileBrowsers::again`]), and it is dropped, to be typed again, once a
//! device may have refused it, a transfer's login included, and when the
//! vault locks.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::mpsc;

pub(super) mod edit;
mod folder;
mod hand_out;
mod permissions;
mod sync;
pub use edit::{
    sweep_edit_scratch, EditError, EditFormat, EditOpened, FileVersion, LineEnding, SaveOptions,
    SaveOutcome, TextEncoding, EDIT_MAX_BYTES, SCRATCH_KEPT,
};
pub use folder::{
    FolderFailure, FolderPlan, FolderRunId, FolderStarted, FolderSummary, PlanId, Skipped,
    FOLDER_MAX_FILES, FOLDER_MAX_FOLDERS, SHOWN_MAX,
};
pub use hand_out::{HandOut, HandOutError, HandedOut, OfferedFile, Piece, PIECE_NAME_MAX};
pub use permissions::Permissions;
pub use sync::{Side, SyncDelete, SyncItem, SyncMode, SyncPlan, SyncReason};

use super::dir_listing::{self, DirAnswer};
use super::recorded::{Change, DeviceRecord};
use super::sftp::{EntryKind, FileError, RemoteEntry, Sftp, Space, StartError};
use super::transfer::{
    Connect, ConnectFailure, Connecting, Direction, Hashes, Link, Outcome, Partial, Presence,
    ResumeError, ResumeOffer, SizeCheck, Status, Transfer, TransferError, TransferId,
    TransferWatch, Transfers, PARALLEL_DEFAULT,
};
use super::verify::{run_over, ChecksumMismatch, UploadCheck, Verification};
use super::{Files, Protocol, Scp};
use crate::credentials::{AddressChange, Profiles};
use crate::known_hosts::KnownHosts;
use crate::logging::{ActionRecord, FileChangeKind};
use crate::platform::{built_in_platform, PlatformDefinition};
use crate::session::connection::{ConnectError, FileConnection, OpeningEvent};
use crate::session::kept_login::KeptLogin;
use crate::session::{
    device_text, HostKeyDecision, HostKeyQuestion, HostSession, LockGate, LoginPrompt, QuestionId,
    ReconnectRefused, Reply, SessionTarget, SshTarget,
};
use crate::workspace::HostMove;

/// How long a closed browser's connection stays for its host's cancelled
/// transfer to clean up (remove its partial file).
const CLOSE_WAIT: Duration = Duration::from_secs(30);

/// Which browser a command is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct BrowserId(pub u64);

/// One folder's contents: folders first, then files, each by name (hidden
/// ones included).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listing {
    /// The folder, as the device writes it (absolute when it says so).
    pub folder: String,
    /// The folder above it; `None` at the top.
    pub parent: Option<String>,
    pub entries: Vec<RemoteEntry>,
}

/// What a browser reports, in order: its questions while it logs in, then
/// one of `Connected`, `NoSftp` or `Failed`; after `Connected`, `Lost` when
/// the connection ends (not when it is closed).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BrowserEvent {
    /// An untrusted host key: decide with [`FileBrowsers::decide_host_key`].
    HostKey { question: HostKeyQuestion },
    /// A login question: [`FileBrowsers::answer`] or [`FileBrowsers::cancel`].
    Prompt { prompt: LoginPrompt },
    /// Something the login tells the user, that ends nothing: a key
    /// passphrase that could not be saved in the profile (#121). The tab
    /// shows it. Never a secret.
    Notice { text: String },
    /// What the login waits for before it can go on, in plain words (a
    /// touch of the security key, #124); no `text` once that is over. After
    /// `TransferOnly`, the login of a transfer's connection.
    Waiting { text: Option<String> },
    /// Logged in, SFTP started, the starting folder listed. `notice` says
    /// why it is not the folder asked for, when it is not. `kept`: the
    /// login the user typed got in, and is kept to connect again
    /// ([`FileBrowsers::again`]).
    Connected {
        listing: Listing,
        notice: Option<String>,
        kept: bool,
    },
    /// Logged in, but the device offers no SFTP (to this account): the
    /// browser sends and fetches by path over SCP, connecting for each
    /// transfer, and holds no connection meanwhile. `reason` says why there
    /// is no SFTP, `hint` how to get a listing (Junos), `folder` is the
    /// folder it was asked to start in (the platform's file folder).
    /// `kept`: as for `Connected`.
    TransferOnly {
        reason: String,
        hint: Option<String>,
        folder: Option<String>,
        /// A folder can be read with the platform's `dir`, when the user
        /// asks for it ([`FileBrowsers::list_by_command`], #689).
        lists: bool,
        kept: bool,
    },
    /// It could not be opened (cancelled included): why. `kept`: the login
    /// the user typed is kept to connect again, as nothing of it was
    /// refused; otherwise it is dropped, as another try could lock the
    /// account.
    Failed { reason: String, kept: bool },
    /// The connection ended: why. After `TransferOnly`, which holds none:
    /// the login its transfers connect with was dropped (the vault was
    /// locked, or the device refused it to a transfer), and they wait for
    /// the next browser. `kept`: as for `Connected`.
    Lost { reason: String, kept: bool },
    /// After `TransferOnly`: the question asked for a transfer's
    /// connection is no longer open, though nobody answered it (the
    /// transfer was cancelled, or its connection gave up). The tab takes it
    /// off.
    QuestionClosed,
}

/// Why a browser command failed, in the app's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowseError {
    /// The session to browse is not an SSH one.
    #[error("files go over SSH, and this is not an SSH connection")]
    NotSsh,
    /// The browser is not connected (still logging in, lost, or closed).
    #[error("not connected")]
    NotConnected,
    #[error("{reason}")]
    BadName { reason: String },
    #[error("{0}")]
    File(#[from] FileError),
    /// A mode that is not up to four octal digits (#167).
    #[error("{reason}")]
    BadMode { reason: String },
    /// The device took a new mode, but asking what it holds now failed
    /// (#167): the change was made.
    #[error("the permissions were changed, but reading them back failed: {reason}")]
    ChangedNotRead { reason: String },
    /// A transfer cannot go on from where it stopped.
    #[error("{0}")]
    Resume(#[from] ResumeError),
    /// A folder the device says it has no room for (#165).
    #[error("the device has {free} bytes free and the folder is {needed} bytes: it may not fit. Nothing was sent")]
    NoRoom { free: u64, needed: u64 },
    /// `dir` gave no answer to read (#689).
    #[error("{folder} was not listed: {reason}")]
    NotListed { folder: String, reason: String },
}

/// How long `dir` may take on the device, and how long the device may say
/// nothing meanwhile (#689).
const DIR_LIMIT: Duration = Duration::from_secs(120);
const DIR_QUIET: Duration = Duration::from_secs(30);

/// How much of an answer that was not understood the tab shows.
const DIR_TEXT_MAX: usize = 64 * 1024;

/// Whether hosts on `platform` answer `dir` as [`super::dir_listing`] reads
/// it.
fn has_dir(platform: Option<&PlatformDefinition>) -> bool {
    platform.is_some_and(|platform| platform.name.eq_ignore_ascii_case("ios"))
}

enum Command {
    Answer(Reply<Vec<String>>),
    Decide(Reply<HostKeyDecision>),
    Cancel,
}

/// A connected browser's connection and SFTP on it. SFTP goes first.
struct Browser {
    sftp: Sftp,
    connection: Arc<FileConnection>,
    host: HostName,
    record: Arc<DeviceRecord>,
    /// The last request was answered as if SFTP were over ([`Self::recorded`]).
    over: AtomicBool,
}

/// What changes the device over SFTP, but for transfers: only through these, so
/// that each is recorded (#616).
impl Browser {
    /// Makes the folder `path`.
    async fn make_folder(&self, path: &str) -> Result<(), FileError> {
        let change = Change::of(FileChangeKind::NewFolder, path);
        self.recorded(&change, self.sftp.make_folder(path)).await
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), FileError> {
        let change = Change::renamed(from, to);
        self.recorded(&change, self.sftp.rename(from, to)).await
    }

    /// Deletes the empty folder `path`.
    async fn delete_folder(&self, path: &str) -> Result<(), FileError> {
        let change = Change::of(FileChangeKind::Delete, path);
        self.recorded(&change, self.sftp.delete_folder(path)).await
    }

    /// Deletes the file or link at `path`, and the note that the file's upload
    /// failed its check (#522), which `link` keeps. A note is of the file a link
    /// leads to, which stays when the link goes, and so does its note.
    async fn delete_file(&self, link: &Link, path: &str) -> Result<(), FileError> {
        // Read first: a device may not say the path of a file that is gone.
        let mut note = link.upload_note(path).await.ok().flatten();
        if note.is_some()
            && !matches!(self.sftp.lstat(path).await, Ok(entry) if entry.kind == EntryKind::File)
        {
            note = None;
        }
        let change = Change::of(FileChangeKind::Delete, path);
        self.recorded(&change, self.sftp.delete_file(path)).await?;
        if let Some(note) = note {
            link.forget_upload(&note.path).await;
        }
        Ok(())
    }

    async fn set_mode(&self, path: &str, mode: u32) -> Result<(), FileError> {
        let change = Change::permissions(path, mode);
        self.recorded(&change, self.sftp.set_mode(path, mode)).await
    }

    /// Records what `request`, which makes `change`, comes to.
    async fn recorded(
        &self,
        change: &Change<'_>,
        request: impl Future<Output = Result<(), FileError>>,
    ) -> Result<(), FileError> {
        // What is left of a folder or a synchronisation is asked for though
        // SFTP is over, and is never sent. One such answer alone does not say
        // so: a device can give it to a request and go on.
        let over = self.over.load(Ordering::Acquire) || self.sftp.lost_reason().is_some();
        let answer = request.await;
        let unsent = matches!(
            &answer,
            Err(FileError::ConnectionLost | FileError::SessionEnded)
        );
        if !(over && unsent) {
            self.record.answered(&self.host.get(), change, &answer);
        }
        self.over.store(unsent, Ordering::Release);
        answer
    }
}

/// What a browser has once logged in: SFTP (listing and transfers), or
/// only the SCP link (transfers by path).
#[derive(Default)]
struct Reach {
    browser: Option<Arc<Browser>>,
    link: Option<Link>,
}

struct Slot {
    host: HostName,
    commands: mpsc::UnboundedSender<Command>,
    task: tokio::task::JoinHandle<()>,
    open: Arc<Mutex<Reach>>,
    /// Whether an SCP transfer's question is open over this browser.
    asking: Arc<AtomicBool>,
    /// How the browser's uploads are checked on the device (#166).
    check: UploadCheck,
    /// Its folders can be read with `dir` (#689).
    dir: bool,
    /// The browser is closed, though its slot may live on for a cancelled
    /// transfer: a listing going on ends.
    gone: tokio::sync::watch::Sender<bool>,
    /// Its transfers give the finished file its source's modification time
    /// (#167). On as it starts.
    keep_times: Arc<AtomicBool>,
    /// Its SCP transfers send the file's time too (`scp -p`). Off as it
    /// starts: a device's `scp` may refuse the flag (#167).
    keep_times_scp: Arc<AtomicBool>,
    /// The window whose tab it serves, once named ([`FileBrowsers::set_owner`]).
    owner: Option<u64>,
    /// The login the user typed for it, to connect again.
    typed: KeptLogin,
}

/// The id of a browser's host, shared by the browser's slot and its login.
/// Whoever acts on the host's transfers by its id holds this meanwhile
/// ([`HostName::lock`]), so that a rename (#463,
/// [`FileBrowsers::move_hosts`]) comes before or after, never between.
#[derive(Clone)]
struct HostName(Arc<Mutex<String>>);

impl HostName {
    fn new(host: &str) -> Self {
        Self(Arc::new(Mutex::new(host.to_owned())))
    }

    fn lock(&self) -> MutexGuard<'_, String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is(&self, host: &str) -> bool {
        *self.lock() == host
    }

    fn get(&self) -> String {
        self.lock().clone()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How a browser starts and sends ([`FileBrowsers::open_session`]).
#[derive(Debug, Clone, Default)]
pub struct BrowseSettings<'a> {
    /// The folder it starts in, as for [`FileBrowsers::open`].
    pub start: Option<String>,
    /// The host's platform, for the hint after a fall back to SCP.
    pub platform: Option<&'a PlatformDefinition>,
    /// How its uploads are checked on the device once sent (#166).
    pub check: UploadCheck,
}

/// The numbers of an upload that does not fit (#167).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct NotEnoughSpace {
    /// Bytes the device says are free in the folder.
    pub free: u64,
    /// Bytes the file needs.
    pub needed: u64,
}

/// A transfer a browser added, as the Files tab lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    pub id: TransferId,
    pub direction: Direction,
    /// The file's name (the last part of its path).
    pub name: String,
    /// The path on the device.
    pub remote: String,
    /// The local file.
    pub local: PathBuf,
    /// The name a download gets here when its own was taken, by a file it
    /// may not replace or by another download on its way (#524).
    pub saved_as: Option<String>,
    /// What to tell the user when the transfer fails or is cancelled and
    /// cannot go on from where it stopped: over SCP, that it starts again
    /// (#164). `None` over SFTP.
    pub resume_note: Option<String>,
}

/// A transfer's [`Status`] as the Files tab shows it: the outcome's parts
/// in the app's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TransferState {
    Waiting,
    /// Connecting for the transfer (SCP).
    Connecting,
    Running {
        done: u64,
        total: Option<u64>,
    },
    /// Sent, and being checked on the device (#166).
    Verifying,
    Done {
        bytes: u64,
        /// An upload's local file.
        hashes: Option<Hashes>,
        /// Whether the size was checked, in words.
        size: String,
        checked: bool,
        /// How it came to be at its name, in words, when that is worth
        /// saying (#168): the old file removed just before the rename, an
        /// SCP upload written in place.
        placed: Option<String>,
        /// What the check on the device said (#166).
        verification: Verification,
        /// Why the file's modification time was not kept, when it was
        /// asked to be and was not (#167).
        time: Option<String>,
        /// A resume that sent the whole file again, its part being no
        /// longer the file's (#359): why.
        restarted: Option<String>,
    },
    Failed {
        /// The device's words, or the app's.
        reason: String,
        /// An upload the device could only take by overwriting the file in
        /// place, which it was not allowed to (#168): sent again with
        /// `send_in_place`, it goes.
        in_place_only: bool,
        /// An upload the device said it has no room for, before a byte was
        /// sent (#167): the numbers for the question; `send_anyway` sends it.
        not_enough_space: Option<NotEnoughSpace>,
        /// The app's hint for that refusal, apart from it.
        hint: Option<String>,
        /// What was left behind.
        partial: String,
        /// The partial file was kept: the transfer can go on from it
        /// (`resume`, after `check_resume`) (#164).
        resumable: bool,
        /// For an upload whose checksum on the device differs: both
        /// values (#166).
        checksum: Option<ChecksumMismatch>,
        /// A synchronisation's copy left out because its target changed
        /// since the comparison (#359): not a failure, and the run's
        /// summary counts it as left out.
        left_out: bool,
    },
    Cancelled {
        partial: String,
        /// As for `Failed`.
        resumable: bool,
    },
}

impl From<&Status> for TransferState {
    fn from(status: &Status) -> Self {
        match status {
            Status::Waiting => Self::Waiting,
            Status::Connecting => Self::Connecting,
            Status::Running { done, total } => Self::Running {
                done: *done,
                total: *total,
            },
            Status::Verifying => Self::Verifying,
            Status::Finished(Outcome::Done(done)) => Self::Done {
                bytes: done.bytes,
                hashes: done.hashes.clone(),
                size: done.size.to_string(),
                checked: done.size == SizeCheck::Checked,
                placed: done.placed.note(),
                verification: done.verification.clone(),
                time: done.time.note(),
                restarted: done.restarted.clone(),
            },
            Status::Finished(Outcome::Failed { error, partial }) => Self::Failed {
                reason: error.to_string(),
                in_place_only: matches!(
                    error,
                    TransferError::OnlyInPlace { .. }
                        | TransferError::LinkInPlace { .. }
                        | TransferError::NoCopyBehindLink { .. }
                        | TransferError::NoRoomForCopy { .. }
                ),
                not_enough_space: match error {
                    TransferError::NotEnoughSpace { free, needed, .. } => Some(NotEnoughSpace {
                        free: *free,
                        needed: *needed,
                    }),
                    _ => None,
                },
                hint: match error {
                    TransferError::Scp(error) => error.hint().map(str::to_owned),
                    _ => None,
                },
                partial: partial.to_string(),
                resumable: matches!(partial, Partial::Kept { .. }),
                checksum: match error {
                    TransferError::ChecksumDiffers {
                        algorithm,
                        sent,
                        device,
                    } => Some(ChecksumMismatch {
                        algorithm: *algorithm,
                        sent: sent.clone(),
                        device: device.clone(),
                    }),
                    _ => None,
                },
                left_out: matches!(
                    error,
                    TransferError::TargetChanged { .. } | TransferError::UploadUnproven { .. }
                ),
            },
            Status::Finished(Outcome::Cancelled { partial }) => Self::Cancelled {
                partial: partial.to_string(),
                resumable: matches!(partial, Partial::Kept { .. }),
            },
        }
    }
}

/// Follows a transfer for the interface: its state now, then each change,
/// at most one per `every` (states in between are skipped, never the last
/// one). Ends after the last state, or when `send` returns `false`.
pub async fn follow(
    mut watch: TransferWatch,
    every: Duration,
    mut send: impl FnMut(TransferState) -> bool,
) {
    let mut status = watch.latest();
    loop {
        let finished = matches!(status, Status::Finished(_));
        if !send(TransferState::from(&status)) || finished {
            return;
        }
        tokio::time::sleep(every).await;
        status = match watch.changed().await {
            Some(status) => status,
            None => return,
        };
    }
}

/// The numbered name a download asked to be saved as `wanted` got, when it
/// is not `wanted` (#524).
fn saved_as(wanted: &Path, local: &Path) -> Option<String> {
    let name = local.file_name().filter(|_| local != wanted)?;
    Some(name.to_string_lossy().into_owned())
}

/// Where a file the device names `name` goes in the local folder `into`,
/// unless the name cannot be one file there. A device names files as it
/// likes: on Unix a backslash or a colon is an ordinary character, while on
/// Windows `..\x`, `C:x` or `\\server\share` would leave `into` or name
/// another computer. Refused on every system by the one rule for a name a
/// device gives ([`crate::names::plain_file_name`], ZMODEM's and the TFTP
/// server's too, #351).
fn local_path(into: &Path, name: &str) -> Result<PathBuf, BrowseError> {
    if let Err(why) = crate::names::plain_file_name(name) {
        return Err(bad_name(&format!(
            "{name} cannot be a file here ({why}): rename it on the device first"
        )));
    }
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(into.join(name)),
        _ => Err(bad_name(&format!(
            "{name} cannot be a file here: rename it on the device first"
        ))),
    }
}

/// [`FileBrowsers::locks`], as it changes.
struct LockSignal(tokio::sync::watch::Sender<u64>);

impl Default for LockSignal {
    fn default() -> Self {
        Self(tokio::sync::watch::channel(0).0)
    }
}

/// The open browsers, by id, and their hosts' transfers. Closing one (or
/// dropping this) closes its connection.
#[derive(Default)]
pub struct FileBrowsers {
    slots: Mutex<HashMap<BrowserId, Slot>>,
    next: AtomicU64,
    transfers: Transfers,
    /// Every host given a transfer, for [`FileBrowsers::close_all`].
    hosts: Mutex<HashSet<String>>,
    /// Folder plans waiting for a yes, and started folders (#165).
    plans: Mutex<HashMap<u64, folder::StoredPlan>>,
    syncs: Mutex<HashMap<u64, sync::StoredSync>>,
    runs: Mutex<HashMap<u64, folder::Run>>,
    next_plan: AtomicU64,
    /// How many times the logins were dropped ([`Self::forget_logins`]):
    /// a browser still logging in at a lock keeps nothing (#96).
    locks: Arc<AtomicU64>,
    /// The same count, for the browsers waiting for the user to follow
    /// (#355: a lock ends a card with a stored login behind it).
    lock_signal: LockSignal,
    /// The transfers each window's tabs added to a host (#167), by window
    /// and host so that a reconnect (a new browser) keeps them: closing the
    /// tab cancels these, and only these, whatever other tabs the host has.
    owned: Mutex<HashMap<(u64, String), Vec<TransferId>>>,
    /// Browsers of a host that is gone, closed because another host was
    /// given its id (#463): their tab closing closes nothing of the other's
    /// ([`FileBrowsers::close_tab`]).
    replaced: Mutex<HashSet<BrowserId>>,
    /// Held while hosts get new ids and while browsers close, so that one
    /// comes after the other. Taken before every other lock here.
    moving: Mutex<()>,
    /// Where the editor's scratch folders go (#359): the app's private
    /// data folder; the system's temporary folder when none was given.
    scratch: Option<PathBuf>,
    /// The folders made there for files handed to other programs (#167).
    stages: Mutex<Vec<PathBuf>>,
    /// Where what is changed on the devices is recorded (#616).
    record: ActionRecord,
}

impl FileBrowsers {
    pub fn new() -> Self {
        Self::default()
    }

    /// As [`Self::new`], with the editor's scratch folders (a device's file
    /// in transit, a configuration often) made in `folder`, the app's
    /// private data folder, instead of the system's temporary folder
    /// (#359). Old ones a crash left there are removed by
    /// [`sweep_edit_scratch`], which the app runs at start.
    pub fn with_scratch_folder(folder: PathBuf) -> Self {
        Self {
            scratch: Some(folder),
            ..Self::default()
        }
    }

    /// The same, what each browser opened from then on changes on its device
    /// told to `record` (#616).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        self.record = record;
        self
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<BrowserId, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens a browser on the host `host` at `target` (build it with
    /// `Profiles::profile_target` / `prompted_target`), checking host keys
    /// against `known_hosts`. It starts in `start` (the platform's file
    /// folder, or where a reconnect was) or, without one or when that
    /// cannot be listed, in the login's folder. `platform` is the host's,
    /// for the hint after a fall back to SCP. Once connected, `host`'s
    /// waiting transfers go through it. Returns at once; follow the events.
    /// Must be called from within a Tokio runtime.
    pub fn open(
        &self,
        host: &str,
        target: SshTarget,
        known_hosts: KnownHosts,
        start: Option<String>,
        platform: Option<&PlatformDefinition>,
    ) -> (BrowserId, mpsc::UnboundedReceiver<BrowserEvent>) {
        self.open_checking(
            host,
            target,
            known_hosts,
            start,
            platform,
            UploadCheck::Off,
            Vec::new(),
        )
    }

    /// As [`Self::open`], and the browser's uploads are checked on the
    /// device as `check` says once sent (#166; build it with
    /// `Workspace::upload_check`). A host-key question about a host of
    /// `moves` says it moved (#93; `Profiles::address_changes`, worked out
    /// before the target).
    #[allow(clippy::too_many_arguments)]
    pub fn open_checking(
        &self,
        host: &str,
        target: SshTarget,
        known_hosts: KnownHosts,
        start: Option<String>,
        platform: Option<&PlatformDefinition>,
        check: UploadCheck,
        moves: Vec<AddressChange>,
    ) -> (BrowserId, mpsc::UnboundedReceiver<BrowserEvent>) {
        let as_of = self.locks();
        self.open_checking_as_of(
            host,
            target,
            known_hosts,
            start,
            platform,
            check,
            moves,
            as_of,
        )
    }

    /// How many times the logins were dropped so far
    /// ([`Self::forget_logins`]): read it before working the target out,
    /// and give it to [`Self::open_checking_as_of`].
    pub fn locks(&self) -> u64 {
        self.locks.load(Ordering::SeqCst)
    }

    /// [`Self::open_checking`], for a `target` worked out when
    /// [`Self::locks`] was `as_of`: if the logins were dropped since (#96:
    /// the vault was locked), the browser does not go on with it once its
    /// login is made ([`VAULT_LOCKED_WHILE_LOGGING_IN`]).
    #[allow(clippy::too_many_arguments)]
    pub fn open_checking_as_of(
        &self,
        host: &str,
        target: SshTarget,
        known_hosts: KnownHosts,
        start: Option<String>,
        platform: Option<&PlatformDefinition>,
        check: UploadCheck,
        moves: Vec<AddressChange>,
        as_of: u64,
    ) -> (BrowserId, mpsc::UnboundedReceiver<BrowserEvent>) {
        let settings = BrowseSettings {
            start,
            platform,
            check,
        };
        let login = Login {
            target,
            moves,
            typed: KeptLogin::default(),
            note: None,
            workspace: None,
            as_of,
        };
        self.start(host, login, known_hosts, settings)
    }

    /// Opens a browser on the host of `session` (from
    /// [`Profiles::host_session`] or [`Self::again`], worked out when
    /// [`Self::locks`] was `as_of`), as [`Self::open_checking_as_of`] does.
    /// A login the user typed is kept beside it to connect again. `before`:
    /// the tab's browser until now, which this one replaces: it is closed
    /// first. The host's waiting transfers go on through this one, those
    /// added before it was renamed too ([`Self::move_hosts`]).
    pub fn open_session(
        &self,
        session: HostSession,
        known_hosts: KnownHosts,
        settings: BrowseSettings<'_>,
        as_of: u64,
        before: Option<BrowserId>,
    ) -> Result<(BrowserId, mpsc::UnboundedReceiver<BrowserEvent>), BrowseError> {
        let SessionTarget::Ssh(target) = session.target else {
            return Err(BrowseError::NotSsh);
        };
        if let Some(before) = before {
            self.close(before);
        }
        let host = session.origin.host().clone();
        let login = Login {
            target,
            workspace: Some(session.origin.workspace_identity()),
            moves: session.origin.address_moves().to_vec(),
            typed: KeptLogin::of(session.origin),
            note: session.note,
            as_of,
        };
        Ok(self.start(host.as_str(), login, known_hosts, settings))
    }

    /// The session that connects again as the browser `id` did, with the
    /// login the user typed for it, by the rule of a terminal's reconnect
    /// by hand ([`crate::session::Reconnection::work_out_confirmed`],
    /// `confirmed` as there): refused with
    /// [`ReconnectRefused::AddressToConfirm`] while the host is at another
    /// address than the login was typed for, and the browser stays as it
    /// is. Give it to [`Self::open_session`]. `None`: no typed login is
    /// kept.
    pub fn again(
        &self,
        id: BrowserId,
        profiles: &Profiles<'_>,
        confirmed: &[AddressChange],
    ) -> Option<Result<HostSession, ReconnectRefused>> {
        let typed = self.slots().get(&id)?.typed.clone();
        typed.again(profiles, confirmed)
    }

    /// The hosts of `moves` in the workspace at `root` have new ids: the
    /// browsers' typed logins are for the new ones, as sessions' are
    /// ([`crate::session::SessionManager::move_hosts`]), and so are the
    /// browsers of every window and all the hosts' transfers, running,
    /// waiting and ended (#463). Nothing stops or starts again.
    ///
    /// A new id that still has browsers or transfers had them from a host
    /// deleted since (no host moves onto one that is there): those are
    /// closed as with its tab, so that none of them reaches the device of
    /// the host moved there. Within a Tokio runtime, a cancelled upload of
    /// theirs removes its partial file first.
    pub fn move_hosts(&self, root: &Path, moves: &[HostMove]) {
        let to_new: HashMap<&str, &str> = moves
            .iter()
            .map(|host| (host.from.as_str(), host.to.as_str()))
            .filter(|(from, to)| from != to)
            .collect();
        let _moving = self.moving();
        let mut known: HashSet<String> = self.hosts().clone();
        known.extend(self.slots().values().map(|slot| slot.host.get()));
        for taken in to_new.values().filter(|to| !to_new.contains_key(*to)) {
            if known.contains(*taken) {
                self.replace_host(taken);
            }
        }
        // The slots first, then their names, as everywhere.
        let slots = self.slots();
        for slot in slots.values() {
            slot.typed.follow(root, moves);
        }
        let mut names: Vec<MutexGuard<'_, String>> =
            slots.values().map(|slot| slot.host.lock()).collect();
        self.transfers.move_hosts(&to_new);
        let new_id = |host: &str| to_new.get(host).copied().unwrap_or(host).to_owned();
        {
            let mut owned = self.owned();
            for ((window, host), ids) in std::mem::take(&mut *owned) {
                owned
                    .entry((window, new_id(&host)))
                    .or_default()
                    .extend(ids);
            }
        }
        {
            let mut hosts = self.hosts();
            *hosts = hosts.iter().map(|host| new_id(host)).collect();
        }
        for name in &mut names {
            **name = new_id(name);
        }
    }

    fn moving(&self) -> MutexGuard<'_, ()> {
        self.moving.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Closes what the id `host` still has: another host takes it.
    fn replace_host(&self, host: &str) {
        let browsers: Vec<BrowserId> = self
            .slots()
            .iter()
            .filter(|(_, slot)| slot.host.is(host))
            .map(|(id, _)| *id)
            .collect();
        self.replaced
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(browsers);
        self.owned().retain(|(_, owned), _| owned != host);
        self.close_all_of(host);
    }

    fn start(
        &self,
        host: &str,
        login: Login,
        known_hosts: KnownHosts,
        settings: BrowseSettings<'_>,
    ) -> (BrowserId, mpsc::UnboundedReceiver<BrowserEvent>) {
        let Login {
            target,
            moves,
            typed,
            note,
            workspace,
            as_of,
        } = login;
        let record = Arc::new(DeviceRecord {
            record: self.record.clone(),
            workspace,
            address: target.host.clone(),
            port: target.port,
        });
        let id = BrowserId(self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let host = HostName::new(host);
        let (events_tx, events) = mpsc::unbounded_channel();
        let (commands_tx, commands) = mpsc::unbounded_channel();
        let open = Arc::new(Mutex::new(Reach::default()));
        let asking = Arc::new(AtomicBool::new(false));
        if let Some(text) = note {
            let _ = events_tx.send(BrowserEvent::Notice { text });
        }
        // A card with a stored login behind it ends at a lock (#355).
        let lock_gate = target
            .holds_stored_login()
            .then(|| LockGate::new(self.lock_signal.0.subscribe(), as_of));
        let task = tokio::spawn(run(
            Run {
                lock_gate,
                locks: self.locks.clone(),
                as_of,
                key: id.0,
                host: host.clone(),
                transfers: self.transfers.clone(),
                target,
                known_hosts,
                moves,
                start: settings.start,
                platform: settings.platform.cloned(),
                asking: asking.clone(),
                typed: typed.clone(),
                record,
            },
            events_tx,
            commands,
            open.clone(),
        ));
        self.slots().insert(
            id,
            Slot {
                host,
                commands: commands_tx,
                task,
                open,
                asking,
                check: settings.check,
                dir: has_dir(settings.platform),
                gone: tokio::sync::watch::channel(false).0,
                keep_times: Arc::new(AtomicBool::new(true)),
                keep_times_scp: Arc::new(AtomicBool::new(false)),
                owner: None,
                typed: typed.clone(),
            },
        );
        // A lock that came before it was among them.
        if self.locks() != as_of {
            typed.let_go();
        }
        (id, events)
    }

    /// Names the window (any number the caller keeps) whose Files tab the
    /// browser serves (#167), so that closing one window's tab or the window
    /// itself leaves the browsers of another window's tab to the same host
    /// alone ([`Self::close_host_of`], [`Self::close_owner`]).
    pub fn set_owner(&self, id: BrowserId, owner: u64) {
        if let Some(slot) = self.slots().get_mut(&id) {
            slot.owner = Some(owner);
        }
    }

    /// The Files tab of `owner` on `host` closed, and `browser` was its
    /// last browser: as [`Self::close_host_of`], for the host as it is
    /// called now if it was renamed as the tab closed, and nothing at all
    /// if its host was gone and another took the id (#463:
    /// [`Self::move_hosts`] closed it then). A tab that never had a browser
    /// has nothing to close: its id alone may be another host's by now.
    pub fn close_tab(&self, host: &str, owner: u64, browser: BrowserId) {
        let _moving = self.moving();
        let replaced = self
            .replaced
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&browser);
        if replaced {
            return;
        }
        let now = self.slots().get(&browser).map(|slot| slot.host.get());
        self.close_window_of(now.as_deref().unwrap_or(host), owner);
    }

    /// The host's Files tab of `owner` closed (#167): its browsers close and
    /// the transfers they added are cancelled, running and waiting, and
    /// nothing else: another window's tab to the host keeps its connection
    /// and its transfers. Those may run over this tab's connection (the
    /// host's link is the newest browser's): each running transfer holds the
    /// connection it runs on until it ends, and the host's waiting ones go
    /// on over the other tab's (#348). With no other owner on the host this
    /// is [`Self::close_host`]. A cancelled upload removes its partial file
    /// over its own connection first, as for a closed host.
    pub fn close_host_of(&self, host: &str, owner: u64) {
        let _moving = self.moving();
        self.close_window_of(host, owner);
    }

    /// [`Self::close_host_of`], while no host moves.
    fn close_window_of(&self, host: &str, owner: u64) {
        self.prune_owned();
        let (mine, mut others): (Vec<BrowserId>, bool) = {
            let slots = self.slots();
            let mut mine = Vec::new();
            let mut others = false;
            for (id, slot) in slots.iter().filter(|(_, slot)| slot.host.is(host)) {
                if slot.owner == Some(owner) {
                    mine.push(*id);
                } else {
                    others = true;
                }
            }
            (mine, others)
        };
        let ids: Vec<TransferId> = {
            let mut owned = self.owned();
            // A tab of another window that is mid-reconnect has no browser
            // but still has transfers on the host.
            others |= owned
                .keys()
                .any(|(window, other)| *window != owner && other == host);
            owned.remove(&(owner, host.to_owned())).unwrap_or_default()
        };
        if !others {
            return self.close_all_of(host);
        }
        for id in &ids {
            self.transfers.cancel_closing(*id);
        }
        let closing: Vec<(BrowserId, Slot)> = {
            let mut all = self.slots();
            mine.iter()
                .filter_map(|id| take(&mut all, *id).map(|slot| (*id, slot)))
                .collect()
        };
        // Released with the slots unlocked: the host's link goes to a
        // browser still open on it.
        let slots: Vec<Slot> = closing
            .into_iter()
            .map(|(id, slot)| {
                self.release(id, &slot);
                slot
            })
            .collect();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return drop(slots);
        };
        let transfers = self.transfers.clone();
        let host = host.to_owned();
        runtime.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_WAIT, async {
                while ids.iter().any(|id| transfers.is_active(*id)) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                while transfers.discarding(&host) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await;
            drop(slots);
        });
    }

    /// The window `owner` is gone (#167): every host it had a browser on is
    /// closed for it ([`Self::close_host_of`]).
    pub fn close_owner(&self, owner: u64) {
        let _moving = self.moving();
        let mut hosts: HashSet<String> = self
            .slots()
            .values()
            .filter(|slot| slot.owner == Some(owner))
            .map(|slot| slot.host.get())
            .collect();
        // A tab whose browser was replaced (a reconnect) still has its transfers.
        hosts.extend(
            self.owned()
                .keys()
                .filter(|(window, _)| *window == owner)
                .map(|(_, host)| host.clone()),
        );
        for host in hosts {
            self.close_window_of(&host, owner);
        }
    }

    /// How many browsers `owner`'s tabs have open (#167).
    pub fn owned_by(&self, owner: u64) -> usize {
        self.slots()
            .values()
            .filter(|slot| slot.owner == Some(owner))
            .count()
    }

    fn command(&self, id: BrowserId, command: Command) {
        if let Some(slot) = self.slots().get(&id) {
            let _ = slot.commands.send(command);
        }
    }

    /// Answers the login question waiting, in its order (the browser's own
    /// login's, or after `TransferOnly` a transfer's), whichever it is.
    pub fn answer(&self, id: BrowserId, answers: Vec<String>) {
        self.command(id, Command::Answer(Reply::current(answers)));
    }

    /// Answers the prompt `prompt` only ([`LoginPrompt::id`]): dropped if
    /// another question waits by the time it arrives (#98).
    pub fn answer_prompt(&self, id: BrowserId, prompt: QuestionId, answers: Vec<String>) {
        self.command(id, Command::Answer(Reply::to(prompt, answers)));
    }

    /// Decides the host-key question waiting, whichever it is.
    pub fn decide_host_key(&self, id: BrowserId, decision: HostKeyDecision) {
        self.command(id, Command::Decide(Reply::current(decision)));
    }

    /// Decides the host-key question `question` only
    /// ([`HostKeyQuestion::id`]): dropped if another question waits by the
    /// time it arrives (#98).
    pub fn decide_host_key_question(
        &self,
        id: BrowserId,
        question: QuestionId,
        decision: HostKeyDecision,
    ) {
        self.command(id, Command::Decide(Reply::to(question, decision)));
    }

    /// Gives up a login still going on: it ends `Failed`, cancelled. After
    /// `TransferOnly`, the login of the transfer asking: that transfer
    /// fails, "the login was cancelled", and the next one connects.
    pub fn cancel(&self, id: BrowserId) {
        self.command(id, Command::Cancel);
    }

    /// Closes the browser and its connection; nothing more is reported. A
    /// transfer asking over it is cancelled; one running over its SFTP
    /// connection holds it until it ends (#348). The host's waiting ones go
    /// on over another browser open on the host, else wait for the next.
    pub fn close(&self, id: BrowserId) {
        let _moving = self.moving();
        let slot = take(&mut self.slots(), id);
        if let Some(slot) = &slot {
            self.release(id, slot);
        }
        drop(slot);
    }

    /// What closing a browser undoes besides dropping its slot.
    fn release(&self, id: BrowserId, slot: &Slot) {
        let host = slot.host.get();
        self.transfers.remove_notice(&host, id.0);
        let link = slot
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .link
            .clone();
        // The host's transfers go on over another browser's link (#348).
        let others: Vec<Link> = self
            .slots()
            .values()
            .filter(|other| other.host.is(&host))
            .filter_map(|other| {
                other
                    .open
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .link
                    .clone()
            })
            .collect();
        self.transfers.hand_over(&host, link.as_ref(), others);
        if slot.asking.load(Ordering::SeqCst) {
            for connecting in self.transfers.connecting(&host) {
                self.transfers.cancel(connecting);
            }
        }
    }

    fn owned(&self) -> MutexGuard<'_, HashMap<(u64, String), Vec<TransferId>>> {
        self.owned.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `transfer` under `key`: its browser's window (any, until named)
    /// and host.
    fn own(&self, key: (u64, String), transfer: TransferId) {
        self.owned().entry(key).or_default().push(transfer);
    }

    /// Forgets the transfers that are done or forgotten, and the entries left empty, so a
    /// long-lived tab's list stays small.
    fn prune_owned(&self) {
        let mut owned = self.owned();
        // A failed or cancelled one that can still be resumed keeps its tab.
        let kept = self.transfers.kept();
        for ids in owned.values_mut() {
            ids.retain(|id| kept.contains(id));
        }
        owned.retain(|_, ids| !ids.is_empty());
    }

    /// Closes the host's browsers and cancels its transfers, running and
    /// waiting (its tab closed).
    pub fn close_host(&self, host: &str) {
        let _moving = self.moving();
        self.close_all_of(host);
    }

    /// [`Self::close_host`], while no host moves.
    fn close_all_of(&self, host: &str) {
        let slots: Vec<Slot> = {
            let mut all = self.slots();
            let ids: Vec<BrowserId> = all
                .iter()
                .filter(|(_, slot)| slot.host.is(host))
                .map(|(id, _)| *id)
                .collect();
            ids.iter().filter_map(|id| take(&mut all, *id)).collect()
        };
        self.transfers.close(host);
        self.hosts().remove(host);
        self.drop_after_cancelled(vec![host.to_owned()], slots);
    }

    /// Drops the logins kept for later connections (#96: the vault was
    /// locked): an SCP-only browser's transfers are refused from now on
    /// ([`super::VAULT_LOCKED_LOGIN`]) and its tab is told it lost its
    /// login; a browser connected over SFTP stays connected. The logins the
    /// user typed go too: connecting again asks for them.
    pub fn forget_logins(&self) {
        // First: a browser that keeps its link after this sees it.
        let locks = self.locks.fetch_add(1, Ordering::SeqCst) + 1;
        self.lock_signal.0.send_replace(locks);
        let links: Vec<Link> = self
            .slots()
            .values()
            .filter_map(|slot| {
                slot.typed.let_go();
                slot.open
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .link
                    .clone()
            })
            .collect();
        for link in links {
            link.forget_login();
        }
        self.transfers.forget_logins();
    }

    /// Closes every browser and cancels every transfer (the window that
    /// showed them is gone).
    pub fn close_all(&self) {
        self.owned().clear();
        let slots: Vec<Slot> = {
            let mut all = self.slots();
            let ids: Vec<BrowserId> = all.keys().copied().collect();
            ids.iter().filter_map(|id| take(&mut all, *id)).collect()
        };
        let hosts: Vec<String> = self.hosts().drain().collect();
        for host in &hosts {
            self.transfers.close(host);
        }
        self.drop_after_cancelled(hosts, slots);
    }

    /// Drops closed browsers once `hosts`' cancelled transfers have ended
    /// (at most [`CLOSE_WAIT`]): a cancelled upload removes its partial
    /// file over the browser's connection. Outside a runtime, at once.
    fn drop_after_cancelled(&self, hosts: Vec<String>, slots: Vec<Slot>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return drop(slots);
        };
        let transfers = self.transfers.clone();
        runtime.spawn(async move {
            let _ = tokio::time::timeout(CLOSE_WAIT, async {
                while hosts.iter().any(|host| transfers.busy(host)) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await;
            drop(slots);
        });
    }

    fn hosts(&self) -> MutexGuard<'_, HashSet<String>> {
        self.hosts.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn browser(&self, id: BrowserId) -> Result<Arc<Browser>, BrowseError> {
        let slots = self.slots();
        let slot = slots.get(&id).ok_or(BrowseError::NotConnected)?;
        let open = slot.open.lock().unwrap_or_else(|e| e.into_inner());
        open.browser.clone().ok_or(BrowseError::NotConnected)
    }

    /// The browser's host and its link (SFTP while connected, SCP once
    /// fallen back).
    fn link(&self, id: BrowserId) -> Result<(HostName, Link), BrowseError> {
        let slots = self.slots();
        let slot = slots.get(&id).ok_or(BrowseError::NotConnected)?;
        let open = slot.open.lock().unwrap_or_else(|e| e.into_inner());
        let link = open.link.clone().ok_or(BrowseError::NotConnected)?;
        Ok((slot.host.clone(), link))
    }

    /// Adds `transfers` (each with its file's name) to the end of the
    /// browser's host's waiting list.
    fn add(
        &self,
        id: BrowserId,
        transfers: Vec<(String, Transfer)>,
    ) -> Result<Vec<(Added, TransferWatch)>, BrowseError> {
        self.add_keeping(id, transfers, true)
    }

    /// As [`Self::add`]; `keep` says whether a failed or cancelled SFTP
    /// transfer keeps its partial file to go on from (the tab's own do; a
    /// folder's files do not).
    fn add_keeping(
        &self,
        id: BrowserId,
        transfers: Vec<(String, Transfer)>,
        keep: bool,
    ) -> Result<Vec<(Added, TransferWatch)>, BrowseError> {
        self.add_with(id, transfers, keep, true)
    }

    /// As [`Self::add_keeping`]; `times` says whether the browser's
    /// [`Self::keep_times`] choice applies (the editor's scratch files
    /// have no time worth keeping). A transfer that asks for its source's
    /// time itself (a synchronisation's) keeps it either way.
    fn add_with(
        &self,
        id: BrowserId,
        transfers: Vec<(String, Transfer)>,
        keep: bool,
        times: bool,
    ) -> Result<Vec<(Added, TransferWatch)>, BrowseError> {
        let (host, link) = self.link(id)?;
        let (check, window) = {
            let slots = self.slots();
            let slot = slots.get(&id).ok_or(BrowseError::NotConnected)?;
            (slot.check.clone(), slot.owner.unwrap_or(u64::MAX))
        };
        let scp = link.protocol() == Protocol::Scp;
        // SFTP sets the time as part of the transfer; SCP only sends it, with
        // `-p`, which is its own choice (a device may refuse it).
        let times = times
            && match scp {
                true => self.keep_times_scp(id),
                false => self.keep_times(id),
            };
        // A link the engine dropped (an SCP connection that failed) is
        // given again: the browser still reaches the device that way.
        // Once for all of them: it looks at every transfer still kept.
        self.prune_owned();
        let host = host.lock();
        if !self.transfers.is_connected(&host) {
            self.transfers.connect(&host, link);
        }
        self.hosts().insert(host.clone());
        Ok(transfers
            .into_iter()
            .map(|(name, transfer)| {
                // The tab keeps a partial file to go on from (#164).
                let times = times || transfer.keep_time;
                let transfer = transfer.keep_part(keep).keeping_time(times);
                // An upload is checked on the device once sent; a download
                // only when it went on from a part (#359).
                let transfer = transfer.checking(check.clone());
                let direction = transfer.direction;
                let remote = transfer.remote.clone();
                let wanted = transfer.local.clone();
                let (transfer_id, watch, local) = self.transfers.add_landing(&host, transfer);
                self.own((window, host.clone()), transfer_id);
                let added = Added {
                    id: transfer_id,
                    direction,
                    name,
                    remote,
                    saved_as: saved_as(&wanted, &local),
                    local,
                    resume_note: scp.then(|| ResumeError::Scp.to_string()),
                };
                (added, watch)
            })
            .collect())
    }

    /// How many transfers the browser's host runs at once (#167): up to
    /// [`super::PARALLEL_MAX`], [`PARALLEL_DEFAULT`] until set. A device that
    /// refuses an extra channel lowers it, and the tab is told once
    /// ([`BrowserEvent::Notice`]).
    pub fn parallel(&self, id: BrowserId) -> usize {
        self.slots().get(&id).map_or(PARALLEL_DEFAULT, |slot| {
            self.transfers.parallel(&slot.host.lock())
        })
    }

    /// Sets how many transfers the browser's host runs at once, between 1
    /// and [`PARALLEL_MAX`] (clamped). Running ones go on.
    pub fn set_parallel(&self, id: BrowserId, count: usize) {
        let host = self.slots().get(&id).map(|slot| slot.host.clone());
        if let Some(host) = host {
            self.transfers.set_parallel(&host.lock(), count);
        }
    }

    /// Whether the browser's SFTP transfers keep the files' modification
    /// time (#167). On as a browser opens.
    pub fn keep_times(&self, id: BrowserId) -> bool {
        self.slots()
            .get(&id)
            .is_none_or(|slot| slot.keep_times.load(Ordering::Relaxed))
    }

    /// Whether the browser's SCP transfers send `-p`, to keep the files'
    /// modification time (#167). Off as a browser opens.
    pub fn keep_times_scp(&self, id: BrowserId) -> bool {
        self.slots()
            .get(&id)
            .is_some_and(|slot| slot.keep_times_scp.load(Ordering::Relaxed))
    }

    /// Chooses whether the browser's SCP transfers added from now on run
    /// `scp -p` (#167). Some devices refuse the flag, so it is never sent
    /// unless this is on.
    pub fn set_keep_times_scp(&self, id: BrowserId, keep: bool) {
        if let Some(slot) = self.slots().get(&id) {
            slot.keep_times_scp.store(keep, Ordering::Relaxed);
        }
    }

    /// Chooses whether the browser's SFTP transfers added from now on keep
    /// the files' modification time (#167): uploads and downloads give the
    /// finished file its source's time (SCP: see [`Self::set_keep_times_scp`]).
    pub fn set_keep_times(&self, id: BrowserId, keep: bool) {
        if let Some(slot) = self.slots().get(&id) {
            slot.keep_times.store(keep, Ordering::Relaxed);
        }
    }

    /// Uploads the local files `locals` into `folder` on the device, under
    /// their own names, replacing files there, after the host's other
    /// transfers.
    pub fn upload(
        &self,
        id: BrowserId,
        folder: &str,
        locals: Vec<PathBuf>,
    ) -> Result<Vec<(Added, TransferWatch)>, BrowseError> {
        let transfers = locals
            .into_iter()
            .map(|local| {
                let name = local_name(&local)?;
                let remote = join_path(folder, &name);
                Ok((name, Transfer::upload(local, remote)))
            })
            .collect::<Result<Vec<_>, BrowseError>>()?;
        self.add(id, transfers)
    }

    /// Which of `names` a download into the local folder `folder` would
    /// replace: what the user is asked about first. Not a name that another
    /// download is on its way to (#524): that one gets a numbered name.
    pub fn existing_locally(&self, folder: &Path, names: &[String]) -> Vec<String> {
        names
            .iter()
            .filter(|name| {
                // Any entry counts, a link that points nowhere included: the
                // download would put its file over it.
                local_path(folder, name).is_ok_and(|path| {
                    !self.transfers.is_landing(&path) && std::fs::symlink_metadata(path).is_ok()
                })
            })
            .cloned()
            .collect()
    }

    /// Downloads the files `names` in `folder` into the local folder
    /// `into`, under their own names. Only the files of `replace` (names the
    /// user said yes to) are replaced; a file whose name is taken otherwise,
    /// now or by the time it is whole, or that another download is on its
    /// way to, gets a numbered name (#524).
    pub fn download(
        &self,
        id: BrowserId,
        folder: &str,
        names: Vec<String>,
        into: &Path,
        replace: &[String],
    ) -> Result<Vec<(Added, TransferWatch)>, BrowseError> {
        let transfers = names
            .into_iter()
            .map(|name| {
                listed_name(&name)?;
                let remote = join_path(folder, &name);
                let local = local_path(into, &name)?;
                let agreed = replace.contains(&name);
                let download = Transfer::download(remote, local).replacing_only(agreed);
                Ok((name, download))
            })
            .collect::<Result<Vec<_>, BrowseError>>()?;
        self.add(id, transfers)
    }

    /// Sends the local file `local` to the path `remote` (the device's own
    /// form), replacing a file there.
    pub fn send(
        &self,
        id: BrowserId,
        local: PathBuf,
        remote: &str,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        self.send_allowing(id, local, remote, false)
    }

    /// As [`Self::send`], overwriting a file in place (the answer to a
    /// transfer that failed with [`TransferState::Failed`]'s
    /// `in_place_only`).
    pub fn send_in_place(
        &self,
        id: BrowserId,
        local: PathBuf,
        remote: &str,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        self.send_allowing(id, local, remote, true)
    }

    /// As [`Self::send`], whatever the device says about its free space
    /// (the answer to a transfer that failed with
    /// `TransferError::NotEnoughSpace`, #167).
    pub fn send_anyway(
        &self,
        id: BrowserId,
        local: PathBuf,
        remote: &str,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        self.send_with(id, local, remote, false, true)
    }

    fn send_allowing(
        &self,
        id: BrowserId,
        local: PathBuf,
        remote: &str,
        in_place: bool,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        self.send_with(id, local, remote, in_place, false)
    }

    fn send_with(
        &self,
        id: BrowserId,
        local: PathBuf,
        remote: &str,
        in_place: bool,
        ignore_space: bool,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        let name = listed_name(remote_name(remote))
            .map_err(|_| bad_name("a path on the device, ending in the file's name, is needed"))?
            .to_owned();
        local_name(&local)?;
        let upload = Transfer::upload(local, remote)
            .in_place(in_place)
            .write_in_place(in_place)
            .ignore_space(ignore_space);
        let mut added = self.add(id, vec![(name, upload)])?;
        Ok(added.pop().expect("one added"))
    }

    /// Fetches the file at `remote` into the local folder `into`, under
    /// its own name, replacing a file there only with the user's yes,
    /// `replace` (as [`Self::download`]).
    pub fn fetch(
        &self,
        id: BrowserId,
        remote: &str,
        into: &Path,
        replace: bool,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        let name = listed_name(remote_name(remote))
            .map_err(|_| bad_name("a path to a file on the device is needed"))?
            .to_owned();
        let local = local_path(into, &name)?;
        let download = Transfer::download(remote, local).replacing_only(replace);
        let mut added = self.add(id, vec![(name, download)])?;
        Ok(added.pop().expect("one added"))
    }

    /// The free and total space of the file system holding `folder`, where
    /// the device says (#167). `None` is unknown: over SCP, or a device
    /// without the statvfs extension. Never a guess.
    pub async fn space(&self, id: BrowserId, folder: &str) -> Result<Option<Space>, BrowseError> {
        let (_, link) = self.link(id)?;
        Ok(link.space(folder).await?)
    }

    /// Which of `names` are already in `folder` on the device. Over SCP
    /// nothing can be asked: none.
    pub async fn present(
        &self,
        id: BrowserId,
        folder: &str,
        names: Vec<String>,
    ) -> Result<Vec<String>, BrowseError> {
        let (_, link) = self.link(id)?;
        let mut present = Vec::new();
        for name in names {
            let path = join_path(folder, &name);
            if let Presence::Exists { .. } = link.presence(&path).await? {
                present.push(name);
            }
        }
        Ok(present)
    }

    /// Compares the partial file a failed or cancelled transfer kept with
    /// the device's side, moving no byte: what the user is asked before
    /// `resume` (#164). Over SCP it says SCP cannot resume.
    pub async fn check_resume(&self, transfer: TransferId) -> Result<ResumeOffer, BrowseError> {
        Ok(self.transfers.check_resume(transfer).await?)
    }

    /// Goes on with a failed or cancelled transfer from its kept partial
    /// file, as a new transfer after the host's others (#164).
    pub fn resume(&self, transfer: TransferId) -> Result<(Added, TransferWatch), BrowseError> {
        self.resume_with(transfer, false)
    }

    /// As [`Self::resume`], whatever the device says about its free space
    /// (the answer to a resumed upload that failed with
    /// `TransferError::NotEnoughSpace`, #167).
    pub fn resume_anyway(
        &self,
        transfer: TransferId,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        self.resume_with(transfer, true)
    }

    fn resume_with(
        &self,
        transfer: TransferId,
        ignore_space: bool,
    ) -> Result<(Added, TransferWatch), BrowseError> {
        let old = self
            .transfers
            .ended_transfer(transfer)
            .ok_or(ResumeError::Nothing)?;
        // No rename between taking it and adding it again (#463).
        let moving = self.moving();
        let (id, watch, local) = self.transfers.resume_landing(transfer, ignore_space)?;
        drop(moving);
        // The resumed transfer belongs to the tab the old one did.
        if let Some(own) = self
            .owned()
            .values_mut()
            .find(|own| own.contains(&transfer))
        {
            own.push(id);
        }
        let name = match old.direction {
            Direction::Upload => remote_name(&old.remote).to_owned(),
            Direction::Download => local_name(old.wanted())?,
        };
        let added = Added {
            id,
            direction: old.direction,
            name,
            saved_as: saved_as(old.wanted(), &local),
            remote: old.remote,
            local,
            resume_note: None,
        };
        Ok((added, watch))
    }

    /// Cancels a waiting or running transfer; `false` once it has ended.
    pub fn cancel_transfer(&self, id: TransferId) -> bool {
        self.transfers.cancel(id)
    }

    /// Lists `path`, typed in the path box while `folder` was shown: a
    /// relative path is taken from `folder`, an empty one is `folder`
    /// (Refresh).
    pub async fn list(
        &self,
        id: BrowserId,
        folder: &str,
        path: &str,
    ) -> Result<Listing, BrowseError> {
        let browser = self.browser(id)?;
        Ok(listing(&browser.sftp, &resolve_path(folder, path)).await?)
    }

    /// Lists `path` (a file system or a folder of one, `flash:/images`) on a
    /// device with no SFTP, from what its `dir` prints (#689): one more login,
    /// as for a transfer, with its questions. Only where the browser said
    /// `lists` ([`BrowserEvent::TransferOnly`]). An answer that is not
    /// understood whole is given as it is, never half read.
    pub async fn list_by_command(
        &self,
        id: BrowserId,
        path: &str,
    ) -> Result<DirAnswer, BrowseError> {
        let (_, link) = self.link(id)?;
        let gone = self
            .slots()
            .get(&id)
            .filter(|slot| slot.dir)
            .map(|slot| slot.gone.subscribe());
        let (Protocol::Scp, Some(mut gone)) = (link.protocol(), gone) else {
            return Err(FileError::TransferOnly {
                action: "list a folder".into(),
            }
            .into());
        };
        let command = dir_listing::command(path).map_err(|reason| bad_name(&reason))?;
        let refused = |reason: String| BrowseError::NotListed {
            folder: path.trim().to_owned(),
            reason,
        };
        // A closed tab takes its login with it: no line of the device is held
        // for a list that nobody sees.
        let output = tokio::select! {
            biased;
            _ = gone.wait_for(|gone| *gone) => return Err(BrowseError::NotConnected),
            output = run_over(&link, &command, DIR_LIMIT, DIR_QUIET) => output.map_err(refused)?,
        };
        if let Some(line) = dir_listing::refusal(&output.text) {
            return Err(refused(device_text(line, 300, false)));
        }
        if output.text.trim().is_empty() {
            return Err(refused("the device answered nothing".into()));
        }
        // The built-in definition's, never a workspace's: a pattern of its
        // own could hide files from the list.
        let ignored = built_in_platform("ios")
            .and_then(|platform| platform.ignored_lines)
            .and_then(|pattern| regex::Regex::new(pattern).ok());
        let read = if output.cut {
            Err("it is longer than the app reads".into())
        } else {
            dir_listing::parse(&output.text, ignored.as_ref())
        };
        Ok(match read {
            Ok(listing) => DirAnswer::Listed { listing },
            Err(reason) => DirAnswer::Unread {
                reason,
                text: plain_text(&output.text),
            },
        })
    }

    /// Renames `from` in `folder` to `to` (never replacing anything), then
    /// lists `folder` again.
    pub async fn rename(
        &self,
        id: BrowserId,
        folder: &str,
        from: &str,
        to: &str,
    ) -> Result<Listing, BrowseError> {
        let to = checked_name(to)?;
        let browser = self.browser(id)?;
        browser
            .rename(&join_path(folder, from), &join_path(folder, to))
            .await?;
        Ok(listing(&browser.sftp, folder).await?)
    }

    /// Deletes the file (or link) or the empty folder `name` in `folder`,
    /// then lists `folder` again.
    pub async fn delete(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
        kind: EntryKind,
    ) -> Result<Listing, BrowseError> {
        let browser = self.browser(id)?;
        let path = join_path(folder, name);
        match kind {
            EntryKind::Folder => browser.delete_folder(&path).await?,
            _ => {
                let (_, link) = self.link(id)?;
                browser.delete_file(&link, &path).await?;
            }
        }
        Ok(listing(&browser.sftp, folder).await?)
    }

    /// Makes the folder `name` in `folder`, then lists `folder` again.
    pub async fn make_folder(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
    ) -> Result<Listing, BrowseError> {
        let name = checked_name(name)?;
        let browser = self.browser(id)?;
        browser.make_folder(&join_path(folder, name)).await?;
        Ok(listing(&browser.sftp, folder).await?)
    }
}

/// Takes the browser `id` off `slots`, to close it. The login kept to
/// connect again goes now, however long its connection stays for a cancelled
/// transfer to clean up.
fn take(slots: &mut HashMap<BrowserId, Slot>, id: BrowserId) -> Option<Slot> {
    let slot = slots.remove(&id)?;
    slot.typed.let_go();
    slot.gone.send_replace(true);
    Some(slot)
}

/// What a browser logs in with.
struct Login {
    target: SshTarget,
    /// What a host-key question says about where its hosts were (#93).
    moves: Vec<AddressChange>,
    typed: KeptLogin,
    /// What the user is told about the login first.
    note: Option<String>,
    /// The identity of its host's workspace, if it is a workspace's.
    workspace: Option<String>,
    /// [`FileBrowsers::locks`] when it was worked out.
    as_of: u64,
}

/// What a browser's task is given.
struct Run {
    /// The browser's id: what its notice is kept under.
    key: u64,
    host: HostName,
    transfers: Transfers,
    target: SshTarget,
    known_hosts: KnownHosts,
    moves: Vec<AddressChange>,
    start: Option<String>,
    platform: Option<PlatformDefinition>,
    asking: Arc<AtomicBool>,
    /// [`FileBrowsers::locks`], and its count when the browser opened.
    locks: Arc<AtomicU64>,
    as_of: u64,
    /// Ends its login's waits for the user at a lock (#355).
    lock_gate: Option<LockGate>,
    typed: KeptLogin,
    record: Arc<DeviceRecord>,
}

/// Why the transfers of a browser without SFTP connect no more once a
/// device refused the login typed for them (#453).
const REFUSED_LOGIN: &str =
    "the login typed for this tab did not get in for a transfer: type it again";

/// Why nothing connects any more with the login typed in a tab that closed.
const CLOSED_LOGIN: &str = "the tab its login was typed in was closed";

/// Why a browser that was logging in when the vault was locked (#96) did
/// not go on: the login it made had been read from the vault.
pub const VAULT_LOCKED_WHILE_LOGGING_IN: &str =
    "the vault was locked while this tab was logging in: unlock it and connect again";

/// A browser's life: log in (passing questions out and answers in), start
/// SFTP (or fall back to SCP, whose transfers then ask over the browser),
/// list the starting folder, then wait for the connection to end.
async fn run(
    run: Run,
    events: mpsc::UnboundedSender<BrowserEvent>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    open: Arc<Mutex<Reach>>,
) {
    let Run {
        key,
        host,
        transfers,
        target,
        known_hosts,
        moves,
        start,
        platform,
        asking,
        locks,
        as_of,
        lock_gate,
        typed,
        record,
    } = run;
    let locked = || locks.load(Ordering::SeqCst) != as_of;
    let send = |event| {
        let _ = events.send(event);
    };
    // The login did not get in: nothing of it was sent, or it goes.
    let failed = |reason: String, unsent: bool| BrowserEvent::Failed {
        reason,
        kept: typed.after_failure(unsent),
    };
    // The tab is told, once, when the device takes fewer transfers at once
    // than asked (#167).
    let notices = events.clone();
    transfers.on_notice(&host.lock(), key, move |text| {
        let _ = notices.send(BrowserEvent::Notice { text });
    });
    let mut opening = FileConnection::open_gated(target, known_hosts, moves, lock_gate);
    let mut trusted = TrustedOnce::default();
    let connection = loop {
        tokio::select! {
            event = opening.next() => match event {
                Some(OpeningEvent::HostKey(question)) => {
                    trusted.asked(&question);
                    send(BrowserEvent::HostKey { question });
                }
                Some(OpeningEvent::Prompt(prompt)) => send(BrowserEvent::Prompt { prompt }),
                Some(OpeningEvent::Notice(text)) => send(BrowserEvent::Notice { text }),
                Some(OpeningEvent::Waiting(text)) => send(BrowserEvent::Waiting { text }),
                Some(OpeningEvent::Opened(connection)) => break connection,
                Some(OpeningEvent::Failed(error)) => {
                    return send(failed(error.to_string(), error.nothing_was_sent()));
                }
                None => {
                    return send(failed(
                        "the connection ended while it was being opened".into(),
                        false,
                    ));
                }
            },
            command = commands.recv() => match command {
                Some(Command::Answer(answers)) => opening.reply(answers),
                Some(Command::Decide(decision)) => {
                    trusted.decided(&decision);
                    opening.decide(decision);
                }
                Some(Command::Cancel) | None => {
                    drop(opening);
                    return send(failed("the login was cancelled".into(), false));
                }
            },
        }
    };
    drop(opening);
    if locked() {
        connection.close().await;
        return send(failed(VAULT_LOCKED_WHILE_LOGGING_IN.into(), false));
    }
    // In, but maybe not by the password typed.
    let refused_typed = typed.is_kept() && !typed.after_login(&connection);
    let (connection, sftp) = match connection.start_files(platform.as_ref()).await {
        Ok(Files::Sftp {
            mut connection,
            sftp,
        }) => {
            // It connects no more: only the login kept above may.
            connection.forget_login();
            (connection, sftp)
        }
        Ok(Files::Scp(scp)) => {
            if refused_typed {
                scp.ask_password();
            }
            let reason = StartError::NoSftp(scp.no_sftp()).to_string();
            let hint = scp.hint().map(str::to_owned);
            // A lock since the login began: the new `Scp` starts forgotten,
            // before any transfer can connect with it.
            let locked_before = locked();
            if locked_before {
                scp.forget_login();
            }
            let link = Link::scp(Asking {
                scp,
                events: events.clone(),
                commands: tokio::sync::Mutex::new(commands),
                asking,
                sends_typed: AtomicBool::new(typed.is_kept()),
                typed: typed.clone(),
                refused: AtomicBool::new(false),
                trusted: Mutex::new(trusted),
            })
            .with_record(record);
            open.lock().unwrap_or_else(|e| e.into_inner()).link = Some(link.clone());
            transfers.connect(&host.lock(), link.clone());
            send(BrowserEvent::TransferOnly {
                reason,
                hint,
                folder: start,
                lists: has_dir(platform.as_ref()),
                kept: typed.is_kept(),
            });
            if locked_before {
                send(BrowserEvent::Lost {
                    reason: super::VAULT_LOCKED_LOGIN.into(),
                    kept: false,
                });
            } else if locked() {
                // A lock while the link was being kept: it may have missed
                // it.
                link.forget_login();
            }
            return;
        }
        // The login got in: what failed after it is not its fault.
        Err(error) => return send(failed(error.to_string(), true)),
    };
    let mut notice = None;
    let first = match &start {
        Some(folder) => match listing(&sftp, folder).await {
            Ok(listing) => Ok(listing),
            Err(error) => {
                notice = Some(format!(
                    "{folder} could not be opened ({error}); this is the login's folder"
                ));
                login_folder(&sftp).await
            }
        },
        None => login_folder(&sftp).await,
    };
    let listing = match first {
        Ok(listing) => listing,
        // The login got in: what failed after it is not its fault.
        Err(error) => return send(failed(error.to_string(), true)),
    };
    let connection = Arc::new(connection);
    // The link holds the connection too (#348): transfers running over it,
    // whichever window added them, outlive this browser.
    let link = Link::sftp_held(sftp.clone(), connection.clone()).with_record(record.clone());
    let browser = Arc::new(Browser {
        sftp,
        connection,
        host: host.clone(),
        record,
        over: AtomicBool::new(false),
    });
    *open.lock().unwrap_or_else(|e| e.into_inner()) = Reach {
        browser: Some(browser.clone()),
        link: Some(link.clone()),
    };
    // The host's waiting transfers (from before a loss) go on through it.
    transfers.connect(&host.lock(), link);
    send(BrowserEvent::Connected {
        listing,
        notice,
        kept: typed.is_kept(),
    });
    let lost = browser.connection.lost().await;
    *open.lock().unwrap_or_else(|e| e.into_inner()) = Reach::default();
    drop(browser);
    send(BrowserEvent::Lost {
        reason: lost.to_string(),
        kept: typed.is_kept(),
    });
}

/// The host keys the user trusted once in a browser. Without SFTP each of its
/// transfers makes a connection of its own, which would ask about the same key
/// again: "once" is for the browser, and for that very key.
#[derive(Default)]
struct TrustedOnce {
    /// The question that waits for its answer.
    waiting: Option<HostKeyQuestion>,
    keys: Vec<HostKeyQuestion>,
}

impl TrustedOnce {
    fn asked(&mut self, question: &HostKeyQuestion) {
        self.waiting = Some(question.clone());
    }

    /// Notes `decision`, unless it answers another question than the one that
    /// waits.
    fn decided(&mut self, decision: &Reply<HostKeyDecision>) {
        let Some(asked) = &self.waiting else { return };
        if decision.question().is_some_and(|named| named != asked.id) {
            return;
        }
        let asked = self.waiting.take();
        if *decision.value() == HostKeyDecision::TrustOnce {
            self.keys.extend(asked);
        }
    }

    /// Whether the user already trusted the key `question` is about, for the
    /// same host and beside the same stored keys. What is not a host key (a
    /// proxy command) and an address that moved are always asked about.
    fn covers(&self, question: &HostKeyQuestion) -> bool {
        let HostKeyQuestion {
            id: _,
            host,
            port,
            key,
            stored,
            certificate,
            moved: None,
            unvouched,
            cannot_remember: _,
            ca_file: None,
            tls: None,
            proxy_command: None,
            anti_idle: None,
        } = question
        else {
            return false;
        };
        self.keys.iter().any(|trusted| {
            trusted.host == *host
                && trusted.port == *port
                && trusted.key == *key
                && trusted.stored == *stored
                && trusted.certificate == *certificate
                && trusted.unvouched == *unvouched
        })
    }
}

/// How an SCP-only browser's transfers connect, one connection each:
/// attended, as the browser's own login was. A host-key or login question
/// goes out as the browser's event and its answer comes in through the
/// browser's commands. The login typed for the tab is in the target, so
/// only what the device itself asks is asked. Transfers run several at a
/// time per host: a question is asked by one connection at a time (each
/// waits for the commands), and the others go on.
///
/// A login the user typed is sent by a transfer only while no device
/// refused it (#453). Refused outright, it is dropped and the tab is told
/// ([`BrowserEvent::Lost`]): the transfers waiting go on through the next
/// browser, whose login is typed again. Refused while another answer may
/// still get in, its password alone is dropped, and each transfer asks for
/// it from then on. Once the browser is closed, no transfer starts to log in
/// with it: those waiting go on over another browser open on the host.
struct Asking {
    scp: Scp,
    events: mpsc::UnboundedSender<BrowserEvent>,
    commands: tokio::sync::Mutex<mpsc::UnboundedReceiver<Command>>,
    /// Whether a question is open (the slot's, for `close`).
    asking: Arc<AtomicBool>,
    /// The browser's typed login.
    typed: KeptLogin,
    /// The transfers still log in with it. Not asked of `typed`, which is
    /// let go as the browser closes while a transfer may go on.
    sends_typed: AtomicBool,
    /// It was dropped because a device refused it to a transfer.
    refused: AtomicBool,
    trusted: Mutex<TrustedOnce>,
}

impl Connect for Asking {
    fn connect(&self) -> Connecting<'_> {
        Box::pin(self.attended())
    }

    fn forget_login(&self) {
        if self.scp.login_forgotten() {
            return;
        }
        self.scp.forget_login();
        let _ = self.events.send(BrowserEvent::Lost {
            reason: super::VAULT_LOCKED_LOGIN.into(),
            kept: false,
        });
    }

    fn no_sftp(&self) -> Option<super::NoSftp> {
        Some(self.scp.no_sftp())
    }

    fn device(&self) -> Option<super::Device> {
        Some(self.scp.device())
    }
}

/// Why a transfer whose login needs the user ends once its tab is closed.
const CLOSED_TAB: &str = "the tab that asked for this transfer was closed";

/// The question a transfer's connection has open: when it goes without an
/// answer (the transfer cancelled, the connection given up), the tab is
/// told to take it off, and so it is about what the login waits for (a
/// security key, #124).
struct Open<'a> {
    events: &'a mpsc::UnboundedSender<BrowserEvent>,
    asking: &'a AtomicBool,
    /// The tab was told that the login waits for something.
    waiting: bool,
}

impl Open<'_> {
    fn ask(&self, event: BrowserEvent) {
        self.asking.store(true, Ordering::SeqCst);
        let _ = self.events.send(event);
    }

    fn answered(&self) {
        self.asking.store(false, Ordering::SeqCst);
    }

    fn waits_for(&mut self, text: Option<String>) {
        self.waiting = text.is_some();
        let _ = self.events.send(BrowserEvent::Waiting { text });
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if self.asking.swap(false, Ordering::SeqCst) {
            let _ = self.events.send(BrowserEvent::QuestionClosed);
        }
        if self.waiting {
            let _ = self.events.send(BrowserEvent::Waiting { text: None });
        }
    }
}

impl Asking {
    /// Why no transfer connects with the login any more, once it was
    /// dropped.
    fn dropped(&self) -> Option<ConnectFailure> {
        if self.refused.load(Ordering::SeqCst) {
            // Not failed: it waits for the login to be typed again.
            return Some(ConnectFailure::NoLogin(REFUSED_LOGIN.into()));
        }
        // Declined, not failed: the link stays, so every transfer waiting
        // is refused at once rather than left waiting for a new one.
        self.scp
            .login_forgotten()
            .then(|| ConnectFailure::Declined(ConnectError::VaultLocked.to_string()))
    }

    /// The device does not take the typed password, though the login goes
    /// on: it is not sent again.
    fn password_refused(&self) {
        if self.sends_typed.swap(false, Ordering::SeqCst) {
            self.typed.let_go();
            self.scp.ask_password();
        }
    }

    /// The device refused the typed login, saying `reason`: no other
    /// transfer sends it, and the tab asks for it again.
    fn login_refused(&self, reason: &str) {
        self.sends_typed.store(false, Ordering::SeqCst);
        self.typed.let_go();
        self.refused.store(true, Ordering::SeqCst);
        self.scp.forget_login();
        let _ = self.events.send(BrowserEvent::Lost {
            reason: format!("{REFUSED_LOGIN} ({reason})"),
            kept: false,
        });
    }

    fn trusted(&self) -> std::sync::MutexGuard<'_, TrustedOnce> {
        self.trusted.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn attended(&self) -> Result<FileConnection, ConnectFailure> {
        let failed = |error: ConnectError| ConnectFailure::Failed(error.to_string());
        if let Some(dropped) = self.dropped() {
            return Err(dropped);
        }
        let mut commands = self.commands.lock().await;
        // Dropped while another transfer was logging in with it.
        if let Some(dropped) = self.dropped() {
            return Err(dropped);
        }
        // What was sent while nothing was asked answers nothing now.
        loop {
            match commands.try_recv() {
                Ok(_) => continue,
                Err(mpsc::error::TryRecvError::Empty) => break,
                // The browser is closed, and the login typed in it goes no
                // further: another tab's connects, if one is open.
                Err(mpsc::error::TryRecvError::Disconnected)
                    if self.sends_typed.load(Ordering::SeqCst) =>
                {
                    return Err(ConnectFailure::NoLogin(CLOSED_LOGIN.into()));
                }
                // Nobody is there to ask.
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    return self.scp.connect_unattended().await.map_err(failed);
                }
            }
        }
        let mut open = Open {
            events: &self.events,
            asking: &self.asking,
            waiting: false,
        };
        let mut opening = self.scp.connect();
        let mut attended = true;
        let mut declined = false;
        // The question asked last: an answer naming another one is dropped
        // here (#98), so it neither ends the asking nor counts as declining.
        let mut waiting: Option<QuestionId> = None;
        let stale = |question: Option<QuestionId>, waiting: Option<QuestionId>| {
            question.is_some_and(|named| Some(named) != waiting)
        };
        loop {
            tokio::select! {
                event = opening.next() => match event {
                    Some(OpeningEvent::HostKey(question)) if !attended => {
                        return Err(failed(ConnectError::HostKeyRefused(Box::new(question))));
                    }
                    Some(OpeningEvent::Prompt(prompt)) if !attended => {
                        return Err(failed(ConnectError::QuestionRefused(Box::new(prompt))));
                    }
                    Some(OpeningEvent::HostKey(question)) if self.trusted().covers(&question) => {
                        opening.decide(Reply::to(question.id, HostKeyDecision::TrustOnce));
                    }
                    Some(OpeningEvent::HostKey(question)) => {
                        self.trusted().asked(&question);
                        waiting = Some(question.id);
                        open.ask(BrowserEvent::HostKey { question });
                    }
                    Some(OpeningEvent::Prompt(prompt)) => {
                        // Now, whatever becomes of the question.
                        if opening.password_refused() {
                            self.password_refused();
                        }
                        waiting = Some(prompt.id);
                        open.ask(BrowserEvent::Prompt { prompt });
                    }
                    Some(OpeningEvent::Notice(text)) => {
                        let _ = self.events.send(BrowserEvent::Notice { text });
                    }
                    Some(OpeningEvent::Waiting(Some(_))) if !attended => {
                        return Err(ConnectFailure::Failed(CLOSED_TAB.into()));
                    }
                    Some(OpeningEvent::Waiting(text)) => open.waits_for(text),
                    Some(OpeningEvent::Opened(connection)) => {
                        if !connection.password_stands() {
                            self.password_refused();
                        }
                        return Ok(connection);
                    }
                    Some(OpeningEvent::Failed(error)) => {
                        let reason = error.to_string();
                        let sent = self.sends_typed.load(Ordering::SeqCst)
                            && !self.scp.login_forgotten();
                        if sent && !declined && !error.nothing_was_sent() {
                            self.login_refused(&reason);
                        }
                        let no_more = matches!(error, crate::session::OpenError::ClosedBeforeLogin);
                        return Err(if declined || error.touch_turned_down() {
                            ConnectFailure::Declined(reason)
                        } else if no_more {
                            ConnectFailure::Refused(reason)
                        } else {
                            ConnectFailure::Failed(reason)
                        });
                    }
                    None => {
                        return Err(ConnectFailure::Failed(
                            "the connection ended while it was being opened".into(),
                        ));
                    }
                },
                command = commands.recv(), if attended => match command {
                    Some(Command::Answer(answers)) if stale(answers.question(), waiting) => {}
                    Some(Command::Decide(decision)) if stale(decision.question(), waiting) => {}
                    Some(Command::Answer(answers)) => {
                        open.answered();
                        waiting = None;
                        opening.reply(answers);
                    }
                    Some(Command::Decide(decision)) => {
                        open.answered();
                        waiting = None;
                        declined |= *decision.value() == HostKeyDecision::Cancel;
                        self.trusted().decided(&decision);
                        opening.decide(decision);
                    }
                    Some(Command::Cancel) => {
                        open.answered();
                        return Err(ConnectFailure::Declined("the login was cancelled".into()));
                    }
                    // The browser closed while this connected (closing
                    // cancels a transfer whose question is open): what is
                    // asked from now on is refused.
                    None if self.asking.load(Ordering::SeqCst) || open.waiting => {
                        return Err(ConnectFailure::Failed(CLOSED_TAB.into()));
                    }
                    None => attended = false,
                },
            }
        }
    }
}

async fn login_folder(sftp: &Sftp) -> Result<Listing, FileError> {
    let home = sftp.home().await?;
    listing(sftp, &home).await
}

/// `path` listed, sorted, under the name the device gives it (its
/// canonical path, when it tells one that lists).
async fn listing(sftp: &Sftp, path: &str) -> Result<Listing, FileError> {
    let canonical = sftp.canonical(path).await.ok();
    let (folder, mut entries) = match canonical {
        Some(canonical) => match sftp.list(&canonical).await {
            Ok(entries) => (canonical, entries),
            Err(error) => match sftp.list(path).await {
                Ok(entries) => (path.to_owned(), entries),
                Err(_) => return Err(error),
            },
        },
        None => (path.to_owned(), sftp.list(path).await?),
    };
    entries.sort_by(|a, b| {
        (a.kind != EntryKind::Folder)
            .cmp(&(b.kind != EntryKind::Folder))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(Listing {
        parent: parent_folder(&folder),
        folder,
        entries,
    })
}

/// A device's lines as they are, to be read: no control or invisible
/// character among them, and no more than [`DIR_TEXT_MAX`].
fn plain_text(text: &str) -> String {
    let shown = |c: &char| *c == '\n' || !(c.is_control() || crate::platform::invisible(*c));
    let text = text.replace('\t', " ");
    let mut chars = text.chars().filter(shown);
    let mut kept: String = chars.by_ref().take(DIR_TEXT_MAX).collect();
    if chars.next().is_some() {
        kept.push('…');
    }
    kept
}

fn bad_name(reason: &str) -> BrowseError {
    BrowseError::BadName {
        reason: reason.into(),
    }
}

/// A local file's name, as it is called on the device.
fn local_name(local: &Path) -> Result<String, BrowseError> {
    local
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| bad_name(&format!("{} is not a file", local.display())))
}

/// The last part of a device path (after `/` or a file system's `:`).
fn remote_name(path: &str) -> &str {
    path.rsplit(['/', ':']).next().unwrap_or(path)
}

/// A name the user typed for a new folder or a rename, trimmed, unless it
/// cannot be one.
fn checked_name(name: &str) -> Result<&str, BrowseError> {
    listed_name(name.trim())
}

/// A name as the device listed it (or the last part of a path), used
/// exactly as it is (#359): a name with a blank at either end is another
/// file than the one without, so it is never trimmed. Refused only when it
/// cannot be one name in a folder.
pub(super) fn listed_name(name: &str) -> Result<&str, BrowseError> {
    let reason = if name.is_empty() {
        "a name is needed"
    } else if name.contains('/') {
        "a name cannot contain /"
    } else if name == "." || name == ".." {
        "a name cannot be . or .."
    } else {
        return Ok(name);
    };
    Err(BrowseError::BadName {
        reason: reason.into(),
    })
}

/// The folder above `path`, as the device writes paths (`/var/tmp`,
/// `flash:/dir`, `flash:dir`); `None` at the top (`/`, `flash:`).
pub fn parent_folder(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => Some("/".into()),
        Some(at) => {
            let head = &trimmed[..at];
            Some(if head.ends_with(':') {
                format!("{head}/")
            } else {
                head.to_owned()
            })
        }
        None => match trimmed.find(':') {
            Some(at) if at + 1 < trimmed.len() => Some(trimmed[..=at].to_owned()),
            _ => None,
        },
    }
}

/// `name` in `folder`.
pub fn join_path(folder: &str, name: &str) -> String {
    if folder.ends_with('/') || folder.ends_with(':') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// What `typed` names while `folder` is shown: itself when absolute (or a
/// device's file system, `flash:`), else taken from `folder`; empty is
/// `folder`.
pub fn resolve_path(folder: &str, typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        folder.to_owned()
    } else if typed.starts_with('/') || typed.contains(':') {
        typed.to_owned()
    } else {
        join_path(folder, typed)
    }
}
