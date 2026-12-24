//! Automatic reconnect (#24): when a session that drops may try again by
//! itself, how long it waits before each try, and when it gives up.
//!
//! The interface only runs the countdown the core hands it and calls
//! `reconnect`. Everything that decides lives here: which closes may be
//! retried ([`CloseReason::allows_auto_reconnect`]), of which sessions
//! ([`AutoReconnects::follow`]), the waits, the count,
//! the reset once a session has stayed connected and the stop when the user
//! presses a key. The time is passed in, so a test needs no clock.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{CloseReason, SessionId, SessionRecord};
use crate::workspace::{HostId, Workspace};

/// How long an automatic reconnect waits before each try, one entry per
/// try: spaced further apart each time. After the last, it gives up.
pub const AUTO_RECONNECT_DELAYS: [Duration; 8] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(60),
    Duration::from_secs(60),
];

/// How long a session must stay connected before its close counts as new
/// trouble, starting the count again. A session that drops sooner (a peer
/// that accepts and then resets, a device that hangs up right after the
/// login) keeps counting, so its tries run out.
pub const AUTO_RECONNECT_STABLE: Duration = Duration::from_secs(60);

/// The next try: wait `after`, then reconnect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    pub after: Duration,
    /// Which try this is, from 1.
    pub attempt: usize,
    /// How many tries there are before it gives up.
    pub of: usize,
}

/// One session's automatic reconnect.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AutoReconnect {
    tries: usize,
    stopped: bool,
    gave_up: bool,
    /// When the session last connected, until it closes.
    connected_at: Option<Instant>,
}

impl AutoReconnect {
    pub fn new() -> Self {
        Self::default()
    }

    /// The session closed for `reason` at `now`: the next try, or `None`
    /// when it must not try again by itself (the reason does not allow it,
    /// the user stopped it, or the tries ran out; see [`Self::gave_up`]).
    /// If it had stayed connected for [`AUTO_RECONNECT_STABLE`], the count
    /// starts again first.
    pub fn after_close(&mut self, reason: &CloseReason, now: Instant) -> Option<Retry> {
        if let Some(since) = self.connected_at.take() {
            if now.saturating_duration_since(since) >= AUTO_RECONNECT_STABLE {
                self.tries = 0;
            }
        }
        if self.stopped || !reason.allows_auto_reconnect() {
            return None;
        }
        let Some(after) = AUTO_RECONNECT_DELAYS.get(self.tries) else {
            self.gave_up = true;
            return None;
        };
        self.tries += 1;
        Some(Retry {
            after: *after,
            attempt: self.tries,
            of: AUTO_RECONNECT_DELAYS.len(),
        })
    }

    /// The session connected at `now`: a stop is over. The count goes on
    /// until it has stayed connected for [`AUTO_RECONNECT_STABLE`] (see
    /// [`Self::after_close`]).
    pub fn connected(&mut self, now: Instant) {
        self.stopped = false;
        self.gave_up = false;
        self.connected_at = Some(now);
    }

    /// The user reconnects by hand: the count starts again.
    pub fn restart(&mut self) {
        *self = Self::default();
    }

    /// The user pressed a key: no more tries until it connects again.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// Whether the last close found the tries used up.
    pub fn gave_up(&self) -> bool {
        self.gave_up
    }
}

/// The automatic reconnect of every session that has one, by session id,
/// and which hosts of the open workspace reconnect by themselves. Whether a
/// session does is settled here as it closes, from its record, so it is the
/// same whichever window shows it (#537).
///
/// Neither lock is held for longer than a lookup, and the workspace is not
/// needed at a close: a session's events must not wait for it.
#[derive(Debug, Default)]
pub struct AutoReconnects {
    sessions: Mutex<HashMap<SessionId, Entry>>,
    hosts: Mutex<Option<Hosts>>,
}

/// The hosts whose `auto_reconnect` is on, in the workspace at `root`.
#[derive(Debug)]
struct Hosts {
    root: PathBuf,
    ids: BTreeSet<HostId>,
}

#[derive(Debug, Default)]
struct Entry {
    state: AutoReconnect,
    /// The try the last close planned and when it is due, until it begins
    /// or is called off.
    planned: Option<(Retry, Instant)>,
}

impl AutoReconnects {
    pub fn new() -> Self {
        Self::default()
    }

    fn with<T>(&self, session: SessionId, f: impl FnOnce(&mut Entry) -> T) -> T {
        f(self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(session)
            .or_default())
    }

    fn hosts(&self) -> MutexGuard<'_, Option<Hosts>> {
        self.hosts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `workspace` is the open one, as it is now: call it each time it
    /// opens or changes.
    pub fn follow(&self, workspace: &Workspace) {
        let hosts = Hosts {
            root: workspace.root().to_path_buf(),
            ids: workspace.hosts_reconnecting_by_themselves(),
        };
        *self.hosts() = Some(hosts);
    }

    /// Whether the session `record` is of reconnects by itself: its host's
    /// setting in the open workspace. Never a quick connection, nor one to
    /// a host that is gone or of another workspace.
    fn reconnects(&self, record: &SessionRecord) -> bool {
        let hosts = self.hosts();
        let (Some(hosts), Some(host)) = (hosts.as_ref(), &record.host) else {
            return false;
        };
        record.of_workspace(&hosts.root) && hosts.ids.contains(host)
    }

    /// [`AutoReconnect::after_close`] for `session`, whose record is
    /// `record`; `None` too if its host does not reconnect by itself.
    pub fn after_close(
        &self,
        session: SessionId,
        record: Option<&SessionRecord>,
        reason: &CloseReason,
        now: Instant,
    ) -> Option<Retry> {
        let reconnects = record.is_some_and(|record| self.reconnects(record));
        self.with(session, |entry| {
            let next = reconnects
                .then(|| entry.state.after_close(reason, now))
                .flatten();
            entry.planned = next.map(|next| (next, now + next.after));
            next
        })
    }

    /// The try `session` waits for at `now`, with what is left of its wait:
    /// for a window that takes the closed session over from another.
    pub fn planned(&self, session: SessionId, now: Instant) -> Option<Retry> {
        self.with(session, |entry| {
            entry.planned.map(|(next, due)| Retry {
                after: due.saturating_duration_since(now),
                ..next
            })
        })
    }

    /// Whether the tries of `session` ran out at its last close.
    pub fn gave_up(&self, session: SessionId) -> bool {
        self.with(session, |entry| entry.state.gave_up())
    }

    /// `session` is being reconnected: the try it waited for has begun.
    pub fn trying(&self, session: SessionId) {
        self.with(session, |entry| entry.planned = None);
    }

    pub fn connected(&self, session: SessionId, now: Instant) {
        self.with(session, |entry| entry.state.connected(now));
    }

    pub fn restart(&self, session: SessionId) {
        self.with(session, |entry| {
            entry.state.restart();
            entry.planned = None;
        });
    }

    pub fn stop(&self, session: SessionId) {
        self.with(session, |entry| {
            entry.state.stop();
            entry.planned = None;
        });
    }

    /// The session is gone for good.
    pub fn forget(&self, session: SessionId) {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }
}
