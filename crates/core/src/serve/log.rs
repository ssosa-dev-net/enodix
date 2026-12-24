//! The log of a server devices log in to (#137), SFTP or FTP: its latest
//! lines, kept in memory only and shown in the server's panel.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;

use super::life::{now_millis, Life};
use super::{names, MAX_LOG};

/// What a line of the log is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerOperation {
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
pub enum ServerOutcome {
    /// Being carried; `bytes` so far.
    #[serde(rename_all = "camelCase")]
    InProgress {
        bytes: u64,
    },
    LoggedIn,
    /// The file was sent whole (over SFTP: `bytes` were read, its size at
    /// least).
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
pub struct ServerLogEntry {
    pub id: u64,
    /// When, in milliseconds since 1970 (UTC).
    pub at: u64,
    /// The device's address and port.
    pub peer: SocketAddr,
    pub operation: ServerOperation,
    /// The path or user name given, control characters shown as `?`,
    /// characters that show as nothing or turn the text around left out.
    pub file: String,
    /// FTP only: the file was asked for or sent in ASCII mode (`TYPE A`).
    /// The server carries it unchanged, but the device may change its line
    /// ends, which damages an image.
    pub ascii: bool,
    pub outcome: ServerOutcome,
}

/// The latest lines of a server, oldest first ([`MAX_LOG`] at most).
pub(super) struct Log {
    lines: Mutex<VecDeque<ServerLogEntry>>,
    next_id: AtomicU64,
    life: Arc<Life>,
}

impl Log {
    pub(super) fn new(life: Arc<Life>) -> Self {
        Self {
            lines: Mutex::new(VecDeque::new()),
            next_id: AtomicU64::new(1),
            life,
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<ServerLogEntry>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a line; its id.
    pub(super) fn add(
        &self,
        peer: SocketAddr,
        operation: ServerOperation,
        file: &str,
        outcome: ServerOutcome,
    ) -> u64 {
        self.add_line(peer, operation, file, false, outcome)
    }

    /// Adds the line of a file starting to be carried; its id.
    pub(super) fn add_transfer(
        &self,
        peer: SocketAddr,
        operation: ServerOperation,
        file: &str,
        ascii: bool,
    ) -> u64 {
        let outcome = ServerOutcome::InProgress { bytes: 0 };
        self.add_line(peer, operation, file, ascii, outcome)
    }

    fn add_line(
        &self,
        peer: SocketAddr,
        operation: ServerOperation,
        file: &str,
        ascii: bool,
        outcome: ServerOutcome,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut lines = self.lock();
            if lines.len() >= MAX_LOG {
                lines.pop_front();
            }
            lines.push_back(ServerLogEntry {
                id,
                at: now_millis(),
                peer,
                operation,
                file: names::printable(file),
                ascii,
                outcome,
            });
        }
        self.life.changed();
        id
    }

    /// Changes the outcome of the line `id`, if it is still kept.
    pub(super) fn update(&self, id: u64, outcome: ServerOutcome) {
        if let Some(line) = self.lock().iter_mut().rev().find(|line| line.id == id) {
            line.outcome = outcome;
        }
        self.life.changed();
    }

    /// The partial uploads of an earlier run found at start: listed, never
    /// removed.
    pub(super) fn add_partials_left(&self, address: SocketAddr, partials: &[String]) {
        if !partials.is_empty() {
            self.add(
                address,
                ServerOperation::Other,
                &partials.join(", "),
                ServerOutcome::Refused {
                    reason: "left from an earlier run (not deleted, never served)".into(),
                },
            );
        }
    }

    pub(super) fn lines(&self) -> Vec<ServerLogEntry> {
        self.lock().iter().cloned().collect()
    }
}
