//! Known host keys: the SSH host keys the user has trusted, per host and
//! port. They live in the per-user application data folder (never in a
//! workspace), in a file named [`FILE_NAME`] in OpenSSH's `known_hosts`
//! format, so other tools can read it.
//!
//! The file is read again on every check, so keys trusted by another window
//! (or edited by hand) count at once; only [`KnownHosts::snapshot`] keeps
//! what it read. An entry's host may be hashed
//! (`|1|salt|hash`, as `ssh-keygen -H` and `HashKnownHosts yes` write it):
//! it counts as the entry of the one name it hashes. Lines this module does
//! not understand (comments, anything else) are ignored and kept as they
//! are when it writes the file. The marker lines are read but never
//! written by the app: `@cert-authority` lines by
//! [`KnownHosts::certificate_authorities`] (the authorities whose host
//! certificates are trusted) and `@revoked` lines by [`KnownHosts::revoked`]
//! (keys never to accept). Their host patterns may be hashed, as
//! `ssh-keygen -H` writes them. An entry for the host whose key cannot be
//! read fails the check rather than counting as no key.
//!
//! Any stored key differing from the presented one counts as a change, even
//! of another key type (OpenSSH compares within a type). A session asks the
//! device for the key types already stored for it first, as OpenSSH does,
//! so a device that gains a type keeps presenting the trusted one.
//!
//! Copies of the app and of `enodix-cli` share the file. Every save holds
//! an exclusive lock on [`LOCK_FILE_NAME`] beside it, from reading the file
//! to putting the new one in place, so two copies remembering keys at the
//! same moment take turns and neither loses the other's key. The lock is
//! the system's (`File::lock`), let go of with the process's handles; the
//! lock file stays. Readers take no lock, except one that finds no file or
//! is refused it while a lock file is there: it waits for the writer and
//! reads again, as Windows can leave the name missing for a moment while a
//! file is replaced. Both wait in the system's queue for the lock, so a
//! waiter is served in turn however busy the others are, but never longer
//! than [`LOCK_WAIT`]: a copy that hangs while it holds the lock makes the
//! save or read fail with an error, rather than stalling every session of
//! this copy.
//!
//! The TLS certificates trusted for telnet over TLS (#133) are kept beside
//! it, in a file of their own ([`certificates`]), and so is the note of the
//! uploads that failed their check on the device (#522,
//! [`failed_uploads`]).

mod certificates;
mod failed_uploads;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed;

pub use certificates::{
    entry_name as certificate_entry_name, CertificateFingerprint,
    FILE_NAME as CERTIFICATES_FILE_NAME,
};

pub use failed_uploads::FILE_NAME as FAILED_UPLOADS_FILE_NAME;
pub(crate) use failed_uploads::{FailedUpload, Sent};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::keys::{HashAlg, PublicKey};
use serde::Serialize;

/// The known-hosts file's name inside the data folder.
pub const FILE_NAME: &str = "known_hosts";

/// The name of the lock file beside the known-hosts file (see the module's
/// documentation).
pub const LOCK_FILE_NAME: &str = "known_hosts.lock";

/// How long a save, or a read that meets a save going on, waits for the
/// lock before it fails. Saves hold it for milliseconds and waiters are
/// served in turn, so only a copy that hangs while saving makes anyone
/// wait this long.
pub const LOCK_WAIT: Duration = Duration::from_secs(30);

/// The port at which OpenSSH writes a host by its bare name.
const SSH_PORT: u16 = 22;

/// A host key as the user sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostKey {
    /// The key type, such as `ssh-ed25519` or `ssh-rsa`.
    pub algorithm: String,
    /// The SHA-256 fingerprint as OpenSSH shows it: `SHA256:` and base64.
    pub fingerprint: String,
}

impl HostKey {
    pub fn of(key: &PublicKey) -> Self {
        Self {
            algorithm: key.algorithm().as_str().to_owned(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        }
    }
}

/// What the known keys say about the key a server presents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// It is a key trusted for this host and port.
    Trusted,
    /// No key is known for this host and port.
    Unknown,
    /// Other keys are known for this host and port: the key has changed.
    Changed { stored: Vec<HostKey> },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KnownHostsError {
    #[error("cannot read the known host keys in {file}: {reason}")]
    Read { file: String, reason: String },
    #[error("cannot save the host key to {file}: {reason}")]
    Write { file: String, reason: String },
}

/// The trusted host keys. Cloning gives another handle to the same keys.
#[derive(Clone)]
pub struct KnownHosts {
    store: Arc<Mutex<Store>>,
    /// The trusted TLS certificates (#133), in their own file.
    certificates: Arc<Mutex<certificates::Store>>,
    /// The uploads that failed their check (#522), in their own file.
    failed_uploads: Arc<Mutex<certificates::Store>>,
}

enum Store {
    File { file: PathBuf, lock_wait: Duration },
    Memory(Vec<Line>),
}

/// Why a key cannot be remembered for `host`, if it cannot: a name the
/// file would read as more than one plain host (a comma separates hosts,
/// whitespace ends the field, a wildcard or `!` matches others, a leading
/// `#`, `@` or `|` is a comment, a marker or a hashed name). Trusting a key
/// for `core1,x` would trust it for `core1` too, and a shared workspace can
/// name a host so. Brackets too: `[a]:2222` at port 22 would be written as
/// the entry of `a` at port 2222. (A colon alone is harmless, and IPv6
/// addresses need it.) A host key question for such a host offers only
/// "Trust once" ([`crate::session::HostKeyQuestion::cannot_remember`]).
pub fn not_rememberable(host: &str) -> Option<String> {
    (host.is_empty()
        || host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || ",*?![]".contains(c))
        || host.starts_with(['#', '@', '|']))
    .then(|| format!("{host:?} is not a host name or address that can be remembered"))
}

impl KnownHosts {
    /// The keys kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first key is remembered.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::in_data_folder_with_lock_wait(data_folder, LOCK_WAIT)
    }

    /// As [`KnownHosts::in_data_folder`], waiting at most `lock_wait`
    /// rather than [`LOCK_WAIT`] for the lock of another copy's save.
    pub fn in_data_folder_with_lock_wait(data_folder: &Path, lock_wait: Duration) -> Self {
        Self::with(
            Store::File {
                file: data_folder.join(FILE_NAME),
                lock_wait,
            },
            certificates::Store::in_folder(data_folder, CERTIFICATES_FILE_NAME, lock_wait),
            certificates::Store::in_folder(data_folder, FAILED_UPLOADS_FILE_NAME, lock_wait),
        )
    }

    /// Keys kept only as long as this value (and its clones) lives.
    pub fn in_memory() -> Self {
        Self::with(
            Store::Memory(Vec::new()),
            certificates::Store::Memory(Vec::new()),
            certificates::Store::Memory(Vec::new()),
        )
    }

    fn with(
        store: Store,
        certificates: certificates::Store,
        failed_uploads: certificates::Store,
    ) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            certificates: Arc::new(Mutex::new(certificates)),
            failed_uploads: Arc::new(Mutex::new(failed_uploads)),
        }
    }

    /// Whether `key` is trusted for `host` (name or address, compared
    /// ignoring case) at `port`. A file that exists but cannot be read is an
    /// error, never "unknown": that would hide a changed key.
    pub fn check(
        &self,
        host: &str,
        port: u16,
        key: &PublicKey,
    ) -> Result<HostKeyStatus, KnownHostsError> {
        let stored = self.snapshot()?.remembered(host, port)?;
        Ok(if is_in(&stored, key) {
            HostKeyStatus::Trusted
        } else if stored.is_empty() {
            HostKeyStatus::Unknown
        } else {
            HostKeyStatus::Changed {
                stored: stored.iter().map(HostKey::of).collect(),
            }
        })
    }

    /// The keys trusted for `host` at `port`, in file order: none if the
    /// host is unknown. A key a `@revoked` line names for the host is never
    /// among them (see [`Self::revoked_remembered`]). A damaged entry for
    /// them is an error, as in [`Self::check`].
    pub fn trusted(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, KnownHostsError> {
        self.snapshot()?.trusted(host, port)
    }

    /// The keys remembered for `host` at `port` that a `@revoked` line
    /// names for it: what [`Self::trusted`] leaves out. A host with some
    /// of these and no trusted key is one whose key is revoked, not one
    /// to connect to and trust.
    pub fn revoked_remembered(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<PublicKey>, KnownHostsError> {
        let known = self.snapshot()?;
        let revoked = known.marked(REVOKED, "revoked", host, port)?;
        let mut stored = known.remembered(host, port)?;
        stored.retain(|key| is_in(&revoked, key));
        Ok(stored)
    }

    /// [`Self::certificate_authorities`] without the revoked ones: those
    /// that may vouch for `host` at `port`.
    pub fn vouching_authorities(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<PublicKey>, KnownHostsError> {
        let known = self.snapshot()?;
        let revoked = known.marked(REVOKED, "revoked", host, port)?;
        let mut authorities = known.marked(CERT_AUTHORITY, "certificate authority", host, port)?;
        authorities.retain(|key| !is_in(&revoked, key));
        Ok(authorities)
    }

    /// The known keys as they are now, read once: for asking about many
    /// hosts. A key saved later is not among them.
    pub fn snapshot(&self) -> Result<KnownHostsSnapshot, KnownHostsError> {
        let store = self.lock();
        Ok(KnownHostsSnapshot {
            lines: store.load()?,
            file: store.name(),
        })
    }

    /// The certificate authorities trusted for `host` at `port`: the keys of
    /// the `@cert-authority` lines whose patterns match it, in file order.
    /// Patterns are read as OpenSSH reads them: `*` and `?` wildcards,
    /// ignoring case, a matching `!` pattern ruling the line out; a host at
    /// another port than 22 is matched as `[host]:port`. A damaged key on a
    /// matching line is an error, as in [`Self::check`].
    pub fn certificate_authorities(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<PublicKey>, KnownHostsError> {
        self.snapshot()?
            .marked(CERT_AUTHORITY, "certificate authority", host, port)
    }

    /// The keys revoked for `host` at `port`: the keys of the `@revoked`
    /// lines whose patterns match it, read as in
    /// [`Self::certificate_authorities`]. A revoked key is refused whether
    /// it is the host's key, the key inside its host certificate, or the
    /// authority that signed the certificate, as OpenSSH refuses it.
    pub fn revoked(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, KnownHostsError> {
        self.snapshot()?.marked(REVOKED, "revoked", host, port)
    }

    /// Trusts `key` for `host` at `port` from now on, replacing any key
    /// stored for them. Refused for a host [`not_rememberable`] names.
    pub fn remember(&self, host: &str, port: u16, key: &PublicKey) -> Result<(), KnownHostsError> {
        let mut store = self.lock();
        if let Some(reason) = not_rememberable(host) {
            return Err(store.write_error(reason));
        }
        // Held from reading the file to putting the new one in place.
        let _saving = store.lock_for_saving()?;
        let mut lines = store.load_as(Reader::Saving)?;
        let pattern = pattern(host, port);
        lines.retain_mut(|line| match line {
            Line::Entry { patterns, .. } => {
                // A hashed name for the host goes too: left, its old key
                // would make the new one look changed.
                let before = patterns.len();
                patterns.retain(|p| !names(std::slice::from_ref(p), &pattern));
                if patterns.len() < before {
                    // A line that now began with what no host's name starts
                    // with would be read as something it did not say: a
                    // trusted authority (`@`), or a line for the next host.
                    let first = patterns.iter().position(|p| starts_a_line(p));
                    patterns.drain(..first.unwrap_or(patterns.len()));
                }
                !patterns.is_empty()
            }
            Line::Other(_) => true,
        });
        let key_text = key.to_openssh().map_err(|error| store.write_error(error))?;
        lines.push(Line::Entry {
            patterns: vec![pattern],
            key_text,
        });
        store.save(lines)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The known keys as they were at one moment ([`KnownHosts::snapshot`]).
pub struct KnownHostsSnapshot {
    lines: Vec<Line>,
    /// The file they are from, for an error.
    file: String,
}

impl KnownHostsSnapshot {
    /// [`KnownHosts::trusted`], of the keys known at that moment.
    pub fn trusted(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, KnownHostsError> {
        let revoked = self.marked(REVOKED, "revoked", host, port)?;
        let mut stored = self.remembered(host, port)?;
        stored.retain(|key| !is_in(&revoked, key));
        Ok(stored)
    }

    /// The plain keys stored for `host` at `port`, revoked or not.
    fn remembered(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, KnownHostsError> {
        let pattern = pattern(host, port);
        let mut stored = Vec::new();
        for line in &self.lines {
            match line {
                Line::Entry { patterns, key_text } if names(patterns, &pattern) => {
                    // A damaged entry must not make a changed key look new.
                    let key = key_text.parse::<PublicKey>().map_err(|_| {
                        self.read_error(format!("the key stored for {pattern} cannot be read"))
                    })?;
                    stored.push(key);
                }
                _ => {}
            }
        }
        Ok(stored)
    }

    /// The keys of the lines with `marker` whose patterns match `host` at
    /// `port`, in file order; `what` names them in an error.
    fn marked(
        &self,
        marker: &str,
        what: &str,
        host: &str,
        port: u16,
    ) -> Result<Vec<PublicKey>, KnownHostsError> {
        let name = pattern(host, port);
        let mut keys = Vec::new();
        for line in &self.lines {
            let Line::Other(text) = line else { continue };
            let Some((patterns, key)) = marker_line(text, marker) else {
                continue;
            };
            if matches_patterns(patterns, &name) {
                let key = key.parse::<PublicKey>().map_err(|_| {
                    self.read_error(format!("the {what} key for {name} cannot be read"))
                })?;
                keys.push(key);
            }
        }
        Ok(keys)
    }

    fn read_error(&self, error: impl std::fmt::Display) -> KnownHostsError {
        read_error(self.file.clone(), error)
    }
}

/// Whether a line that starts with `pattern` is read as a line for it.
fn starts_a_line(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.starts_with(['#', '@', MARK])
}

/// One line of the file.
#[derive(Clone)]
enum Line {
    /// Host patterns (comma-separated in the file) and their key.
    Entry {
        patterns: Vec<String>,
        /// Everything after the patterns, as it was written: read as a key
        /// only for the host asked about, as the file can have thousands.
        key_text: String,
    },
    /// Anything else, kept exactly.
    Other(String),
}

impl Line {
    fn parse(text: &str) -> Self {
        let other = || Self::Other(text.to_owned());
        let trimmed = text.trim();
        let Some((patterns, rest)) = trimmed.split_once(char::is_whitespace) else {
            return other();
        };
        // Comments and markers (`@revoked`, `@cert-authority`, read by
        // `marker_line`) are no plain entries. Hashed names are.
        if patterns.starts_with(['#', '@']) {
            return other();
        }
        let key_text = rest.trim();
        Self::Entry {
            patterns: patterns.split(',').map(str::to_owned).collect(),
            key_text: key_text.to_owned(),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Entry {
                patterns, key_text, ..
            } => format!("{} {key_text}", patterns.join(",")),
            Self::Other(text) => text.clone(),
        }
    }
}

impl Store {
    /// The lines of the file, read by one that does not hold the save lock.
    fn load(&self) -> Result<Vec<Line>, KnownHostsError> {
        self.load_as(Reader::Outside)
    }

    fn load_as(&self, reader: Reader) -> Result<Vec<Line>, KnownHostsError> {
        match self {
            Self::Memory(lines) => Ok(lines.clone()),
            Self::File { file, lock_wait } => {
                let text =
                    read(file, reader, *lock_wait).map_err(|error| self.read_error(error))?;
                let Some(text) = text else {
                    return Ok(Vec::new());
                };
                Ok(lines_of(&text).map(Line::parse).collect())
            }
        }
    }

    /// The lock held around a save (see the module's documentation): none
    /// for keys kept in memory, which the mutex already guards.
    fn lock_for_saving(&self) -> Result<Option<SaveLock>, KnownHostsError> {
        match self {
            Self::Memory(_) => Ok(None),
            Self::File { file, lock_wait } => SaveLock::take(file, *lock_wait)
                .map(Some)
                .map_err(|error| self.write_error(format!("cannot lock the file: {error}"))),
        }
    }

    fn save(&mut self, lines: Vec<Line>) -> Result<(), KnownHostsError> {
        match self {
            Self::Memory(stored) => {
                *stored = lines;
                Ok(())
            }
            Self::File { file, .. } => {
                let text: String = lines.iter().map(|line| line.text() + "\n").collect();
                write_atomically(file, &text).map_err(|error| self.write_error(error))
            }
        }
    }

    fn read_error(&self, error: impl std::fmt::Display) -> KnownHostsError {
        read_error(self.name(), error)
    }

    fn write_error(&self, error: impl std::fmt::Display) -> KnownHostsError {
        KnownHostsError::Write {
            file: self.name(),
            reason: error.to_string(),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::File { file, .. } => file.display().to_string(),
            Self::Memory(_) => "memory".into(),
        }
    }
}

fn read_error(file: String, error: impl std::fmt::Display) -> KnownHostsError {
    KnownHostsError::Read {
        file,
        reason: error.to_string(),
    }
}

/// The byte order mark, which some editors put at the start of a file.
const MARK: char = '\u{feff}';

/// The lines of a file. A byte order mark is no part of the first line, nor
/// of a later one where such files were put together, with blanks around it
/// or not (#601). None is kept on a save.
fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(|line| {
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || c == MARK);
        let marked = line[..line.len() - bare.len()].contains(MARK);
        if marked {
            bare
        } else {
            line
        }
    })
}

/// The text of `file`, `None` if there is none. Windows can leave the name
/// missing, or the old file refusing to open, for a moment while another
/// copy of the app replaces it: where a lock file says some copy has saved
/// here, a reader that meets either waits for any save going on and reads
/// again before concluding anything. One holding the save lock waits for
/// nobody: no save but its own can be going on.
pub(crate) fn read(file: &Path, reader: Reader, lock_wait: Duration) -> io::Result<Option<String>> {
    let missing = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => Ok(None),
        _ => Err(error),
    };
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error)
            if reader == Reader::Outside
                && matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
        {
            match SaveLock::wait_for_any(file, lock_wait)? {
                Some(_waited) => fs::read_to_string(file).map(Some).or_else(missing),
                None => missing(error),
            }
        }
        Err(error) => missing(error),
    }
}

/// Who reads the file: one holding the save lock, or anyone else.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reader {
    Saving,
    Outside,
}

/// The exclusive lock on the lock file beside the known-hosts file (or the
/// file of approvals, `crate::approvals`, that is saved the same way), held
/// around a save; let go of when dropped, or by the system if the process
/// dies.
pub(crate) struct SaveLock(fs::File);

impl SaveLock {
    /// Waits for the lock of `file` (holders keep it for milliseconds), at
    /// most `lock_wait`, making the lock file, and its folder, if there are
    /// none.
    pub(crate) fn take(file: &Path, lock_wait: Duration) -> io::Result<Self> {
        if let Some(folder) = file.parent() {
            crate::private::make_folders(folder)?;
        }
        let lock = crate::private::new_file(&mut fs::OpenOptions::new())
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_file(file))?;
        wait_for_lock(lock, Kind::Exclusive, lock_wait).map(Self)
    }

    /// Waits, at most `lock_wait`, for a save of `file` going on, if any
    /// copy of the app has ever saved it: `None` if there is no lock file
    /// (or it cannot be opened).
    fn wait_for_any(file: &Path, lock_wait: Duration) -> io::Result<Option<Self>> {
        let Ok(lock) = fs::File::open(lock_file(file)) else {
            return Ok(None);
        };
        wait_for_lock(lock, Kind::Shared, lock_wait).map(|lock| Some(Self(lock)))
    }
}

/// The lock a save takes, or the one a reader waits on.
#[derive(Clone, Copy)]
enum Kind {
    Exclusive,
    Shared,
}

/// Locks `lock`, waiting at most `lock_wait`, so a copy of the app that
/// hangs while saving cannot stall this one's saves and checks for longer.
///
/// A lock free at once is taken here. Otherwise the system's blocking lock,
/// which serves waiters in turn, is taken on a helper thread and handed
/// back; if the wait runs out first, the helper finds nobody to hand it to
/// when it does get the lock and closes the file, which lets go of it.
fn wait_for_lock(lock: fs::File, kind: Kind, lock_wait: Duration) -> io::Result<fs::File> {
    let tried = match kind {
        Kind::Exclusive => lock.try_lock(),
        Kind::Shared => lock.try_lock_shared(),
    };
    match tried {
        Ok(()) => return Ok(lock),
        Err(fs::TryLockError::Error(error)) => return Err(error),
        Err(fs::TryLockError::WouldBlock) => {}
    }
    let (hand_back, taken) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("known-hosts-lock".into())
        .spawn(move || {
            let locked = match kind {
                Kind::Exclusive => lock.lock(),
                Kind::Shared => lock.lock_shared(),
            };
            // Nobody waiting any more: dropping the file lets go of it.
            let _ = hand_back.send(locked.map(|()| lock));
        })?;
    match taken.recv_timeout(lock_wait) {
        Ok(locked) => locked,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "could not get the lock within {} s",
                lock_wait.as_secs_f32()
            ),
        )),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(io::Error::other("the wait for the lock ended without it"))
        }
    }
}

impl Drop for SaveLock {
    fn drop(&mut self) {
        // Closing the file lets go too; Windows may take a moment for that.
        let _ = self.0.unlock();
    }
}

/// The lock file beside `file`: [`LOCK_FILE_NAME`] for the app's.
fn lock_file(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".lock");
    PathBuf::from(path)
}

/// Writes `text` to a temporary file beside `file`, then puts it in place,
/// so that a crash never leaves half a file. Creates the folder if needed.
/// The file is only the user's (0600 on Unix, #97).
pub(crate) fn write_atomically(file: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        crate::private::make_folders(folder)?;
    }
    // Named per process; the save lock keeps two saves from sharing it.
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    crate::private::write(&temporary, text)?;
    fs::rename(&temporary, file)
}

/// How OpenSSH names a host and port in the file: the bare name for port
/// 22, else `[name]:port`. Names are kept lower-case.
fn pattern(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == SSH_PORT {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// Whether an entry's patterns name exactly `pattern`, plainly or hashed
/// (`|1|salt|hash`). Wildcards and negations are not interpreted: they
/// never match.
fn names(patterns: &[String], pattern: &str) -> bool {
    patterns.iter().any(|p| match p.strip_prefix("|1|") {
        Some(hashed) => matches_hashed(hashed, pattern),
        None => p.eq_ignore_ascii_case(pattern),
    })
}

/// Whether `keys` holds `key` (the key itself, whatever its comment).
fn is_in(keys: &[PublicKey], key: &PublicKey) -> bool {
    keys.iter().any(|k| k.key_data() == key.key_data())
}

/// The marker of the lines naming certificate authorities.
const CERT_AUTHORITY: &str = "@cert-authority";
/// The marker of the lines naming revoked keys.
const REVOKED: &str = "@revoked";

/// The patterns and key of a line with `marker`, `None` for any other line.
fn marker_line<'a>(text: &'a str, marker: &str) -> Option<(&'a str, &'a str)> {
    let rest = text.trim().strip_prefix(marker)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (patterns, key) = rest.trim_start().split_once(char::is_whitespace)?;
    Some((patterns, key.trim()))
}

/// Whether comma-separated OpenSSH host `patterns` match `name`: one
/// pattern matches and no `!` pattern does. A hashed pattern
/// (`|1|salt|hash`) stands for one name, compared without regard to case.
fn matches_patterns(patterns: &str, name: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split(',') {
        match pattern.strip_prefix('!') {
            Some(negated) if matches_one(negated, name) => return false,
            Some(_) => {}
            None => matched |= matches_one(pattern, name),
        }
    }
    matched
}

/// Whether one pattern, plain or hashed, matches `name`.
fn matches_one(pattern: &str, name: &str) -> bool {
    match pattern.strip_prefix("|1|") {
        Some(hashed) => matches_hashed(hashed, name),
        None => wildcard(pattern, name),
    }
}

/// Whether `salt|hash` (both base64) is the HMAC-SHA1 of `name` under
/// `salt`, as OpenSSH hashes the names of its known hosts. A hash that
/// cannot be read matches nothing.
fn matches_hashed(hashed: &str, name: &str) -> bool {
    use base64ct::{Base64, Encoding};
    use hmac::{KeyInit, Mac};
    let Some((salt, hash)) = hashed.split_once('|') else {
        return false;
    };
    let (Ok(salt), Ok(hash)) = (Base64::decode_vec(salt), Base64::decode_vec(hash)) else {
        return false;
    };
    let Ok(mut mac) = hmac::Hmac::<sha1::Sha1>::new_from_slice(&salt) else {
        return false;
    };
    // OpenSSH hashes the name as it was given, lower-cased.
    mac.update(name.to_ascii_lowercase().as_bytes());
    mac.verify_slice(&hash).is_ok()
}

/// `*` and `?` wildcard matching, ignoring ASCII case.
fn wildcard(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let name: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and the name position it stood for.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, n));
            p += 1;
        } else if let Some((star_p, star_n)) = star {
            p = star_p + 1;
            n = star_n + 1;
            star = Some((star_p, star_n + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_as_openssh_reads_them() {
        assert!(matches_patterns("*.lab", "r1.lab"));
        assert!(matches_patterns("R?.LAB", "r1.lab"));
        assert!(matches_patterns("*.lab,!r2.lab", "r1.lab"));
        assert!(!matches_patterns("*.lab,!r2.lab", "r2.lab"));
        assert!(!matches_patterns("!r2.lab", "r1.lab"));
        assert!(!matches_patterns("*.lab", "[r1.lab]:2222"));
        assert!(matches_patterns("[*.lab]:2222", "[r1.lab]:2222"));
        assert!(matches_patterns("*", "anything"));
        assert!(!matches_patterns("r1", "r10"));
    }

    #[test]
    fn only_lines_with_the_marker_are_read() {
        let authority = |text| marker_line(text, CERT_AUTHORITY);
        assert_eq!(
            authority("@cert-authority *.lab ssh-ed25519 AAAA ca"),
            Some(("*.lab", "ssh-ed25519 AAAA ca"))
        );
        assert_eq!(authority("@revoked r1 ssh-ed25519 AAAA"), None);
        assert_eq!(authority("@cert-authorityx r1 ssh-ed25519 AAAA"), None);
        assert_eq!(authority("# @cert-authority r1 ssh-ed25519 AAAA"), None);
        assert_eq!(
            marker_line("@revoked * ssh-ed25519 AAAA", REVOKED),
            Some(("*", "ssh-ed25519 AAAA"))
        );
    }

    /// `r1.lab` hashed as `ssh-keygen -H` hashes it, with the salt 1 to 20
    /// (HMAC-SHA1, both base64).
    const HASHED_R1: &str = "|1|AQIDBAUGBwgJCgsMDQ4PEBESExQ=|wej/4NCvhF38Eq06V2Ja/+XAtxQ=";

    #[test]
    fn hashed_patterns_match_the_one_name_they_hash() {
        assert!(matches_patterns(HASHED_R1, "r1.lab"));
        assert!(matches_patterns(HASHED_R1, "R1.LAB"));
        assert!(!matches_patterns(HASHED_R1, "r2.lab"));
        assert!(!matches_patterns(&format!("*.lab,!{HASHED_R1}"), "r1.lab"));
        assert!(matches_patterns(&format!("*.lab,!{HASHED_R1}"), "r2.lab"));
        assert!(!matches_patterns("|1|not base64|x", "r1.lab"));
        assert!(!matches_patterns("|1|nohash", "r1.lab"));
    }

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
    const REVOKED_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB8eHRwbGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgEA";

    #[test]
    fn a_snapshot_answers_as_the_file_does() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE_NAME);
        let text = format!(
            "{HASHED_R1} {KEY}\nr2.lab,[r2.lab]:2222 {KEY}\nr2.lab {REVOKED_KEY}\n\
             @revoked *.lab {REVOKED_KEY}\nr3.lab {REVOKED_KEY}\nr4.lab ssh-ed25519 AAAA\n\
             r5 {KEY}\n@revoked r5 ssh-ed25519 AAAA\n"
        );
        fs::write(&file, text).unwrap();
        let hosts = KnownHosts::in_data_folder(folder.path());
        let known = hosts.snapshot().unwrap();
        let key = |text: &str| text.parse::<PublicKey>().unwrap();
        let trusted = |host, port| {
            let trusted = known.trusted(host, port);
            assert_eq!(trusted, hosts.trusted(host, port), "{host}:{port}");
            trusted
        };

        // Hashed, plain, at another port, and one of them revoked.
        assert_eq!(trusted("r1.lab", 22), Ok(vec![key(KEY)]));
        assert_eq!(trusted("R2.lab", 22), Ok(vec![key(KEY)]));
        assert_eq!(trusted("r2.lab", 2222), Ok(vec![key(KEY)]));
        assert_eq!(trusted("r1.lab", 2222), Ok(Vec::new()));
        assert_eq!(trusted("r3.lab", 22), Ok(Vec::new()));
        assert_eq!(trusted("r9.lab", 22), Ok(Vec::new()));
        // A damaged line is an error for its own host only.
        let unread = |what: &str| {
            Err(KnownHostsError::Read {
                file: file.display().to_string(),
                reason: format!("{what} cannot be read"),
            })
        };
        assert_eq!(trusted("r4.lab", 22), unread("the key stored for r4.lab"));
        assert_eq!(trusted("r5", 22), unread("the revoked key for r5"));

        // A key saved later is in the file, not in what was read before.
        hosts.remember("r9.lab", 22, &key(KEY)).unwrap();
        assert_eq!(hosts.trusted("r9.lab", 22), Ok(vec![key(KEY)]));
        assert_eq!(known.trusted("r9.lab", 22), Ok(Vec::new()));
    }
}
