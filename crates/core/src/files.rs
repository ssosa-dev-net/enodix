//! Files on a device: a logged-in connection without a terminal
//! ([`FileConnection`]) and SFTP on it ([`Sftp`]), which the Files tab and
//! file transfers stand on.
//!
//! A file connection logs in as a terminal session does and opens no shell.
//! Its questions (an untrusted host key, a login question) reach the caller
//! when it is opened attended ([`FileConnection::open`]) and are refused,
//! with a reason naming them, when it is not
//! ([`FileConnection::open_unattended`]). It carries one channel at a time.
//!
//! A device with no SFTP is reached over SCP ([`Scp`]), which only sends
//! and fetches one file, with a connection per transfer;
//! [`FileConnection::start_files`] falls back to it by itself.
//!
//! Transfers (whole files up and down, a waiting list per host, progress,
//! hashes, size checks, partial files, the stall rule) are the engine's,
//! [`Transfers`]; the Files tab and the file job only call it.
//!
//! The Files tab's local pane lists a folder of this computer
//! ([`list_local`]); what goes between the panes is the engine's.
//!
//! A text file on the device opens in the Files tab's editor and is written
//! back through the same engine ([`FileBrowsers::edit_open`],
//! [`FileBrowsers::edit_save`]).
//!
//! IOS and IOS-XE have no SFTP to list a folder with: the browser reads what
//! `dir` prints there ([`FileBrowsers::list_by_command`], [`DirAnswer`]).
//!
//! A file's permissions on the device are read and set over SFTP
//! ([`FileBrowsers::permissions`], [`FileBrowsers::set_permissions`]); the
//! browser's transfers keep the files' modification time
//! ([`FileBrowsers::set_keep_times`], [`TimeKept`]).
//!
//! After an upload, the platform's checksum command can be run on the
//! device and compared with the local file's hash ([`UploadCheck`],
//! [`Verification`]).
//!
//! SFTP's own failures are bare (`Failure: Failure`); [`FileError`] says
//! what happened in the app's words.

mod browser;
pub(crate) mod dir_listing;
mod failed_uploads;
mod free_space;
mod local;
pub(crate) mod local_room;
mod recorded;
mod scp;
mod sftp;
mod transfer;
mod verify;

/// What a fuzzer drives here ([`crate::fuzzing`]).
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed {
    pub(crate) use super::scp::fuzzed::scp;
    pub(crate) use super::sftp::fuzzed::sftp;
}

pub use crate::session::connection::{
    ConnectError, FileConnection, Lost, Opening, OpeningEvent, VAULT_LOCKED_LOGIN,
};
pub use browser::{
    follow, join_path, parent_folder, resolve_path, sweep_edit_scratch, Added, BrowseError,
    BrowseSettings, BrowserEvent, BrowserId, EditError, EditFormat, EditOpened, FileBrowsers,
    FileVersion, FolderFailure, FolderPlan, FolderRunId, FolderStarted, FolderSummary, HandOut,
    HandOutError, HandedOut, LineEnding, Listing, NotEnoughSpace, OfferedFile, Permissions, Piece,
    PlanId, SaveOptions, SaveOutcome, Side, Skipped, SyncDelete, SyncItem, SyncMode, SyncPlan,
    SyncReason, TextEncoding, TransferState, EDIT_MAX_BYTES, FOLDER_MAX_FILES, FOLDER_MAX_FOLDERS,
    PIECE_NAME_MAX, SCRATCH_KEPT, SHOWN_MAX, VAULT_LOCKED_WHILE_LOGGING_IN,
};
pub use dir_listing::{DirAnswer, DirEntry, DirListing};
pub use failed_uploads::Device;
pub use free_space::FOLDER_PLACEHOLDER;
pub(crate) use free_space::{free_space, FreeSpace, SpaceCheck};
pub use local::{
    list_local, local_roots, local_start, LocalEntry, LocalError, LocalListing, LOCAL_SHOWN_MAX,
};
pub use scp::{
    scp_path, Files, Protocol, RefusedPath, Scp, ScpError, UnsafePath, SCP_PATH_MAX, SCP_QUOTED,
};
pub use sftp::{
    EntryKind, FileError, NoSftp, RemoteEntry, RemoteReader, RemoteWriter, Sftp, Space, StartError,
    LIST_MAX_BATCHES, LIST_MAX_ENTRIES, LIST_MAX_NAME, LIST_MAX_NAME_BYTES,
};
pub(crate) use transfer::hash_file;
pub use transfer::{
    Connect, ConnectFailure, Connecting, Direction, Done, Hashes, Link, Outcome, Partial, Placed,
    Presence, ResumeError, ResumeKind, ResumeOffer, SizeCheck, Status, TimeKept, Transfer,
    TransferError, TransferId, TransferWatch, Transfers, CANCEL_REMOVE_WAIT, PARALLEL_DEFAULT,
    PARALLEL_MAX,
};
pub(crate) use verify::check;
pub use verify::{
    command_line, parse_checksum, Algorithm, ChecksumCommand, ChecksumMismatch, UploadCheck,
    Verification, DEFAULT_CHECK_LIMIT, PATH_PLACEHOLDER,
};
