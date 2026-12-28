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
    /// The file was sent (over SFTP: read to its end, `bytes` of it this
    /// time).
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

/// Makes room for one more line in `lines`. What a device may do as often as
/// it likes (`is_common`: a listing, a fetch) takes half of them at most, so
/// that it cannot push out what came of the rest.
pub(super) fn make_room<T>(lines: &mut VecDeque<T>, is_common: impl Fn(&T) -> bool) {
    if lines.len() < MAX_LOG {
        return;
    }
    let mut common = lines.iter().enumerate().filter(|(_, line)| is_common(line));
    let oldest = common.next().map_or(0, |(at, _)| at);
    let many = common.count() + 1 > MAX_LOG / 2;
    lines.remove(if many { oldest } else { 0 });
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
            make_room(&mut lines, |line| {
                matches!(
                    line.operation,
                    ServerOperation::List | ServerOperation::Fetch
                )
            });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_take_half_of_the_log_at_most() {
        let mut lines = VecDeque::new();
        let mut add = |is_common: bool, number: usize| {
            make_room(&mut lines, |(is_common, _)| *is_common);
            lines.push_back((is_common, number));
            lines.clone()
        };
        for number in 0..10 {
            add(false, number);
        }
        for number in 0..3 * MAX_LOG {
            add(true, number);
        }
        let lines = add(true, 0);
        assert_eq!(lines.len(), MAX_LOG);
        // The ten others are there, and the newest listings.
        assert!(lines.iter().take(10).all(|(is_common, _)| !is_common));
        assert_eq!(lines[MAX_LOG - 2], (true, 3 * MAX_LOG - 1));
        // Only others: the oldest goes.
        let mut others: VecDeque<_> = (0..MAX_LOG).collect();
        make_room(&mut others, |_| false);
        assert_eq!(others.front(), Some(&1));
    }
}
