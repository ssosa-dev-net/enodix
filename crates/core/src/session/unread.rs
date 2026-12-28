//! What a connection carried over a shared SSH connection has sent and its
//! reader has not read yet, counted against [`UnreadLimits`]: for the
//! connections through a shared jump host ([`super::hop_channel`], #125)
//! and those of port forwards and tunnels ([`crate::tunnel`], #517).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How much output of one connection over a shared SSH connection may wait
/// unread. russh gives a channel's window back when data arrives, not when
/// it is read, so nothing slows the device down; and a queue that is full
/// would stop everything else the SSH connection carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnreadLimits {
    /// Past this, a connection nothing was read from for `stalled` ends.
    pub limit: usize,
    pub stalled: Duration,
    /// Past this it ends, however it is read.
    pub most: usize,
    /// Past this over all connections, one past an eighth of `limit` ends.
    pub total: usize,
}

impl Default for UnreadLimits {
    fn default() -> Self {
        Self {
            limit: 32 * 1024 * 1024,
            stalled: Duration::from_secs(60),
            most: 256 * 1024 * 1024,
            total: 512 * 1024 * 1024,
        }
    }
}

/// What waits to be read of one connection.
pub(crate) struct Unread {
    bytes: AtomicUsize,
    /// Over all the connections counted together.
    total: Arc<AtomicUsize>,
    limits: UnreadLimits,
    /// When something was last read, or, if that is later, when something
    /// first waited again.
    read_at: Mutex<Instant>,
}

impl Unread {
    /// Nothing yet, counted in `total` too.
    pub(crate) fn new(limits: UnreadLimits, total: Arc<AtomicUsize>) -> Self {
        Self {
            bytes: AtomicUsize::new(0),
            total,
            limits,
            read_at: Mutex::new(Instant::now()),
        }
    }

    pub(crate) fn add(&self, bytes: usize) {
        self.total.fetch_add(bytes, Ordering::SeqCst);
        if self.bytes.fetch_add(bytes, Ordering::SeqCst) == 0 {
            // A reader with nothing to read was not slow.
            self.progress();
        }
    }

    pub(crate) fn take(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::SeqCst);
        self.total.fetch_sub(bytes, Ordering::SeqCst);
        self.progress();
    }

    fn progress(&self) {
        *self.read_at.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn idle(&self) -> Duration {
        self.read_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
    }

    /// Slowly read is not unread: only what nobody reads ends at the first
    /// limit. Many below it are too much together.
    pub(crate) fn is_too_much(&self) -> bool {
        let waiting = self.bytes.load(Ordering::SeqCst);
        if waiting <= self.limits.limit {
            return waiting > self.limits.limit / 8
                && self.total.load(Ordering::SeqCst) > self.limits.total;
        }
        waiting > self.limits.most
            || self.total.load(Ordering::SeqCst) > self.limits.total
            || self.idle() >= self.limits.stalled
    }

    /// The limit that what waits has passed, once it is too much.
    pub(crate) fn passed(&self) -> usize {
        let waiting = self.bytes.load(Ordering::SeqCst);
        if waiting > self.limits.most {
            self.limits.most
        } else if waiting > self.limits.limit {
            self.limits.limit
        } else {
            self.limits.limit / 8
        }
    }

    /// Returns once it is too much though nothing more arrives: past the
    /// first limit, and not read from for that long.
    pub(crate) async fn stalled(&self) {
        while !self.is_too_much() {
            let left = self.limits.stalled.saturating_sub(self.idle());
            // Idle that long already, and under the limit: looked at again
            // later (what arrives is looked at as it does).
            let wait = if left.is_zero() {
                self.limits.stalled
            } else {
                left
            };
            tokio::time::sleep(wait.max(Duration::from_millis(10))).await;
        }
    }
}

impl Drop for Unread {
    fn drop(&mut self) {
        self.total
            .fetch_sub(*self.bytes.get_mut(), Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many connections, none past its own limit, still end once they hold
    /// too much together; one that holds little is left alone.
    #[test]
    fn many_connections_below_their_limit_are_too_much_together() {
        let limits = UnreadLimits {
            limit: 800,
            total: 2000,
            ..UnreadLimits::default()
        };
        let total = Arc::default();
        let held: Vec<_> = (0..5)
            .map(|_| {
                let unread = Unread::new(limits, Arc::clone(&total));
                unread.add(400);
                unread
            })
            .collect();
        assert!(!held[0].is_too_much());
        let small = Unread::new(limits, Arc::clone(&total));
        small.add(100);
        assert!(!small.is_too_much());
        assert!(held[0].is_too_much());
        assert_eq!(held[0].passed(), 100);
        drop(held);
        small.add(400);
        assert!(!small.is_too_much());
    }
}
