//! The transfer engine: whole files up to a device and down from it, over
//! the protocol its files are reached by (SFTP, or SCP with a connection
//! per transfer), one at a time per host, the rest waiting in order.
//!
//! A caller (the Files tab, the file job) gives the engine a [`Link`] for
//! each host and adds [`Transfer`]s; each comes back with a
//! [`TransferWatch`] that follows it from waiting to its [`Outcome`].
//! Watching never holds a transfer up: a watch keeps only the latest
//! status, however slowly (or never) it is read.
//!
//! What a transfer does besides moving bytes:
//!
//! - an upload computes the local file's MD5 and SHA-256 while reading it
//!   and gives them when it ends;
//! - the size is checked: after an SFTP upload the remote file is stat'ed,
//!   after a download the local file's size is compared with what the
//!   device said (SFTP's stat, SCP's header); an SCP upload cannot be
//!   checked, and its outcome says so;
//! - an SFTP upload is written under a temporary name beside the target,
//!   checked there ([`Transfer::check`], #522) and renamed over it when
//!   whole, so a failure or a cancel leaves the file that was there
//!   (#168). Where the device cannot rename over an
//!   existing file, the old file is renamed aside first, the new one
//!   renamed into place, and only then the old one deleted; any failure
//!   in between puts the old file back, or names where both are. A
//!   device that cannot rename at all can only be overwritten in place,
//!   which is refused until the transfer says it may ([`Transfer::in_place`]).
//!   A link at the target's name stays, and the file it leads to is what is
//!   replaced; where the device does not say which that is, it can only be
//!   overwritten in place as well (#639).
//!   A download is written to a `.<name>.part` file beside the target and
//!   renamed over it when whole;
//! - a failed or cancelled SFTP upload removes its partial remote file (or
//!   says why it remains), an SCP upload says one may remain, a failed or
//!   cancelled download removes its partial local file;
//! - a transfer fails as stalled when the device sends no byte for three
//!   connect timeouts (the stall rule counts the bytes it sends back, not
//!   how long a request takes: a slow link that keeps answering never
//!   stalls, #164);
//! - an SFTP transfer that failed or was cancelled can keep its partial file
//!   ([`Transfer::keep_part`]) and go on from it ([`Transfers::resume`])
//!   once [`Transfers::check_resume`] has compared the part with the other
//!   side and the user said yes; SCP cannot resume, and says so;
//! - a lost connection fails the running transfer with the reason; the
//!   waiting ones wait until the caller gives the host a new link
//!   ([`Transfers::connect`]) or cancels them.
//!
//! An SCP upload writes to the final name: SCP has no rename, so a failure
//! can leave a partial file in the original's place ([`Placed::InPlace`]).
//! A file is never held in memory: it goes through a buffer of
//! [`BUFFER_SIZE`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use sha2::Digest;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::watch;

use super::browser::edit::{FileVersion, NO_LONGER_THERE};
use super::failed_uploads::{Device, Verdict};
use super::local_room::LocalRoom;
use super::recorded::DeviceRecord;
use super::scp::{checked, DeviceTime};
use super::sftp::{file_error, RemoteWriter};
use super::verify::{verify_upload, Algorithm, Checked, UploadCheck, Verification};
use super::{
    FileConnection, FileError, Files, Lost, NoSftp, Protocol, RemoteEntry, Scp, ScpError, Sftp,
    Space,
};
use crate::logging::hex;

/// How much of a file is read (or written) at a time, locally.
const BUFFER_SIZE: usize = 256 * 1024;

/// How long a transfer that failed for a lost SCP connection waits to
/// learn why.
const LOST_REASON_WAIT: Duration = Duration::from_secs(1);

/// How long a cancelled SFTP upload waits for the device to remove its
/// partial file (#137). A device that stopped answering would otherwise
/// hold a cancel for the stall limit (45 s by default), longer than the
/// app waits for its jobs when it closes; the outcome then says a partial
/// file may remain.
pub const CANCEL_REMOVE_WAIT: Duration = Duration::from_secs(2);

/// One transfer, as [`Transfers::add`] numbers it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct TransferId(u64);

/// Which way a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// A local file to the device.
    Upload,
    /// A file on the device to a local file.
    Download,
}

/// What to transfer: a local file and a path on the device (its own
/// form: `/var/tmp/x`, `flash:x`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    /// An upload may overwrite a file in place when the device cannot
    /// rename, or when the file is behind a link and can be replaced in no
    /// other way (#639); a failure part-way then leaves a partial file in
    /// the old one's place. Without it such an upload to an existing file is
    /// refused before it sends a byte.
    pub in_place: bool,
    /// The user chose to write over the file in place, whatever the device
    /// can do (the answer to a device with no room for a second copy).
    pub write_in_place: bool,
    /// Send even when the device says it has less room than the file needs
    /// (#167): the answer to [`TransferError::NotEnoughSpace`]. The device's
    /// number can be wrong (a quota, a compressing file system).
    pub ignore_space: bool,
    /// A failed or cancelled SFTP transfer keeps the partial file it was
    /// writing (the temporary name on the device, the `.part` file beside
    /// the target) and says so ([`Partial::Kept`]), so that
    /// [`Transfers::resume`] can go on from it. Without it the partial file
    /// is removed.
    pub keep_part: bool,
    /// How an upload is checked on the device once it is sent (#166),
    /// before it is renamed into place where it is (#522), and
    /// a download that went on from a part once it is whole (#359).
    /// Nothing by default.
    pub check: UploadCheck,
    /// The finished file gets its source's modification time (#167): set
    /// over SFTP (`setstat` for an upload, the local file's time for a
    /// download), asked with `scp -p` over SCP. Off by default here; the
    /// Files tab's browsers turn it on.
    pub keep_time: bool,
    /// The part to go on from (set by [`Transfers::resume`]): the
    /// temporary name on the device for an upload, the local `.part` path
    /// for a download.
    resume: Option<String>,
    /// What the source (the local file of an upload, the device's file of
    /// a download) was when the kept part was started (#359): a resume
    /// goes on only while it still is.
    source: Option<Seen>,
    /// What the target must still be when the transfer starts (#359): a
    /// synchronisation's copy, checked again just before it runs, since
    /// its plan may be hours old by then.
    expect: Option<Expected>,
    /// The link an upload over SFTP goes through (#639), as [`run`] finds
    /// when its turn comes.
    through: Option<Through>,
    /// What a download does when something has its local name (#524):
    /// `None` replaces it, whatever it is.
    landing: Option<Landing>,
    /// The SHA-256 the local file of an upload must have: over SFTP a copy
    /// of other bytes is removed before it takes its place.
    content: Option<String>,
    /// An upload of what the user saved in the editor, which the record of
    /// the log folder tells apart (#616).
    pub(super) edited: bool,
    /// A download to a file of the app's own, which the user never opens: it
    /// gets no mark of where it came from.
    pub(super) scratch: bool,
}

/// Where a download that replaces nothing without a yes goes (#524).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Landing {
    /// The name asked for. While that is taken the file gets a number:
    /// `startup (2).cfg`.
    wanted: PathBuf,
    /// Something that may not be replaced had the name when it was asked
    /// for.
    taken: bool,
    /// The file at the name that the user said may be replaced, as it was
    /// then.
    replaces: Option<Seen>,
}

/// A file's size and modification time, as seen at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<std::time::SystemTime>,
}

impl Seen {
    /// What `metadata` says of a local file.
    fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            size: Some(metadata.len()),
            modified: metadata.modified().ok(),
        }
    }

    /// Whether `now` is the same file state as this, on the fields both
    /// give: a device may give fewer attributes in a listing than for a
    /// single file (#359), and a field one side lacks says nothing.
    fn agrees(self, now: Seen) -> bool {
        fn same<T: PartialEq>(then: Option<T>, now: Option<T>) -> bool {
            match (then, now) {
                (Some(then), Some(now)) => then == now,
                _ => true,
            }
        }
        same(self.size, now.size) && same(self.modified, now.modified)
    }
}

/// The link an upload goes through, which stays (#594, #639).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Through {
    /// The target is the file this link led to. When it does not lead there
    /// any more the upload fails with [`TransferError::LinkMoved`].
    To(String),
    /// The target is the link itself, as the device does not say where it
    /// leads: a rename would replace it, so it is written in place or not at
    /// all.
    Itself,
}

/// What a transfer's target must be when it starts ([`Transfer::expect`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Expected {
    /// Nothing at the name.
    Absent,
    /// A plain file (not a link) of this size and time.
    File(Seen),
    /// The file the editor opened (#525), through a link too: by size and
    /// time over SFTP, by its contents over SCP, which cannot stat.
    Opened(FileVersion),
}

impl Transfer {
    fn new(direction: Direction, local: PathBuf, remote: String) -> Self {
        Self {
            direction,
            local,
            remote,
            in_place: false,
            write_in_place: false,
            ignore_space: false,
            keep_part: false,
            check: UploadCheck::Off,
            keep_time: false,
            resume: None,
            source: None,
            expect: None,
            through: None,
            landing: None,
            content: None,
            edited: false,
            scratch: false,
        }
    }

    /// Sends the local file `local` to `remote`, replacing a file there.
    pub fn upload(local: impl Into<PathBuf>, remote: impl Into<String>) -> Self {
        Self::new(Direction::Upload, local.into(), remote.into())
    }

    /// Checks the upload on the device once it is sent, as `check` says
    /// (#166): the platform's checksum command, run and compared with the
    /// local file's hash.
    pub fn checking(mut self, check: UploadCheck) -> Self {
        self.check = check;
        self
    }

    /// Gives the finished file its source's modification time
    /// ([`Transfer::keep_time`]).
    pub fn keeping_time(mut self, keep: bool) -> Self {
        self.keep_time = keep;
        self
    }

    /// Writes the upload over the file in place, even on a device that
    /// renames: a failure part-way leaves a partial file in the old one's
    /// place.
    pub fn write_in_place(mut self, chosen: bool) -> Self {
        self.write_in_place = chosen;
        self
    }

    /// Sends an upload whatever the device says about its free space
    /// ([`Transfer::ignore_space`]).
    pub fn ignore_space(mut self, chosen: bool) -> Self {
        self.ignore_space = chosen;
        self
    }

    /// Keeps the partial file of a failed or cancelled SFTP transfer, to go
    /// on from ([`Transfer::keep_part`]).
    pub fn keep_part(mut self, keep: bool) -> Self {
        self.keep_part = keep;
        self
    }

    /// Lets an upload overwrite a file in place where nothing else goes
    /// ([`Transfer::in_place`]).
    pub fn in_place(mut self, allowed: bool) -> Self {
        self.in_place = allowed;
        self
    }

    /// Starts only while the target is still `target` (#359), and looks
    /// again just before the file is put in place. Otherwise it fails with
    /// [`TransferError::TargetChanged`] (a synchronisation's copies, SFTP
    /// only) or [`TransferError::ChangedSinceOpened`] (the editor's save),
    /// and the target stays as it is.
    pub(crate) fn expecting(mut self, target: Expected) -> Self {
        self.expect = Some(target);
        self
    }

    /// Puts an upload in place only if what was read has this SHA-256
    /// ([`Transfer::content`]).
    pub(crate) fn of_content(mut self, sha256: String) -> Self {
        self.content = Some(sha256);
        self
    }

    /// It is what the user saved in the editor ([`Transfer::edited`]).
    pub(super) fn edited(mut self) -> Self {
        self.edited = true;
        self
    }

    /// Fetches `remote` into the local file `local`, replacing a file
    /// there.
    pub fn download(remote: impl Into<String>, local: impl Into<PathBuf>) -> Self {
        Self::new(Direction::Download, local.into(), remote.into())
    }

    /// The download replaces nothing without a yes (#524). `replace` is
    /// that yes, for the file that has the name now; anything else that has
    /// the name when the download is added, or by the time it is whole,
    /// stays, and the file is saved beside it under a numbered name
    /// ([`Placed::SavedAs`]). So is one whose name another download is on its
    /// way to. Looks at the disk.
    pub(crate) fn replacing_only(mut self, replace: bool) -> Self {
        let there = std::fs::symlink_metadata(&self.local).ok();
        let replaces = there
            .as_ref()
            .filter(|there| replace && !there.is_dir())
            .map(Seen::of);
        self.landing = Some(Landing {
            wanted: self.local.clone(),
            taken: there.is_some() && replaces.is_none(),
            replaces,
        });
        self
    }

    /// The local name a download was asked to have, which is not its
    /// [`Self::local`] when that was taken (#524).
    pub(crate) fn wanted(&self) -> &Path {
        self.landing
            .as_ref()
            .map_or(&self.local, |landing| &landing.wanted)
    }
}

/// Where a transfer is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// In its host's waiting list.
    Waiting,
    /// Connecting for the transfer (SCP).
    Connecting,
    /// Moving bytes: `done` of `total` (`None` while the size is not known).
    Running { done: u64, total: Option<u64> },
    /// An upload is sent and being checked on the device (#166).
    Verifying,
    /// Ended. The last status.
    Finished(Outcome),
}

/// How a transfer ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(Done),
    Failed {
        error: TransferError,
        partial: Partial,
    },
    /// Cancelled, waiting or running.
    Cancelled {
        partial: Partial,
    },
}

/// A transfer that went through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// The file's size.
    pub bytes: u64,
    /// The local file's hashes, for an upload.
    pub hashes: Option<Hashes>,
    pub size: SizeCheck,
    /// How the file came to be at its name.
    pub placed: Placed,
    /// What the check of the upload on the device said (#166).
    pub verification: Verification,
    /// What became of the file's modification time (#167).
    pub time: TimeKept,
    /// A resume that could not go on from its part and sent the whole
    /// file instead (#359): why.
    pub restarted: Option<String>,
}

/// What a transfer did about the file's modification time (#167).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeKept {
    /// It was not asked to keep it.
    NotAsked,
    /// The finished file has its source's time (to the second over SFTP).
    Kept,
    /// Over SCP, an upload sent the time (`scp -p`): the device does not
    /// say whether it kept it.
    Sent,
    /// The file is in place with a time of its own: the reason.
    NotKept { reason: String },
}

impl TimeKept {
    /// What the user should be told, if anything.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::NotAsked | Self::Kept => None,
            Self::Sent => Some(
                "the file's modification time was sent to the device; SCP cannot say whether it kept it"
                    .into(),
            ),
            Self::NotKept { reason } => Some(format!(
                "the file's modification time was not kept: {reason}"
            )),
        }
    }
}

/// How a transfer put the file at its name (#168).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Placed {
    /// It was written under another name and put in place when whole:
    /// until then a file already at the name stayed as it was.
    Renamed,
    /// It was written to its own name: SCP cannot rename, and some SFTP
    /// devices cannot either. A failure may leave a partial file where the
    /// old one was.
    InPlace,
    /// It was written in place, through the link at its name (#639).
    InPlaceThroughLink,
    /// As `InPlace`, and the rename probe's empty file could not be
    /// removed: it is kept under this name.
    InPlaceLeaving { name: String },
    /// It is in place, but the old file could not be deleted afterwards:
    /// it is kept under this name.
    OldKept { name: String },
    /// A download whose local name `wanted` was taken (#524): it was saved
    /// as `path`, and what has the name stays.
    SavedAs { wanted: PathBuf, path: PathBuf },
}

impl Placed {
    /// What the user should be told, if anything.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Renamed => None,
            Self::InPlace => Some(
                "this device cannot rename files: the file was written to its own name, so a failure would have left a partial file in the old one's place"
                    .into(),
            ),
            Self::InPlaceThroughLink => Some(
                "the file behind the link at that name was written in place, so a failure would have left a partial file there"
                    .into(),
            ),
            Self::InPlaceLeaving { name } => Some(format!(
                "this device cannot rename files: the file was written to its own name, so a failure would have left a partial file in the old one's place; an empty file {name} left by the check for that could not be removed"
            )),
            Self::OldKept { name } => Some(format!(
                "the new file is in place, but the old one could not be deleted: it is kept as {name}"
            )),
            Self::SavedAs { wanted, path } => Some(format!(
                "the name {} was taken here, or another download was on its way to it: this file was saved as {}",
                name_of(wanted),
                name_of(path)
            )),
        }
    }

    /// Where a finished download to `local` is.
    pub(crate) fn at<'a>(&'a self, local: &'a Path) -> &'a Path {
        match self {
            Self::SavedAs { path, .. } => path,
            _ => local,
        }
    }
}

/// The last part of a local path, for words.
fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A file's hashes, in lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hashes {
    pub md5: String,
    pub sha256: String,
}

/// Whether the size of what arrived was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum SizeCheck {
    /// The size that arrived is the size that was sent.
    #[error("the size was checked")]
    Checked,
    /// It could not be: an SCP upload (SCP has no way to ask), or a device
    /// that did not say a file's size.
    #[error("the size the device wrote could not be checked")]
    NotChecked,
}

/// What a transfer that did not go through left behind.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Partial {
    #[error("no partial file was left")]
    Nothing,
    #[error("the partial file was removed from the device")]
    RemovedFromDevice,
    /// The remove failed (a Junos read-only login cannot delete; the
    /// connection was lost).
    #[error("a partial file remains on the device; it could not be removed ({reason})")]
    RemainsOnDevice { reason: String },
    /// Written in place through a link that does not say where it leads
    /// (#639): a remove would take the link away, not the file.
    #[error("a partial file remains on the device, where the link at that name leads: it was not removed, as that would have removed the link")]
    RemainsBehindLink,
    /// Written over the old file at its own name: that one is gone already,
    /// and what came of the new one is not removed, as nothing would be left
    /// there (#659).
    #[error("a partial file remains on the device under the file's own name: it was written over the old one")]
    RemainsInPlace,
    /// SCP cannot remove a file; some devices (IOS) remove it themselves.
    #[error("a partial file may remain on the device (SCP cannot remove it)")]
    MayRemainOnDevice,
    /// A cancelled upload's remove went unanswered for
    /// [`CANCEL_REMOVE_WAIT`]: the device may still do it, or not.
    #[error(
        "a partial file may remain on the device: it did not answer the request to remove it within {} s",
        .after.as_secs()
    )]
    RemoveUnanswered { after: Duration },
    /// An overwrite that failed after the old file was moved aside and the
    /// new one could not be put at its name, and the old one could not be
    /// put back: both files are on the device.
    #[error("both files are on the device: the old one is kept as {old} and the new one as {new}")]
    BothKept { old: String, new: String },
    /// Kept on purpose ([`Transfer::keep_part`]): the temporary file on the
    /// device or the `.part` file beside the target, to go on from.
    #[error("the partial file was kept as {part}: the transfer can go on from it")]
    Kept { part: String },
    /// An upload written to its own name whose checksum on the device
    /// differs (#166): the whole file is there, as it was sent.
    #[error("the file as it was sent is on the device{}", not_noted(.unnoted))]
    SentWhole {
        /// Why Synchronise and file jobs will not know of it (#522).
        unnoted: Option<String>,
    },
    #[error("the partial local file was removed")]
    RemovedLocally,
    /// The transfer stopped on a fault in the app before it could say
    /// what it left (#347).
    #[error("a partial file may remain: the transfer stopped before it could tell")]
    Unknown,
    /// The device was asked to put the new file at its name, or to open the
    /// one there to write over it, and whether it did is not known (#616).
    #[error(
        "the device did not say whether it did it: the file there may be the old one, the new one or empty"
    )]
    MayBeReplaced,
    #[error("a partial local file remains; it could not be removed ({reason})")]
    RemainsLocally { reason: String },
}

/// Why a transfer failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransferError {
    /// The local file could not be read or written.
    #[error("{0}")]
    Local(String),
    /// This computer's disk has no room for a download: why. Its part is
    /// removed, never kept, as it is what fills the disk.
    #[error("{0}")]
    NoRoomHere(String),
    /// SFTP's refusal or failure, in the app's words.
    #[error("{0}")]
    Device(FileError),
    /// SCP's.
    #[error("{0}")]
    Scp(ScpError),
    #[error("the connection was lost: {0}")]
    Lost(Lost),
    /// Lost while the device worked out an SFTP upload's checksum, before
    /// the file got its name (#522).
    #[error("the connection was lost while the device worked out the checksum, before the file was put in place: {0}. If this happens each time, turn \"Check uploads on the device\" off for the host")]
    LostWhileChecked(Lost),
    /// No byte moved for the stall limit (three connect timeouts).
    #[error("no byte moved for {} s: the device stopped answering", .after.as_secs())]
    Stalled { after: Duration },
    /// Bytes came, but so few that the transfer would not end: in a job,
    /// which nobody may be watching.
    #[error("hardly anything moved for {} minutes: the device is too slow or keeps the transfer open", .after.as_secs() / 60)]
    TooSlow { after: Duration },
    /// After an SFTP upload the device holds another size than was sent.
    #[error("the device holds {found} bytes of the {sent} sent")]
    SizeOnDevice { sent: u64, found: u64 },
    /// After an upload the device's checksum is not the local file's
    /// (#166).
    #[error("the {algorithm} checksum on the device ({device}) is not the file's ({sent}): the file did not arrive as it was sent")]
    ChecksumDiffers {
        algorithm: Algorithm,
        sent: String,
        device: String,
    },
    /// A download ended with another size than the device announced.
    #[error("the device announced {announced} bytes and {received} arrived")]
    SizeDiffers { announced: u64, received: u64 },
    /// The local file of an upload was not the planned one any more when it
    /// was read ([`Transfer::of_content`]).
    #[error("the file changed while it was sent: what was read is not the file that was planned (SHA-256 {read} read, {planned} planned), and it was not put in place")]
    OtherContent { read: String, planned: String },
    /// The device cannot rename files, so a file at the name could only be
    /// overwritten in place; the transfer was not allowed to
    /// ([`Transfer::in_place`]). Nothing was sent or changed.
    #[error("this device cannot rename files, so {path} could only be overwritten in place: a failure part-way would leave a partial file in the old one's place. Nothing was sent and the old file is as it was")]
    OnlyInPlace { path: String },
    /// A link has the name, and the device does not say where it leads
    /// (#639). A rename would replace the link, so the file behind it could
    /// only be overwritten in place, which the transfer was not allowed to
    /// ([`Transfer::in_place`]). Nothing was sent or changed.
    #[error("{path} is a link, and the device does not say where it leads, so the file behind it could only be overwritten in place: a failure part-way would leave a partial file there. Nothing was sent and the file is as it was")]
    LinkInPlace { path: String },
    /// The device lets this login make no file in the folder of the file a
    /// link leads to (#639), so that file could only be overwritten in
    /// place, which the transfer was not allowed to
    /// ([`Transfer::in_place`]). Nothing was sent or changed.
    #[error("{path} leads to {target}, and the device refused a new file beside that one ({reason}), so it could only be overwritten in place: a failure part-way would leave a partial file there. Nothing was sent and the file is as it was")]
    NoCopyBehindLink {
        path: String,
        target: String,
        reason: String,
    },
    /// What a link leads to is a device, a pipe or a socket (#639):
    /// `/dev/null`, say, which nothing may take the place of.
    #[error("{path} is a link to something that is not a file. Nothing was sent")]
    LinkToNoFile { path: String },
    /// The same, and nothing is behind the link, or the device does not let
    /// it be looked at.
    #[error("{path} is a link, and what it leads to is not there or the device does not let it be looked at. Nothing was sent")]
    LinkToNothing { path: String },
    /// The link an upload goes through was turned to something else while it
    /// ran: looked at just before the copy is put in place. Nothing was
    /// replaced.
    #[error(
        "the link {path} was turned to something else during the upload. Nothing was replaced"
    )]
    LinkMoved { path: String },
    /// The name an upload was to have is a folder's on the device, or a link
    /// to one (#524): looked at before a byte is sent, and again before what
    /// has the name is moved aside. The folder is where it was.
    #[error("a folder with that name is there: {path}. The file was not put in its place, and the folder is as it was")]
    FolderThere { path: String },
    /// The copy beside the old file could not be written, with a file at
    /// the name: the device may have no room for a second copy. The old
    /// file is untouched.
    #[error("{reason}. The old file {path} is untouched. If the device has no room for a second copy, delete the old file first, or overwrite it in place")]
    NoRoomForCopy { path: String, reason: String },
    /// Before an SFTP upload sends a byte, the device said it has less free
    /// room in the folder than the file needs (#167). Nothing was written;
    /// [`Transfer::ignore_space`] sends it anyway.
    #[error("the device has {free} bytes free in {folder}{} and the file is {needed} bytes: it may not fit. Nothing was sent", wanted(*in_flight))]
    NotEnoughSpace {
        folder: String,
        free: u64,
        needed: u64,
        /// What the host's other uploads under way still need of `free`
        /// (#167).
        in_flight: u64,
    },
    /// The part to go on from is not what the other side holds (#164): the
    /// transfer did not start; the part was removed.
    #[error("the partial file cannot be continued: {0}")]
    ResumeRefused(String),
    /// The target is no longer what the plan saw (#359): a
    /// synchronisation's copy, checked again just before it starts. Nothing
    /// was moved.
    #[error("{path} changed since the comparison: not copied")]
    TargetChanged { path: String },
    /// A synchronisation's copy from the device of a file whose last upload
    /// failed its checksum, or is still being checked (#522): looked at just
    /// before it starts and again before it is put in place. Nothing here was
    /// changed.
    #[error("{reason}")]
    UploadUnproven { reason: &'static str },
    /// The file on the device is not the one the editor opened (#525): why.
    /// Looked at when the save starts and again before it is put in place.
    /// The file there is as it was.
    #[error(
        "the file changed on the device since it was opened: {reason}. It was not overwritten"
    )]
    ChangedSinceOpened { reason: String },
    /// Over SCP, the device refused to give back the file the editor opened,
    /// so whether it changed is not known (#594): the device's words.
    /// Nothing was sent.
    #[error("the file on the device could not be read again to see whether it changed: {reason}. It was not overwritten")]
    NotReadAgain { reason: String },
    /// Connecting for an SCP transfer failed.
    #[error("could not connect for the transfer: {0}")]
    Connect(String),
    /// The device took no more sessions (#167): the transfer waits for
    /// another to end when others run, and fails with this when none does.
    #[error("the device took no more sessions: {0}")]
    SessionRefused(String),
    /// The login was let go before the transfer sent anything (#453): it
    /// waits for the host's next link, and never ends with this while its
    /// host is open.
    #[error("could not connect for the transfer: {0}")]
    NoLogin(String),
    /// The user said no to a question while the transfer connected (the
    /// login cancelled, the host key refused): why. Only this transfer
    /// fails; the host's next one connects and asks for itself.
    #[error("{0}")]
    Declined(String),
    /// The transfer stopped on a fault in the app (a panic): what it said.
    /// The host's next transfer goes on (#347).
    #[error("the transfer stopped on a fault in the app ({0})")]
    Fault(String),
}

/// The words for a damaged file that could not be noted.
fn not_noted(reason: &Option<String>) -> String {
    match reason {
        None => String::new(),
        Some(reason) => format!(
            "; that could not be noted ({reason}), so do not copy it back: a later Synchronise will not know that it is damaged"
        ),
    }
}

/// The words for what other transfers under way want of the free room.
fn wanted(in_flight: u64) -> String {
    match in_flight {
        0 => String::new(),
        n => format!(" ({n} of them wanted by other transfers under way)"),
    }
}

impl TransferError {
    /// Whether the device refused an extra session or channel (#167): it
    /// closed the connection before the login began, or would not open the
    /// channel on a connection that was up. Never a failed login, a
    /// rejected one-time code or an unreachable host: those fail the
    /// transfer, and are not tried again by it.
    fn channel_refused(&self) -> bool {
        matches!(
            self,
            Self::SessionRefused(_) | Self::Scp(super::scp::ScpError::Connection(_))
        )
    }

    /// Whether the host's connection is gone: its waiting transfers then
    /// wait for a new link.
    fn connection_gone(&self) -> bool {
        matches!(
            self,
            Self::Lost(_)
                | Self::LostWhileChecked(_)
                | Self::Connect(_)
                | Self::SessionRefused(_)
                | Self::NoLogin(_)
        )
    }
}

/// Whether a file is on the device, for an overwrite question and the
/// file job's "already there" rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Presence {
    /// It is there (`size` when the device says).
    Exists {
        size: Option<u64>,
    },
    Absent,
    /// The protocol cannot ask (SCP).
    CannotTell,
}

impl Sftp {
    /// Whether `path` is there, and its size.
    pub async fn presence(&self, path: &str) -> Result<Presence, FileError> {
        match self.stat(path).await {
            Ok(entry) => Ok(Presence::Exists { size: entry.size }),
            Err(FileError::NotFound { .. }) => Ok(Presence::Absent),
            Err(error) => Err(error),
        }
    }
}

impl Files {
    /// [`Sftp::presence`]; over SCP, [`Presence::CannotTell`].
    pub async fn presence(&self, path: &str) -> Result<Presence, FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.presence(path).await,
            Self::Scp(_) => Ok(Presence::CannotTell),
        }
    }
}

/// A future the engine awaits; `Send`, for its tasks.
pub type Connecting<'a> =
    Pin<Box<dyn Future<Output = Result<FileConnection, ConnectFailure>> + Send + 'a>>;

/// Why [`Connect::connect`] gave no connection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectFailure {
    /// The connection failed (`TransferError::Connect`): the host's
    /// waiting transfers wait for a new link.
    #[error("{0}")]
    Failed(String),
    /// The user said no to a question (`TransferError::Declined`): this
    /// transfer fails alone and the next one connects.
    #[error("{0}")]
    Declined(String),
    /// The device took no more sessions (it closed the connection before
    /// the login began, as IOS does when its lines are in use): nothing
    /// was sent, so a transfer may wait for another to end and try again
    /// (#167). A failed login, a rejected code or an unreachable host is
    /// never this.
    #[error("{0}")]
    Refused(String),
    /// The login it connects with was let go before this transfer sent
    /// anything (#453: the device refused it to the transfer before): it
    /// goes back to the queue, and waits with the others for a new link.
    #[error("{0}")]
    NoLogin(String),
}

impl From<String> for ConnectFailure {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// How an SCP transfer gets its connection: one per transfer. [`Scp`]
/// connects unattended; a caller that asks the user (the Files tab) gives
/// its own.
pub trait Connect: Send + Sync + 'static {
    /// A new logged-in connection, or why there is none.
    fn connect(&self) -> Connecting<'_>;

    /// Why the host's files are reached over SCP, when SFTP was tried
    /// first: a path SCP refuses says so, since SFTP would take it.
    fn no_sftp(&self) -> Option<NoSftp> {
        None
    }

    /// The device it connects to, for the note of an upload that failed its
    /// check (#522). `None`: nothing is noted.
    fn device(&self) -> Option<Device> {
        None
    }

    /// Wipes and drops the login it connects with (#96: the vault was
    /// locked); its later connections are refused. Nothing by default.
    fn forget_login(&self) {}
}

impl Connect for Scp {
    fn no_sftp(&self) -> Option<NoSftp> {
        Some(Scp::no_sftp(self))
    }

    fn device(&self) -> Option<Device> {
        Some(Scp::device(self))
    }

    fn forget_login(&self) {
        Scp::forget_login(self);
    }

    fn connect(&self) -> Connecting<'_> {
        Box::pin(async move {
            self.connect_unattended()
                .await
                .map_err(|error| match error {
                    // Every transfer waiting is refused at once (#96), rather
                    // than left waiting for a new link.
                    crate::session::connection::ConnectError::VaultLocked => {
                        ConnectFailure::Declined(error.to_string())
                    }
                    crate::session::connection::ConnectError::Failed(
                        crate::session::OpenError::ClosedBeforeLogin,
                    ) => ConnectFailure::Refused(error.to_string()),
                    error => ConnectFailure::Failed(error.to_string()),
                })
        })
    }
}

/// How the engine reaches a host's files.
#[derive(Clone)]
pub struct Link {
    pub(super) inner: LinkInner,
    /// Where the uploads that go over it are recorded, if they are (#616).
    record: Option<Arc<DeviceRecord>>,
}

#[derive(Clone)]
pub(super) enum LinkInner {
    /// SFTP on an open connection, shared by the host's transfers.
    Sftp {
        sftp: Sftp,
        /// Held when the link owns it ([`Link::from`] a [`Files`]).
        _connection: Option<Arc<FileConnection>>,
        /// The connection an upload's check runs its command over (#166):
        /// the one SFTP is on, held by whoever opened it.
        commands: Option<Weak<FileConnection>>,
    },
    /// SCP: a connection per transfer.
    Scp(Arc<dyn Connect>),
}

impl Link {
    fn over(inner: LinkInner) -> Self {
        Self {
            inner,
            record: None,
        }
    }

    /// The same link, each upload that goes over it told to `record` (#616).
    pub(super) fn with_record(mut self, record: Arc<DeviceRecord>) -> Self {
        self.record = Some(record);
        self
    }

    /// SFTP on a connection the caller keeps open (the Files tab's
    /// browser shares it).
    pub fn sftp(sftp: Sftp) -> Self {
        Self::over(LinkInner::Sftp {
            sftp,
            _connection: None,
            commands: None,
        })
    }

    /// SFTP on `connection`, which the caller keeps open and shares: an
    /// upload's check (#166) runs its command over it, as long as the
    /// caller holds it.
    pub fn sftp_on(sftp: Sftp, connection: &Arc<FileConnection>) -> Self {
        Self::over(LinkInner::Sftp {
            sftp,
            _connection: None,
            commands: Some(Arc::downgrade(connection)),
        })
    }

    /// SFTP on `connection`, which the link holds open too (#348): a Files
    /// tab's browser gives this to the engine, so that the connection ends
    /// only once the browser, the host's engine entry and every transfer
    /// running over it have all let go.
    pub(crate) fn sftp_held(sftp: Sftp, connection: Arc<FileConnection>) -> Self {
        Self::over(LinkInner::Sftp {
            sftp,
            commands: Some(Arc::downgrade(&connection)),
            _connection: Some(connection),
        })
    }

    /// SCP, connecting for each transfer with `connect`.
    pub fn scp(connect: impl Connect) -> Self {
        Self::over(LinkInner::Scp(Arc::new(connect)))
    }

    pub fn protocol(&self) -> Protocol {
        match self.inner {
            LinkInner::Sftp { .. } => Protocol::Sftp,
            LinkInner::Scp(_) => Protocol::Scp,
        }
    }

    /// Whether `path` is there ([`Sftp::presence`]); over SCP,
    /// [`Presence::CannotTell`].
    pub async fn presence(&self, path: &str) -> Result<Presence, FileError> {
        match &self.inner {
            LinkInner::Sftp { sftp, .. } => sftp.presence(path).await,
            LinkInner::Scp(_) => Ok(Presence::CannotTell),
        }
    }

    /// The details of `path` ([`Sftp::stat`]); over SCP, `None`: it cannot
    /// say (#167).
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>, FileError> {
        match &self.inner {
            LinkInner::Sftp { sftp, .. } => sftp.stat(path).await.map(Some),
            LinkInner::Scp(_) => Ok(None),
        }
    }

    /// Whether `path` is a link on the device, and where it leads (#594).
    /// Over SCP always [`Behind::NoLink`]: it cannot say, and writes through
    /// a link anyway.
    pub(crate) async fn behind_link(&self, path: &str) -> Result<Behind, FileError> {
        let LinkInner::Sftp { sftp, .. } = &self.inner else {
            return Ok(Behind::NoLink);
        };
        // An answer of `None` is the device's no, not a fault on the way.
        fn answered<T>(answer: Result<T, FileError>) -> Result<Option<T>, FileError> {
            match answer {
                Ok(answer) => Ok(Some(answer)),
                Err(
                    FileError::NotFound { .. }
                    | FileError::PermissionDenied { .. }
                    | FileError::Refused { .. },
                ) => Ok(None),
                Err(error) => Err(error),
            }
        }
        let is_link = |entry: &RemoteEntry| entry.kind == super::EntryKind::Link;
        if !answered(sftp.lstat(path).await)?.is_some_and(|entry| is_link(&entry)) {
            return Ok(Behind::NoLink);
        }
        let there = answered(sftp.stat(path).await)?.is_some();
        // Some devices only tidy the path up, and answer with the link's.
        if let Some(target) = answered(sftp.canonical(path).await)? {
            let led_to = match sftp.lstat(&target).await {
                Ok(entry) => !is_link(&entry),
                // The end of a link that leads nowhere yet, as OpenSSH says it.
                Err(FileError::NotFound { .. }) => !there,
                error => answered(error)?.is_some(),
            };
            if led_to {
                return Ok(Behind::File(target));
            }
        }
        Ok(if there {
            Behind::Unsaid
        } else {
            Behind::Nothing
        })
    }

    /// The free and total space of the file system holding `folder`
    /// ([`Sftp::space`]); over SCP, and where the device does not say,
    /// `None`: unknown, never a guess (#167).
    pub async fn space(&self, folder: &str) -> Result<Option<Space>, FileError> {
        match &self.inner {
            LinkInner::Sftp { sftp, .. } => sftp.space(folder).await,
            LinkInner::Scp(_) => Ok(None),
        }
    }

    /// Whether `other` is this link (or a clone of it): the same SCP
    /// connector, or SFTP on the same connection.
    fn is(&self, other: &Link) -> bool {
        match (&self.inner, &other.inner) {
            (LinkInner::Scp(this), LinkInner::Scp(other)) => Arc::ptr_eq(this, other),
            (
                LinkInner::Sftp {
                    commands: Some(this),
                    ..
                },
                LinkInner::Sftp {
                    commands: Some(other),
                    ..
                },
            ) => Weak::ptr_eq(this, other),
            _ => false,
        }
    }

    /// Wipes and drops the login an SCP link connects with (#96); an SFTP
    /// link's connection is open and stays so.
    pub(super) fn forget_login(&self) {
        if let LinkInner::Scp(connect) = &self.inner {
            connect.forget_login();
        }
    }

    /// Whether the link's connection is known to be gone.
    fn lost(&self) -> bool {
        match &self.inner {
            LinkInner::Sftp { sftp, .. } => sftp.lost_reason().is_some(),
            LinkInner::Scp(_) => false,
        }
    }
}

impl From<Files> for Link {
    /// A link that owns the connection (SFTP) or connects per transfer
    /// (SCP, unattended).
    fn from(files: Files) -> Self {
        match files {
            Files::Sftp { connection, sftp } => {
                let connection = Arc::new(connection);
                Self::sftp_held(sftp, connection)
            }
            Files::Scp(scp) => Self::scp(scp),
        }
    }
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Link").field(&self.protocol()).finish()
    }
}

/// What is behind a name on the device ([`Link::behind_link`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Behind {
    /// It is no link.
    NoLink,
    /// It is a link to the file of this path (which may be gone).
    File(String),
    /// It is a link to something, and the device does not say to what.
    Unsaid,
    /// It is a link to something that is not there, and the device does not
    /// say to what.
    Nothing,
}

/// Follows one transfer: its latest [`Status`], ending with
/// [`Status::Finished`]. Only the latest status is kept, so a watch read
/// slowly (or never) costs the transfer nothing.
#[derive(Debug, Clone)]
pub struct TransferWatch {
    status: watch::Receiver<Status>,
}

impl TransferWatch {
    /// The latest status.
    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    /// The latest status, marked as seen.
    pub(crate) fn latest(&mut self) -> Status {
        self.status.borrow_and_update().clone()
    }

    /// The next status not seen yet (statuses in between may be skipped);
    /// `None` once the finished one has been seen.
    pub async fn changed(&mut self) -> Option<Status> {
        self.status.changed().await.ok()?;
        Some(self.status.borrow_and_update().clone())
    }

    /// Waits for the transfer to end.
    pub async fn outcome(mut self) -> Outcome {
        let finished = self
            .status
            .wait_for(|status| matches!(status, Status::Finished(_)))
            .await;
        match finished.as_deref() {
            Ok(Status::Finished(outcome)) => outcome.clone(),
            _ => Outcome::Failed {
                error: TransferError::Local("the transfer ended without an outcome".into()),
                partial: Partial::Nothing,
            },
        }
    }
}

/// The transfer engine: a waiting list per host, one transfer running per
/// host, hosts side by side. Cloning gives another handle on the same
/// engine.
///
/// [`Transfers::add`] and [`Transfers::connect`] start tasks: they must be
/// called within a Tokio runtime.
#[derive(Clone, Default)]
pub struct Transfers {
    state: Arc<Mutex<State>>,
    /// Never locked while waiting for `state`.
    names: Arc<LocalNames>,
}

/// The local names that downloads are on their way to, waiting ones
/// included, over every host (#524).
#[derive(Default)]
struct LocalNames(Mutex<HashMap<PathBuf, usize>>);

impl LocalNames {
    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, usize>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Notes `path`; `None` when `only_free` and a download is on its way
    /// to it.
    fn take(self: &Arc<Self>, path: &Path, only_free: bool) -> Option<NameTaken> {
        let key = local_key(path);
        let mut held = self.held();
        let count = held.entry(key.clone()).or_default();
        if only_free && *count > 0 {
            return None;
        }
        *count += 1;
        Some(NameTaken {
            names: self.clone(),
            key,
        })
    }

    /// Takes the local name of the download `transfer`, giving it a
    /// numbered one when its own is taken and it may not replace what has
    /// it ([`Transfer::replacing_only`]). A name that is taken on the disk
    /// after this is seen when the file is put in place.
    fn land(self: &Arc<Self>, transfer: &mut Transfer) -> Option<NameTaken> {
        let Some(landing) = &mut transfer.landing else {
            return self.take(&transfer.local, false);
        };
        if !landing.taken {
            if let Some(name) = self.take(&transfer.local, true) {
                return Some(name);
            }
        }
        for copy in 2..NUMBERS_TRIED {
            let path = numbered(&landing.wanted, copy);
            if std::fs::symlink_metadata(&path).is_ok() {
                continue;
            }
            if let Some(name) = self.take(&path, true) {
                transfer.local = path;
                landing.taken = false;
                landing.replaces = None;
                return Some(name);
            }
        }
        // No name is free: putting it in place says so.
        self.take(&transfer.local, false)
    }
}

/// A download's local name, free again when this is dropped.
struct NameTaken {
    names: Arc<LocalNames>,
    key: PathBuf,
}

impl Drop for NameTaken {
    fn drop(&mut self) {
        let mut held = self.names.held();
        if let Some(count) = held.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                held.remove(&self.key);
            }
        }
    }
}

/// How many numbered names are tried for one download.
const NUMBERS_TRIED: u32 = 10_000;

/// `path` with ` (copy)` before its extension.
fn numbered(path: &Path, copy: u32) -> PathBuf {
    path.with_file_name(crate::names::numbered(&name_of(path), copy))
}

#[derive(Default)]
struct State {
    next: u64,
    hosts: HashMap<String, Host>,
    /// The latest failed or cancelled transfers, for [`Transfers::resume`]
    /// and the answer to why SCP cannot.
    ended: VecDeque<(TransferId, Ended)>,
    /// The host of each kept part being removed ([`Transfers::busy`]), by a
    /// number of its own, so that it follows a host that is renamed.
    discarding: HashMap<u64, String>,
    /// The last such number.
    discarded: u64,
    /// The last [`Host::generation`] given, to any host.
    generation: u64,
}

impl State {
    fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// The host the transfer `id` runs under: its id now, which is not the
    /// one it started under once the host was renamed (#463).
    fn runs_under(&mut self, id: TransferId) -> Option<(&String, &mut Host)> {
        self.hosts
            .iter_mut()
            .find(|(_, host)| host.running.iter().any(|running| running.id == id))
    }

    /// The id now of the host of `moves` that was `host`.
    fn follow(moves: &HashMap<&str, &str>, host: &mut String) {
        if let Some(to) = moves.get(host.as_str()) {
            *host = (*to).to_owned();
        }
    }
}

/// How many ended transfers the engine remembers.
const ENDED_KEPT: usize = 64;

/// A failed or cancelled transfer, as [`Transfers::resume`] needs it.
struct Ended {
    host: String,
    transfer: Transfer,
    /// The partial file it kept ([`Partial::Kept`]).
    part: Option<String>,
    protocol: Protocol,
}

/// Whether a failed or cancelled transfer can go on from where it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ResumeKind {
    /// Its partial file was kept: [`Transfers::resume`] goes on from it.
    Available,
    /// It went over SCP, which cannot resume: it starts again from the
    /// beginning.
    Scp,
    /// Nothing was kept (or the transfer is not known).
    Nothing,
}

/// What a part to go on from holds, once compared with the other side.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeOffer {
    /// The bytes the part holds: the transfer goes on from here (0 when
    /// it starts over).
    pub bytes: u64,
    /// The file's size (0 when the device does not give it).
    pub total: u64,
    /// How many bytes at the end of the part were read back from the other
    /// side and found equal (the device cannot give a hash: russh-sftp
    /// offers no `check-file`, so the check is the size and this tail).
    pub compared: u64,
    /// The part cannot be gone on from (#359): the source's size or time
    /// is not what it was when the part was started, or its bytes are not
    /// the source's. Resuming then sends the whole file again; this says
    /// why.
    pub starts_over: Option<String>,
}

impl ResumeOffer {
    /// An offer to send the whole file of `total` bytes again, and why.
    fn over(total: u64, why: String) -> Self {
        Self {
            bytes: 0,
            total,
            compared: 0,
            starts_over: Some(why),
        }
    }
}

/// A part compared with its source: the offer, and what the source is now.
struct PartCheck {
    offer: ResumeOffer,
    now: Seen,
}

/// Why a transfer cannot be resumed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResumeError {
    /// SCP cannot resume.
    #[error("SCP cannot resume a transfer: it starts again from the beginning")]
    Scp,
    /// No partial file was kept for it (it finished, was removed, or the
    /// transfer is not remembered any more).
    #[error("there is no partial file to go on from")]
    Nothing,
    /// The host has no link to check the part against.
    #[error("the device is not connected: connect to it first")]
    NotConnected,
    /// The part is not what the other side holds, or the check failed.
    #[error("{0}")]
    Check(TransferError),
}

#[derive(Default)]
struct Host {
    link: Option<Link>,
    /// Which link it holds, counted over every host, so that a transfer
    /// that lost another one does not drop this one.
    generation: u64,
    waiting: VecDeque<Queued>,
    running: Vec<Running>,
    /// How many transfers run at once ([`PARALLEL_DEFAULT`] until set).
    limit: Option<usize>,
    /// Whether the user was told the device took fewer at once.
    told: bool,
    /// Told once when the device refuses an extra session; one per tab
    /// (browser) on the host.
    notices: Vec<(u64, Notice)>,
    /// What the running uploads still need of the device's room.
    claims: Arc<Claims>,
}

struct Queued {
    id: TransferId,
    transfer: Transfer,
    status: watch::Sender<Status>,
    /// A download's local name, held until it has ended (#524).
    name: Option<NameTaken>,
}

/// How a host's tab is told something that ends nothing.
type Notice = Arc<dyn Fn(String) + Send + Sync>;

/// How many transfers an SFTP host runs at once unless told otherwise
/// (#167).
pub const PARALLEL_DEFAULT: usize = 3;
/// The most a host may be told to run at once.
pub const PARALLEL_MAX: usize = 8;

/// How many transfers an SCP host runs at once unless told otherwise: each
/// is a separate login (a one-time code each time), so more is opt-in.
pub const PARALLEL_DEFAULT_SCP: usize = 1;

impl Host {
    /// The limit chosen, or the default of the link's protocol.
    fn limit(&self) -> usize {
        self.limit
            .unwrap_or_else(|| match self.link.as_ref().map(Link::protocol) {
                Some(Protocol::Scp) => PARALLEL_DEFAULT_SCP,
                _ => PARALLEL_DEFAULT,
            })
    }
}

/// The room the running uploads of a host still need (#167), so that the
/// free-space check of one counts the bytes of the others.
#[derive(Default)]
pub(super) struct Claims {
    /// One check at a time, so that two uploads starting together do not
    /// both see the same free room.
    gate: tokio::sync::Mutex<()>,
    /// Held while an upload is put in place: a link and the file it leads to
    /// are two names of one file (#639), which for a moment is at neither.
    /// Uploads through no link share it, as they have a file each.
    placing: tokio::sync::RwLock<()>,
    list: Mutex<Vec<Claim>>,
}

/// [`Claims::placing`], held.
enum Placing<'a> {
    Shared {
        _held: tokio::sync::RwLockReadGuard<'a, ()>,
    },
    Alone {
        _held: tokio::sync::RwLockWriteGuard<'a, ()>,
    },
}

struct Claim {
    id: TransferId,
    folder: String,
    needed: u64,
    /// Where the transfer's count of bytes started (a part gone on from).
    had: u64,
    done: u64,
}

impl Claims {
    /// Waits until no other upload is putting in place what may be the same
    /// file: `linked` for an upload through a link.
    async fn placing(&self, linked: bool) -> Placing<'_> {
        match linked {
            true => Placing::Alone {
                _held: self.placing.write().await,
            },
            false => Placing::Shared {
                _held: self.placing.read().await,
            },
        }
    }

    fn others(&self, id: TransferId, folder: &str) -> u64 {
        let list = self.list.lock().unwrap();
        list.iter()
            .filter(|claim| claim.id != id && claim.folder == folder)
            .map(|claim| {
                claim
                    .needed
                    .saturating_sub(claim.done.saturating_sub(claim.had))
            })
            .fold(0, u64::saturating_add)
    }

    fn set(&self, id: TransferId, folder: &str, needed: u64, had: u64) {
        let mut list = self.list.lock().unwrap();
        list.retain(|claim| claim.id != id);
        list.push(Claim {
            id,
            folder: folder.to_owned(),
            needed,
            had,
            done: had,
        });
    }

    fn advance(&self, id: TransferId, done: u64) {
        let mut list = self.list.lock().unwrap();
        if let Some(claim) = list.iter_mut().find(|claim| claim.id == id) {
            claim.done = done;
        }
    }

    fn release(&self, id: TransferId) {
        self.list.lock().unwrap().retain(|claim| claim.id != id);
    }
}

struct Running {
    id: TransferId,
    remote: String,
    local: PathBuf,
    direction: Direction,
    /// Watches the status, to tell which transfers are connecting.
    status: watch::Receiver<Status>,
    cancel: Arc<watch::Sender<bool>>,
    /// Whether a stop keeps the partial file ([`Transfer::keep_part`]);
    /// closing the host clears it, so that nothing is left behind.
    keep: Arc<AtomicBool>,
    /// Its host was closed while it runs: it removes the part it kept
    /// instead of recording it.
    closed: bool,
}

impl Transfers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Gives `host` the link its transfers use from now on (a running one
    /// keeps its own), and starts the next waiting one.
    pub fn connect(&self, host: &str, link: Link) {
        {
            let mut state = self.state.lock().unwrap();
            let generation = state.next_generation();
            let entry = state.hosts.entry(host.to_owned()).or_default();
            entry.link = Some(link);
            entry.generation = generation;
        }
        self.pump(host);
    }

    /// Drops the logins the hosts' links keep for later connections (#96:
    /// the vault was locked): an SCP link's transfers are refused from now
    /// on ([`super::VAULT_LOCKED_LOGIN`]) until the host gets a new link.
    /// Connections open now (SFTP, a transfer running) go on.
    pub fn forget_logins(&self) {
        let links: Vec<Link> = {
            let state = self.state.lock().unwrap();
            state
                .hosts
                .values()
                .filter_map(|host| host.link.clone())
                .collect()
        };
        for link in links {
            link.forget_login();
        }
    }

    /// Whether `host` has a link that is not known to be lost. Without
    /// one, its transfers wait.
    pub fn is_connected(&self, host: &str) -> bool {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .and_then(|host| host.link.as_ref())
            .is_some_and(|link| !link.lost())
    }

    /// Adds `transfer` to the end of `host`'s waiting list. It starts when
    /// it comes first and the host has a link.
    pub fn add(&self, host: &str, transfer: Transfer) -> (TransferId, TransferWatch) {
        let (id, watch, _) = self.add_landing(host, transfer);
        (id, watch)
    }

    /// Whether a download is on its way to the local file `local` (#524).
    pub(crate) fn is_landing(&self, local: &Path) -> bool {
        self.names.held().contains_key(&local_key(local))
    }

    /// As [`Transfers::add`], with the local file the transfer has now: a
    /// download may have been given a numbered name
    /// ([`Transfer::replacing_only`]).
    pub(crate) fn add_landing(
        &self,
        host: &str,
        mut transfer: Transfer,
    ) -> (TransferId, TransferWatch, PathBuf) {
        let name = match transfer.direction {
            Direction::Download => self.names.land(&mut transfer),
            Direction::Upload => None,
        };
        let local = transfer.local.clone();
        let (status, watch) = watch::channel(Status::Waiting);
        let mut gone = Vec::new();
        let id = {
            let mut state = self.state.lock().unwrap();
            if transfer.resume.is_none() {
                // An older part kept for the same target is not offered
                // any more (this transfer picks a new one): it goes.
                let link = state.hosts.get(host).and_then(|h| h.link.clone());
                let (older, rest): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut state.ended)
                    .into_iter()
                    .partition(|(_, ended)| {
                        ended.host == host
                            && ended.part.is_some()
                            && ended.transfer.direction == transfer.direction
                            && ended.transfer.local == transfer.local
                            && ended.transfer.remote == transfer.remote
                    });
                state.ended = rest;
                gone.extend(older.into_iter().map(|(_, e)| (e, link.clone())));
            }
            state.next += 1;
            let id = TransferId(state.next);
            let entry = state.hosts.entry(host.to_owned()).or_default();
            entry.waiting.push_back(Queued {
                id,
                transfer,
                status,
                name,
            });
            id
        };
        self.discard(gone);
        self.pump(host);
        (id, TransferWatch { status: watch }, local)
    }

    /// `host`'s waiting transfers, in the order they will run.
    pub fn waiting(&self, host: &str) -> Vec<TransferId> {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .map(|host| host.waiting.iter().map(|queued| queued.id).collect())
            .unwrap_or_default()
    }

    /// `host`'s running transfer (the oldest, when several run).
    pub fn running(&self, host: &str) -> Option<TransferId> {
        self.running_all(host).first().copied()
    }

    /// Every transfer `host` runs now, the oldest first.
    pub fn running_all(&self, host: &str) -> Vec<TransferId> {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .map(|host| host.running.iter().map(|r| r.id).collect())
            .unwrap_or_default()
    }

    /// The transfers of `host` that are connecting now (over SCP, where a
    /// question may be open).
    pub fn connecting(&self, host: &str) -> Vec<TransferId> {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .map(|host| {
                host.running
                    .iter()
                    .filter(|r| matches!(*r.status.borrow(), Status::Connecting))
                    .map(|r| r.id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How many transfers `host` runs at once (#167).
    pub fn parallel(&self, host: &str) -> usize {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .map_or(PARALLEL_DEFAULT, |host| host.limit())
    }

    /// Sets how many transfers `host` runs at once, between 1 and
    /// [`PARALLEL_MAX`] (the number is clamped), and starts waiting ones if
    /// there is room now. Running transfers go on. A device that refused an
    /// extra channel may have lowered it ([`Transfers::on_notice`]): this
    /// sets it again.
    pub fn set_parallel(&self, host: &str, count: usize) {
        {
            let mut state = self.state.lock().unwrap();
            let entry = state.hosts.entry(host.to_owned()).or_default();
            entry.limit = Some(count.clamp(1, PARALLEL_MAX));
            entry.told = false;
        }
        self.pump(host);
    }

    /// Gives `host` what tells the tab `key` (its browser), once, that the
    /// device took fewer transfers at once than asked. A key given again
    /// replaces its own; other tabs on the host keep theirs.
    pub fn on_notice(&self, host: &str, key: u64, notice: impl Fn(String) + Send + Sync + 'static) {
        let mut state = self.state.lock().unwrap();
        let entry = state.hosts.entry(host.to_owned()).or_default();
        entry.notices.retain(|(held, _)| *held != key);
        entry.notices.push((key, Arc::new(notice)));
    }

    /// Takes away what [`Transfers::on_notice`] gave `key` (its tab closed).
    pub fn remove_notice(&self, host: &str, key: u64) {
        let mut state = self.state.lock().unwrap();
        if let Some(entry) = state.hosts.get_mut(host) {
            entry.notices.retain(|(held, _)| *held != key);
        }
    }

    /// Cancels a transfer: a waiting one leaves its list at once
    /// ([`Outcome::Cancelled`], nothing left behind); a running one stops
    /// and deals with its partial file. `false` when it is not waiting or
    /// running (finished, or unknown).
    pub fn cancel(&self, id: TransferId) -> bool {
        let mut state = self.state.lock().unwrap();
        for host in state.hosts.values_mut() {
            if let Some(at) = host.waiting.iter().position(|queued| queued.id == id) {
                let queued = host.waiting.remove(at).expect("just found");
                drop(queued.name);
                queued
                    .status
                    .send_replace(Status::Finished(Outcome::Cancelled {
                        partial: Partial::Nothing,
                    }));
                return true;
            }
            if let Some(running) = host.running.iter().find(|r| r.id == id) {
                running.cancel.send_replace(true);
                return true;
            }
        }
        false
    }

    /// Cancels the transfer `id` as its tab closing does (#167): a running
    /// one removes its partial file instead of keeping it to go on from.
    pub fn cancel_closing(&self, id: TransferId) -> bool {
        {
            let state = self.state.lock().unwrap();
            for host in state.hosts.values() {
                if let Some(running) = host.running.iter().find(|r| r.id == id) {
                    running.keep.store(false, Ordering::Release);
                }
            }
        }
        self.cancel(id)
    }

    /// Cancels every transfer of `host`, waiting and running, and forgets
    /// its link (the Files tab closing).
    pub fn close(&self, host: &str) {
        let (ids, gone) = {
            let mut state = self.state.lock().unwrap();
            let generation = state.next_generation();
            let Some(entry) = state.hosts.get_mut(host) else {
                return;
            };
            let link = entry.link.take();
            entry.generation = generation;
            entry.told = false;
            entry.notices.clear();
            for running in &mut entry.running {
                running.keep.store(false, Ordering::Release);
                running.closed = true;
            }
            let ids: Vec<TransferId> = entry
                .running
                .iter()
                .map(|r| r.id)
                .chain(entry.waiting.iter().map(|queued| queued.id))
                .collect();
            let (mine, rest): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut state.ended)
                .into_iter()
                .partition(|(_, ended)| ended.host == host);
            state.ended = rest;
            let gone: Vec<(Ended, Option<Link>)> = mine
                .into_iter()
                .map(|(_, ended)| (ended, link.clone()))
                .collect();
            (ids, gone)
        };
        self.discard(gone);
        for id in ids {
            self.cancel(id);
        }
    }

    /// Whether the transfer `id` is still running or waiting (#167).
    pub fn is_active(&self, id: TransferId) -> bool {
        let state = self.state.lock().unwrap();
        state.hosts.values().any(|entry| {
            entry.running.iter().any(|r| r.id == id)
                || entry.waiting.iter().any(|queued| queued.id == id)
        })
    }

    /// Every transfer still running or waiting, and every ended one that
    /// can still be asked about.
    pub(super) fn kept(&self) -> HashSet<TransferId> {
        let state = self.state.lock().unwrap();
        let queued = state.hosts.values().flat_map(|entry| {
            let running = entry.running.iter().map(|running| running.id);
            running.chain(entry.waiting.iter().map(|queued| queued.id))
        });
        queued
            .chain(state.ended.iter().map(|(id, _)| *id))
            .collect()
    }

    /// Whether kept parts of `host`'s ended transfers are being removed
    /// (#167).
    pub fn discarding(&self, host: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.discarding.values().any(|held| held == host)
    }

    /// Whether `host` still has a transfer running or kept parts being
    /// removed (what closing its connection has to wait for).
    pub fn busy(&self, host: &str) -> bool {
        let state = self.state.lock().unwrap();
        state
            .hosts
            .get(host)
            .is_some_and(|entry| !entry.running.is_empty())
            || state.discarding.values().any(|held| held == host)
    }

    /// Removes the parts the ended transfers `gone` kept: local ones at
    /// once, remote ones over the link given (while it is up), on the
    /// runtime. A part that cannot be removed stays; nothing here fails.
    /// Never called with the state locked.
    fn discard(&self, gone: Vec<(Ended, Option<Link>)>) {
        // The link is held until the part is removed: it may own the connection.
        let mut parts: Vec<(String, Link, String)> = Vec::new();
        for (ended, link) in gone {
            let Some(part) = ended.part else { continue };
            match ended.transfer.direction {
                Direction::Download => {
                    let _ = std::fs::remove_file(&part);
                }
                Direction::Upload => {
                    if let Some(link) = link
                        .filter(|link| matches!(link.inner, LinkInner::Sftp { .. }) && !link.lost())
                    {
                        parts.push((ended.host, link, part));
                    }
                }
            }
        }
        if parts.is_empty() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let remote: Vec<(u64, Link, String)> = {
            let mut state = self.state.lock().unwrap();
            parts
                .into_iter()
                .map(|(host, link, part)| {
                    state.discarded += 1;
                    let number = state.discarded;
                    state.discarding.insert(number, host);
                    (number, link, part)
                })
                .collect()
        };
        let engine = self.clone();
        runtime.spawn(async move {
            for (number, link, part) in remote {
                if let LinkInner::Sftp { sftp, .. } = &link.inner {
                    let _ = remove_remote(sftp, &part).await;
                }
                engine.state.lock().unwrap().discarding.remove(&number);
            }
        });
    }

    /// The hosts of `moves` (old id to new) were renamed or moved (#463):
    /// everything of theirs is under the new id from now on, in the same
    /// order and over the same link: what runs, what waits, the ended ones
    /// that can go on, and the limit and notices. A new id that is taken
    /// must have been closed first ([`Transfers::close`]): what it still
    /// runs, on its way out, ends beside the moved host's own, and nothing
    /// else of it stays. All the moves are made at once, so that a folder's
    /// hosts, or two that change places, do not meet. Within a Tokio runtime
    /// what waits and may run starts: a transfer that ended just before asks
    /// for the next one by the old id, where nothing waits any more.
    pub(crate) fn move_hosts(&self, moves: &HashMap<&str, &str>) {
        self.move_state(moves);
        if tokio::runtime::Handle::try_current().is_ok() {
            for to in moves.values() {
                self.pump(to);
            }
        }
    }

    /// [`Transfers::move_hosts`], but for starting what waits.
    fn move_state(&self, moves: &HashMap<&str, &str>) {
        let mut state = self.state.lock().unwrap();
        let moved: Vec<(&str, Host)> = moves
            .iter()
            .filter_map(|(from, to)| Some((*to, state.hosts.remove(*from)?)))
            .collect();
        for (to, mut host) in moved {
            if let Some(gone) = state.hosts.remove(to) {
                host.running.extend(gone.running);
                host.running.sort_by_key(|running| running.id);
            }
            state.hosts.insert(to.to_owned(), host);
        }
        for (_, ended) in &mut state.ended {
            State::follow(moves, &mut ended.host);
        }
        for host in state.discarding.values_mut() {
            State::follow(moves, host);
        }
    }

    /// The browser whose link is `gone` (if it had one) closed (#348): if
    /// `host`'s link is that one, or one known to be lost, or was dropped
    /// (an SCP login that failed), the host takes the first of `others`
    /// (the links of the tabs still open on it) that is not lost,
    /// and its waiting transfers start over it; with none, they wait for
    /// the next browser. A running one keeps its own link, and with it the
    /// connection, until it ends.
    pub(crate) fn hand_over(&self, host: &str, gone: Option<&Link>, others: Vec<Link>) {
        let handed = {
            let mut state = self.state.lock().unwrap();
            let generation = state.next_generation();
            let Some(entry) = state.hosts.get_mut(host) else {
                return;
            };
            if entry
                .link
                .as_ref()
                .is_some_and(|held| !gone.is_some_and(|gone| held.is(gone)) && !held.lost())
            {
                return;
            }
            entry.link = others.into_iter().find(|link| !link.lost());
            entry.generation = generation;
            entry.link.is_some()
        };
        if handed {
            self.pump(host);
        }
    }

    /// The failed or cancelled transfer `id`, as it was asked.
    pub(crate) fn ended_transfer(&self, id: TransferId) -> Option<Transfer> {
        let state = self.state.lock().unwrap();
        let (_, ended) = state.ended.iter().find(|(ended, _)| *ended == id)?;
        Some(ended.transfer.clone())
    }

    /// Whether the failed or cancelled transfer `id` can go on from where
    /// it stopped.
    pub fn resume_kind(&self, id: TransferId) -> ResumeKind {
        let state = self.state.lock().unwrap();
        match state.ended.iter().find(|(ended, _)| *ended == id) {
            Some((_, ended)) if ended.part.is_some() => ResumeKind::Available,
            Some((_, ended)) if ended.protocol == Protocol::Scp => ResumeKind::Scp,
            _ => ResumeKind::Nothing,
        }
    }

    /// Compares the partial file the failed or cancelled transfer `id` kept
    /// with the other side, without moving a byte: the size, and the last
    /// bytes read back from both. The answer is what the user is asked
    /// before [`Transfers::resume`]. Needs the host's link (SFTP).
    pub async fn check_resume(&self, id: TransferId) -> Result<ResumeOffer, ResumeError> {
        let (transfer, part, sftp) = {
            let state = self.state.lock().unwrap();
            let Some((_, ended)) = state.ended.iter().find(|(ended, _)| *ended == id) else {
                return Err(ResumeError::Nothing);
            };
            let Some(part) = ended.part.clone() else {
                return Err(if ended.protocol == Protocol::Scp {
                    ResumeError::Scp
                } else {
                    ResumeError::Nothing
                });
            };
            let link = state
                .hosts
                .get(&ended.host)
                .and_then(|host| host.link.clone());
            let sftp = match link.as_ref().map(|link| &link.inner) {
                Some(LinkInner::Sftp { sftp, .. }) if sftp.lost_reason().is_none() => sftp.clone(),
                Some(LinkInner::Scp(_)) => return Err(ResumeError::Scp),
                _ => return Err(ResumeError::NotConnected),
            };
            (ended.transfer.clone(), part, sftp)
        };
        let checked = match transfer.direction {
            Direction::Upload => {
                check_upload_part(&sftp, &transfer.local, &part, transfer.source).await
            }
            Direction::Download => {
                check_download_part(&sftp, &transfer.remote, Path::new(&part), transfer.source)
                    .await
            }
        };
        checked.map(|check| check.offer).map_err(ResumeError::Check)
    }

    /// Goes on with the failed or cancelled transfer `id` from the partial
    /// file it kept: adds it again to its host's waiting list. The part is
    /// compared with the other side when it starts
    /// ([`Transfers::check_resume`] asks that first); a part that does not
    /// match fails the transfer with [`TransferError::ResumeRefused`] and
    /// is removed.
    pub fn resume(&self, id: TransferId) -> Result<(TransferId, TransferWatch), ResumeError> {
        self.resume_with(id, false)
    }

    /// As [`Transfers::resume`], with the free-space check off when
    /// `ignore_space`: the answer to a resumed upload that failed with
    /// [`TransferError::NotEnoughSpace`] (#167).
    pub fn resume_with(
        &self,
        id: TransferId,
        ignore_space: bool,
    ) -> Result<(TransferId, TransferWatch), ResumeError> {
        let (id, watch, _) = self.resume_landing(id, ignore_space)?;
        Ok((id, watch))
    }

    /// As [`Transfers::resume_with`], with the local file the transfer has
    /// now ([`Transfers::add_landing`]).
    pub(crate) fn resume_landing(
        &self,
        id: TransferId,
        ignore_space: bool,
    ) -> Result<(TransferId, TransferWatch, PathBuf), ResumeError> {
        let (host, transfer) = {
            let mut state = self.state.lock().unwrap();
            let Some(at) = state.ended.iter().position(|(ended, _)| *ended == id) else {
                return Err(ResumeError::Nothing);
            };
            let ended = &state.ended[at].1;
            let Some(part) = ended.part.clone() else {
                return Err(if ended.protocol == Protocol::Scp {
                    ResumeError::Scp
                } else {
                    ResumeError::Nothing
                });
            };
            let mut transfer = ended.transfer.clone();
            transfer.resume = Some(part);
            transfer.keep_part = true;
            transfer.ignore_space = transfer.ignore_space || ignore_space;
            let (_, ended) = state.ended.remove(at).expect("just found");
            (ended.host, transfer)
        };
        Ok(self.add_landing(&host, transfer))
    }

    /// Starts the waiting transfers of `host` while it runs fewer than its
    /// limit and has a link.
    fn pump(&self, host: &str) {
        while self.start_next(host) {}
    }

    /// Starts the first waiting transfer that may run now. A transfer to a
    /// path another running one writes waits for it (the ones after it go
    /// by); with a limit of 1 the order is strict.
    fn start_next(&self, host: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(entry) = state.hosts.get_mut(host) else {
            return false;
        };
        if entry.running.len() >= entry.limit() || entry.waiting.is_empty() {
            return false;
        }
        let Some(link) = entry.link.clone() else {
            return false;
        };
        if link.lost() {
            // The waiting ones wait for a new link.
            entry.link = None;
            return false;
        }
        let Some(at) = entry.waiting.iter().position(|queued| {
            !entry.running.iter().any(|running| {
                running.remote == queued.transfer.remote
                    // A local file one writes (a download) is not read or
                    // written by another.
                    || (same_local(&running.local, &queued.transfer.local)
                        && (running.direction == Direction::Download
                            || queued.transfer.direction == Direction::Download))
            })
        }) else {
            return false;
        };
        let queued = entry.waiting.remove(at).expect("just found");
        let (cancel, cancelled) = watch::channel(false);
        let cancel = Arc::new(cancel);
        let keep = Arc::new(AtomicBool::new(queued.transfer.keep_part));
        let seen = Arc::new(Mutex::new(None));
        let wrote = Arc::new(Wrote::default());
        entry.running.push(Running {
            id: queued.id,
            remote: queued.transfer.remote.clone(),
            local: queued.transfer.local.clone(),
            direction: queued.transfer.direction,
            status: queued.status.subscribe(),
            cancel: cancel.clone(),
            keep: keep.clone(),
            closed: false,
        });
        let claims = entry.claims.clone();
        let generation = entry.generation;
        let engine = self.clone();
        let host = host.to_owned();
        tokio::spawn(async move {
            // Whatever ends this task, the transfer leaves the running list
            // and the next one starts (#347).
            let mut guard = RunGuard {
                engine: engine.clone(),
                id: queued.id,
                claims: claims.clone(),
                armed: true,
            };
            // A panic in the transfer (a device's bytes the code did not
            // expect) fails this transfer only, with a reason.
            let outcome = CatchPanic(Box::pin(run(
                &link,
                &queued.transfer,
                &queued.status,
                cancelled,
                keep,
                (claims.clone(), queued.id),
                (seen.clone(), wrote.clone()),
            )))
            .await
            .unwrap_or_else(|fault| Outcome::Failed {
                error: TransferError::Fault(fault),
                partial: Partial::Unknown,
            });
            claims.release(queued.id);
            if let Some(record) = &link.record {
                // The host's id now, as below. Not recorded under the lock.
                let under = {
                    let mut state = engine.state.lock().unwrap();
                    state.runs_under(queued.id).map(|(host, _)| host.clone())
                };
                let host = under.as_ref().unwrap_or(&host);
                record.transferred(host, &queued.transfer, &wrote, &outcome);
            }
            let protocol = link.protocol();
            let gone = matches!(&outcome, Outcome::Failed { error, .. } if error.connection_gone());
            let refused =
                matches!(&outcome, Outcome::Failed { error, .. } if error.channel_refused());
            let mut leftovers: Vec<(Ended, Option<Link>)> = Vec::new();
            let host = {
                let mut state = engine.state.lock().unwrap();
                let mut closed = false;
                let mut others = 0;
                // The host's id now: it may have been renamed meanwhile.
                let mut host = host;
                if let Some((under, entry)) = state.runs_under(queued.id) {
                    host = under.clone();
                    closed = entry
                        .running
                        .iter()
                        .any(|running| running.id == queued.id && running.closed);
                    entry.running.retain(|running| running.id != queued.id);
                    others = entry.running.len();
                    // A refusal while others run keeps the link: it is the
                    // device's limit, not a lost connection.
                    if gone && !(refused && others > 0) && entry.generation == generation {
                        entry.link = None;
                    }
                }
                let no_login = matches!(
                    &outcome,
                    Outcome::Failed {
                        error: TransferError::NoLogin(_),
                        ..
                    }
                );
                if no_login && !closed {
                    if let Some(entry) = state.hosts.get_mut(&host) {
                        queued.status.send_replace(Status::Waiting);
                        // Where it was: those put back with it keep their order.
                        let at = entry
                            .waiting
                            .iter()
                            .position(|other| other.id > queued.id)
                            .unwrap_or(entry.waiting.len());
                        entry.waiting.insert(
                            at,
                            Queued {
                                id: queued.id,
                                transfer: queued.transfer,
                                status: queued.status,
                                name: queued.name,
                            },
                        );
                    }
                    drop(state);
                    guard.armed = false;
                    engine.pump(&host);
                    return;
                }
                // The device took no extra channel or connection while
                // others ran: it takes as many as run now, and this one
                // waits its turn instead of failing.
                // Only one that wrote nothing is put back.
                if refused
                    && !closed
                    && others > 0
                    && matches!(
                        &outcome,
                        Outcome::Failed {
                            partial: Partial::Nothing,
                            ..
                        }
                    )
                {
                    let mut say: Vec<(Notice, String)> = Vec::new();
                    if let Some(entry) = state.hosts.get_mut(&host) {
                        entry.limit = Some(others.min(entry.limit()));
                        if !entry.told {
                            entry.told = true;
                            let text = format!(
                                "The device does not take that many transfers at once: running {others} at a time"
                            );
                            say = entry
                                .notices
                                .iter()
                                .map(|(_, notice)| (notice.clone(), text.clone()))
                                .collect();
                        }
                        queued.status.send_replace(Status::Waiting);
                        entry.waiting.push_front(Queued {
                            id: queued.id,
                            transfer: queued.transfer,
                            status: queued.status,
                            name: queued.name,
                        });
                    }
                    drop(state);
                    for (notice, text) in say {
                        notice(text);
                    }
                    guard.armed = false;
                    engine.pump(&host);
                    return;
                }
                let part = match &outcome {
                    Outcome::Failed { partial, .. } | Outcome::Cancelled { partial } => {
                        Some(match partial {
                            Partial::Kept { part } => Some(part.clone()),
                            _ => None,
                        })
                    }
                    Outcome::Done(_) => None,
                };
                // Only a transfer that can be resumed is remembered: the files
                // of a folder (and a file job's) keep no part, and would push
                // the tab's own out of the last 64.
                let part = part.filter(|_| queued.transfer.keep_part);
                if let Some(part) = part {
                    // The part remembers what its source was when it was
                    // started (#359).
                    let mut transfer = queued.transfer.clone();
                    transfer.source = *seen.lock().unwrap();
                    let ended = Ended {
                        host: host.clone(),
                        transfer,
                        part,
                        protocol,
                    };
                    if closed {
                        // The host was closed while this ran: nothing is
                        // kept for a tab that is gone.
                        leftovers.push((ended, Some(link.clone())));
                    } else {
                        state.ended.push_back((queued.id, ended));
                    }
                    while state.ended.len() > ENDED_KEPT {
                        if let Some((_, old)) = state.ended.pop_front() {
                            let link = state.hosts.get(&old.host).and_then(|h| h.link.clone());
                            leftovers.push((old, link));
                        }
                    }
                }
                // Whoever sees the outcome finds the name free (#524).
                drop(queued.name);
                // Sent under the lock, so that a caller who sees the
                // outcome sees the next transfer started (or the host
                // waiting for a link).
                queued.status.send_replace(Status::Finished(outcome));
                host
            };
            guard.armed = false;
            engine.discard(leftovers);
            engine.pump(&host);
        });
        true
    }
}

/// Takes a running transfer off its host's running list when its task ends
/// some other way than through its clean-up (a panic there, the task
/// dropped): the host's queue goes on instead of waiting for ever (#347).
/// Its watch then ends with "the transfer ended without an outcome".
struct RunGuard {
    engine: Transfers,
    id: TransferId,
    claims: Arc<Claims>,
    armed: bool,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.claims
            .list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|claim| claim.id != self.id);
        let host = {
            let mut state = self
                .engine
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some((host, entry)) = state.runs_under(self.id) else {
                return;
            };
            entry.running.retain(|running| running.id != self.id);
            host.clone()
        };
        // Starting the next one spawns: only within a runtime.
        if tokio::runtime::Handle::try_current().is_ok() {
            let engine = self.engine.clone();
            // Not under an unwinding panic's frames: a task of its own.
            tokio::spawn(async move { engine.pump(&host) });
        }
    }
}

/// A future that ends with the panic's message instead of unwinding
/// through its caller.
struct CatchPanic<F>(Pin<Box<F>>);

impl<F: Future> Future for CatchPanic<F> {
    type Output = Result<F::Output, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = self.0.as_mut();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(panic) => Poll::Ready(Err(panic_message(panic.as_ref()))),
        }
    }
}

/// What a panic said, when it said it in words.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else {
        "an unexpected error".to_owned()
    }
}

/// Whether two local paths name the same file: on Windows without regard to
/// case or the kind of slash.
fn same_local(a: &Path, b: &Path) -> bool {
    local_key(a) == local_key(b)
}

/// `path` as local paths are compared ([`same_local`]).
fn local_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        let fold = path.to_string_lossy().replace('/', "\\").to_lowercase();
        PathBuf::from(fold)
    } else {
        path.to_path_buf()
    }
}

/// Resolves when the transfer is cancelled (never, if the engine is gone).
pub(super) async fn cancelled(mut cancel: watch::Receiver<bool>) {
    if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Runs one transfer to its outcome.
async fn run(
    link: &Link,
    transfer: &Transfer,
    status: &watch::Sender<Status>,
    cancel: watch::Receiver<bool>,
    keep: Arc<AtomicBool>,
    claims: (Arc<Claims>, TransferId),
    (seen, wrote): (Arc<Mutex<Option<Seen>>>, Arc<Wrote>),
) -> Outcome {
    let progress = Progress {
        status,
        total: Mutex::new(None),
        keep,
        claims,
        seen,
        wrote,
    };
    // A link at an upload's name stays, and the file it leads to is
    // replaced (#639).
    let resolved = match &link.inner {
        LinkInner::Sftp { sftp, .. } => {
            Box::pin(through_link(link, sftp, transfer, &progress)).await
        }
        LinkInner::Scp(_) => Ok(None),
    };
    let named = transfer.remote.as_str();
    let transfer = match &resolved {
        Ok(None) => transfer,
        Ok(Some(resolved)) => resolved,
        Err(error) => {
            return Outcome::Failed {
                error: error.clone(),
                partial: match &transfer.resume {
                    Some(part) => Partial::Kept { part: part.clone() },
                    None => Partial::Nothing,
                },
            }
        }
    };
    let local = transfer.local.as_path();
    let remote = transfer.remote.as_str();
    // A synchronisation's copy starts only while its target is what the
    // plan saw (#359), and the editor's save while the file is the one it
    // opened (#525): a file edited since then is not overwritten.
    let as_expected = match (&transfer.expect, &link.inner) {
        (Some(_), LinkInner::Sftp { sftp, .. }) => still_as_expected(link, sftp, transfer).await,
        (Some(Expected::Opened(opened)), LinkInner::Scp(connect)) => {
            let reading =
                scp_as_opened(connect.as_ref(), remote, opened, &progress, cancel.clone());
            match reading.await {
                Some(read) => read,
                None => {
                    return Outcome::Cancelled {
                        partial: Partial::Nothing,
                    }
                }
            }
        }
        _ => Ok(()),
    };
    if let Err(error) = as_expected {
        return Outcome::Failed {
            error,
            partial: Partial::Nothing,
        };
    }
    let _ = progress.wrote.path.set(remote.to_owned());
    let checking = cancel.clone();
    // Boxed: in a debug build their frames together all but fill a thread's
    // stack.
    let transferring = async {
        match (&link.inner, transfer.direction) {
            (LinkInner::Sftp { sftp, .. }, Direction::Upload) => {
                Box::pin(sftp_upload(
                    link, sftp, local, remote, transfer, &progress, cancel,
                ))
                .await
            }
            (LinkInner::Sftp { sftp, .. }, Direction::Download) => {
                Box::pin(sftp_download(
                    link, sftp, remote, local, transfer, &progress, cancel,
                ))
                .await
            }
            (LinkInner::Scp(connect), Direction::Upload) => {
                let keep = transfer.keep_time;
                Box::pin(scp_upload(
                    connect.as_ref(),
                    local,
                    remote,
                    keep,
                    &progress,
                    cancel,
                ))
                .await
            }
            (LinkInner::Scp(connect), Direction::Download) => {
                Box::pin(scp_download(
                    connect.as_ref(),
                    remote,
                    local,
                    transfer,
                    &progress,
                    cancel,
                ))
                .await
            }
        }
    };
    let outcome = transferring.await;
    if let Outcome::Failed { partial, .. } | Outcome::Cancelled { partial } = &outcome {
        if *partial == Partial::RemainsInPlace {
            link.note_cut_short(remote).await;
        }
    }
    match outcome {
        Outcome::Done(done) if transfer.direction == Direction::Upload => {
            let asked = matches!(transfer.check, UploadCheck::Command(_));
            // Checked already when it was before it got its name (#522).
            let checked = done.verification != Verification::Off;
            let began = link
                .check_begins(remote, done.bytes, asked && !checked)
                .await;
            let mut outcome = if checked {
                Outcome::Done(done)
            } else {
                if asked {
                    progress.verifying();
                }
                verify_upload(link, &transfer.check, remote, done, checking).await
            };
            let verdict = match &outcome {
                Outcome::Done(done) => match done.verification {
                    Verification::NotVerified { .. } if asked => Verdict::Unknown,
                    _ => Verdict::Good,
                },
                _ => Verdict::Bad,
            };
            let noted = link.check_ended(began, verdict).await;
            if let Outcome::Failed {
                partial: Partial::SentWhole { unnoted },
                ..
            } = &mut outcome
            {
                *unnoted = noted.err();
            }
            outcome
        }
        // In the words of the name the upload was given.
        Outcome::Failed {
            error: TransferError::FolderThere { .. },
            partial,
        } => Outcome::Failed {
            error: TransferError::FolderThere {
                path: named.to_owned(),
            },
            partial,
        },
        outcome => outcome,
    }
}

/// `transfer` as it goes through the link that has its name on the device
/// (#639); `None` when none has. A synchronisation's copy goes through no
/// link: it fails where one took the place of its target.
async fn through_link(
    link: &Link,
    sftp: &Sftp,
    transfer: &Transfer,
    progress: &Progress<'_>,
) -> Result<Option<Transfer>, TransferError> {
    let synchronised = matches!(transfer.expect, Some(Expected::Absent | Expected::File(_)));
    if transfer.direction == Direction::Download || synchronised {
        return Ok(None);
    }
    // Under way from here, however long the device takes to answer.
    let local = tokio::fs::metadata(&transfer.local).await;
    progress.total(local.ok().map(|metadata| metadata.len()));
    let path = transfer.remote.clone();
    let mut behind = device_step(sftp, link.behind_link(&path)).await?;
    if matches!(behind, Behind::Unsaid | Behind::Nothing) {
        // Another upload may have been putting that file in place.
        let _alone = progress.claims.0.placing(true).await;
        behind = device_step(sftp, link.behind_link(&path)).await?;
    }
    // The part of the file the link led to is no other file's.
    let beside = |part: &str| part.rfind(".part-").map(|at| part[..at].to_owned());
    if let (Some(part), Behind::File(_) | Behind::NoLink) = (&transfer.resume, &behind) {
        let goes_to = match &behind {
            Behind::File(target) => target,
            _ => &path,
        };
        if beside(part) != beside(&remote_temp(goes_to, 0)) {
            return Err(TransferError::LinkMoved { path });
        }
    }
    let mut through = transfer.clone();
    match behind {
        Behind::NoLink => return Ok(None),
        Behind::File(target) => {
            through.remote = target;
            through.through = Some(Through::To(path));
        }
        Behind::Unsaid => {
            through.write_in_place |= through.in_place;
            through.through = Some(Through::Itself);
        }
        Behind::Nothing => return Err(TransferError::LinkToNothing { path }),
    }
    Ok(Some(through))
}

/// Whether the target of `transfer` is still what it expects
/// ([`Transfer::expect`]; `Ok` when it expects nothing), and the link it
/// goes through still leads there ([`Transfer::through`]), looked at just
/// before it starts and again just before the copy is put in place (#359):
/// an edit made during a long copy is not overwritten.
async fn still_as_expected(
    link: &Link,
    sftp: &Sftp,
    transfer: &Transfer,
) -> Result<(), TransferError> {
    if let Some(Through::To(name)) = &transfer.through {
        let behind = device_step(sftp, link.behind_link(name)).await?;
        if behind != Behind::File(transfer.remote.clone()) {
            return Err(TransferError::LinkMoved { path: name.clone() });
        }
    }
    match &transfer.expect {
        Some(Expected::Opened(opened)) => {
            let reason = match device_step(sftp, sftp.stat(&transfer.remote)).await {
                Ok(entry) => opened.changed(&entry),
                Err(TransferError::Device(FileError::NotFound { .. })) => {
                    Some(NO_LONGER_THERE.into())
                }
                Err(error) => return Err(error),
            };
            match reason {
                Some(reason) => Err(TransferError::ChangedSinceOpened { reason }),
                None => Ok(()),
            }
        }
        Some(expected) => target_as_expected(link, sftp, transfer, expected).await,
        None => Ok(()),
    }
}

/// Whether the target of a synchronisation's `transfer` is still `expected`,
/// without following a link: the device's file for an upload, the local
/// file for a download. A download's source must not be an upload that
/// failed its check or is being checked (#522).
async fn target_as_expected(
    link: &Link,
    sftp: &Sftp,
    transfer: &Transfer,
    expected: &Expected,
) -> Result<(), TransferError> {
    if transfer.direction == Direction::Download {
        if let Some(note) = link.upload_note(&transfer.remote).await? {
            return Err(TransferError::UploadUnproven {
                reason: note.why_left_alone(),
            });
        }
    }
    let now = match transfer.direction {
        Direction::Upload => match device_step(sftp, sftp.lstat(&transfer.remote)).await {
            Ok(entry) => Some((
                entry.kind == super::EntryKind::File,
                Seen {
                    size: entry.size,
                    modified: entry.modified,
                },
            )),
            Err(TransferError::Device(FileError::NotFound { .. })) => None,
            Err(error) => return Err(error),
        },
        Direction::Download => match tokio::fs::symlink_metadata(&transfer.local).await {
            Ok(metadata) => Some((
                metadata.is_file() && !metadata.file_type().is_symlink(),
                Seen {
                    size: Some(metadata.len()),
                    modified: metadata.modified().ok(),
                },
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(local_error("read", &transfer.local, error)),
        },
    };
    let same = match (expected, now) {
        (Expected::Absent, None) => true,
        (Expected::File(then), Some((true, seen))) => then.agrees(seen),
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(TransferError::TargetChanged {
            path: match transfer.direction {
                Direction::Upload => transfer.remote.clone(),
                Direction::Download => transfer.local.display().to_string(),
            },
        })
    }
}

/// Gives the whole copy of an SFTP upload the time its source had when the
/// copy began ([`Progress::source_time`]). `copy` is its name on the device
/// now: the time is set before the copy gets its own name, so that an edit
/// made there afterwards keeps the time of the edit (#523). Written in
/// place, the copy has its name already: its time is set right after the
/// last byte.
async fn keep_time_up(sftp: &Sftp, copy: &str, time: Option<std::time::SystemTime>) -> TimeKept {
    let Some(time) = time else {
        return TimeKept::NotKept {
            reason: "the local file's time could not be read".into(),
        };
    };
    match device_step(sftp, sftp.set_modified(copy, time)).await {
        Ok(()) => TimeKept::Kept,
        Err(error) => TimeKept::NotKept {
            reason: format!("the device refused it ({error})"),
        },
    }
}

/// The same for a download, whose whole copy is the local file `copy`.
async fn keep_time_down(copy: &Path, time: Option<std::time::SystemTime>) -> TimeKept {
    match time {
        Some(time) => set_local_time(copy, time).await,
        None => TimeKept::NotKept {
            reason: "the device did not say the file's time".into(),
        },
    }
}

/// Sets the modification time of the local file `local`.
async fn set_local_time(local: &Path, time: std::time::SystemTime) -> TimeKept {
    let path = local.to_path_buf();
    let set = tokio::task::spawn_blocking(move || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(time))
    })
    .await;
    match set {
        Ok(Ok(())) => TimeKept::Kept,
        Ok(Err(error)) => TimeKept::NotKept {
            reason: format!("this computer refused it ({error})"),
        },
        Err(error) => TimeKept::NotKept {
            reason: error.to_string(),
        },
    }
}

/// A running transfer's progress, sent to its watch.
struct Progress<'a> {
    status: &'a watch::Sender<Status>,
    total: Mutex<Option<u64>>,
    keep: Arc<AtomicBool>,
    claims: (Arc<Claims>, TransferId),
    /// What the source was when the part being written was started
    /// (#359), recorded with a kept part.
    seen: Arc<Mutex<Option<Seen>>>,
    wrote: Arc<Wrote>,
}

/// What the record of an upload is told besides its outcome (#616).
#[derive(Default)]
pub(super) struct Wrote {
    /// The path it goes to: that of the file behind a link, where one has its
    /// name (#639).
    pub(super) path: OnceLock<String>,
    /// Over SFTP, whether a file was opened on the device to send it to. A
    /// part that is not gone on with is from before.
    pub(super) began: AtomicBool,
}

impl Progress<'_> {
    /// Records what the source was when the part was started.
    fn saw(&self, seen: Seen) {
        *self.seen.lock().unwrap() = Some(seen);
    }

    /// The source's time as [`Self::saw`] recorded it: a source edited while
    /// it was copied is newer than its copy, and a comparison shows it.
    fn source_time(&self) -> Option<std::time::SystemTime> {
        self.seen.lock().unwrap().and_then(|seen| seen.modified)
    }

    /// Whether a stop now keeps the partial file.
    fn keeping(&self) -> bool {
        self.keep.load(Ordering::Acquire)
    }

    fn total(&self, total: Option<u64>) {
        *self.total.lock().unwrap() = total;
        self.moved(0);
    }

    fn moved(&self, done: u64) {
        self.claims.0.advance(self.claims.1, done);
        let total = *self.total.lock().unwrap();
        self.status.send_replace(Status::Running { done, total });
    }

    /// Asks the device whether `needed` more bytes fit in `folder`, counting
    /// what the host's other running uploads still need, and keeps the
    /// claim while this one runs. `Ok` where the device does not say.
    /// `Err` has the free bytes and what the others need.
    async fn room(
        &self,
        sftp: &Sftp,
        folder: &str,
        needed: u64,
        had: u64,
    ) -> Result<(), (u64, u64)> {
        let (claims, id) = &self.claims;
        let _gate = claims.gate.lock().await;
        if let Ok(Some(free)) = device_step(sftp, sftp.free_bytes(folder)).await {
            let others = claims.others(*id, folder);
            if free < needed.saturating_add(others) {
                return Err((free, others));
            }
        }
        claims.set(*id, folder, needed, had);
        Ok(())
    }

    fn connecting(&self) {
        self.status.send_replace(Status::Connecting);
    }

    /// Only an upload with a check shows as being checked.
    fn verifying(&self) {
        self.status.send_replace(Status::Verifying);
    }
}

/// MD5 and SHA-256 together.
struct Hasher {
    md5: md5::Context,
    sha256: sha2::Sha256,
}

impl Hasher {
    fn new() -> Self {
        Self {
            md5: md5::Context::new(),
            sha256: sha2::Sha256::new(),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        self.md5.consume(bytes);
        self.sha256.update(bytes);
    }

    fn finish(self) -> Hashes {
        Hashes {
            md5: hex(self.md5.finalize().0),
            sha256: hex(self.sha256.finalize()),
        }
    }
}

/// The hashes of the local file at `path`, read through a buffer of
/// [`BUFFER_SIZE`] (blocking: call it off the runtime's threads).
pub(crate) fn hash_file(path: &std::path::Path) -> std::io::Result<Hashes> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Hasher::new();
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finish());
        }
        hasher.update(&buffer[..read]);
    }
}

/// `operation`, failing as stalled when the device sends no byte for the
/// stall limit (#164): how long it takes does not matter while it answers.
async fn within<T>(
    sftp: &Sftp,
    operation: impl Future<Output = Result<T, TransferError>>,
) -> Result<T, TransferError> {
    sftp.watching(operation, |after| TransferError::Stalled { after })
        .await
}

/// `operation` on `sftp`, failing at once when the connection ends.
async fn while_connected<T>(
    sftp: &Sftp,
    operation: impl Future<Output = Result<T, TransferError>>,
) -> Result<T, TransferError> {
    tokio::select! {
        biased;
        lost = sftp.ended() => Err(TransferError::Lost(lost)),
        done = operation => done,
    }
}

/// SFTP's `error` as a transfer's: the lost connection with its reason, a
/// request that timed out as the stall rule.
fn device_error(sftp: &Sftp, error: FileError) -> TransferError {
    if let Some(lost) = sftp.lost_reason() {
        return TransferError::Lost(lost);
    }
    match error {
        FileError::TimedOut { after } => TransferError::Stalled { after },
        FileError::ConnectionLost => {
            TransferError::Lost(Lost::Broken("the connection ended".into()))
        }
        error => TransferError::Device(error),
    }
}

fn local_error(action: &str, path: &Path, error: io::Error) -> TransferError {
    TransferError::Local(format!("could not {action} {}: {error}", path.display()))
}

/// Removes a failed SFTP upload's partial file.
async fn remove_remote(sftp: &Sftp, remote: &str) -> Partial {
    let removing = async {
        sftp.delete_file(remote)
            .await
            .map_err(|error| device_error(sftp, error))
    };
    match while_connected(sftp, removing).await {
        Ok(()) => Partial::RemovedFromDevice,
        Err(TransferError::Device(FileError::NotFound { .. })) => Partial::Nothing,
        Err(error) => {
            let text = error.to_string();
            Partial::RemainsOnDevice {
                reason: if text.contains(remote) {
                    text
                } else {
                    format!("{text}; it is {remote}")
                },
            }
        }
    }
}

/// A cancelled SFTP upload: its partial file removed, waiting for the
/// device at most [`CANCEL_REMOVE_WAIT`].
async fn cancelled_upload(sftp: &Sftp, remote: &str) -> Outcome {
    let removing = tokio::time::timeout(CANCEL_REMOVE_WAIT, remove_remote(sftp, remote));
    Outcome::Cancelled {
        partial: removing.await.unwrap_or(Partial::RemoveUnanswered {
            after: CANCEL_REMOVE_WAIT,
        }),
    }
}

/// Removes a failed download's partial local file.
async fn remove_local(local: &Path) -> Partial {
    match tokio::fs::remove_file(local).await {
        Ok(()) => Partial::RemovedLocally,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Partial::Nothing,
        Err(error) => Partial::RemainsLocally {
            reason: error.to_string(),
        },
    }
}

/// The most bytes of a file's name kept in its temporary name, so that the
/// temporary name stays under the 255 bytes most devices allow.
const TEMP_NAME_KEPT: usize = 200;

/// Where an upload to `remote` is written until it is whole: in the same
/// folder, as `.<name>.part-<token>`. The name has no `/`, so it cannot
/// leave the folder; `token` is random, and the caller looks that nothing
/// is there ([`free_remote_temp`]).
fn remote_temp(remote: &str, token: u64) -> String {
    let (folder, name) = match remote.rfind('/') {
        Some(at) => remote.split_at(at + 1),
        None => ("", remote),
    };
    let mut end = name.len().min(TEMP_NAME_KEPT);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{folder}.{}.part-{token:010x}", &name[..end])
}

/// Whether `name` is the partial file of an unfinished transfer (#359):
/// an upload's temporary name on the device (`.<name>.part-<token>`,
/// [`remote_temp`]) or a download's beside its target (`.<name>.part`,
/// `.<name>.<n>.part`, [`free_part`]). A synchronisation leaves these out:
/// a kept part is not a file of the folder. The download form cannot be
/// told from a real hidden file of that shape (`.config.part`): such a
/// file is left out too, and listed as left out, never copied or deleted.
pub(crate) fn is_part_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    if rest.len() > ".part".len() && rest.ends_with(".part") {
        return true;
    }
    match rest.rsplit_once(".part-") {
        Some((stem, token)) => {
            !stem.is_empty() && token.len() == 10 && token.bytes().all(|b| b.is_ascii_hexdigit())
        }
        None => false,
    }
}

/// A temporary name for an upload to `remote` that nothing on the device
/// has.
async fn free_remote_temp(sftp: &Sftp, remote: &str) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut temp = String::new();
    for _ in 0..5 {
        let token = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
            & 0xff_ffff_ffff;
        temp = remote_temp(remote, token);
        if sftp.stat(&temp).await.is_err() {
            break;
        }
    }
    temp
}

/// Makes the temporary file `temp` beside a file with the mode `old_mode`:
/// from its first byte no more open than that one.
async fn create_beside(
    sftp: &Sftp,
    temp: &str,
    old_mode: Option<u32>,
) -> Result<RemoteWriter, FileError> {
    match old_mode {
        Some(mode) if mode & 0o044 != 0o044 => sftp.create_as(temp, mode | 0o600).await,
        _ => sftp.create(temp).await,
    }
}

/// Whether the device renames files: an empty file is made at `first` and
/// renamed to `temp`, which is where the upload then goes. Asked before a
/// byte of it is sent. `Ok(false)` when the device refused the rename; the
/// name of the empty file is given when it could not be removed (and a
/// lost connection or a stall is an error).
async fn device_renames(
    sftp: &Sftp,
    first: &str,
    temp: &str,
    old_mode: Option<u32>,
) -> Result<(bool, Option<String>), Box<(TransferError, Partial)>> {
    let left = |partial: Partial| match partial {
        Partial::RemainsOnDevice { .. } => Some(first.to_owned()),
        _ => None,
    };
    if let Err(error) = device_step(sftp, async {
        create_beside(sftp, first, old_mode).await?.finish().await
    })
    .await
    {
        return Err(Box::new((error, remove_remote(sftp, first).await)));
    }
    match device_step(sftp, sftp.rename(first, temp)).await {
        Ok(()) => {
            sftp.note_renames();
            Ok((true, None))
        }
        Err(TransferError::Device(_)) => Ok((false, left(remove_remote(sftp, first).await))),
        Err(error) => Err(Box::new((error, remove_remote(sftp, first).await))),
    }
}

/// A name for the old file to be kept under while the new one is put at
/// its name: beside it, as `temp`'s name with `.old` for `.part`.
fn aside_name(temp: &str) -> String {
    match temp.rfind(".part-") {
        Some(at) => format!("{}.old-{}", &temp[..at], &temp[at + ".part-".len()..]),
        None => format!("{temp}.old"),
    }
}

/// Puts the finished upload `temp` at `remote`, never deleting the old
/// file before the new one is at the name: renamed over it where the device
/// does that; else the old file is renamed aside, the new one renamed in and
/// the old one deleted. A failure in between puts the old file back, or
/// names where both files are.
async fn place_upload(
    sftp: &Sftp,
    temp: &str,
    remote: &str,
) -> Result<Placed, Box<(TransferError, Partial)>> {
    let fail = |error, partial| Err(Box::new((error, partial)));
    match device_step(sftp, sftp.rename(temp, remote)).await {
        Ok(()) => return Ok(Placed::Renamed),
        Err(TransferError::Device(FileError::AlreadyExists { .. })) => {}
        Err(error) => {
            let partial = match (remove_remote(sftp, temp).await, &error) {
                // It is not at that name, and the device did not say that it
                // did not rename it.
                (Partial::Nothing, error) if !refused(error) => Partial::MayBeReplaced,
                (partial, _) => partial,
            };
            return fail(error, partial);
        }
    }
    // Only a file is moved aside: a folder stays where the device's own
    // programs look for it (#524).
    let error = match Box::pin(is_folder(sftp, remote)).await {
        Ok(false) => None,
        Ok(true) => Some(TransferError::FolderThere {
            path: remote.to_owned(),
        }),
        Err(error) => Some(error),
    };
    if let Some(error) = error {
        return fail(error, remove_remote(sftp, temp).await);
    }
    let aside = aside_name(temp);
    if let Err(error) = device_step(sftp, sftp.rename(remote, &aside)).await {
        // Nothing was moved: the old file is at its name.
        return fail(error, remove_remote(sftp, temp).await);
    }
    if let Err(error) = device_step(sftp, sftp.rename(temp, remote)).await {
        return match device_step(sftp, sftp.rename(&aside, remote)).await {
            Ok(()) => fail(error, remove_remote(sftp, temp).await),
            Err(_) => fail(
                error,
                Partial::BothKept {
                    old: aside,
                    new: temp.to_owned(),
                },
            ),
        };
    }
    match device_step(sftp, sftp.delete_file(&aside)).await {
        Ok(()) => Ok(Placed::Renamed),
        Err(_) => Ok(Placed::OldKept { name: aside }),
    }
}

/// Whether `mode` says that it is a device, a pipe or a socket.
fn is_special(mode: Option<u32>) -> bool {
    mode.is_some_and(|mode| {
        matches!(
            mode & 0o170_000,
            0o010_000 | 0o020_000 | 0o060_000 | 0o140_000
        )
    })
}

/// Whether `remote` is a folder on the device, or a link to one (#524). A
/// device that does not say what kind of entry it is (its mode has no type)
/// is asked to list it.
async fn is_folder(sftp: &Sftp, remote: &str) -> Result<bool, TransferError> {
    match device_step(sftp, sftp.stat(remote)).await {
        Ok(entry) if entry.kind == super::EntryKind::Other => {
            match device_step(sftp, sftp.list(remote)).await {
                Ok(_)
                | Err(TransferError::Device(
                    FileError::TooManyEntries { .. }
                    | FileError::EndlessListing { .. }
                    | FileError::ListingTooLarge { .. },
                )) => Ok(true),
                Err(TransferError::Device(
                    FileError::Refused { .. } | FileError::NotFound { .. },
                )) => Ok(false),
                Err(error) => Err(error),
            }
        }
        Ok(entry) => Ok(entry.kind == super::EntryKind::Folder),
        // Gone since, or a link that points nowhere.
        Err(TransferError::Device(FileError::NotFound { .. })) => Ok(false),
        Err(error) => Err(error),
    }
}

/// One request of the steps that put an upload in place: it ends when the
/// device answers, the stall limit passes or the connection ends. A cancel
/// does not stop it: the steps are done, or undone.
async fn device_step<T>(
    sftp: &Sftp,
    operation: impl Future<Output = Result<T, FileError>>,
) -> Result<T, TransferError> {
    while_connected(
        sftp,
        within(sftp, async {
            operation.await.map_err(|error| device_error(sftp, error))
        }),
    )
    .await
}

/// Whether the device answered, with a no. SFTP that ends under a request is
/// no answer.
fn refused(error: &TransferError) -> bool {
    matches!(error, TransferError::Device(error) if *error != FileError::SessionEnded)
}

/// What a stop before the first byte leaves: the file the probe made at
/// the temporary name. In place there is none, but opening the file empties
/// it: `may_be_open` says that the device was asked to, and did not refuse.
async fn before_bytes(
    link: &Link,
    sftp: &Sftp,
    in_place: bool,
    temp: &str,
    may_be_open: bool,
) -> Partial {
    match (in_place, may_be_open) {
        (false, _) => remove_remote(sftp, temp).await,
        (true, true) => {
            // It may be empty now, with the newer time.
            link.note_cut_short(temp).await;
            Partial::MayBeReplaced
        }
        (true, false) => Partial::Nothing,
    }
}

/// What the device keeps when the rename probe's empty file could not be
/// removed.
fn left_partial(name: Option<String>) -> Partial {
    match name {
        Some(name) => Partial::RemainsOnDevice {
            reason: format!("the empty file {name}, made to check that the device renames, could not be removed"),
        },
        None => Partial::Nothing,
    }
}

/// How many bytes at the end of a part are read back from both sides before
/// a transfer goes on from it.
const TAIL_COMPARED: u64 = BUFFER_SIZE as u64;

/// The upload's part `part` on the device, compared with the local file:
/// the local file must still be what it was when the part was started
/// (`source`, its size and time, #359), the part must not pass its size,
/// and the part's last bytes must be the local file's bytes at the same
/// place. (The device cannot give a hash: russh-sftp has no `check-file`.)
/// A part that fails any of these is offered to start over, with why.
async fn check_upload_part(
    sftp: &Sftp,
    local: &Path,
    part: &str,
    source: Option<Seen>,
) -> Result<PartCheck, TransferError> {
    use tokio::io::AsyncSeekExt;
    let mut file = tokio::fs::File::open(local)
        .await
        .map_err(|error| local_error("open", local, error))?;
    let metadata = file
        .metadata()
        .await
        .map_err(|error| local_error("read", local, error))?;
    let total = metadata.len();
    let now = Seen {
        size: Some(total),
        modified: metadata.modified().ok(),
    };
    let over = |why: String| {
        Ok(PartCheck {
            offer: ResumeOffer::over(total, why),
            now,
        })
    };
    if source.is_some_and(|then| then != now) {
        return over(
            "the local file's size or time is not what it was when the part was started: it changed"
                .into(),
        );
    }
    let entry = match device_step(sftp, sftp.stat(part)).await {
        Ok(entry) => entry,
        Err(TransferError::Device(FileError::NotFound { .. })) => {
            return over(format!("{part} is no longer on the device"))
        }
        Err(error) => return Err(error),
    };
    let Some(have) = entry.size else {
        return over(format!("the device does not say the size of {part}"));
    };
    if have > total {
        return over(format!(
            "the device holds {have} bytes of it and the local file has {total}: the local file changed"
        ));
    }
    let compared = have.min(TAIL_COMPARED);
    let at = have - compared;
    let mut mine = vec![0; compared as usize];
    file.seek(io::SeekFrom::Start(at))
        .await
        .map_err(|error| local_error("read", local, error))?;
    file.read_exact(&mut mine)
        .await
        .map_err(|error| local_error("read", local, error))?;
    let theirs = read_remote_at(sftp, part, at, compared as usize).await?;
    if mine != theirs {
        return over(format!(
            "the last {compared} bytes of {part} are not the local file's: it is another file, or the local file changed"
        ));
    }
    Ok(PartCheck {
        offer: ResumeOffer {
            bytes: have,
            total,
            compared,
            starts_over: None,
        },
        now,
    })
}

/// `len` bytes of the device's file `path` from `offset`.
async fn read_remote_at(
    sftp: &Sftp,
    path: &str,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, TransferError> {
    let mut bytes = vec![0; len];
    let reading = within(sftp, async {
        let mut reader = sftp
            .open_read_at(path, offset)
            .await
            .map_err(|error| device_error(sftp, error))?;
        reader
            .read_exact(&mut bytes)
            .await
            .map_err(|error| device_error(sftp, file_error(error)))?;
        Ok(())
    });
    while_connected(sftp, reading).await?;
    Ok(bytes)
}

/// The download's part `part` (a local file), compared with the device's
/// file `remote`: the device's file must still have the size and time it
/// had when the part was started (`source`, #359), the part must not be
/// longer than the file, and its last bytes must be the device's bytes at
/// the same place. A part that fails any of these is offered to start
/// over, with why.
async fn check_download_part(
    sftp: &Sftp,
    remote: &str,
    part: &Path,
    source: Option<Seen>,
) -> Result<PartCheck, TransferError> {
    use tokio::io::AsyncSeekExt;
    let entry = device_step(sftp, sftp.stat(remote)).await?;
    let now = Seen {
        size: entry.size,
        modified: entry.modified,
    };
    let total = entry.size.unwrap_or(0);
    let over = |why: String| {
        Ok(PartCheck {
            offer: ResumeOffer::over(total, why),
            now,
        })
    };
    if source.is_some_and(|then| then != now) {
        return over(format!(
            "{remote} on the device has another size or time than when the part was started: it changed"
        ));
    }
    let Some(total) = entry.size else {
        return over(format!("the device does not say the size of {remote}"));
    };
    let mut file = match tokio::fs::File::open(part).await {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return over(format!("{} is no longer there", part.display()))
        }
        Err(error) => return Err(local_error("open", part, error)),
    };
    let have = file
        .metadata()
        .await
        .map_err(|error| local_error("read", part, error))?
        .len();
    if have > total {
        return over(format!(
            "{} holds {have} bytes and the file on the device has {total}: the file changed",
            part.display()
        ));
    }
    let compared = have.min(TAIL_COMPARED);
    let at = have - compared;
    let mut mine = vec![0; compared as usize];
    file.seek(io::SeekFrom::Start(at))
        .await
        .map_err(|error| local_error("read", part, error))?;
    file.read_exact(&mut mine)
        .await
        .map_err(|error| local_error("read", part, error))?;
    let theirs = read_remote_at(sftp, remote, at, compared as usize).await?;
    if mine != theirs {
        return over(format!(
            "the last {compared} bytes of {} are not the device's: the file on the device changed",
            part.display()
        ));
    }
    Ok(PartCheck {
        offer: ResumeOffer {
            bytes: have,
            total,
            compared,
            starts_over: None,
        },
        now,
    })
}

/// What an upload that stopped leaves of its temporary file: kept to go on
/// from when asked ([`Transfer::keep_part`]) and worth it, else removed.
async fn leave_upload(sftp: &Sftp, keep: bool, temp: &str, worth_keeping: bool) -> Partial {
    if keep && worth_keeping {
        Partial::Kept {
            part: temp.to_owned(),
        }
    } else {
        remove_remote(sftp, temp).await
    }
}

/// Checks the upload to `remote` while it is still at its temporary name
/// `temp` (#522). A name the command cannot be given is refused as it is
/// for the file itself, in the words about that name.
async fn check_unplaced(
    link: &Link,
    command: &super::verify::ChecksumCommand,
    remote: &str,
    temp: &str,
    hashes: &Hashes,
    cancel: watch::Receiver<bool>,
) -> Checked {
    match super::verify::command_line(&command.template, remote) {
        Ok(_) => super::verify::ask(link, command, temp, Some(hashes), cancel).await,
        Err(reason) => Checked::Is(Verification::NotVerified { reason }),
    }
}

/// The folder part of a path on the device.
fn remote_folder(remote: &str) -> &str {
    match remote.rfind('/') {
        Some(0) => "/",
        Some(at) => &remote[..at],
        None => ".",
    }
}

async fn sftp_upload(
    link: &Link,
    sftp: &Sftp,
    local: &Path,
    remote: &str,
    options: &Transfer,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Outcome {
    let (allow_in_place, always_in_place) = (options.in_place, options.write_in_place);
    let linked = options.through.is_some();
    // The upload's own name, where it goes through a link.
    let named = match &options.through {
        Some(Through::To(name)) => name,
        _ => remote,
    };
    let failed = |error| Outcome::Failed {
        error,
        partial: Partial::Nothing,
    };
    let mut file = match tokio::fs::File::open(local).await {
        Ok(file) => file,
        Err(error) => return failed(local_error("open", local, error)),
    };
    let metadata = file.metadata().await.ok();
    let total = metadata.as_ref().map(|metadata| metadata.len());
    progress.total(total);
    // What the local file is as this part starts (#359).
    progress.saw(Seen {
        size: total,
        modified: metadata.and_then(|metadata| metadata.modified().ok()),
    });
    // Going on from a part: it is compared with the local file first, and
    // goes on being written under the same temporary name (never the
    // target in place, #168). A part that is no longer the file's is
    // removed, and the whole file sent again (#359).
    let mut start = 0u64;
    let mut had = 0u64;
    let mut resumed: Option<String> = None;
    let mut restarted: Option<String> = None;
    if let Some(part) = &options.resume {
        let checking = async { check_upload_part(sftp, local, part, options.source).await };
        let checked = tokio::select! {
            biased;
            () = cancelled(cancel.clone()) => {
                return Outcome::Cancelled { partial: Partial::Kept { part: part.clone() } };
            }
            checked = while_connected(sftp, checking) => checked,
        };
        match checked {
            Ok(PartCheck {
                offer:
                    ResumeOffer {
                        starts_over: Some(why),
                        ..
                    },
                ..
            }) => {
                if let partial @ Partial::RemainsOnDevice { .. } = remove_remote(sftp, part).await {
                    return Outcome::Failed {
                        error: TransferError::ResumeRefused(why),
                        partial,
                    };
                }
                restarted = Some(why);
            }
            Ok(PartCheck { offer, .. }) => {
                had = offer.bytes;
                // The requests in flight when it stopped may have landed
                // out of order, leaving a hole before the end that the
                // tail check does not see: that window is sent again.
                start = offer.bytes.saturating_sub(super::sftp::WRITE_WINDOW);
                resumed = Some(part.clone());
                // The part keeps the time it was started at.
                if let Some(source) = options.source {
                    progress.saw(source);
                }
            }
            Err(error) => {
                return Outcome::Failed {
                    error,
                    partial: Partial::Kept { part: part.clone() },
                }
            }
        }
    }
    // Written beside the target and renamed over it at the end (#168). The
    // old file's permissions are asked now, and whether the device renames
    // before a byte is sent: where it does not, the file is written in
    // place, which only a new file or an allowed transfer does.
    let mut temp = match &resumed {
        Some(part) => part.clone(),
        None => free_remote_temp(sftp, remote).await,
    };
    let there = {
        // Another upload may be putting that file in place, through a link.
        let _placing = progress.claims.0.placing(linked).await;
        device_step(sftp, sftp.attributes(remote)).await
    };
    let old_mode = match there {
        // Nothing is sent to a folder's name, which it could not take (#524).
        Ok(there) if there.is_dir() => {
            return Outcome::Failed {
                error: TransferError::FolderThere {
                    path: remote.to_owned(),
                },
                partial: match resumed {
                    Some(part) => Partial::Kept { part },
                    None => Partial::Nothing,
                },
            }
        }
        // Nor does anything take the place of `/dev/null` (#639). A device
        // that does not say what is there is believed to hold a file.
        Ok(there) if linked && is_special(there.permissions) => {
            return Outcome::Failed {
                error: TransferError::LinkToNoFile {
                    path: named.to_owned(),
                },
                partial: match resumed {
                    Some(part) => Partial::Kept { part },
                    None => Partial::Nothing,
                },
            }
        }
        // Not the setuid, setgid and sticky bits: the new file is this
        // login's, whoever owned the old one.
        Ok(there) => Some(there.permissions.map(|mode| mode & 0o777)),
        Err(TransferError::Device(_)) => None,
        Err(error) => {
            let partial = if resumed.is_some() {
                Partial::Kept { part: temp }
            } else {
                Partial::Nothing
            };
            return Outcome::Failed { error, partial };
        }
    };
    // Put at the link's name, a copy would replace the link (#594): the file
    // behind it is written in place, and only one that is still there.
    if options.through == Some(Through::Itself) {
        let path = remote.to_owned();
        let error = if old_mode.is_none() {
            Some(TransferError::LinkToNothing { path })
        } else if !always_in_place || resumed.is_some() {
            Some(TransferError::LinkInPlace { path })
        } else {
            None
        };
        if let Some(error) = error {
            return Outcome::Failed {
                error,
                partial: match resumed {
                    Some(part) => Partial::Kept { part },
                    None => Partial::Nothing,
                },
            };
        }
    }
    // Free room, asked where the device can tell (#167): before anything is
    // written, so the user can cancel or send anyway. A device that does
    // not say is never blocked. A file that is there has its own check
    // below, for the second copy.
    // A part gone on from needs only the rest.
    if old_mode.is_none() && !options.ignore_space {
        if let Some(needed) = total.map(|total| total.saturating_sub(had)) {
            let folder = remote_folder(remote);
            if let Err((free, in_flight)) = progress.room(sftp, folder, needed, had).await {
                // A part that was kept stays, to go on from.
                return Outcome::Failed {
                    error: TransferError::NotEnoughSpace {
                        folder: folder.to_owned(),
                        free,
                        needed,
                        in_flight,
                    },
                    partial: match &resumed {
                        Some(part) => Partial::Kept { part: part.clone() },
                        None => Partial::Nothing,
                    },
                };
            }
        }
    }
    let mut in_place = false;
    let mut probe_left: Option<String> = None;
    if resumed.is_some() {
        // The part was written beside the target: the device renames.
    } else if always_in_place && old_mode.is_some() {
        in_place = true;
        temp = remote.to_owned();
    } else {
        // The copy needs room beside the old file: asked where the device
        // can tell.
        if let (Some(_), Some(size)) = (&old_mode, total) {
            let folder = remote_folder(remote);
            if let Err((free, in_flight)) = progress.room(sftp, folder, size, 0).await {
                let others = wanted(in_flight);
                return failed(TransferError::NoRoomForCopy {
                    path: remote.to_owned(),
                    reason: format!(
                        "the device has {free} bytes free beside {remote}{others} and the file is {size} bytes"
                    ),
                });
            }
        }
        let first = free_remote_temp(sftp, remote).await;
        // Asked again behind a link: its folder may take no new files.
        let known = sftp.renames_known() && !linked;
        let renames = match known {
            true => Ok((true, None)),
            false => device_renames(sftp, &first, &temp, old_mode.flatten()).await,
        };
        match renames {
            Ok((true, _)) => {}
            Err(failure)
                if linked
                    && old_mode.is_some()
                    && matches!(
                        failure.0,
                        TransferError::Device(FileError::PermissionDenied { .. })
                    ) =>
            {
                if !allow_in_place {
                    return failed(TransferError::NoCopyBehindLink {
                        path: named.to_owned(),
                        target: remote.to_owned(),
                        reason: failure.0.to_string(),
                    });
                }
                in_place = true;
                temp = remote.to_owned();
            }
            Ok((false, left)) if old_mode.is_some() && !allow_in_place => {
                return Outcome::Failed {
                    error: TransferError::OnlyInPlace {
                        path: remote.to_owned(),
                    },
                    partial: left_partial(left),
                }
            }
            Ok((false, left)) => {
                in_place = true;
                temp = remote.to_owned();
                probe_left = left;
            }
            Err(failure) => {
                let (error, partial) = *failure;
                return Outcome::Failed { error, partial };
            }
        }
    }
    // Written over the file itself, there is no later moment to look: the
    // checks above took time, and opening it empties it (#525).
    let placing = match in_place {
        true => Some(progress.claims.0.placing(linked).await),
        false => None,
    };
    if in_place {
        if let Err(error) = still_as_expected(link, sftp, options).await {
            return Outcome::Failed {
                error,
                partial: left_partial(probe_left),
            };
        }
    }
    // Only a temporary file beside the target is kept: never one written in
    // place, which is the target.
    let can_keep = !in_place;
    let asked = std::sync::atomic::AtomicBool::new(false);
    let writer = tokio::select! {
        biased;
        () = cancelled(cancel.clone()) => {
            return Outcome::Cancelled {
                partial: if resumed.is_some() {
                    Partial::Kept { part: temp }
                } else {
                    before_bytes(link, sftp, in_place, &temp, asked.load(Ordering::Acquire)).await
                },
            };
        }
        created = while_connected(sftp, within(sftp, async {
            asked.store(true, Ordering::Release);
            let writer = match &resumed {
                Some(_) => sftp.open_write_at(&temp, start).await,
                None if in_place => sftp.create(&temp).await,
                None => create_beside(sftp, &temp, old_mode.flatten()).await,
            };
            writer.map_err(|error| device_error(sftp, error))
        })) => match created {
            Ok(writer) => writer,
            Err(error) => {
                let partial = if resumed.is_some() {
                    Partial::Kept { part: temp }
                } else {
                    let may_be_open = asked.load(Ordering::Acquire) && !refused(&error);
                    before_bytes(link, sftp, in_place, &temp, may_be_open).await
                };
                return Outcome::Failed { error, partial };
            }
        },
    };
    drop(placing);
    progress.wrote.began.store(true, Ordering::Release);
    let mut hasher = Hasher::new();
    let written = std::sync::atomic::AtomicU64::new(0);
    let copying = async {
        let mut writer = writer;
        let mut buffer = vec![0; BUFFER_SIZE];
        let mut done = 0u64;
        loop {
            let n = file
                .read(&mut buffer)
                .await
                .map_err(|error| local_error("read", local, error))?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            // What the device holds already is only hashed.
            let skip = start.saturating_sub(done).min(n as u64) as usize;
            if skip < n {
                within(sftp, async {
                    writer
                        .write_all(&buffer[skip..n])
                        .await
                        .map_err(|error| device_error(sftp, file_error(error)))
                })
                .await?;
                written.fetch_add((n - skip) as u64, Ordering::AcqRel);
            }
            done += n as u64;
            progress.moved(done);
        }
        within(sftp, async {
            writer
                .finish()
                .await
                .map_err(|error| device_error(sftp, error))
        })
        .await?;
        Ok(done)
    };
    let copied = tokio::select! {
        biased;
        () = cancelled(cancel.clone()) => None,
        copied = while_connected(sftp, copying) => Some(copied),
    };
    let worth_keeping = had > 0 || written.load(Ordering::Acquire) > 0;
    // Removing the link's name would remove the link.
    let link_itself = in_place && options.through == Some(Through::Itself);
    // What stays where it was written if this fails. A new file goes.
    let stays = match (link_itself, in_place && old_mode.is_some()) {
        (true, _) => Some(Partial::RemainsBehindLink),
        (false, true) => Some(Partial::RemainsInPlace),
        (false, false) => None,
    };
    let keep = can_keep && progress.keeping();
    let sent = match copied {
        None if keep && worth_keeping => {
            return Outcome::Cancelled {
                partial: Partial::Kept { part: temp },
            }
        }
        None => {
            return match stays {
                Some(partial) => Outcome::Cancelled { partial },
                None => cancelled_upload(sftp, &temp).await,
            }
        }
        Some(Err(error)) => {
            // A write that fails on the copy beside a file that is there:
            // the device may have no room for the second copy.
            let (error, keeps) = match error {
                TransferError::Device(_) if old_mode.is_some() && !in_place => (
                    TransferError::NoRoomForCopy {
                        path: remote.to_owned(),
                        reason: error.to_string(),
                    },
                    false,
                ),
                other => (other, true),
            };
            return Outcome::Failed {
                error,
                partial: match stays {
                    Some(partial) => partial,
                    None => leave_upload(sftp, keep && keeps, &temp, worth_keeping).await,
                },
            };
        }
        Some(Ok(sent)) => sent,
    };
    let stat = async {
        // Behind a link another upload may be putting that file in place.
        let _alone = match link_itself {
            true => Some(progress.claims.0.placing(true).await),
            false => None,
        };
        sftp.stat(&temp)
            .await
            .map_err(|error| device_error(sftp, error))
    };
    let stat = tokio::select! {
        biased;
        () = cancelled(cancel.clone()) => None,
        stat = while_connected(sftp, stat) => Some(stat),
    };
    let size = match stat {
        None => {
            return match stays {
                Some(partial) => Outcome::Cancelled { partial },
                None => cancelled_upload(sftp, &temp).await,
            }
        }
        Some(Ok(entry)) => entry.size,
        Some(Err(error)) => {
            return Outcome::Failed {
                error,
                partial: match stays {
                    Some(partial) => partial,
                    None => remove_remote(sftp, &temp).await,
                },
            }
        }
    };
    match size {
        Some(found) if found != sent => Outcome::Failed {
            error: TransferError::SizeOnDevice { sent, found },
            partial: match stays {
                Some(partial) => partial,
                None => remove_remote(sftp, &temp).await,
            },
        },
        found => {
            let hashes = hasher.finish();
            match &options.content {
                Some(planned) if *planned != hashes.sha256 && !in_place => {
                    return Outcome::Failed {
                        error: TransferError::OtherContent {
                            read: hashes.sha256,
                            planned: planned.clone(),
                        },
                        partial: remove_remote(sftp, &temp).await,
                    };
                }
                _ => {}
            }
            let time = if options.keep_time {
                Box::pin(keep_time_up(sftp, &temp, progress.source_time())).await
            } else {
                TimeKept::NotAsked
            };
            // Lost meanwhile: the copy is whole, but not at its name.
            if let (Some(lost), false) = (sftp.lost_reason(), in_place) {
                let keep = progress.keeping();
                return Outcome::Failed {
                    error: TransferError::Lost(lost),
                    partial: leave_upload(sftp, keep, &temp, worth_keeping).await,
                };
            }
            // Checked before it gets its name (#522): a copy that did not
            // arrive as it was sent never replaces anything. What stays
            // `Off` here is checked at its name (`run`).
            let mut verification = Verification::Off;
            if let (UploadCheck::Command(command), false) = (&options.check, in_place) {
                progress.verifying();
                match check_unplaced(link, command, remote, &temp, &hashes, cancel).await {
                    Checked::Is(checked) => verification = checked,
                    Checked::Unread(_) => {}
                    Checked::Differs(error) => {
                        return Outcome::Failed {
                            error,
                            partial: remove_remote(sftp, &temp).await,
                        }
                    }
                    Checked::Cancelled if progress.keeping() && worth_keeping => {
                        return Outcome::Cancelled {
                            partial: Partial::Kept { part: temp },
                        }
                    }
                    Checked::Cancelled => return cancelled_upload(sftp, &temp).await,
                }
                // Lost while it was checked: the copy is whole, but not at
                // its name.
                if let Some(lost) = sftp.lost_reason() {
                    let keep = progress.keeping();
                    return Outcome::Failed {
                        error: TransferError::LostWhileChecked(lost),
                        partial: leave_upload(sftp, keep, &temp, worth_keeping).await,
                    };
                }
            }
            // Not cancellable from here: the file is whole. It keeps the
            // permissions of the file it replaces (not its owner).
            let placed = if in_place {
                Ok(match probe_left {
                    Some(name) => Placed::InPlaceLeaving { name },
                    None if linked => Placed::InPlaceThroughLink,
                    None => Placed::InPlace,
                })
            } else {
                let _placing = progress.claims.0.placing(linked).await;
                // Lost while it waited: whole, but not at its name.
                if let Some(lost) = sftp.lost_reason() {
                    let keep = progress.keeping();
                    return Outcome::Failed {
                        error: TransferError::Lost(lost),
                        partial: leave_upload(sftp, keep, &temp, worth_keeping).await,
                    };
                }
                if let Err(error) = still_as_expected(link, sftp, options).await {
                    return Outcome::Failed {
                        error,
                        partial: remove_remote(sftp, &temp).await,
                    };
                }
                if let Some(Some(mode)) = old_mode {
                    let _ = device_step(sftp, sftp.set_mode(&temp, mode)).await;
                }
                place_upload(sftp, &temp, remote).await
            };
            match placed {
                Err(failed) => {
                    let (error, partial) = *failed;
                    Outcome::Failed { error, partial }
                }
                Ok(placed) => Outcome::Done(Done {
                    bytes: sent,
                    hashes: Some(hashes),
                    size: if found.is_some() {
                        SizeCheck::Checked
                    } else {
                        SizeCheck::NotChecked
                    },
                    placed,
                    verification,
                    time,
                    restarted,
                }),
            }
        }
    }
}

async fn sftp_download(
    link: &Link,
    sftp: &Sftp,
    remote: &str,
    local: &Path,
    options: &Transfer,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Outcome {
    let failed = |error| Outcome::Failed {
        error,
        partial: Partial::Nothing,
    };
    // Going on from a part: compared with the device's file first; it goes
    // on being written to the same `.part` file. A part that is no longer
    // the file's is removed, and the whole file fetched again (#359).
    let mut start = 0u64;
    let mut resumed: Option<PathBuf> = None;
    let mut restarted: Option<String> = None;
    if let Some(part) = &options.resume {
        let part = PathBuf::from(part);
        let checking = async { check_download_part(sftp, remote, &part, options.source).await };
        let checked = tokio::select! {
            biased;
            () = cancelled(cancel.clone()) => {
                return Outcome::Cancelled { partial: Partial::Kept { part: part.display().to_string() } };
            }
            checked = while_connected(sftp, checking) => checked,
        };
        match checked {
            Ok(PartCheck {
                offer:
                    ResumeOffer {
                        starts_over: Some(why),
                        ..
                    },
                ..
            }) => {
                if let partial @ Partial::RemainsLocally { .. } = remove_local(&part).await {
                    return Outcome::Failed {
                        error: TransferError::ResumeRefused(why),
                        partial,
                    };
                }
                restarted = Some(why);
            }
            Ok(PartCheck { offer, now }) => {
                start = offer.bytes;
                resumed = Some(part);
                // The part keeps what the file was when it was started.
                progress.saw(options.source.unwrap_or(now));
            }
            Err(error) => {
                return Outcome::Failed {
                    error,
                    partial: Partial::Kept {
                        part: part.display().to_string(),
                    },
                }
            }
        }
    }
    let kept = |part: &Path| Partial::Kept {
        part: part.display().to_string(),
    };
    let opened = tokio::select! {
        biased;
        () = cancelled(cancel.clone()) => {
            return Outcome::Cancelled {
                partial: match &resumed {
                    Some(part) => kept(part),
                    None => Partial::Nothing,
                },
            };
        }
        opened = while_connected(sftp, within(sftp, async {
            let opening = async {
                let entry = sftp.stat(remote).await?;
                let reader = sftp.open_read_at(remote, start).await?;
                Ok((entry, reader))
            };
            opening.await.map_err(|error| device_error(sftp, error))
        })) => opened,
    };
    let (announced, reader) = match opened {
        Ok((entry, reader)) => {
            // What the device's file is as this part starts (#359).
            if resumed.is_none() {
                progress.saw(Seen {
                    size: entry.size,
                    modified: entry.modified,
                });
            }
            (entry.size, reader)
        }
        Err(error) => {
            return Outcome::Failed {
                error,
                partial: match &resumed {
                    Some(part) => kept(part),
                    None => Partial::Nothing,
                },
            }
        }
    };
    progress.total(announced);
    let coming = announced.unwrap_or(0).saturating_sub(start);
    let mut room = match LocalRoom::of(local, coming) {
        Ok(room) => room,
        // Nothing was written: a part that was kept stays.
        Err(reason) => {
            return Outcome::Failed {
                error: TransferError::NoRoomHere(reason),
                partial: resumed.as_deref().map_or(Partial::Nothing, kept),
            }
        }
    };
    // Written beside the target and renamed over it at the end (#168).
    let part = match &resumed {
        Some(part) => part.clone(),
        None => match free_part(local) {
            Ok(part) => part,
            Err(error) => return failed(local_error("create", local, error)),
        },
    };
    let file = match &resumed {
        Some(_) => tokio::fs::OpenOptions::new().append(true).open(&part).await,
        None => create_part(&part, local).map(tokio::fs::File::from_std),
    };
    let mut file = match file {
        Ok(file) => file,
        Err(error) => {
            return Outcome::Failed {
                error: local_error(
                    if resumed.is_some() { "open" } else { "create" },
                    &part,
                    error,
                ),
                partial: resumed.as_deref().map_or(Partial::Nothing, kept),
            }
        }
    };
    let got = std::sync::atomic::AtomicU64::new(0);
    let copying = async {
        let mut reader = reader;
        let mut buffer = vec![0; BUFFER_SIZE];
        let mut received = start;
        loop {
            let n = within(sftp, async {
                reader
                    .read(&mut buffer)
                    .await
                    .map_err(|error| device_error(sftp, file_error(error)))
            })
            .await?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])
                .await
                .map_err(|error| not_written(local, error))?;
            room.wrote(n as u64).map_err(TransferError::NoRoomHere)?;
            received += n as u64;
            got.fetch_add(n as u64, Ordering::AcqRel);
            progress.moved(received);
            // A device that sends more than it said it would is stopped
            // at once, not read to its end.
            if let Some(announced) = announced.filter(|announced| received > *announced) {
                return Err(TransferError::SizeDiffers {
                    announced,
                    received,
                });
            }
        }
        file.flush()
            .await
            .map_err(|error| not_written(local, error))?;
        Ok(received)
    };
    let checking = cancel.clone();
    let copied = tokio::select! {
        biased;
        () = cancelled(cancel) => None,
        copied = while_connected(sftp, copying) => Some(copied),
    };
    // What was written is on disk before the file is closed: a kept part
    // is read again, and a removed or renamed one must not be open.
    let _ = file.flush().await;
    drop(file);
    let worth_keeping = start > 0 || got.load(Ordering::Acquire) > 0;
    let leave = || async {
        if progress.keeping() && worth_keeping {
            kept(&part)
        } else {
            remove_local(&part).await
        }
    };
    // A download gone on from a part is hashed whole and compared with
    // the device's checksum where the device can give one (#359): the
    // tail check sees only the end of the part.
    let mut verification = Verification::Off;
    if let (Some(Ok(_)), Some(_)) = (&copied, &resumed) {
        if matches!(options.check, UploadCheck::Command(_)) {
            progress.verifying();
        }
        match verify_resumed(link, &options.check, remote, &part, checking).await {
            Ok(checked) => verification = checked,
            // The part could not be read: it is kept, to go on from later.
            Err(Unchecked::Unread(error)) => {
                return Outcome::Failed {
                    error,
                    partial: kept(&part),
                }
            }
            Err(Unchecked::Differs(error)) => {
                return Outcome::Failed {
                    error,
                    partial: remove_local(&part).await,
                }
            }
        }
    }
    let time = match &copied {
        Some(Ok(_)) if options.keep_time => keep_time_down(&part, progress.source_time()).await,
        _ => TimeKept::NotAsked,
    };
    // The local file is looked at again before the part replaces it.
    let mut changed = None;
    if let Some(Ok(_)) = &copied {
        changed = still_as_expected(link, sftp, options).await.err();
    }
    let outcome = match copied {
        None => Outcome::Cancelled {
            partial: leave().await,
        },
        Some(Err(error)) => Outcome::Failed {
            partial: match error {
                TransferError::NoRoomHere(_) => remove_local(&part).await,
                _ => leave().await,
            },
            error,
        },
        Some(Ok(_)) if changed.is_some() => Outcome::Failed {
            error: changed.expect("checked"),
            partial: remove_local(&part).await,
        },
        Some(Ok(received)) => match announced {
            Some(announced) => finish_download(&part, local, options, announced, received).await,
            None => {
                let done = Done {
                    bytes: received,
                    hashes: None,
                    size: SizeCheck::NotChecked,
                    placed: Placed::Renamed,
                    verification: Verification::Off,
                    time: TimeKept::NotAsked,
                    restarted: None,
                };
                place_download(&part, local, options, done).await
            }
        },
    };
    match outcome {
        Outcome::Done(mut done) => {
            done.verification = verification;
            done.time = time;
            done.restarted = restarted;
            Outcome::Done(done)
        }
        outcome => outcome,
    }
}

/// Why a resumed download's part was not taken ([`verify_resumed`]).
enum Unchecked {
    /// It could not be read to hash: it is kept.
    Unread(TransferError),
    /// It is not the device's file: it is removed.
    Differs(TransferError),
}

/// The whole of a resumed download's part, hashed here and compared with
/// the device's checksum of `remote` where the device can give one (the
/// platform's command, `how`; #359). Where the host asks for a check the
/// device cannot give, it says so ([`Verification::NotVerified`]).
async fn verify_resumed(
    link: &Link,
    how: &UploadCheck,
    remote: &str,
    part: &Path,
    cancel: watch::Receiver<bool>,
) -> Result<Verification, Unchecked> {
    let command = match how {
        UploadCheck::Off => return Ok(Verification::Off),
        UploadCheck::Unavailable(why) => {
            return Ok(Verification::NotVerified {
                reason: format!("the resumed download was not checked whole: {why}"),
            })
        }
        UploadCheck::Command(command) => command,
    };
    let path = part.to_path_buf();
    let hashes = match tokio::task::spawn_blocking(move || hash_file(&path)).await {
        Ok(Ok(hashes)) => hashes,
        Ok(Err(error)) => return Err(Unchecked::Unread(local_error("read", part, error))),
        Err(error) => return Err(Unchecked::Unread(TransferError::Local(error.to_string()))),
    };
    super::verify::check(link, command, remote, Some(&hashes), cancel)
        .await
        .map_err(Unchecked::Differs)
}

/// Why a download could not be written to `local`.
fn not_written(local: &Path, error: io::Error) -> TransferError {
    let full = matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    );
    match local_error("write", local, error) {
        TransferError::Local(reason) if full => TransferError::NoRoomHere(reason),
        other => other,
    }
}

/// The new file `part` a download to `local` is written to: an error if
/// something is there. It is from its first byte no more open to other users
/// than a file it is to replace.
fn create_part(part: &Path, _local: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Ok(old) = std::fs::metadata(_local) {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(old.permissions().mode() & 0o777 | 0o600);
    }
    options.open(part)
}

/// Where a download to `local` is written until it is whole: a
/// `.<name>.part` file beside it (`.<name>.2.part` and so on if a file of
/// that name is there), as the XMODEM receive does (#168). It has no
/// separator, so it cannot leave the folder, and it is a name nothing is
/// at.
fn free_part(local: &Path) -> io::Result<PathBuf> {
    let name = local
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file name"))?;
    for count in 1..1000 {
        let mut part = std::ffi::OsString::from(".");
        part.push(name);
        if count > 1 {
            part.push(format!(".{count}"));
        }
        part.push(".part");
        let path = local.with_file_name(part);
        if std::fs::symlink_metadata(&path).is_err() {
            return Ok(path);
        }
    }
    Err(io::Error::other("too many .part files beside it"))
}

/// A finished download: `part` checked for the size the device announced,
/// then put at `local` ([`place_download`]). Any failure removes `part` and
/// leaves the file that was at `local`.
async fn finish_download(
    part: &Path,
    local: &Path,
    options: &Transfer,
    announced: u64,
    received: u64,
) -> Outcome {
    match checked_on_disk(part, announced, received).await {
        Outcome::Done(done) => place_download(part, local, options, done).await,
        other => other,
    }
}

/// `part` put at `local`. A download that may replace what is there is
/// renamed over it, as the platform does (atomically where it can). One that
/// replaces nothing without a yes ([`Transfer::replacing_only`]) looks again:
/// only the file the yes was for, as it was then, is replaced; beside
/// anything else it gets a numbered name (#524).
async fn place_download(part: &Path, local: &Path, options: &Transfer, mut done: Done) -> Outcome {
    if !options.scratch {
        crate::downloaded::mark(part);
    }
    let there = tokio::fs::symlink_metadata(local).await.ok();
    if let Some(landing) = &options.landing {
        let agreed = match (landing.replaces, &there) {
            // An empty file that is still empty holds nothing to lose: some
            // shares change its time after it is made.
            (Some(then), Some(there)) => {
                let empty = then.size == Some(0) && there.is_file() && there.len() == 0;
                empty || (!there.is_dir() && then.agrees(Seen::of(there)))
            }
            _ => false,
        };
        if !agreed {
            let (from, to, wanted) = (
                part.to_path_buf(),
                local.to_path_buf(),
                landing.wanted.clone(),
            );
            let placing =
                tokio::task::spawn_blocking(move || place_beside(&from, to, &wanted)).await;
            return match placing.unwrap_or_else(|error| Err(io::Error::other(error))) {
                Ok(path) => {
                    if path != landing.wanted {
                        done.placed = Placed::SavedAs {
                            wanted: landing.wanted.clone(),
                            path,
                        };
                    }
                    Outcome::Done(done)
                }
                Err(error) => Outcome::Failed {
                    error: local_error("save", local, error),
                    partial: remove_local(part).await,
                },
            };
        }
    }
    // The file it replaces keeps its permissions (not its owner).
    #[cfg(unix)]
    if let Ok(old) = tokio::fs::metadata(local).await {
        let _ = tokio::fs::set_permissions(part, old.permissions()).await;
    }
    match tokio::fs::rename(part, local).await {
        Ok(()) => Outcome::Done(done),
        Err(error) => Outcome::Failed {
            error: local_error("replace", local, error),
            partial: remove_local(part).await,
        },
    }
}

/// Renames `part` to `to`, or to the first numbered name of `wanted` that is
/// free when something has that name; never over anything. Returns the name
/// it has.
fn place_beside(part: &Path, mut to: PathBuf, wanted: &Path) -> io::Result<PathBuf> {
    for copy in 2..NUMBERS_TRIED {
        match crate::data_folders::rename_new(part, &to) {
            Ok(()) => return Ok(to),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            // A file system that has no such rename, nor hard links, or a
            // path too long for it: a plain one, right after a look.
            Err(error) => match std::fs::symlink_metadata(&to) {
                Err(gone) if gone.kind() == io::ErrorKind::NotFound => {
                    return std::fs::rename(part, &to).map(|()| to);
                }
                Ok(_) => {}
                Err(_) => return Err(error),
            },
        }
        to = numbered(wanted, copy);
    }
    Err(io::Error::other("too many files of that name"))
}

/// A download that went through, once the local file holds the size the
/// device announced; it is removed otherwise.
async fn checked_on_disk(local: &Path, announced: u64, received: u64) -> Outcome {
    let on_disk = match tokio::fs::metadata(local).await {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            return Outcome::Failed {
                error: local_error("read the size of", local, error),
                partial: remove_local(local).await,
            }
        }
    };
    if on_disk != announced {
        return Outcome::Failed {
            error: TransferError::SizeDiffers {
                announced,
                received: on_disk,
            },
            partial: remove_local(local).await,
        };
    }
    Outcome::Done(Done {
        bytes: received,
        hashes: None,
        size: SizeCheck::Checked,
        placed: Placed::Renamed,
        verification: Verification::Off,
        time: TimeKept::NotAsked,
        restarted: None,
    })
}

/// Connects for an SCP transfer, unless it is cancelled first (`None`).
async fn scp_connection(
    connect: &dyn Connect,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Option<Result<FileConnection, TransferError>> {
    progress.connecting();
    tokio::select! {
        biased;
        () = cancelled(cancel) => None,
        connected = connect.connect() => Some(connected.map_err(|failure| match failure {
            ConnectFailure::Failed(reason) => TransferError::Connect(reason),
            ConnectFailure::Declined(reason) => TransferError::Declined(reason),
            ConnectFailure::Refused(reason) => TransferError::SessionRefused(reason),
            ConnectFailure::NoLogin(reason) => TransferError::NoLogin(reason),
        })),
    }
}

/// SCP's `error` as a transfer's.
async fn scp_error(connection: &FileConnection, error: ScpError) -> TransferError {
    match error {
        ScpError::ConnectionLost => {
            let reason = tokio::time::timeout(LOST_REASON_WAIT, connection.lost())
                .await
                .unwrap_or_else(|_| Lost::Broken("the connection ended".into()));
            TransferError::Lost(reason)
        }
        ScpError::TimedOut { after } => TransferError::Stalled { after },
        ScpError::Local(reason) => TransferError::Local(reason),
        error => TransferError::Scp(error),
    }
}

/// Whether the device's file `remote` still has the contents the editor
/// opened (#525): read over a connection of its own, as SCP cannot stat, and
/// given up at the size it announces when that is another. `None` when the
/// transfer was cancelled.
async fn scp_as_opened(
    connect: &dyn Connect,
    remote: &str,
    opened: &FileVersion,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Option<Result<(), TransferError>> {
    // Before a connection is made (#91).
    if let Err(refused) = checked(remote, connect.no_sftp()) {
        return Some(Err(TransferError::Scp(refused)));
    }
    let connection = match scp_connection(connect, progress, cancel.clone()).await? {
        Ok(connection) => connection,
        Err(error) => return Some(Err(error)),
    };
    let size = std::sync::OnceLock::new();
    let mut contents = Comparing {
        hasher: sha2::Sha256::new(),
        size: &size,
        wanted: opened.size,
    };
    let fetching = connection.scp_fetch_announcing(remote, &mut contents, false, |announced| {
        let _ = size.set(announced);
    });
    let fetched = tokio::select! {
        biased;
        () = cancelled(cancel) => None,
        fetched = fetching => Some(fetched),
    };
    let contents = hex(contents.hasher.finalize());
    let read = match (fetched, size.get()) {
        (None, _) => None,
        (Some(_), Some(size)) if *size != opened.size => {
            Some(Err(TransferError::ChangedSinceOpened {
                reason: opened.other_size(*size),
            }))
        }
        (Some(Ok(_)), _) if contents == opened.sha256 => Some(Ok(())),
        (Some(Ok(_)), _) => Some(Err(TransferError::ChangedSinceOpened {
            reason: "its contents on the device are not the ones you opened".into(),
        })),
        (Some(Err(error)), _) => Some(Err(match scp_error(&connection, error).await {
            // A file that is gone is a refusal in the device's own words, as
            // SCP has no code for it (#594). One the app has a hint for is of
            // SCP as a whole, and the upload would meet it too. A folder is
            // no question: the device would put the upload inside it.
            TransferError::Scp(ScpError::Refused {
                message,
                hint: None,
            }) if !says_it_is_no_file(&message) => {
                if says_it_is_gone(&message) {
                    TransferError::ChangedSinceOpened {
                        reason: NO_LONGER_THERE.into(),
                    }
                } else {
                    TransferError::NotReadAgain { reason: message }
                }
            }
            error => error,
        })),
    };
    connection.close().await;
    read
}

/// Whether a device's refusal to send a file says that there is none, and
/// not that its `scp` program, or a library of it, is missing.
fn says_it_is_gone(message: &str) -> bool {
    let message = message.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|words| message.contains(words));
    says(&["no such file", "file not found"]) && !says(&["scp: no such file", "shared object"])
}

/// Whether a device's refusal to send a file (or the app's, on its folder
/// header) says that something else has the name.
fn says_it_is_no_file(message: &str) -> bool {
    let message = message.to_lowercase();
    ["not a regular file", "is a directory", "is a folder"]
        .iter()
        .any(|words| message.contains(words))
}

/// The mode an SCP upload announces for a local file: the usual one, without
/// the reading the file itself does not allow others here.
fn sent_mode(metadata: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        0o600 | (metadata.permissions().mode() & 0o044)
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        super::scp::USUAL_MODE
    }
}

async fn scp_upload(
    connect: &dyn Connect,
    local: &Path,
    remote: &str,
    keep_time: bool,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Outcome {
    let failed = |error| Outcome::Failed {
        error,
        partial: Partial::Nothing,
    };
    // Before the file is opened or a connection made (#91).
    if let Err(refused) = checked(remote, connect.no_sftp()) {
        return failed(TransferError::Scp(refused));
    }
    let file = match tokio::fs::File::open(local).await {
        Ok(file) => file,
        Err(error) => return failed(local_error("open", local, error)),
    };
    let (size, modified, mode) = match file.metadata().await {
        Ok(metadata) => (
            metadata.len(),
            metadata.modified().ok(),
            sent_mode(&metadata),
        ),
        Err(error) => return failed(local_error("read", local, error)),
    };
    let modified = modified.filter(|_| keep_time);
    let connection = match scp_connection(connect, progress, cancel.clone()).await {
        None => {
            return Outcome::Cancelled {
                partial: Partial::Nothing,
            }
        }
        Some(Err(error)) => return failed(error),
        Some(Ok(connection)) => connection,
    };
    progress.total(Some(size));
    let mut source = Reading {
        inner: file,
        hasher: Hasher::new(),
        done: 0,
        progress,
    };
    let sent = connection
        .scp_send_timed(remote, size, &mut source, cancelled(cancel), modified, mode)
        .await;
    let outcome = match sent {
        Ok(()) => Outcome::Done(Done {
            bytes: size,
            hashes: Some(source.hasher.finish()),
            size: SizeCheck::NotChecked,
            placed: Placed::InPlace,
            verification: Verification::Off,
            time: match (keep_time, modified) {
                (false, _) => TimeKept::NotAsked,
                (true, Some(_)) => TimeKept::Sent,
                (true, None) => TimeKept::NotKept {
                    reason: "the local file's time could not be read".into(),
                },
            },
            restarted: None,
        }),
        Err(ScpError::Cancelled) => Outcome::Cancelled {
            partial: Partial::MayRemainOnDevice,
        },
        // Some devices create the file when the header comes.
        Err(error) => Outcome::Failed {
            error: scp_error(&connection, error).await,
            partial: Partial::MayRemainOnDevice,
        },
    };
    connection.close().await;
    outcome
}

async fn scp_download(
    connect: &dyn Connect,
    remote: &str,
    local: &Path,
    options: &Transfer,
    progress: &Progress<'_>,
    cancel: watch::Receiver<bool>,
) -> Outcome {
    let keep_time = options.keep_time;
    // Before a connection is made (#91).
    if let Err(refused) = checked(remote, connect.no_sftp()) {
        return Outcome::Failed {
            error: TransferError::Scp(refused),
            partial: Partial::Nothing,
        };
    }
    let connection = match scp_connection(connect, progress, cancel.clone()).await {
        None => {
            return Outcome::Cancelled {
                partial: Partial::Nothing,
            }
        }
        Some(Err(error)) => {
            return Outcome::Failed {
                error,
                partial: Partial::Nothing,
            }
        }
        Some(Ok(connection)) => connection,
    };
    progress.total(None);
    // Written beside the target and renamed over it at the end (#168).
    let part = match free_part(local) {
        Ok(part) => part,
        Err(error) => {
            connection.close().await;
            return Outcome::Failed {
                error: local_error("create", local, error),
                partial: Partial::Nothing,
            };
        }
    };
    let announced = std::sync::OnceLock::new();
    let mut destination = Writing {
        path: &part,
        local,
        announced: &announced,
        file: None,
        done: 0,
        progress,
    };
    let fetching = connection.scp_fetch_announcing(remote, &mut destination, keep_time, |size| {
        let _ = announced.set(size);
        progress.total(Some(size));
    });
    let fetched = tokio::select! {
        biased;
        () = cancelled(cancel) => None,
        fetched = fetching => Some(fetched),
    };
    let created = destination.file.is_some();
    drop(destination);
    // Only a file this transfer created is removed: a refused fetch never
    // touched the file at the name.
    let partial = || async {
        if created {
            remove_local(&part).await
        } else {
            Partial::Nothing
        }
    };
    let outcome = match fetched {
        None => Outcome::Cancelled {
            partial: partial().await,
        },
        Some(Ok((bytes, modified))) => {
            // An empty file has no first byte to create it.
            let made = if created {
                Ok(())
            } else {
                create_part(&part, local).map(drop)
            };
            match made {
                Ok(()) => match finish_download(&part, local, options, bytes, bytes).await {
                    Outcome::Done(mut done) if keep_time => {
                        done.time = match modified {
                            DeviceTime::Given(time) => {
                                set_local_time(done.placed.at(local), time).await
                            }
                            DeviceTime::NotSent => TimeKept::NotKept {
                                reason: "the device did not send the file's time".into(),
                            },
                            DeviceTime::Unusable(reason) => TimeKept::NotKept { reason },
                        };
                        Outcome::Done(done)
                    }
                    other => other,
                },
                Err(error) => Outcome::Failed {
                    error: local_error("create", &part, error),
                    partial: Partial::Nothing,
                },
            }
        }
        Some(Err(ScpError::Short { expected, received })) => Outcome::Failed {
            error: TransferError::SizeDiffers {
                announced: expected,
                received,
            },
            partial: partial().await,
        },
        Some(Err(error)) => Outcome::Failed {
            error: scp_error(&connection, error).await,
            partial: partial().await,
        },
    };
    connection.close().await;
    outcome
}

/// The local file of an upload, hashed and counted as it is read.
struct Reading<'a, 'b, R> {
    inner: R,
    hasher: Hasher,
    done: u64,
    progress: &'a Progress<'b>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Reading<'_, '_, R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let before = buf.filled().len();
        let polled = Pin::new(&mut this.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = polled {
            let read = &buf.filled()[before..];
            if !read.is_empty() {
                this.hasher.update(read);
                this.done += read.len() as u64;
                this.progress.moved(this.done);
            }
        }
        polled
    }
}

/// Where a file read only to compare it goes: hashed, not kept. It refuses
/// the first byte of a file that announced another size than `wanted`.
struct Comparing<'a> {
    hasher: sha2::Sha256,
    size: &'a std::sync::OnceLock<u64>,
    wanted: u64,
}

impl AsyncWrite for Comparing<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.size.get() != Some(&self.wanted) {
            return Poll::Ready(Err(io::Error::other("the file has another size")));
        }
        self.hasher.update(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The `.part` file of a download, created at the first byte (so that a
/// fetch the device refuses leaves nothing behind) and counted as it is
/// written.
struct Writing<'a, 'b> {
    path: &'a Path,
    /// The file it is to become.
    local: &'a Path,
    /// The size the device announced.
    announced: &'a std::sync::OnceLock<u64>,
    file: Option<(tokio::fs::File, LocalRoom)>,
    done: u64,
    progress: &'a Progress<'b>,
}

impl Writing<'_, '_> {
    fn file(&mut self) -> io::Result<&mut (tokio::fs::File, LocalRoom)> {
        if self.file.is_none() {
            let coming = self.announced.get().copied().unwrap_or(0);
            let room = LocalRoom::of(self.local, coming).map_err(io::Error::other)?;
            let created = create_part(self.path, self.local)?;
            self.file = Some((tokio::fs::File::from_std(created), room));
        }
        Ok(self.file.as_mut().expect("just created"))
    }
}

impl AsyncWrite for Writing<'_, '_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let (file, room) = match this.file() {
            Ok(file) => file,
            Err(error) => return Poll::Ready(Err(error)),
        };
        let polled = Pin::new(file).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = polled {
            if let Err(reason) = room.wrote(n as u64) {
                return Poll::Ready(Err(io::Error::other(reason)));
            }
            if n > 0 {
                this.done += n as u64;
                this.progress.moved(this.done);
            }
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.file.as_mut() {
            Some((file, _)) => Pin::new(file).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.file.as_mut() {
            Some((file, _)) => Pin::new(file).poll_shutdown(cx),
            None => Poll::Ready(Ok(())),
        }
    }
}

#[cfg(test)]
mod claims_tests {
    use super::*;

    #[test]
    fn the_others_in_flight_are_summed_for_one_folder_and_shrink_as_they_write() {
        let claims = Claims::default();
        let (a, b, c) = (TransferId(1), TransferId(2), TransferId(3));
        claims.set(a, "/flash", 400, 0);
        claims.set(b, "/flash", 300, 0);
        claims.set(c, "/other", 900, 0);
        // What a sees of the rest: b's bytes, not c's (another folder), not
        // its own.
        assert_eq!(claims.others(a, "/flash"), 300);
        assert_eq!(claims.others(c, "/flash"), 700);
        claims.advance(b, 100);
        assert_eq!(claims.others(a, "/flash"), 200);
        claims.release(b);
        assert_eq!(claims.others(a, "/flash"), 0);
    }

    #[test]
    fn the_names_of_partial_files_are_told_apart_from_others() {
        use super::{free_part, is_part_name, remote_temp};
        let up = remote_temp("/cfg/run.cfg", 0x12_3456_789a);
        assert!(is_part_name(up.rsplit('/').next().unwrap()), "{up}");
        let down = free_part(std::path::Path::new("no-such-folder/run.cfg")).unwrap();
        assert!(is_part_name(down.file_name().unwrap().to_str().unwrap()));
        for name in [".run.cfg.2.part", ".a.part-00000000ff"] {
            assert!(is_part_name(name), "{name}");
        }
        for name in [
            "run.cfg",
            "run.part",
            ".part",
            ".x.part-zz",
            ".x.part-123",
            ".x.old-0123456789",
            "x.part-0123456789",
        ] {
            assert!(!is_part_name(name), "{name}");
        }
    }

    #[test]
    fn a_part_gone_on_from_counts_only_what_it_still_sends() {
        let claims = Claims::default();
        let (a, b) = (TransferId(1), TransferId(2));
        // 500 bytes still to send, the count of bytes starting at 800.
        claims.set(a, "/flash", 500, 800);
        assert_eq!(claims.others(b, "/flash"), 500);
        claims.advance(a, 1000);
        assert_eq!(claims.others(b, "/flash"), 300);
    }
}
