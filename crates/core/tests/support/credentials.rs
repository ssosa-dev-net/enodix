//! A credential store that stands in for a keychain that fails: an
//! in-memory store whose listing, or whose deletes after a number of them,
//! fail as a real keychain can, or whose puts fail after a number of them
//! (or just one of them), or whose every read is refused; whose deletes
//! say done and keep the entry; which refuses to hold a password longer
//! than a limit (as a Windows credential refuses a large entry); and whose
//! listing can stop at a [`Gate`] until the test opens it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, OneChange, ProfileAuth, SecretValue,
    StoreContents, StoreError,
};

/// How a [`FailingStore`] fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct Failures {
    /// Listing everything ([`CredentialStore::contents`]) fails.
    pub contents: bool,
    /// Deletes (profiles and secrets alike) succeed this many times, then
    /// every one fails.
    pub deletes_after: Option<usize>,
    /// Puts succeed this many times, then every one fails.
    pub puts_after: Option<usize>,
    /// Only this put (counting from 0, profiles and secrets alike) fails.
    pub failing_put: Option<usize>,
    /// Every read (list, get, secret names, a secret, everything) fails
    /// with [`READ_REFUSED`], as a keychain that denies access does.
    pub reads: bool,
    /// Deletes say they removed the entry and keep it.
    pub deletes_kept: bool,
    /// The first this many deletes say they removed the entry and keep it:
    /// the change was undone (#464).
    pub deletes_undone: usize,
    /// Only this delete (counting from 0) fails, and the entry goes all the
    /// same.
    pub delete_refused_yet_made: Option<usize>,
    /// Once that delete was refused every read fails, as with
    /// [`Self::reads`].
    pub reads_fail_after_refusal: bool,
    /// Only this put (counting from 0) is undone, half of
    /// [`Self::settles_within`] after it was made: the entry goes.
    pub put_undone: Option<usize>,
    /// How long a change takes to show
    /// ([`CredentialStore::settles_within`]).
    pub settles_within: Duration,
    /// [`CredentialStore::check_fits`] refuses a profile whose password is
    /// longer than this, with [`TOO_LARGE`].
    pub largest_password: Option<usize>,
}

/// What a [`FailingStore`] with [`Failures::reads`] says to every read.
pub const READ_REFUSED: &str = "access to the keychain was denied";
/// What a [`FailingStore`] with [`Failures::largest_password`] says.
pub const TOO_LARGE: &str = "the stand-in keychain cannot hold that profile";

/// A point where a [`FailingStore`]'s listing ([`CredentialStore::contents`])
/// stops until the test opens it: the test knows a move is under way and
/// holds it there. Once open, listings go through.
#[derive(Clone, Default)]
pub struct Gate {
    state: Arc<(Mutex<GateState>, Condvar)>,
}

#[derive(Default)]
struct GateState {
    reached: bool,
    open: bool,
}

impl Gate {
    /// Waits until a listing reached the gate; whether one did `within`.
    pub fn wait_reached(&self, within: Duration) -> bool {
        let (state, changed) = &*self.state;
        let until = Instant::now() + within;
        let mut held = state.lock().unwrap();
        while !held.reached {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            held = changed.wait_timeout(held, left).unwrap().0;
        }
        true
    }

    /// Lets the listing waiting at the gate, and every later one, go on.
    pub fn open(&self) {
        let (state, changed) = &*self.state;
        state.lock().unwrap().open = true;
        changed.notify_all();
    }

    /// The next listing stops here again.
    pub fn close(&self) {
        *self.state.0.lock().unwrap() = GateState::default();
    }

    fn pass(&self) {
        let (state, changed) = &*self.state;
        let mut held = state.lock().unwrap();
        held.reached = true;
        changed.notify_all();
        while !held.open {
            held = changed.wait(held).unwrap();
        }
    }
}

/// Clones share one store, so a test keeps a handle to look inside after
/// giving one away.
#[derive(Clone)]
pub struct FailingStore {
    inner: Arc<MemoryStore>,
    failures: Failures,
    deletes: Arc<AtomicUsize>,
    puts: Arc<AtomicUsize>,
    reads_refused: Arc<AtomicUsize>,
    /// Reads fail for now ([`FailingStore::refuse_reads`]).
    refuses_reads: Arc<AtomicBool>,
    refused_a_delete: Arc<AtomicBool>,
    undone: Arc<Mutex<Vec<UndonePut>>>,
    gate: Option<Gate>,
    others: Option<Arc<FailingStore>>,
    listings: Arc<AtomicUsize>,
    saved_after: Option<Arc<(usize, String, CredentialProfile)>>,
}

/// A put to undo ([`Failures::put_undone`]).
struct UndonePut {
    at: Instant,
    scope: String,
    name: String,
    secret: bool,
}

impl FailingStore {
    pub fn new(failures: Failures) -> Self {
        Self {
            inner: Arc::default(),
            failures,
            deletes: Arc::default(),
            puts: Arc::default(),
            reads_refused: Arc::default(),
            refuses_reads: Arc::default(),
            refused_a_delete: Arc::default(),
            undone: Arc::default(),
            gate: None,
            others: None,
            listings: Arc::default(),
            saved_after: None,
        }
    }

    /// The store of a copy of the app that shares its keychain with
    /// `others` ([`CredentialStore::others`]).
    pub fn beside(self, others: &FailingStore) -> Self {
        Self {
            others: Some(Arc::new(others.clone())),
            ..self
        }
    }

    /// A store whose listings stop at `gate` until it is opened.
    pub fn gated(failures: Failures, gate: Gate) -> Self {
        Self {
            gate: Some(gate),
            ..Self::new(failures)
        }
    }

    /// A store into which another program saves `profile` right after the
    /// listing numbered `listing` (counting from 0).
    pub fn saved_into_after(self, listing: usize, scope: &str, profile: CredentialProfile) -> Self {
        Self {
            saved_after: Some(Arc::new((listing, scope.into(), profile))),
            ..self
        }
    }

    /// The same entries in a store that fails like this from now on.
    pub fn failing(&self, failures: Failures) -> Self {
        Self {
            inner: self.inner.clone(),
            ..Self::new(failures)
        }
    }

    /// The same entries in a store that works.
    pub fn mended(&self) -> Self {
        self.failing(Failures::default())
    }

    /// From now on every read fails, as with [`Failures::reads`], or works
    /// again: a keyring that is locked for a while.
    pub fn refuse_reads(&self, refuse: bool) {
        self.refuses_reads.store(refuse, Ordering::SeqCst);
    }

    /// What it holds, read past the failures.
    pub fn held(&self) -> StoreContents {
        self.undo_puts();
        self.inner.contents().unwrap().sorted()
    }

    /// How many puts (profiles and secrets) were asked of it so far.
    pub fn puts_made(&self) -> usize {
        self.puts.load(Ordering::SeqCst)
    }

    /// How many reads it refused so far.
    pub fn reads_refused(&self) -> usize {
        self.reads_refused.load(Ordering::SeqCst)
    }

    /// Undoes the puts whose time has come.
    fn undo_puts(&self) {
        self.undone.lock().unwrap().retain(|put| {
            if Instant::now() < put.at {
                return true;
            }
            if put.secret {
                self.inner.delete_secret(&put.scope, &put.name).unwrap();
            } else {
                self.inner.delete(&put.scope, &put.name).unwrap();
            }
            false
        });
    }

    /// Notes the put numbered `done` as one to undo, if it is.
    fn was_put(&self, done: usize, scope: &str, name: &str, secret: bool) {
        if self.failures.put_undone == Some(done) {
            self.undone.lock().unwrap().push(UndonePut {
                at: Instant::now() + self.failures.settles_within / 2,
                scope: scope.into(),
                name: name.into(),
                secret,
            });
        }
    }

    /// Counts one more delete: whether the entry goes, and what is said.
    fn deleting(&self) -> Result<(bool, Result<(), StoreError>), StoreError> {
        let done = counted(&self.deletes, self.failures.deletes_after)?;
        let kept = self.failures.deletes_kept || done < self.failures.deletes_undone;
        let said = match self.failures.delete_refused_yet_made {
            Some(refused) if refused == done => {
                self.refused_a_delete.store(true, Ordering::SeqCst);
                Err(StoreError("the keychain says it is still there".into()))
            }
            _ => Ok(()),
        };
        Ok((!kept, said))
    }

    fn reading(&self) -> Result<(), StoreError> {
        self.undo_puts();
        let refused =
            self.failures.reads_fail_after_refusal && self.refused_a_delete.load(Ordering::SeqCst);
        if self.failures.reads || refused || self.refuses_reads.load(Ordering::SeqCst) {
            self.reads_refused.fetch_add(1, Ordering::SeqCst);
            return Err(StoreError(READ_REFUSED.into()));
        }
        Ok(())
    }

    fn putting(&self) -> Result<usize, StoreError> {
        let done = counted(&self.puts, self.failures.puts_after)?;
        if self.failures.failing_put == Some(done) {
            return Err(StoreError("the keychain refused this one".into()));
        }
        Ok(done)
    }
}

/// Makes the vault's record at `path` say that its turn on is still under
/// way, as one that was cut short after the vault was written leaves it.
pub fn cut_the_turn_on_short(path: &Path) {
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    record["turning_on"] = true.into();
    std::fs::write(path, record.to_string()).unwrap();
}

/// Counts one more call (resolving to how many were made before it); fails
/// once `limit` calls were made.
fn counted(calls: &AtomicUsize, limit: Option<usize>) -> Result<usize, StoreError> {
    let done = calls.fetch_add(1, Ordering::SeqCst);
    match limit {
        Some(limit) if done >= limit => Err(StoreError("the keychain refused".into())),
        _ => Ok(done),
    }
}

impl CredentialStore for FailingStore {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.reading()?;
        self.inner.list(scope)
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        self.reading()?;
        self.inner.get(scope, name)
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        let done = self.putting()?;
        self.inner.put(scope, profile)?;
        self.was_put(done, scope, &profile.name, false);
        Ok(())
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        let (goes, said) = self.deleting()?;
        let found = if goes {
            self.inner.delete(scope, name)?
        } else {
            self.inner.get(scope, name)?.is_some()
        };
        said.map(|()| found)
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.reading()?;
        self.inner.secret_names(scope)
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.reading()?;
        self.inner.get_secret(scope, name)
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        let done = self.putting()?;
        self.inner.put_secret(scope, name, value)?;
        self.was_put(done, scope, name, true);
        Ok(())
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        let (goes, said) = self.deleting()?;
        let found = if goes {
            self.inner.delete_secret(scope, name)?
        } else {
            self.inner.get_secret(scope, name)?.is_some()
        };
        said.map(|()| found)
    }

    /// Stops at the gate, if any, once the listing is taken: what is put
    /// while it waits is not in it.
    fn contents(&self) -> Result<StoreContents, StoreError> {
        let listed = (|| {
            self.reading()?;
            if self.failures.contents {
                return Err(StoreError("the keychain cannot be listed".into()));
            }
            self.inner.contents()
        })();
        if let Some(gate) = &self.gate {
            gate.pass();
        }
        let listing = self.listings.fetch_add(1, Ordering::SeqCst);
        if let Some((after, scope, profile)) = self.saved_after.as_deref() {
            if *after == listing {
                self.inner.put(scope, profile)?;
            }
        }
        listed
    }

    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        work(self)
    }

    fn check_fits(&self, contents: &StoreContents) -> Result<(), StoreError> {
        let Some(largest) = self.failures.largest_password else {
            return Ok(());
        };
        let too_large = contents.profiles.iter().any(|entry| {
            matches!(&entry.profile.auth, ProfileAuth::Password { password } if password.len() > largest)
        });
        if too_large {
            return Err(StoreError(TOO_LARGE.into()));
        }
        Ok(())
    }

    fn settles_within(&self) -> Duration {
        self.failures.settles_within
    }

    fn others(&self) -> Option<&dyn CredentialStore> {
        self.others
            .as_deref()
            .map(|others| others as &dyn CredentialStore)
    }
}
