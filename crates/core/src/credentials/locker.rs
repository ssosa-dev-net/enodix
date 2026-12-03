//! Locking the vault again while the app runs (#96): on demand, once the
//! user has given the app no input for a while, and when the computer locks
//! or goes to sleep.
//!
//! Locking wipes what an unlock gave: the vault's key and every profile and
//! secret read from it ([`ActiveStore::lock`]), the logins sessions keep for
//! their reconnects ([`SessionManager::forget_logins`]), the key
//! passphrases remembered until the app closes
//! ([`crate::session::forget_key_passphrases`]), and whatever else the app
//! keeps logins in, through the hooks given to [`VaultLocker::on_lock`]
//! (the job plans on screen, the Files tabs). Open sessions stay
//! connected. From then on the credential agent answers "locked", and a
//! reconnect that needs a stored login is refused with
//! [`crate::session::ReconnectRefused::VaultLocked`] until the vault is
//! unlocked.
//!
//! The clocks of the idle lock are the caller's: it reports input
//! ([`VaultLocker::input`]) and asks every so often
//! ([`VaultLocker::lock_if_idle`]) with the time it is now, on the
//! monotonic clock and on the wall clock: the monotonic one does not count
//! time asleep on every system (Linux), the wall clock does, so either one
//! past the wait locks. What counts as input (keys, clicks, the terminal's
//! typing) is the interface's to say; nothing here looks at the system.
//!
//! Likewise the computer locking or going to sleep is the caller's to
//! notice (the shell watches the system for it): it calls
//! [`VaultLocker::computer_locked`], which locks if the user wants that
//! ([`VaultLocker::set_lock_with_computer`]).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::{ActiveStore, VaultError, VaultStatus};
use crate::session::{forget_key_passphrases, SessionManager};

/// The longest wait before the idle lock that can be set: a day.
pub const MAX_IDLE_LOCK_MINUTES: u32 = 24 * 60;

/// A moment on both clocks the idle lock reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub monotonic: Instant,
    pub wall: SystemTime,
}

impl Moment {
    /// Now, on both clocks.
    pub fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    /// `elapsed` later on both clocks.
    pub fn after(self, elapsed: Duration) -> Self {
        Self {
            monotonic: self.monotonic + elapsed,
            wall: self.wall + elapsed,
        }
    }
}

type Hook = Box<dyn Fn() + Send + Sync>;

/// Locks the app's vault: on demand, and after so many minutes without
/// input. One per app, beside its [`ActiveStore`] and [`SessionManager`].
pub struct VaultLocker {
    store: Arc<ActiveStore>,
    sessions: SessionManager,
    /// Minutes without input before the vault locks; 0: never.
    idle_minutes: AtomicU32,
    /// The vault locks when the computer locks or sleeps.
    with_computer: AtomicBool,
    last_input: Mutex<Moment>,
    hooks: Mutex<Vec<Hook>>,
}

impl VaultLocker {
    /// The locker of `store`, dropping the logins `sessions` keep when it
    /// locks. The idle lock is off until [`Self::set_idle_minutes`], and
    /// so is the lock with the computer until
    /// [`Self::set_lock_with_computer`].
    pub fn new(store: Arc<ActiveStore>, sessions: SessionManager) -> Self {
        Self {
            store,
            sessions,
            idle_minutes: AtomicU32::new(0),
            with_computer: AtomicBool::new(false),
            last_input: Mutex::new(Moment::now()),
            hooks: Mutex::new(Vec::new()),
        }
    }

    /// Calls `forget` at every lock, after the vault is locked: it drops
    /// the logins something else keeps (the job plans on screen, the Files
    /// tabs' connections to come).
    pub fn on_lock(&self, forget: impl Fn() + Send + Sync + 'static) {
        self.hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(forget));
    }

    /// Locks the vault now and drops everything an unlock gave (see the
    /// module documentation). Whether it was unlocked; with the vault off
    /// (or its file missing) it is refused and nothing is dropped.
    pub fn lock(&self) -> Result<bool, VaultError> {
        let locked = self.store.lock()?;
        // Dropped even when it was locked already: an unlock elsewhere
        // never refills them, so this costs nothing.
        self.sessions.forget_logins();
        forget_key_passphrases();
        for forget in self
            .hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            forget();
        }
        Ok(locked)
    }

    /// The vault locks after `minutes` without input (0: never; at most
    /// [`MAX_IDLE_LOCK_MINUTES`]). The wait starts again now.
    pub fn set_idle_minutes(&self, minutes: u32) {
        self.idle_minutes
            .store(minutes.min(MAX_IDLE_LOCK_MINUTES), Ordering::Relaxed);
        self.input_at(Moment::now());
    }

    /// The minutes without input before the vault locks; 0: never.
    pub fn idle_minutes(&self) -> u32 {
        self.idle_minutes.load(Ordering::Relaxed)
    }

    /// Whether the vault locks when the computer locks or goes to sleep.
    pub fn set_lock_with_computer(&self, on: bool) {
        self.with_computer.store(on, Ordering::Relaxed);
    }

    /// Whether the vault locks when the computer locks or goes to sleep.
    pub fn locks_with_computer(&self) -> bool {
        self.with_computer.load(Ordering::Relaxed)
    }

    /// The computer's session locked or the computer is going to sleep:
    /// locks the vault as [`Self::lock`] does, if the user wants that and
    /// it is unlocked. Whether it locked it now. Nothing here tells the
    /// two apart, or looks at the system: the caller noticed.
    pub fn computer_locked(&self) -> bool {
        if !self.locks_with_computer() || self.store.status() != VaultStatus::Unlocked {
            return false;
        }
        self.lock().unwrap_or(false)
    }

    /// The user gave the app input now.
    pub fn input(&self) {
        self.input_at(Moment::now());
    }

    /// The user gave the app input at `when`.
    pub fn input_at(&self, when: Moment) {
        let mut last = self
            .last_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if when.monotonic > last.monotonic {
            *last = when;
        }
    }

    /// Locks the vault if it is unlocked and `now` is the idle lock's
    /// minutes or more past the last input, on either clock. Whether it
    /// locked it now.
    pub fn lock_if_idle(&self, now: Moment) -> bool {
        let minutes = self.idle_minutes();
        if minutes == 0 || self.store.status() != VaultStatus::Unlocked {
            return false;
        }
        let last = *self
            .last_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wait = Duration::from_secs(u64::from(minutes) * 60);
        let monotonic = now.monotonic.saturating_duration_since(last.monotonic);
        // A wall clock set back gives no time at all.
        let wall = now.wall.duration_since(last.wall).unwrap_or_default();
        if monotonic < wait && wall < wait {
            return false;
        }
        self.lock().unwrap_or(false)
    }
}
