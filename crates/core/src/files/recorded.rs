//! What a Files tab changes on a device, in the record of the log folder
//! (#616, [`ActionRecord`]): files sent to it, saved on it in the editor and
//! deleted, folders made, names and permissions changed, a folder's and a
//! synchronisation's one by one.
//!
//! The device is what the tab's connection reaches, so the engine finds it with
//! the [`Link`](super::Link) a transfer ran over: one that waited for another
//! connection is told with that one's address. A link of a job has none, as the
//! job's own lines tell of its files.
//!
//! The log folder is that of the workspace the tab was opened in
//! ([`ActionRecord::of_workspace`]), whichever is open as the change ends: a
//! long upload can end after another one was opened.
//!
//! What is not there: a download, which changes nothing, and what left the
//! device as it was (it refused, or nothing was sent). A change that may have
//! been made is there as failed. So is a file the device refused once its bytes
//! had begun to go, or over SCP, where nobody can say what is left of it.

use std::sync::atomic::Ordering;

use super::sftp::FileError;
use super::transfer::{Direction, Outcome, Partial, Transfer, Wrote};
use crate::logging::{ActionRecord, Device, Entry, FileChangeKind, JobResult};

/// A device, and where the changes made on it are recorded.
#[derive(Debug, Clone)]
pub(super) struct DeviceRecord {
    pub(super) record: ActionRecord,
    /// The identity of its host's workspace, if a workspace has it.
    pub(super) workspace: Option<String>,
    pub(super) address: String,
    pub(super) port: u16,
}

/// A change of a file or folder on a device.
#[derive(Debug)]
pub(super) struct Change<'a> {
    kind: FileChangeKind,
    path: &'a str,
    to: Option<&'a str>,
    mode: Option<u32>,
    size: Option<u64>,
    sha256: Option<&'a str>,
}

impl<'a> Change<'a> {
    pub(super) fn of(kind: FileChangeKind, path: &'a str) -> Self {
        Self {
            kind,
            path,
            to: None,
            mode: None,
            size: None,
            sha256: None,
        }
    }

    pub(super) fn renamed(path: &'a str, to: &'a str) -> Self {
        Self {
            to: Some(to),
            ..Self::of(FileChangeKind::Rename, path)
        }
    }

    pub(super) fn permissions(path: &'a str, mode: u32) -> Self {
        Self {
            mode: Some(mode),
            ..Self::of(FileChangeKind::Permissions, path)
        }
    }
}

impl DeviceRecord {
    /// Records that `change` on the host whose id is `host` came to `result`.
    fn keep(&self, host: &str, change: &Change, result: JobResult) {
        let chain = match &self.workspace {
            Some(workspace) => self.record.of_workspace(workspace),
            None => self.record.now(),
        };
        let Some(chain) = chain else { return };
        chain.keep([Entry::FileChange {
            change: change.kind,
            by: chain.by(),
            device: Device {
                workspace: self.workspace.clone(),
                host: host.to_owned(),
                address: self.address.clone(),
                port: self.port,
            },
            path: change.path.to_owned(),
            to: change.to.map(str::to_owned),
            mode: change.mode.map(|mode| format!("{mode:04o}")),
            size: change.size,
            sha256: change.sha256.map(str::to_owned),
            result,
        }]);
    }

    /// Records what a request over SFTP came to.
    pub(super) fn answered<T>(&self, host: &str, change: &Change, answer: &Result<T, FileError>) {
        match answer {
            Ok(_) => self.keep(host, change, JobResult::Done),
            // The device may have done it all the same.
            Err(
                FileError::ConnectionLost | FileError::TimedOut { .. } | FileError::SessionEnded,
            ) => self.keep(host, change, JobResult::Failed),
            Err(_) => {}
        }
    }

    /// Records what the transfer `transfer` came to, which `wrote` this.
    pub(super) fn transferred(
        &self,
        host: &str,
        transfer: &Transfer,
        wrote: &Wrote,
        outcome: &Outcome,
    ) {
        if transfer.direction != Direction::Upload {
            return;
        }
        let kind = match transfer.edited {
            true => FileChangeKind::Edit,
            false => FileChangeKind::Upload,
        };
        let mut change = Change::of(kind, wrote.path.get().unwrap_or(&transfer.remote));
        let result = match outcome {
            Outcome::Failed {
                partial: Partial::Nothing,
                ..
            }
            | Outcome::Cancelled {
                partial: Partial::Nothing,
            } => return,
            // Not gone on with: the part is from before.
            Outcome::Failed {
                partial: Partial::Kept { .. },
                ..
            }
            | Outcome::Cancelled {
                partial: Partial::Kept { .. },
            } if !wrote.began.load(Ordering::Acquire) => return,
            Outcome::Failed { .. } => JobResult::Failed,
            Outcome::Cancelled { .. } => JobResult::Cancelled,
            Outcome::Done(done) => {
                change.size = Some(done.bytes);
                // Of a short text someone typed, a hash gives it away.
                let hashes = done.hashes.as_ref().filter(|_| !transfer.edited);
                change.sha256 = hashes.map(|hashes| hashes.sha256.as_str());
                JobResult::Done
            }
        };
        self.keep(host, &change, result);
    }
}
