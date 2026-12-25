//! Where a log is written: its folder, which moves with its host.
//!
//! The thread that creates a log's file and the app that moves the host's
//! logs ([`crate::history::carry`]) do not wait for each other's disk, so a
//! file can be created in a folder its host has just left (#618). What keeps
//! the two in step:
//!
//! - Who moves logs gives the log its new folder **first**, then lists the old
//!   one and moves what is there. [`MovingLogs`] is held until that is done.
//! - Who creates a file asks for the folder before and after
//!   ([`Place::settled`], which waits for a move under way). The same folder
//!   both times: any later move finds the file. Another one: the file was
//!   moved, or was not there yet when the old folder was listed. Its own
//!   thread takes it along then.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use super::SessionLog;

/// The folder of one session's log, shared by its clones.
#[derive(Debug)]
pub(super) struct Place {
    now: Mutex<Now>,
    moved: Condvar,
}

#[derive(Debug)]
struct Now {
    folder: PathBuf,
    /// How many are moving the files of this log right now.
    moving: usize,
}

impl Place {
    pub(super) fn new(folder: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Now { folder, moving: 0 }),
            moved: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn folder(&self) -> PathBuf {
        self.lock().folder.clone()
    }

    /// The folder once no files are being moved to it. Can wait for the disk:
    /// only for the log's own thread.
    pub(super) fn settled(&self) -> PathBuf {
        self.moved
            .wait_while(self.lock(), |now| now.moving > 0)
            .unwrap_or_else(PoisonError::into_inner)
            .folder
            .clone()
    }

    /// Changes the folder to what `to` makes of it, if it makes anything.
    pub(super) fn change(&self, to: impl FnOnce(&Path) -> Option<PathBuf>) {
        let mut now = self.lock();
        if let Some(folder) = to(&now.folder) {
            now.folder = folder;
        }
    }
}

/// The files of some logs are being moved, until this is dropped.
#[must_use]
pub(crate) struct MovingLogs(Vec<Arc<Place>>);

impl MovingLogs {
    /// Makes each of `logs` that logs to the folder `from` log to `to` from
    /// now on. The caller then moves the files.
    pub(crate) fn begin<'a>(
        logs: impl IntoIterator<Item = &'a SessionLog>,
        from: &Path,
        to: &Path,
    ) -> Self {
        let mut moving = Vec::new();
        for log in logs {
            let mut now = log.place.lock();
            // Clones share it: each is changed once.
            if now.folder == from && from != to {
                now.folder = to.to_path_buf();
                now.moving += 1;
                moving.push(log.place.clone());
            }
        }
        Self(moving)
    }

    /// Whether no log changed its folder.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn and(mut self, mut other: Self) -> Self {
        self.0.append(&mut other.0);
        self
    }
}

impl Drop for MovingLogs {
    fn drop(&mut self) {
        for place in &self.0 {
            place.lock().moving -= 1;
            place.moved.notify_all();
        }
    }
}
