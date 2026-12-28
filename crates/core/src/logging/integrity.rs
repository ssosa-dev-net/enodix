//! The record of the session logs (#154) and of what is sent to devices
//! (#495): what was written and done, as a chain of hashes, one file per day
//! in [`RECORD_FOLDER`] below the log folder.
//!
//! Each line of a day's file (`2026-12-22.jsonl`) is one JSON object: the
//! logs there were before the record (from before this version), a log
//! was started, a log was finished (its size and the SHA-256 of what was
//! written to it), logs moved with their host, the keep-for-days setting
//! deleted one; and what [`super::actions`] hands in: a job run began, one of
//! its hosts ended, it ended, it was deleted, a snippet's steps, a paste, a
//! script's lines, an approval, a backup made on login, a file changed on a
//! device. Each line holds the SHA-256 of the line before it, and the first
//! line of a day that of the last line of the day before, so a line that was
//! changed, removed or put in shows ([`super::check`]).
//!
//! **What it proves, and what it does not.** The chain is not signed: there
//! is no secret in it, and whoever can write the log folder can change a log
//! and write a whole new chain that fits. It finds accidents, and changes
//! by someone who did not rewrite the chain. It proves that nothing recorded
//! up to a line was changed only to someone who kept that line's hash where
//! the one who changed it could not reach.
//!
//! **Never in the session's way.** A log's thread only queues what to
//! record. One thread per log folder writes it, several entries at a time,
//! and ends when nothing waits. When the folder cannot be written, the
//! entries wait (at most [`WAITING_LIMIT`]; what does not fit is counted and
//! the count recorded), it is tried again with growing pauses, and the day's
//! activity says so once.
//!
//! **Several sessions and several copies of the app** (or computers, on a
//! share) write to the same files: each append is under the system's lock on
//! [`LOCK_FILE`], and goes on from the last line as the file has it then. A
//! line a crash cut short has no line end: the next append removes it, and
//! records that it did. An append goes to the newest day's file even if this
//! computer's clock says an earlier day, so a finished day never changes.
//!
//! **What a line says of a log** is said by whoever did it, as it was done:
//! the name as the disk had it then ([`on_disk`]) and the time. Neither is
//! looked up when the line is written, as that can be much later. A log has
//! an id, which its started and its finished line hold: another copy of the
//! app may have moved it meanwhile. How the lines are read is in
//! [`super::ledger`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::copies::LogCopies;
use super::held::Held;
use super::ledger::fold;
use super::root::make_folders_in;
use crate::activity::ActivityLog;
use crate::approvals::ApprovalKind;
use crate::configs::VERSION_EXTENSION;
use crate::job::results::deleting::NoteFile;

/// The folder below the log folder that holds the record.
pub const RECORD_FOLDER: &str = "integrity";

/// The file every writer of the record locks.
pub const LOCK_FILE: &str = ".lock";

/// The longest line of a record that is read; the app writes none near it.
const LONGEST_LINE: u64 = 1 << 20;

/// How many entries of one log folder may wait to be written.
const WAITING_LIMIT: usize = 20_000;

/// How many entries are written at once.
const BATCH: usize = 512;

/// How many logs one line names that were there before the record began.
const EARLIER_A_LINE: usize = 100;

/// How often it is looked, as a record begins, until the logs stand still.
const LOOKS: usize = 10;

/// How long one try to write waits for another writer's lock.
const LOCK_LIMIT: Duration = Duration::from_secs(10);

/// The longest pause between two tries to write.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// What one line of the record says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Entry {
    /// The first line of a day's file; `after` is the file before it, whose
    /// last line's hash this line holds.
    Begin { after: Option<String> },
    /// Logs that were there already when the record began: only right after
    /// the [`Entry::Begin`] that follows no other day. What they held is not
    /// known. Both lines hold when it was looked what is there, which can be
    /// after what the lines that follow say ([`look`]).
    Earlier { files: Vec<String> },
    /// A log was started; `id` is its own.
    Started {
        file: String,
        #[serde(default)]
        id: String,
    },
    /// The log `id` was finished: its size, and the SHA-256 of what the app
    /// wrote to it. `file` is what who wrote it called it, which another copy
    /// of the app may have changed. `read_back`: a write or the closing had
    /// failed, so the hash is of the file as it was found right after.
    Finished {
        file: String,
        #[serde(default)]
        id: String,
        size: u64,
        sha256: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_back: bool,
    },
    /// The file or folder `from` is `file` now (its host moved).
    Moved { from: String, file: String },
    /// The app deleted a log, for `why`.
    Deleted { file: String, why: String },
    /// The `bytes` of a line a crash cut short were removed from the end of
    /// `record`.
    Repaired { record: String, bytes: u64 },
    /// So many entries did not fit in the queue while the folder could not
    /// be written.
    Lost { entries: usize },
    /// A job run began (#495). `id` is its own, which all its lines hold;
    /// `run` is what it is kept as, `<workspace id>/<run id>`, in the
    /// `folder` for job results on the computer of `by`.
    JobStarted {
        id: String,
        run: String,
        by: By,
        folder: String,
        /// "snippet Upgrade on folder Site".
        what: String,
        /// What is sent, to which hosts: [`crate::job::JobPlan::review_digest`].
        digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule: Option<String>,
        /// For a run of a script file: the SHA-256 of the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script_sha256: Option<String>,
        /// How many hosts it runs on, and how many it leaves out.
        count: usize,
        skipped: usize,
        /// The first of them; the others are in the lines that follow.
        hosts: Vec<JobHostName>,
    },
    /// More hosts of the run that began.
    JobHosts {
        id: String,
        run: String,
        hosts: Vec<JobHostName>,
    },
    /// A host of a run ended; for a run of a script, the script did.
    JobHost {
        id: String,
        run: String,
        host: String,
        name: String,
        address: String,
        result: JobResult,
        /// When its session began to be opened; `None`: it never was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended: Option<String>,
        /// The lines it was to be sent, with secrets hidden, as SHA-256;
        /// `None` for one that came to no login, and so was sent none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_digest: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_status: Option<i32>,
        /// Its output, below the run's folder; `None`: not kept whole.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<KeptFile>,
    },
    /// A run ended: how many hosts came to what, and its description, which
    /// is not written any more.
    JobEnded {
        id: String,
        run: String,
        done: usize,
        failed: usize,
        not_tried: usize,
        cancelled: usize,
        /// For a run that sent a file: that file, if it was read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_file: Option<KeptFile>,
        /// `None`: it could not be written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<KeptFile>,
    },
    /// A scheduled run did not run at all; why is in its description.
    JobNotRun {
        id: String,
        run: String,
        by: By,
        folder: String,
        what: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule: Option<String>,
        description: KeptFile,
    },
    /// The app deleted a kept run. `id` is missing for one that no line of a
    /// record told of, and for one whose description could not be read. The
    /// same line can be there twice: it is handed in until it is known to be
    /// there ([`crate::job::results::deleting`]).
    RunDeleted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        run: String,
        by: By,
        why: WhyDeleted,
        /// For one deleted by its age: how many days the user keeps runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_days: Option<u32>,
        /// Its description as it was then: what its age was read from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<KeptFile>,
    },
    /// Something else that was sent to devices, or allowed to be.
    Action {
        action: ActionKind,
        by: By,
        /// "snippet Upgrade, steps 1 to 7", "paste of 12 lines".
        what: String,
        /// The names of the sessions.
        sessions: Vec<String>,
        /// Of the lines sent, under this computer's key
        /// ([`crate::activity::ActivityLog::paste_confirmed`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
    },
    /// An approval kept on this computer was given, or taken back.
    Approval {
        given: bool,
        /// It was given for the session that asked only, and is kept nowhere.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        once: bool,
        approval: ApprovalKind,
        by: By,
        /// What it covers, but for what can hold a secret
        /// ([`crate::approvals`]).
        covers: serde_json::Map<String, serde_json::Value>,
    },
    /// The config backup made as the user logged in to a host (#616). Why one
    /// failed is not in it, as for a job's host.
    LoginBackup {
        by: By,
        device: Device,
        result: JobResult,
        /// When it began.
        started: String,
        /// The lines it was to be sent, with secrets hidden, as SHA-256
        /// ([`Entry::JobHost`]); `None` for one that got no channel, and so was
        /// sent none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_digest: Option<String>,
    },
    /// Something was changed on a device from the Files tab (#616), or was
    /// begun to be: `failed` if it may have come only halfway, or the device
    /// did not say. It is written once that ended; what the device refused is
    /// not there, unless that may have left something (a file over SCP, or one
    /// whose bytes had begun to go).
    FileChange {
        change: FileChangeKind,
        by: By,
        device: Device,
        /// Of the file or folder on the device.
        path: String,
        /// For one that was renamed: the path it was given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        /// For new permissions: those, as `ls -l` in octal ("0644").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        /// How long the file is that was sent whole.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        /// Of an uploaded file that was sent whole. Not of one saved in the
        /// editor: a short text typed there could be guessed from it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
        result: JobResult,
    },
    /// A version of a host's configuration was kept (#617); its `file` is the
    /// version's name.
    VersionKept {
        by: By,
        #[serde(flatten)]
        history: History,
        version: KeptFile,
    },
    /// The app deleted `versions` of a host's configuration, as the retention
    /// the user approved says. As every line that a note holds
    /// ([`Event::Noted`]), it can be there twice.
    VersionsDeleted {
        by: By,
        #[serde(flatten)]
        history: History,
        versions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_versions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_days: Option<u32>,
    },
    /// `versions` of a host are in the folder `to` now, below that of the
    /// workspace: the host was renamed or moved.
    VersionsMoved {
        by: By,
        #[serde(flatten)]
        history: History,
        to: String,
        versions: Vec<String>,
    },
    /// From now on another record tells of the versions of a workspace, as its
    /// logs go to another folder: this one does not hear of it when one is
    /// deleted or moved. `history` is of no host.
    HistoryElsewhere {
        by: By,
        #[serde(flatten)]
        history: History,
    },
}

/// The kept configurations of a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct History {
    /// The random id of the app's folder for them, which stays with it when the
    /// folder is moved, or used on another computer; empty if it could not be
    /// given one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) store: String,
    /// That folder, on the computer of the line.
    pub(crate) folder: String,
    pub(crate) workspace: String,
    /// The host's folder below that of the workspace, joined with `/`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) host: String,
}

impl History {
    /// The file of `version`, below [`Self::folder`], joined with `/`.
    pub(crate) fn file_of(&self, version: &str) -> String {
        let (workspace, host) = (&self.workspace, &self.host);
        format!("{workspace}/{host}/{version}.{VERSION_EXTENSION}")
    }
}

/// A device that something was done on, as it was then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    /// The id of its host's workspace, or, for one without an id, `path:` and
    /// its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workspace: Option<String>,
    /// Its host's id.
    pub(crate) host: String,
    pub(crate) address: String,
    pub(crate) port: u16,
}

/// What an [`Entry::FileChange`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum FileChangeKind {
    /// A file was sent to it.
    Upload,
    /// A file was saved on it in the editor.
    Edit,
    Delete,
    Rename,
    NewFolder,
    Permissions,
}

/// Who did it, as [`crate::job::results::Operator`] has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct By {
    pub(crate) user: String,
    pub(crate) computer: String,
    pub(crate) app_version: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) user_from_environment: bool,
}

/// A host a job runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct JobHostName {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) address: String,
}

/// What a host of a job came to. Why one failed can quote what the device
/// said, so it is only in the run's description.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum JobResult {
    Done,
    AlreadyThere,
    Failed,
    NotTried,
    Cancelled,
}

/// A file of a job run as it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptFile {
    pub(crate) file: String,
    pub(crate) size: u64,
    pub(crate) sha256: String,
}

/// Why the app deleted a kept run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhyDeleted {
    /// The user deleted that run.
    User,
    /// It was older than the user keeps runs (#510).
    Age,
}

/// What an [`Entry::Action`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ActionKind {
    /// A snippet's steps started.
    Steps,
    /// The user confirmed a paste.
    Paste,
    /// The user let a script drive sessions.
    ScriptAllowed,
    /// A script sent lines.
    ScriptSent,
}

impl Entry {
    /// The names of logs in it.
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        let (some, one, other) = match self {
            Self::Earlier { files } => (&files[..], None, None),
            Self::Started { file, .. }
            | Self::Finished { file, .. }
            | Self::Deleted { file, .. } => (&[][..], Some(file), None),
            Self::Moved { from, file } => (&[][..], Some(from), Some(file)),
            Self::Begin { .. } | Self::Repaired { .. } | Self::Lost { .. } => (&[][..], None, None),
            // They name no logs.
            Self::JobStarted { .. }
            | Self::JobHosts { .. }
            | Self::JobHost { .. }
            | Self::JobEnded { .. }
            | Self::JobNotRun { .. }
            | Self::RunDeleted { .. }
            | Self::Action { .. }
            | Self::Approval { .. }
            | Self::LoginBackup { .. }
            | Self::FileChange { .. }
            | Self::VersionKept { .. }
            | Self::VersionsDeleted { .. }
            | Self::VersionsMoved { .. }
            | Self::HistoryElsewhere { .. } => (&[][..], None, None),
        };
        some.iter().chain(one).chain(other).map(String::as_str)
    }
}

/// A line of the record: the entry, when, and the hash of the line before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Line {
    pub(crate) prev: Option<String>,
    pub(crate) at: String,
    #[serde(flatten)]
    pub(crate) entry: Entry,
}

/// What a log's thread hands in.
#[derive(Debug, Clone)]
pub(super) enum Event {
    Entry(Entry),
    /// An entry that is written down in the file `note` too, until it is in
    /// the record: the note is told so then, and who finds one hands the
    /// entry in again. If the note is gone, another copy of the app was
    /// first. Without one, the entry could not be written down.
    Noted {
        entry: Entry,
        note: Option<NoteFile>,
        /// It says that a run was deleted whose lines are in the record of
        /// another log folder, as the run says. That record may have been moved
        /// or copied here: it is only written if this one tells of the run.
        if_known: bool,
        /// The log folder is not the one of now: a record that is not there
        /// is not begun, and nothing waits for it. The note stays.
        elsewhere: bool,
    },
    /// A log that ended after a failed write: hashed as it is on the disk,
    /// on the record's own thread, and through the handle it was written
    /// with ([`read_back`]), so nothing is written to it any more. `file` is
    /// the name it was started with, `identity` which file it was then.
    ReadBack {
        file: String,
        id: String,
        open: Arc<File>,
        identity: Option<Identity>,
    },
}

impl Event {
    fn is_elsewhere(&self) -> bool {
        matches!(
            self,
            Self::Noted {
                elsewhere: true,
                ..
            }
        )
    }

    fn note(&self) -> Option<&NoteFile> {
        match self {
            Self::Noted { note, .. } => note.as_ref(),
            _ => None,
        }
    }

    /// The note of one that is tried for the last time, for a log folder that
    /// is not the one of now.
    fn last_elsewhere(&self) -> Option<&NoteFile> {
        self.note()
            .filter(|note| note.last_try && self.is_elsewhere())
    }
}

/// Which file of the disk one is, whatever its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    volume: u64,
    /// The file's number there. A later file can get it once this one is
    /// deleted, so when it was made counts too.
    number: u64,
    made: SystemTime,
}

impl Identity {
    /// `None` where the system does not say all of it.
    pub(super) fn of(file: &File) -> Option<Self> {
        let made = file.metadata().ok()?.created().ok()?;
        let (volume, number) = number_of(file).ok()?;
        // Some shares have no numbers.
        (number != 0).then_some(Self {
            volume,
            number,
            made,
        })
    }
}

/// The volume of `file`, and its number there.
#[cfg(unix)]
fn number_of(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn number_of(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: the structure is plain data, filled in by the call; the handle
    // is open for as long as `file` lives.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let number = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((u64::from(info.dwVolumeSerialNumber), number))
}

#[cfg(not(any(unix, windows)))]
fn number_of(_: &File) -> io::Result<(u64, u64)> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Bytes as lower-case hex: digests, mostly.
pub(crate) fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The name `name` of a file or folder, as text: what is no text in it (a
/// file system can hold any bytes) as `\xNN`, so that two that differ only in
/// that do not become one.
pub(super) fn name_of(name: &OsStr) -> String {
    if let Some(name) = name.to_str() {
        return name.to_owned();
    }
    let mut text = String::new();
    for part in name.as_encoded_bytes().utf8_chunks() {
        text.push_str(part.valid());
        for byte in part.invalid() {
            text.push_str(&format!("\\x{byte:02x}"));
        }
    }
    text
}

/// `path` as the record names it: below `root`, its parts joined with `/`.
/// `None` for one that is not below `root`.
pub(super) fn record_name(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<String>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|part| match part {
            Component::Normal(part) => Some(name_of(part)),
            _ => None,
        })
        .collect();
    parts
        .filter(|parts| !parts.is_empty())
        .map(|parts| parts.join("/"))
}

/// A whole line of a record, without its line end.
pub(super) enum RecordLine {
    Line(Vec<u8>),
    /// One far longer than any the app writes, so someone put it there: not
    /// held in memory.
    TooLong {
        length: u64,
        hash: String,
    },
}

/// The next whole line of a record; `None` at the end, or at a line that has
/// no end yet.
pub(super) fn next_line(record: &mut impl BufRead) -> io::Result<Option<RecordLine>> {
    let mut line = Vec::new();
    record
        .by_ref()
        .take(LONGEST_LINE)
        .read_until(b'\n', &mut line)?;
    if line.pop_if(|byte| *byte == b'\n').is_some() {
        return Ok(Some(RecordLine::Line(line)));
    }
    if (line.len() as u64) < LONGEST_LINE {
        return Ok(None);
    }
    let mut length = line.len() as u64;
    let mut hash = Sha256::new_with_prefix(&line);
    loop {
        let bytes = record.fill_buf()?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let end = bytes.iter().position(|byte| *byte == b'\n');
        let rest = end.unwrap_or(bytes.len());
        hash.update(&bytes[..rest]);
        length += rest as u64;
        record.consume(rest + usize::from(end.is_some()));
        if end.is_some() {
            let hash = hex(hash.finalize());
            return Ok(Some(RecordLine::TooLong { length, hash }));
        }
    }
}

/// The whole lines of the record's file `name` in `folder`, from the place
/// `from` on, and where they end. Those written meanwhile are not there: the
/// app may be removing a line that a crash cut short right now, and the start
/// of that and the end of the next, read one after the other, would be a line
/// that never was.
pub(super) fn whole_lines(
    folder: &Path,
    name: &str,
    from: u64,
) -> io::Result<(BufReader<io::Take<File>>, u64)> {
    let mut file = open_no_link(&folder.join(name), Access::Read)?;
    let mut end = file.metadata()?.len();
    let mut bytes = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(64 << 10);
        file.seek(SeekFrom::Start(start))?;
        bytes.clear();
        (&mut file).take(end - start).read_to_end(&mut bytes)?;
        if let Some(last) = bytes.iter().rposition(|byte| *byte == b'\n') {
            end = start + last as u64 + 1;
            break;
        }
        end = start;
    }
    file.seek(SeekFrom::Start(from))?;
    Ok((BufReader::new(file.take(end.saturating_sub(from))), end))
}

/// `folder`, below `root`, with its parts spelled as the disk has them: where
/// the system ignores the case of letters, a folder keeps the spelling it was
/// made with, however its host is typed later. One that is not there, or that
/// a link leads to, stays as it is.
pub(super) fn on_disk(root: &Path, folder: &Path) -> PathBuf {
    let spelled = || {
        let below = folder.strip_prefix(root).ok()?;
        let there = fs::canonicalize(folder).ok()?;
        let there = there.strip_prefix(fs::canonicalize(root).ok()?).ok()?;
        let same = fold(&there.to_string_lossy()) == fold(&below.to_string_lossy());
        same.then(|| root.join(there))
    };
    spelled().unwrap_or_else(|| folder.to_path_buf())
}

/// Whether the system ignores the case of letters in the names below the log
/// folder `root`: the record's folder, the only one of its name, is found by
/// another spelling too.
pub(super) fn ignores_case(root: &Path) -> bool {
    let is_there = |name: &str| fs::symlink_metadata(root.join(name)).is_ok();
    let named = fs::read_dir(root).into_iter().flatten().flatten();
    let own = fold(RECORD_FOLDER);
    let named = named.filter(|entry| fold(&entry.file_name().to_string_lossy()) == own);
    is_there(RECORD_FOLDER) && is_there(&RECORD_FOLDER.to_uppercase()) && named.count() == 1
}

/// The size and SHA-256 of the file at `path`.
pub(super) fn hash_file(path: &Path) -> io::Result<(u64, String)> {
    hash_of(&File::open(path)?)
}

/// The size and SHA-256 of `file`, from its start.
fn hash_of(mut file: &File) -> io::Result<(u64, String)> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let size = io::copy(&mut file, &mut HashWriter(&mut hash))?;
    Ok((size, hex(hash.finalize())))
}

/// The size and SHA-256 of the log `open`, which was started as `file` below
/// `root`. The handle is dead for good once a share was away for longer than
/// its server waits: then the file of that name is read, if it is the very
/// same one. Another log can have the name by now.
fn read_back(
    root: &Path,
    file: &str,
    open: &File,
    identity: Option<Identity>,
) -> io::Result<(u64, String)> {
    hash_of(open).or_else(|error| {
        let parts: Vec<&str> = file.split('/').collect();
        let (name, folders) = parts.split_last().ok_or(io::ErrorKind::InvalidInput)?;
        let named = Held::open(root, folders, false)?.file(name, Access::Read)?;
        if identity.is_none() || Identity::of(&named) != identity {
            return Err(error);
        }
        hash_of(&named)
    })
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// An event, and when it happened.
type Dated = (chrono::DateTime<chrono::Local>, Event);

/// The recorders of this process, one per log folder.
static RECORDERS: Mutex<BTreeMap<PathBuf, Arc<Recorder>>> = Mutex::new(BTreeMap::new());

/// What waits to be recorded for one log folder.
struct Recorder {
    root: PathBuf,
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    events: VecDeque<Dated>,
    /// Entries that did not fit.
    lost: usize,
    /// How much was handed in for this log folder and is in the record.
    recorded: Recorded,
    /// The thread is there; it ends when nothing waits.
    running: bool,
    /// The day's activity was told that the record cannot be written.
    told: bool,
    /// Why the last try to write failed; `None` once one did not.
    problem: Option<String>,
    /// How many tries failed.
    failures: u64,
    /// Someone waits ([`record_now`]): it is tried again without a pause.
    hurry: bool,
    to: Outside,
}

/// A count of what was handed in, but for what a note holds for another log
/// folder.
#[derive(Debug, Clone, Copy, Default)]
struct Recorded {
    events: u64,
    /// The entries that did not fit, once the record says so.
    lost: u64,
}

impl Waiting {
    /// What [`Self::recorded`] is once all that waits now is in the record.
    fn all_of_now(&self) -> Recorded {
        let ours = |(_, event): &&Dated| !event.is_elsewhere();
        Recorded {
            events: self.recorded.events + self.events.iter().filter(ours).count() as u64,
            lost: self.recorded.lost + self.lost as u64,
        }
    }

    fn has_recorded(&self, until: Recorded) -> bool {
        self.recorded.events >= until.events && self.recorded.lost >= until.lost
    }

    /// Takes away what is in the record.
    fn take(&mut self, done: &Done) {
        let taken = self.events.drain(..done.events);
        let ours = taken.filter(|(_, event)| !event.is_elsewhere()).count();
        self.recorded.events += ours as u64;
        self.lost -= done.lost;
        self.recorded.lost += done.lost as u64;
    }
}

/// Who hears of the record: the day's activity when it cannot be written,
/// and the copies, sent by the app `app`, of what is.
#[derive(Debug, Clone, Default)]
pub(super) struct Outside {
    pub(super) activity: Option<ActivityLog>,
    pub(super) copies: LogCopies,
    pub(super) app: String,
}

/// Queues `events`, each with when it happened, for the record of the log
/// folder `root`; never waits for the disk. The activity in `to` is told,
/// once, if they cannot be written, and the copies there of what was.
pub(super) fn record(root: &Path, events: Vec<Dated>, to: Outside) {
    if events.is_empty() {
        return;
    }
    let recorder = recorder(root);
    let mut waiting = recorder.lock();
    waiting.to = to;
    let mut lost = false;
    for (at, event) in events {
        let note = event.note().map(|note| &note.file);
        let is_same = |other: &Event| other.note().map(|note| &note.file) == note;
        if note.is_some() && waiting.events.iter().any(|(_, other)| is_same(other)) {
            continue;
        }
        if waiting.events.len() >= WAITING_LIMIT {
            // What a note holds is not lost.
            if note.is_none() {
                waiting.lost += 1;
                lost = true;
            }
        } else {
            waiting.events.push_back((at, event));
        }
    }
    if lost {
        // Told here too: the thread may be in a write that never returns.
        tell(
            root,
            &mut waiting,
            "too many entries wait for the log folder to answer",
        );
    }
    if !waiting.running {
        waiting.running = true;
        let theirs = recorder.clone();
        let started = thread::Builder::new()
            .name("log record".into())
            .spawn(move || theirs.run());
        if let Err(error) = started {
            waiting.running = false;
            tell(root, &mut waiting, &error.to_string());
        }
    }
}

/// Waits at most `limit` until everything handed in for the log folder
/// `root` is in its record; whether it is.
pub fn wait_until_recorded(root: &Path, limit: Duration) -> bool {
    recorder(root).wait(Instant::now() + limit, |_| true)
}

/// Waits at most `limit` until everything handed in so far for the log folder
/// `root` is in its record, whatever is handed in meanwhile. If it is not there
/// now, it is tried at once, and the error is why that try failed.
pub(super) fn record_now(root: &Path, limit: Duration) -> Result<(), String> {
    recorder(root).write_now(Instant::now() + limit)
}

/// Whether the record of the log folder `root` could be written to now: its
/// folder can be made, and the file every writer locks be opened to be written.
pub(super) fn try_out(root: &Path) -> io::Result<()> {
    let folder = root.join(RECORD_FOLDER);
    make_folders_in(root, &folder)?;
    open_no_link(&folder.join(LOCK_FILE), Access::Create).map(drop)
}

/// [`wait_until_recorded`] for every log folder of this process, but for what
/// a note holds for one that logs do not go to any more.
pub(super) fn wait_until_all_recorded(deadline: Instant) -> bool {
    let all: Vec<_> = RECORDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .cloned()
        .collect();
    let mut done = true;
    for recorder in all {
        done &= recorder.wait(deadline, |event| !event.is_elsewhere());
    }
    done
}

fn recorder(root: &Path) -> Arc<Recorder> {
    RECORDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(root.to_path_buf())
        .or_insert_with(|| {
            Arc::new(Recorder {
                root: root.to_path_buf(),
                waiting: Mutex::default(),
                changed: Condvar::new(),
            })
        })
        .clone()
}

/// Lists in the day's activity that the record cannot be written, once
/// until it can again.
fn tell(root: &Path, waiting: &mut Waiting, reason: &str) {
    if std::mem::replace(&mut waiting.told, true) {
        return;
    }
    let Some(activity) = waiting.to.activity.clone() else {
        return;
    };
    let (folder, reason) = (root.join(RECORD_FOLDER), reason.to_owned());
    // The list may be on a slow disk too.
    thread::spawn(move || {
        if let Err(error) = activity.logs_not_recorded(&folder, &reason) {
            eprintln!("the day's activity could not be written: {error}");
        }
    });
}

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until none of the events that `count` waits any more, or for as
    /// long as `deadline` says; whether so.
    fn wait(&self, deadline: Instant, count: impl Fn(&Event) -> bool) -> bool {
        let mut waiting = self.lock();
        while waiting.lost > 0 || waiting.events.iter().any(|(_, event)| count(event)) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            waiting = self
                .changed
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Waits until nothing of what waits now does any more, for as long as
    /// `deadline` says; the error is why the first try to write from now on
    /// failed.
    fn write_now(&self, deadline: Instant) -> Result<(), String> {
        let mut waiting = self.lock();
        // The try that is under way may have begun before what is waited for
        // was handed in; its failure tells of the folder all the same.
        let failures = waiting.failures;
        let all = waiting.all_of_now();
        while !waiting.has_recorded(all) {
            if waiting.failures > failures {
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(match &waiting.problem {
                    Some(problem) => problem.clone(),
                    None => "the folder does not answer".into(),
                });
            }
            waiting.hurry = true;
            self.changed.notify_all();
            waiting = self
                .changed
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if waiting.has_recorded(all) {
            return Ok(());
        }
        Err(waiting.problem.clone().unwrap_or_default())
    }

    /// Waits for `pause` before the next try, or until someone cannot wait.
    fn pause(&self, pause: Duration) {
        let until = Instant::now() + pause;
        let mut waiting = self.lock();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || std::mem::take(&mut waiting.hurry) {
                return;
            }
            waiting = self
                .changed
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Lets go of what waits for a log folder of before if its record is not
    /// there: the notes hold it. Whether so, if any of `events` is such a one.
    /// This looks at the disk, so only the record's own thread does it.
    fn leave_elsewhere(&self, events: &[Dated], unsure: &mut Option<Unsure>) -> bool {
        if !events.iter().any(|(_, event)| event.is_elsewhere()) {
            return false;
        }
        let only = {
            let waiting = self.lock();
            waiting.lost == 0 && waiting.events.iter().all(|(_, e)| e.is_elsewhere())
        };
        // The lines of a failed write are counted by their place among the
        // events.
        let can = only || unsure.is_none();
        if !can || self.root.join(RECORD_FOLDER).is_dir() {
            return false;
        }
        self.give_up_last();
        let mut waiting = self.lock();
        waiting.events.retain(|(_, event)| !event.is_elsewhere());
        *unsure = None;
        drop(waiting);
        self.changed.notify_all();
        true
    }

    /// Lets go of what was tried for the last time for a log folder of before,
    /// with its notes: they would wait for good. Not while the lines of a
    /// failed write are unsure: those are counted by their place among the
    /// events.
    fn give_up_last(&self) {
        let last: Vec<NoteFile> = {
            let waiting = self.lock();
            let events = waiting.events.iter();
            let last = events.filter_map(|(_, event)| event.last_elsewhere());
            last.cloned().collect()
        };
        if last.is_empty() {
            return;
        }
        // It is as good as told. Not under the lock: the notes are files.
        for note in &last {
            note.recorded(&self.root);
        }
        let gone = |event: &Event| {
            let note = event.last_elsewhere();
            note.is_some_and(|note| last.iter().any(|last| last.file == note.file))
        };
        self.lock().events.retain(|(_, event)| !gone(event));
        self.changed.notify_all();
    }

    fn run(&self) {
        let mut pause = Duration::from_secs(1);
        let mut unsure = None;
        loop {
            let (events, lost) = {
                let mut waiting = self.lock();
                if waiting.events.is_empty() && waiting.lost == 0 {
                    waiting.running = false;
                    return;
                }
                let events: Vec<_> = waiting.events.iter().take(BATCH).cloned().collect();
                (events, waiting.lost)
            };
            if self.leave_elsewhere(&events, &mut unsure) {
                continue;
            }
            let mut progress = Progress::default();
            let appended = self.append(&events, lost, &mut unsure, &mut progress);
            if !progress.written.is_empty() {
                let to = self.lock().to.clone();
                // Before anyone waiting for the record goes on.
                let of_now = lost > 0 || events.iter().any(|(_, event)| !event.is_elsewhere());
                to.copies
                    .recorded(&self.root, &to.app, &progress.written, of_now);
            }
            let done = events.iter().take(progress.done.events).enumerate();
            for (n, (_, event)) in done {
                if let Some(note) = event.note() {
                    if note.last_try || !progress.unknown.contains(&n) {
                        note.recorded(&self.root);
                    }
                }
            }
            {
                // What is in the record is never written again, whatever
                // happened after it.
                self.lock().take(&progress.done);
            }
            match appended {
                Ok(()) => {
                    let mut waiting = self.lock();
                    waiting.told = false;
                    waiting.problem = None;
                    waiting.hurry = false;
                    drop(waiting);
                    self.changed.notify_all();
                    pause = Duration::from_secs(1);
                }
                Err(error) => {
                    {
                        let mut waiting = self.lock();
                        tell(&self.root, &mut waiting, &error.to_string());
                        waiting.problem = Some(error.to_string());
                        waiting.failures += 1;
                        waiting.hurry = false;
                    }
                    // Another copy of the app is no reason to give up.
                    if unsure.is_none() && error.kind() != io::ErrorKind::WouldBlock {
                        self.give_up_last();
                    }
                    self.changed.notify_all();
                    self.pause(pause);
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
            }
        }
    }

    /// Writes `events` (and that `lost` others did not fit) at the end of
    /// the record, under its lock. `progress` gets how many of them are
    /// there now, on an error too. `unsure` holds, from one try to the next,
    /// the lines of a write that failed and may be there all the same.
    fn append(
        &self,
        events: &[Dated],
        lost: usize,
        unsure: &mut Option<Unsure>,
        progress: &mut Progress,
    ) -> io::Result<()> {
        let mut entries: Vec<(chrono::DateTime<chrono::Local>, Entry, Done)> = Vec::new();
        let mut known = KnownRuns::default();
        // Before the lock: hashing a file takes a while.
        for (n, (at, event)) in events.iter().enumerate() {
            let when_in = Done {
                events: n + 1,
                lost: 0,
            };
            match event {
                Event::Entry(entry) => entries.push((*at, entry.clone(), when_in)),
                Event::Noted {
                    entry,
                    note,
                    if_known,
                    ..
                } => {
                    let is_there = |note: &NoteFile| fs::symlink_metadata(&note.file).is_ok();
                    if !note.as_ref().is_none_or(is_there) {
                        continue;
                    }
                    let tells = !if_known || {
                        let tells = known.tells_of(&self.root, entry);
                        if tells.is_none() {
                            progress.unknown.insert(n);
                        }
                        tells == Some(true)
                    };
                    if tells {
                        entries.push((*at, entry.clone(), when_in));
                    }
                }
                // One that cannot be read stays "started": it cannot be
                // vouched for.
                Event::ReadBack {
                    file,
                    id,
                    open,
                    identity,
                } => {
                    if let Ok((size, sha256)) = read_back(&self.root, file, open, *identity) {
                        entries.push((
                            *at,
                            Entry::Finished {
                                file: file.clone(),
                                id: id.clone(),
                                size,
                                sha256,
                                read_back: true,
                            },
                            when_in,
                        ));
                    }
                }
            }
        }
        let all = Done {
            events: events.len(),
            lost,
        };
        if lost > 0 {
            entries.push((chrono::Local::now(), Entry::Lost { entries: lost }, all));
        }
        if entries.is_empty() && unsure.is_none() {
            progress.done = all;
            return Ok(());
        }
        let folder = self.root.join(RECORD_FOLDER);
        make_folders_in(&self.root, &folder)?;
        let _lock = lock(&folder)?;
        if let Some(tried) = unsure {
            let there = tried.there(&folder)?;
            let mut lines = std::mem::take(&mut tried.lines);
            lines.truncate(there);
            let record = std::mem::take(&mut tried.record);
            let unknown = std::mem::take(&mut tried.unknown);
            *unsure = None;
            if there > 0 {
                // What is there was made without these, whatever can be said
                // of them by now.
                progress.unknown = unknown;
                // The rest with the next batch.
                progress.add(&record, lines);
                return Ok(());
            }
        }
        let started: BTreeSet<String> = entries
            .iter()
            .filter_map(|(_, entry, _)| match entry {
                Entry::Started { file, .. } => Some(file.clone()),
                _ => None,
            })
            .collect();
        let earlier = || {
            let (at, mut there) = look(&self.root);
            // The logs that begin the record are no older ones. But if there
            // are others, one may have the name of one of these by now: they
            // are named too, last, and the lines that follow say which is
            // which.
            there.sort_by_key(|name| started.contains(name));
            if there.first().is_some_and(|name| started.contains(name)) {
                there.clear();
            }
            (at, there)
        };
        let mut record = OpenRecord::newest(&folder, &earlier)?;
        for (at, entry, when_in) in entries {
            let day = at.format("%Y-%m-%d").to_string();
            let start_new = match &record {
                None => true,
                Some(open) => open.day() < day.as_str(),
            };
            if start_new {
                let before = match record.take() {
                    Some(mut open) => {
                        open.write(progress, unsure)?;
                        Some((open.name.clone(), open.last.clone()))
                    }
                    None => None,
                };
                record = Some(OpenRecord::begin(&folder, &day, at, before, &earlier)?);
            }
            let open = record.as_mut().expect("a file is open");
            open.push(at, entry, when_in);
        }
        if let Some(mut open) = record {
            open.write(progress, unsure)?;
        }
        progress.done = all;
        Ok(())
    }
}

/// The job runs a record tells of, by the files of it that were looked at.
#[derive(Default)]
struct KnownRuns {
    files: Option<Vec<String>>,
    /// `None` of a file that cannot be read.
    ids: BTreeMap<String, Option<BTreeSet<String>>>,
}

impl KnownRuns {
    /// Whether the record of the log folder `root` tells of the run that
    /// `entry` says was deleted. `None` if that cannot be said: there is no
    /// record, as in a place where a share is not there now, or a file of it
    /// cannot be read; that must not keep other lines from being written. Only
    /// the files of the day the run began, which its name says, and of the next
    /// one are read: it can have begun at midnight.
    fn tells_of(&mut self, root: &Path, entry: &Entry) -> Option<bool> {
        let Entry::RunDeleted { id, run, .. } = entry else {
            return Some(true);
        };
        let (Some(id), Some((_, run))) = (id, run.split_once('/')) else {
            return Some(false);
        };
        let folder = root.join(RECORD_FOLDER);
        let files = self
            .files
            .get_or_insert_with(|| record_files(&folder).unwrap_or_default());
        if files.is_empty() {
            return None;
        }
        let day = run.get(..10).unwrap_or_default();
        let files = files.iter();
        let files = files.filter(|name| day_of_record(name).is_some_and(|of| of >= day));
        let mut all_read = true;
        for name in files.take(2) {
            let ids = self.ids.entry(name.clone());
            match ids.or_insert_with(|| runs_in(&folder.join(name)).ok()) {
                Some(ids) if ids.contains(id) => return Some(true),
                Some(_) => {}
                None => all_read = false,
            }
        }
        all_read.then_some(false)
    }
}

/// The ids of the job runs that the file `file` of a record tells of.
fn runs_in(file: &Path) -> io::Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    let mut lines = BufReader::new(open_no_link(file, Access::Read)?);
    while let Some(line) = next_line(&mut lines)? {
        // One that is too long or cannot be read says nothing of a run.
        let RecordLine::Line(line) = line else {
            continue;
        };
        if let Ok(line) = serde_json::from_slice::<Line>(&line) {
            match line.entry {
                Entry::JobStarted { id, .. }
                | Entry::JobNotRun { id, .. }
                | Entry::JobHost { id, .. }
                | Entry::JobEnded { id, .. } => {
                    ids.insert(id);
                }
                _ => {}
            }
        }
    }
    Ok(ids)
}

/// How much of a batch is in the record: its first `events`, and that so
/// many entries were `lost`.
#[derive(Debug, Clone, Copy, Default)]
struct Done {
    events: usize,
    lost: usize,
}

/// What of a batch is in the record now.
#[derive(Default)]
struct Progress {
    done: Done,
    /// The places of the events of which it cannot be said now whether they are
    /// to be in the record: their notes hold them for another time.
    unknown: BTreeSet<usize>,
    /// The lines, for the copies.
    written: Vec<Written>,
}

impl Progress {
    /// The lines `lines` are in `record`.
    fn add(&mut self, record: &str, lines: Vec<Added>) {
        for line in lines {
            // The line a day begins with is of no batch.
            self.done.events = self.done.events.max(line.done.events);
            self.done.lost = self.done.lost.max(line.done.lost);
            self.written.push(Written {
                record: record.to_owned(),
                hash: line.hash,
                text: line.text,
            });
        }
    }
}

/// A line added to the record, and how much of the batch is done with it.
struct Added {
    text: String,
    hash: String,
    done: Done,
}

/// Lines whose writing failed. They may be in the record: a share that goes
/// away can take them, and then neither confirm them nor take them back.
struct Unsure {
    /// The record's file.
    record: String,
    /// Where in it they were to go.
    at: u64,
    lines: Vec<Added>,
    /// [`Progress::unknown`] as the lines were made.
    unknown: BTreeSet<usize>,
}

impl Unsure {
    /// How many of the lines, from the first on, are in the record in
    /// `folder`.
    fn there(&self, folder: &Path) -> io::Result<usize> {
        let mut file = match open_no_link(&folder.join(&self.record), Access::Read) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        file.seek(SeekFrom::Start(self.at))?;
        let mut file = BufReader::new(file);
        let mut there = 0;
        for line in &self.lines {
            let mut bytes = vec![0; line.text.len() + 1];
            match file.read_exact(&mut bytes) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(error) => return Err(error),
            }
            if bytes.strip_suffix(b"\n") != Some(line.text.as_bytes()) {
                break;
            }
            there += 1;
        }
        Ok(there)
    }
}

/// The lock on the record, held while it lives.
pub(super) struct RecordLock(File);

impl Drop for RecordLock {
    fn drop(&mut self) {
        // Closing the file lets go too; Windows may take a moment for that.
        let _ = self.0.unlock();
    }
}

/// Takes the lock on the record in `folder`; [`io::ErrorKind::WouldBlock`]
/// if another holds it for long.
pub(super) fn lock(folder: &Path) -> io::Result<RecordLock> {
    let file = open_no_link(&folder.join(LOCK_FILE), Access::Create)?;
    let deadline = Instant::now() + LOCK_LIMIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(RecordLock(file)),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another copy of the app holds the lock of the record",
                ))
            }
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// What a file is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    /// Read and write.
    Write,
    /// Read and write, made if it is not there.
    Create,
}

/// Opens `path`, never through a link, nor in a folder that is one: the log
/// folder may be one others can write, and a link planted there must not have
/// the app write into, or copy, another file of the user's.
pub(super) fn open_no_link(path: &Path, access: Access) -> io::Result<File> {
    let text = |name: Option<&OsStr>| name.and_then(OsStr::to_str).map(str::to_owned);
    let (Some(folder), Some(name)) = (path.parent(), text(path.file_name())) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let held = match (folder.parent(), text(folder.file_name())) {
        (Some(above), Some(own)) => Held::open(above, &[&own], false)?,
        _ => Held::open(folder, &[], false)?,
    };
    held.file(&name, access)
}

/// The day a file of the record is for, from its name; `None` for any other
/// file.
pub(super) fn day_of_record(name: &str) -> Option<&str> {
    let day = name.strip_suffix(".jsonl")?;
    (day.len() == 10 && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()).then_some(day)
}

/// The record's files in `folder`, oldest first.
pub(super) fn record_files(folder: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Ok(name) = entry?.file_name().into_string() {
            if day_of_record(&name).is_some() {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}

/// The logs below `root`, and when they were there by those names. The app
/// may be moving some right now: nothing did while this looked, unless they
/// never stand still.
fn look(root: &Path) -> (chrono::DateTime<chrono::Local>, Vec<String>) {
    // The record's times are in milliseconds: none that happens before or
    // after has the one between.
    let moment = || thread::sleep(Duration::from_millis(2));
    let mut before = super::check::names(root);
    let mut tries = 0;
    loop {
        moment();
        let at = chrono::Local::now();
        moment();
        let there = super::check::names(root);
        tries += 1;
        if there == before || tries == LOOKS {
            return (at, there);
        }
        before = there;
    }
}

/// What [`look`] gives.
type Earlier<'a> = &'a dyn Fn() -> (chrono::DateTime<chrono::Local>, Vec<String>);

/// A day's file, open to be added to.
struct OpenRecord {
    name: String,
    file: File,
    /// Where its whole lines end, on the disk.
    end: u64,
    /// The hash of its last line, those in `lines` included.
    last: Option<String>,
    /// The lines to write.
    lines: Vec<Added>,
}

/// A line that is in the record now.
#[derive(Debug, Clone)]
pub(super) struct Written {
    /// The record's file.
    pub(super) record: String,
    pub(super) hash: String,
    pub(super) text: String,
}

impl OpenRecord {
    fn day(&self) -> &str {
        day_of_record(&self.name).unwrap_or_default()
    }

    /// The newest file of the record in `folder`, what a crash left at its
    /// end removed; `None` if there is none.
    fn newest(folder: &Path, earlier: Earlier) -> io::Result<Option<Self>> {
        let mut names = record_files(folder)?;
        let Some(name) = names.pop() else {
            return Ok(None);
        };
        let now = chrono::Local::now();
        let mut open = Self::open(folder, &name, Access::Write)?;
        let mut cut = open.cut()?;
        if open.last.is_none() {
            // Not even its first line is whole: begun again, after the file
            // before it.
            let before = match names.pop() {
                Some(name) => {
                    let mut before = Self::open(folder, &name, Access::Write)?;
                    cut = before.cut()?.or(cut);
                    Some((name, before.last))
                }
                None => None,
            };
            open.push_begin(now, before, earlier);
        } else if names.is_empty() {
            open.push_rest_of_beginning(folder, earlier)?;
        }
        if let Some((record, bytes)) = cut {
            open.push(now, Entry::Repaired { record, bytes }, Done::default());
        }
        Ok(Some(open))
    }

    /// A new file for `day`, after the file and last line in `before`.
    fn begin(
        folder: &Path,
        day: &str,
        at: chrono::DateTime<chrono::Local>,
        before: Option<(String, Option<String>)>,
        earlier: Earlier,
    ) -> io::Result<Self> {
        let mut open = Self::open(folder, &format!("{day}.jsonl"), Access::Create)?;
        open.push_begin(at, before, earlier);
        Ok(open)
    }

    /// The first line of the file, and, if there is no day `before`, the
    /// logs that are there already.
    fn push_begin(
        &mut self,
        at: chrono::DateTime<chrono::Local>,
        before: Option<(String, Option<String>)>,
        earlier: Earlier,
    ) {
        // Not of the batch: what was done before it is known by then.
        if let Some((name, last)) = before {
            self.last = last;
            self.push(at, Entry::Begin { after: Some(name) }, Done::default());
            return;
        }
        self.last = None;
        let (at, there) = earlier();
        self.push(at, Entry::Begin { after: None }, Done::default());
        self.push_earlier(at, &there);
    }

    fn push_earlier(&mut self, at: chrono::DateTime<chrono::Local>, files: &[String]) {
        for files in files.chunks(EARLIER_A_LINE) {
            let files = files.to_vec();
            self.push(at, Entry::Earlier { files }, Done::default());
        }
    }

    /// Goes on with the first lines of a record's first file, if a crash left
    /// only (some of) those: the logs that are there and not named yet.
    fn push_rest_of_beginning(&mut self, folder: &Path, earlier: Earlier) -> io::Result<()> {
        let (mut lines, _) = whole_lines(folder, &self.name, 0)?;
        let mut named = BTreeSet::new();
        while let Some(line) = next_line(&mut lines)? {
            let entry = match line {
                RecordLine::Line(line) => serde_json::from_slice::<Line>(&line).ok(),
                RecordLine::TooLong { .. } => None,
            };
            match entry.map(|line| line.entry) {
                Some(Entry::Begin { .. }) => {}
                Some(Entry::Earlier { files }) => named.extend(files),
                _ => return Ok(()),
            }
        }
        let (at, mut files) = earlier();
        files.retain(|file| !named.contains(file));
        self.push_earlier(at, &files);
        Ok(())
    }

    /// Opens the file and reads it through, for its last line's hash. The
    /// lines are hashed as they are, never read for their meaning: a line
    /// someone spoiled stays, for the check to find.
    fn open(folder: &Path, name: &str, access: Access) -> io::Result<Self> {
        let file = open_no_link(&folder.join(name), access)?;
        let mut reader = BufReader::new(&file);
        let (mut end, mut at) = (0u64, 0u64);
        let mut last = None;
        let mut hash = Sha256::new();
        loop {
            let bytes = reader.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            let (used, ended) = match bytes.iter().position(|byte| *byte == b'\n') {
                Some(line_end) => {
                    hash.update(&bytes[..line_end]);
                    (line_end + 1, true)
                }
                None => {
                    hash.update(bytes);
                    (bytes.len(), false)
                }
            };
            reader.consume(used);
            at += used as u64;
            if ended {
                last = Some(hex(std::mem::take(&mut hash).finalize()));
                end = at;
            }
        }
        Ok(Self {
            name: name.to_owned(),
            file,
            end,
            last,
            lines: Vec::new(),
        })
    }

    /// Removes the line at the end that has no line end; its file and size.
    fn cut(&mut self) -> io::Result<Option<(String, u64)>> {
        let size = self.file.metadata()?.len();
        if size <= self.end {
            return Ok(None);
        }
        self.file.set_len(self.end)?;
        Ok(Some((self.name.clone(), size - self.end)))
    }

    fn push(&mut self, at: chrono::DateTime<chrono::Local>, entry: Entry, done: Done) {
        let line = Line {
            prev: self.last.take(),
            at: at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            entry,
        };
        let text = serde_json::to_string(&line).expect("a line is plain data");
        let hash = hex(Sha256::digest(text.as_bytes()));
        self.last = Some(hash.clone());
        self.lines.push(Added { text, hash, done });
    }

    /// Writes the lines added since, all or (if the disk allows) none:
    /// they are in `progress` then, or else `unsure`.
    fn write(&mut self, progress: &mut Progress, unsure: &mut Option<Unsure>) -> io::Result<()> {
        let mut lines = std::mem::take(&mut self.lines);
        if lines.is_empty() {
            return Ok(());
        }
        let text: String = lines
            .iter()
            .flat_map(|line| [line.text.as_str(), "\n"])
            .collect();
        self.file.seek(SeekFrom::Start(self.end))?;
        let written = self
            .file
            .write_all(text.as_bytes())
            .and_then(|()| self.file.sync_data());
        if let Err(error) = written {
            let _ = self.file.set_len(self.end);
            // What is done already is not in the next batch.
            let done = progress.done.events;
            for line in &mut lines {
                line.done.events = line.done.events.saturating_sub(done);
            }
            let unknown = progress.unknown.iter();
            let unknown = unknown.filter_map(|n| n.checked_sub(done)).collect();
            *unsure = Some(Unsure {
                record: self.name.clone(),
                at: self.end,
                lines,
                unknown,
            });
            return Err(error);
        }
        self.end += text.len() as u64;
        progress.add(&self.name, lines);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{open_part, LogDetails, LogFolder};
    use super::*;

    /// A handle that nothing can be read through, as one is on a share that
    /// was away for long.
    fn dead(path: &Path) -> File {
        fs::OpenOptions::new().write(true).open(path).unwrap()
    }

    /// A line far longer than any the app writes is passed over, and the runs
    /// after it are found.
    #[test]
    fn a_line_too_long_hides_no_run() {
        let temp = tempfile::TempDir::new().unwrap();
        let file = temp.path().join("2026-01-01.jsonl");
        let started = |id: &str| {
            let line = Line {
                prev: None,
                at: "2026-01-01T00:00:00Z".into(),
                entry: Entry::JobEnded {
                    id: id.into(),
                    run: "run".into(),
                    done: 1,
                    failed: 0,
                    not_tried: 0,
                    cancelled: 0,
                    sent_file: None,
                    description: None,
                },
            };
            serde_json::to_string(&line).unwrap()
        };
        let long = "x".repeat(usize::try_from(LONGEST_LINE).unwrap() + 10);
        fs::write(
            &file,
            format!("{}\n{long}\n{}\n", started("a"), started("b")),
        )
        .unwrap();
        let ids = runs_in(&file).unwrap();
        assert_eq!(ids.into_iter().collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn a_log_whose_handle_is_dead_is_read_by_its_name() {
        let temp = tempfile::TempDir::new().unwrap();
        let log = LogFolder::new(temp.path()).quick_log("r1");
        let now = chrono::Local::now();
        let mut opened = open_part(&log, &LogDetails::default(), now, 1).unwrap();
        opened.text.write(b"what the device said\n").unwrap();
        // A write failed, and the share is back only now.
        opened.text.hash = None;
        opened.text.file = dead(&log.folder().join(&opened.name));
        opened.text.record_end(&log, now);
        assert!(wait_until_recorded(temp.path(), Duration::from_secs(30)));
        let check = super::super::check_logs(temp.path(), None).unwrap();
        assert!(check.passed, "{check:?}");
        assert_eq!((check.unchanged, check.unfinished.len()), (1, 0));
    }

    /// A share can take the lines of a write and fail it all the same. Of a
    /// deleted run that was left out of them, as nothing could be said of it
    /// then, the record was told nothing: its note must stay.
    #[test]
    fn what_a_failed_write_left_out_is_not_told_when_its_lines_are_there() {
        let temp = tempfile::TempDir::new().unwrap();
        let folder = temp.path().join(RECORD_FOLDER);
        crate::private::make_folders(&folder).unwrap();
        let by: By = crate::job::results::Operator::here("1.2.3").into();
        let action = |what: &str| {
            Event::Entry(Entry::Action {
                action: ActionKind::Steps,
                by: by.clone(),
                what: what.to_owned(),
                sessions: Vec::new(),
                digest: None,
            })
        };
        let deleted = Event::Noted {
            entry: Entry::RunDeleted {
                id: Some("one".into()),
                run: "lab/2026-01-01_000000".into(),
                by: by.clone(),
                why: WhyDeleted::User,
                after_days: None,
                description: None,
            },
            note: None,
            if_known: true,
            elsewhere: false,
        };
        let now = chrono::Local::now();
        let events = [
            (now, action("first")),
            (now, deleted),
            (now, action("last")),
        ];

        // Two of the three got into the lines of a batch, whose write says that
        // it failed.
        let earlier = || (now, Vec::new());
        let day = now.format("%Y-%m-%d").to_string();
        let mut open = OpenRecord::begin(&folder, &day, now, None, &earlier).unwrap();
        for n in [0, 2] {
            let Event::Entry(entry) = &events[n].1 else {
                unreachable!()
            };
            let when_in = Done {
                events: n + 1,
                lost: 0,
            };
            open.push(now, entry.clone(), when_in);
        }
        let texts: Vec<_> = open.lines.iter().map(|line| line.text.clone()).collect();
        let path = folder.join(&open.name);
        open.file = File::open(&path).unwrap();
        let mut progress = Progress::default();
        progress.unknown.insert(1);
        let mut unsure = None;
        assert!(open.write(&mut progress, &mut unsure).is_err());
        assert_eq!(progress.done.events, 0);
        fs::write(&path, texts.join("\n") + "\n").unwrap();

        let recorder = recorder(temp.path());
        let mut progress = Progress::default();
        recorder
            .append(&events, 0, &mut unsure, &mut progress)
            .unwrap();
        assert_eq!(progress.done.events, 3);
        assert_eq!(progress.unknown, BTreeSet::from([1]));
    }

    #[test]
    fn another_file_is_never_read_for_a_log_whose_handle_is_dead() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("r1.log");
        fs::write(&path, "one").unwrap();
        let open = dead(&path);
        let identity = Identity::of(&open);
        assert!(identity.is_some());
        let read = |identity| read_back(temp.path(), "r1.log", &open, identity);
        assert_eq!(read(identity).unwrap(), (3, hex(Sha256::digest("one"))));
        // Nobody knows which file it was.
        assert!(read(None).is_err());

        // It moved with its host, and another log has the name: one that even
        // holds the same.
        fs::rename(&path, temp.path().join("core-1.log")).unwrap();
        assert!(read(identity).is_err());
        fs::write(&path, "one").unwrap();
        assert!(read(identity).is_err());
    }
}
