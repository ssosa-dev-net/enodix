//! Locking the vault again while the app runs (#96): on demand, once the
//! user has given the app no input for a while, and when the computer locks
//! or goes to sleep.
//!
//! Locking wipes the vault's key and the vault's own contents
//! ([`ActiveStore::lock`]), the logins sessions keep for their reconnects
//! ([`SessionManager::forget_logins`]), the key passphrases remembered
//! until the app closes ([`crate::session::forget_key_passphrases`], with
//! the vault off too; none is remembered again until an unlock or a start
//! over), and whatever else the app keeps logins in, through the hooks given
//! to [`VaultLocker::on_lock`] (the job plans on screen, the Files tabs). A
//! session waiting for the user at a card with a stored login to send
//! afterwards ends ([`crate::session::OpenError::VaultLocked`]). Open
//! sessions stay connected. From then on the credential agent answers
//! "locked", and a reconnect that needs a stored login is refused with
//! [`crate::session::ReconnectRefused::VaultLocked`] until the vault is
//! unlocked.
//!
//! The secrets read from a secret manager are held for a short while
//! ([`super::SecretLookups`], #177): a lock wipes them, a running job's
//! too, and stops the clients still running. With the vault off, those held
//! for sessions go when the computer locks.
//!
//! The kept connections to jump hosts ([`crate::session::SharedJumps`],
//! #125) take no new session from a lock on, with the vault off too: they
//! would let whoever unlocks nothing go on through them. The computer
//! locking does that also when it does not lock the vault.
//!
//! What a lock does not reach (#355): the copies of profiles, secrets and
//! logins made elsewhere are not tracked here; each wipes itself as it is
//! dropped ([`super::CredentialProfile`], [`super::SecretValue`],
//! [`crate::session::SshAuth`] and the proxy and telnet login types). So
//! a lookup's copy goes when the lookup ends, and the login an open
//! connection runs with when that connection ends; a telnet or serial
//! session's login answers when its login watch ends (30 s at most).
//! Copies the app cannot wipe: what russh keeps of a password it sends and
//! of a private key it loaded, and the system's and keychain's buffers.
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
//!
//! An administrator's policy (#176) can require both: it is asked each time,
//! so that it counts from the moment it is in force, whatever was set here.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::{ActiveStore, CredentialStore, SecretLookups, VaultError, VaultStatus};
use crate::policy::Forbidden;
use crate::session::{
    forget_key_passphrases, hold_remembering, remembers_key_passphrases, SessionManager,
};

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
    /// Whether the store withheld its logins when [`Self::follow_policy`] last
    /// looked; `None` before it did.
    withheld: Mutex<Option<bool>>,
    /// Who holds what was read from the secret managers (#177).
    lookups: Mutex<Option<SecretLookups>>,
}

impl VaultLocker {
    /// The locker of `store`, dropping the logins `sessions` keep when it
    /// locks. The idle lock is off until [`Self::set_idle_minutes`], and
    /// so is the lock with the computer until
    /// [`Self::set_lock_with_computer`].
    pub fn new(store: Arc<ActiveStore>, sessions: SessionManager) -> Self {
        // Locked as the app starts: nothing is remembered until an unlock
        // (#355).
        if store.status() == VaultStatus::Locked {
            hold_remembering();
        }
        Self {
            store,
            sessions,
            idle_minutes: AtomicU32::new(0),
            with_computer: AtomicBool::new(false),
            last_input: Mutex::new(Moment::now()),
            hooks: Mutex::new(Vec::new()),
            withheld: Mutex::new(None),
            lookups: Mutex::new(None),
        }
    }

    /// Drops what `lookups` hold at every lock, and stops them (#177).
    pub fn watch_secret_lookups(&self, lookups: &SecretLookups) {
        *self.lookups.lock().unwrap_or_else(PoisonError::into_inner) = Some(lookups.clone());
    }

    fn lookups(&self) -> Option<SecretLookups> {
        self.lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What goes whether or not there is a vault to lock: the remembered
    /// key passphrases, the managers' secrets held for sessions, and new
    /// use of the kept connections to jump hosts.
    fn forget_remembered(&self) {
        forget_key_passphrases();
        self.sessions.shared_jumps().lock();
        if let Some(lookups) = self.lookups() {
            lookups.forget_recent();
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
    /// (or its file missing) it is refused, and only the remembered key
    /// passphrases are forgotten.
    pub fn lock(&self) -> Result<bool, VaultError> {
        // The store holds remembering first (until its next unlock or start
        // over, #355); then what was remembered goes, with the vault off too.
        let locked = self.store.lock();
        self.forget_remembered();
        let locked = locked?;
        self.forget_unlocked();
        Ok(locked)
    }

    /// Drops everything an unlock gave, as [`Self::lock`] does, once the store
    /// has locked the vault itself: it found that another copy of the app
    /// turned it on or changed its master password
    /// ([`ActiveStore::on_noticed`]). The vault is not locked again: this may
    /// come a moment later, and the user can have begun to unlock it (#255).
    pub fn store_has_locked(&self) {
        self.forget_remembered();
        self.forget_unlocked();
    }

    /// To be called as the app starts, and each time the policy has changed
    /// (#176) or the vault was turned on or off. A policy that begins to
    /// require the vault while it is off keeps the keychain's logins from
    /// being used, so those read before go too, as at a lock. One that cannot
    /// be read takes nothing away; at the start nothing was read before it.
    pub fn follow_policy(&self) {
        let mut withheld = self.withheld.lock().unwrap_or_else(PoisonError::into_inner);
        let why = self.store.withholds_logins();
        let unread = why == Some(Forbidden::LoginsInKeychainForNow);
        if why.is_some() && !unread && *withheld != Some(true) {
            self.forget_remembered();
            self.forget_unlocked();
        }
        if !unread || withheld.is_none() {
            *withheld = Some(why.is_some());
        }
    }

    /// What goes with the vault's key, whatever locked it: the logins kept
    /// for connections to come, wherever they are.
    fn forget_unlocked(&self) {
        // Dropped even when it was locked already: an unlock elsewhere
        // never refills them, so this costs nothing.
        self.sessions.forget_logins();
        forget_key_passphrases();
        if let Some(lookups) = self.lookups() {
            lookups.forget();
        }
        for forget in self
            .hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            forget();
        }
    }

    /// The vault locks after `minutes` without input (0: never; at most
    /// [`MAX_IDLE_LOCK_MINUTES`]). The wait starts again now.
    pub fn set_idle_minutes(&self, minutes: u32) {
        self.idle_minutes
            .store(minutes.min(MAX_IDLE_LOCK_MINUTES), Ordering::Relaxed);
        self.input_at(Moment::now());
    }

    /// The minutes without input before the vault locks; 0: never. Those
    /// set, or the policy's (#176) if they are fewer.
    pub fn idle_minutes(&self) -> u32 {
        crate::policy::in_force().vault_lock_minutes(self.idle_minutes.load(Ordering::Relaxed))
    }

    /// Whether the vault locks when the computer locks or goes to sleep.
    pub fn set_lock_with_computer(&self, on: bool) {
        self.with_computer.store(on, Ordering::Relaxed);
    }

    /// Whether the vault locks when the computer locks or goes to sleep: as
    /// set, and always where the policy says so (#176).
    pub fn locks_with_computer(&self) -> bool {
        crate::policy::in_force()
            .vault_locks_with_computer(self.with_computer.load(Ordering::Relaxed))
    }

    /// The computer's session locked or the computer is going to sleep:
    /// locks the vault as [`Self::lock`] does, if the user wants that.
    /// Whether it was unlocked and is locked now. The kept connections to
    /// jump hosts take no new session from then on, whatever the user wants
    /// for the vault (#125): somebody else may come back to it. Nothing here
    /// tells the two apart, or looks at the system: the caller noticed.
    ///
    /// A vault that is locked already is locked again: an unlock still
    /// deriving its key is refused, and does not leave the vault unlocked on
    /// a locked computer (#615).
    pub fn computer_locked(&self) -> bool {
        self.sessions.shared_jumps().lock();
        if !self.locks_with_computer() {
            return false;
        }
        if matches!(self.store.status(), VaultStatus::Off | VaultStatus::Missing) {
            // With no vault to lock, what the app remembers still goes, at
            // once: a lock would wait for a keychain call under way.
            self.forget_remembered();
            return false;
        }
        let locked = self.store.lock().unwrap_or(false);
        self.forget_remembered();
        if locked {
            self.forget_unlocked();
        }
        locked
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
        if minutes == 0 {
            return false;
        }
        // With no vault unlocked, only remembered passphrases and kept
        // connections to jump hosts are left (asked every so often: only
        // when there are some).
        let unlocked = self.store.status() == VaultStatus::Unlocked;
        if !unlocked && !remembers_key_passphrases() && !self.sessions.shared_jumps().any_to_lock()
        {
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
        if !unlocked {
            forget_key_passphrases();
            self.sessions.shared_jumps().lock();
            return false;
        }
        self.lock().unwrap_or(false)
    }
}
