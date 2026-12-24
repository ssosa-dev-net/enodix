//! The vault: the app's own encrypted credential store, one file in the
//! per-user data folder behind a master password.
//!
//! The file is JSON: a plain header (format, version, the key-derivation
//! parameters and salt), a password check, the sealed body and a checksum.
//! The key is derived from the master password with Argon2id (parameters
//! from the header, so they can be raised later); the check and the body
//! are sealed with XChaCha20-Poly1305 under that key, bound to the header.
//! The body holds every scope's profiles and secrets; it is sealed again
//! with a new nonce on every change and written atomically (a temporary
//! file, then a rename). Opening tells a damaged file (it does not parse,
//! or does not match its checksum, or its body does not open) from a wrong
//! password (the check does not open).
//!
//! The master password is never stored. The key and the opened contents
//! live in memory only while the [`Vault`] does and are wiped when it is
//! dropped. `Debug` shows neither.
//!
//! [`ActiveStore`] is the store the app uses: the keychain while there is no
//! vault file, the vault (locked until [`ActiveStore::unlock`]) while there
//! is one. Which one follows from the file existing, never from a setting.
//! What moves between the two is this copy's own: other copies of the app,
//! with other data folders, keep theirs in the same keychain under other
//! names ([`FolderKeychain`](super::FolderKeychain), #519), and nothing here
//! touches those unless the user asks for it
//! ([`ActiveStore::take_in_others`]).
//!
//! Copies of the app (and the command line) share the file. Every write of
//! it (a change, turning on, changing the master password, turning off,
//! starting over), and every save to the keychain while the vault is off,
//! holds an exclusive lock on [`VAULT_LOCK_FILE`] beside it, from reading
//! the file (or the keychain) to the end of the write: two copies saving at
//! once take turns, and each change is made to what the other wrote. The
//! lock is the system's (`File::lock`: `LockFileEx` on Windows, `flock` on
//! Linux), held by an open file: a process that dies lets go of it with its
//! handles, and the lock file it leaves is no lock. The file stays (removing
//! it while another copy waits on it would let a third take a lock of its
//! own). Holders keep it for milliseconds: the slow key derivation is done
//! before it is taken. Readers take no lock while the file is there (a
//! rename replaces it whole, so they see the old file or the new one); only
//! a reader that finds no file, or is refused it, waits for a writer
//! holding the lock and looks again before it concludes anything, since
//! Windows can leave the name missing, or the old file refusing to open,
//! for a moment (tens of milliseconds, measured) while it is replaced.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Duration, SystemTime};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    key, CredentialProfile, CredentialStore, ProfileSummary, ScopedProfile, ScopedSecret,
    SecretValue, StoreContents, StoreError,
};

/// The vault's file name in the data folder.
pub const VAULT_FILE: &str = "credentials.vault";
/// The name of the vault's lock file, beside it.
pub const VAULT_LOCK_FILE: &str = "credentials.vault.lock";

/// Where the vault lives in the per-user data folder `data_folder`.
pub fn vault_file(data_folder: &Path) -> PathBuf {
    data_folder.join(VAULT_FILE)
}

/// The vault's record (#98): kept in the local data folder, apart from the
/// vault (which roams with the settings on Windows). Its presence says the
/// vault is on; it names the vault (a random id kept in its sealed body)
/// and the counter of its last save here. It holds no secret and nothing
/// derived from one. With it the app notices a vault file that was
/// deleted, or put back older than the last one saved here.
pub const VAULT_RECORD_FILE: &str = "vault-record";

/// Where the vault's record lives in the local data folder `local_folder`.
pub fn vault_record_file(local_folder: &Path) -> PathBuf {
    local_folder.join(VAULT_RECORD_FILE)
}

/// Whether the vault is on (its record says so) but its file `vault` is
/// gone (#98), looking only: `enodix-cli` refuses then, as the app does,
/// rather than read the keychain in the vault's place.
pub fn vault_missing(vault: &Path, record: &Path) -> bool {
    !Vault::exists(vault) && matches!(read_record(record), Recorded::Found(_))
}

/// Whether the vault is on: its file is there now, or its record says so. A
/// plain look that waits for nobody, so also for a caller that may hold the
/// vault's lock.
pub(super) fn is_on(vault: &Path, record: &Path) -> bool {
    present(vault) || matches!(read_record(record), Recorded::Found(_))
}

/// What the record says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    vault: String,
    generation: u64,
}

/// The record as found.
enum Recorded {
    None,
    /// There, but not one this version can read: as none.
    Unreadable,
    Found(Record),
}

fn read_record(path: &Path) -> Recorded {
    match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Recorded::None,
        Err(_) => Recorded::Unreadable,
        Ok(bytes) => serde_json::from_slice(&bytes).map_or(Recorded::Unreadable, Recorded::Found),
    }
}

fn write_record(path: &Path, record: &Record) {
    let written = serde_json::to_vec(record)
        .map_err(|error| std::io::Error::other(error.to_string()))
        .and_then(|bytes| {
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
            write_atomically(path, &bytes)
        });
    if let Err(error) = written {
        eprintln!(
            "the vault's record ({}) could not be written: {error}",
            path.display()
        );
    }
}

fn remove_record(path: &Path) {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            eprintln!(
                "the vault's record ({}) could not be removed: {error}",
                path.display()
            );
        }
        _ => {}
    }
}

/// A new vault's id: random, telling one vault from another only.
fn new_vault_id() -> String {
    hex(&Key::generate()[..16])
}

/// A vault file older than the one last saved on this computer (#98):
/// a backup put back, a copy that has not caught up. It is in use as it
/// is; [`ActiveStore::accept_vault_file`] takes it as the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OlderVaultFile {
    /// The file's counter of saves.
    pub file: u64,
    /// The counter of the last save on this computer.
    pub saved_here: u64,
}

const FORMAT: &str = "enodix-vault";
/// The format name vaults were written with before the app was renamed:
/// still read, and the file is written with [`FORMAT`] at its next save.
const FORMAT_BEFORE_RENAME: &str = "netterm-vault";
const VERSION: u32 = 1;
const ALGORITHM: &str = "argon2id";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MIN_SALT_LEN: usize = 16;
/// The most memory a header may ask the key derivation for (1 GiB, 16
/// times the default): a damaged or hostile header must not exhaust the
/// machine (#98; it was 4 GiB).
const MAX_MEMORY_KIB: u32 = 1024 * 1024;
/// The most passes and lanes a header may ask for (the default asks 3 and
/// 4): without a bound, a file someone altered could make unlocking run
/// for ever. With the memory's bound, an unlock costs at most seconds
/// (#98; they were 16 and 16).
const MAX_ITERATIONS: u32 = 10;
const MAX_PARALLELISM: u32 = 8;
/// The largest vault file (32 MiB), read or written (#98). Most vaults
/// hold kilobytes; one entry of the largest size Credential Manager takes
/// (2,560 bytes) is about 5.5 KB sealed (hex doubles it), so this holds
/// some 6,000 of them. A larger file is refused before it is read, so that
/// a file someone put in its place cannot make unlocking take long or use
/// much memory; and the app refuses to write one, so that it never writes
/// a vault it would then refuse.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The shortest new master password.
const MIN_PASSWORD_CHARS: usize = 8;
/// A temporary file of the vault's older than this was left by a write that
/// stopped (a power cut, a crash): no write takes that long.
const LEFTOVER_AGE: Duration = Duration::from_secs(60);

/// Why a change to an unlocked vault whose file was sealed again under
/// another key was refused.
const REPLACED: &str = "the vault's master password was changed (perhaps by another copy of the app) since it was unlocked here: this change was not saved; unlock it again with the master password it has now";
/// Why a change to an unlocked vault whose file is gone was refused.
const TURNED_OFF: &str = "the vault was turned off (perhaps by another copy of the app) since it was unlocked here, and its profiles and secrets moved to the keychain: this change was not saved; restart the app to use the keychain";
/// Why an app using the keychain refuses once a vault file appeared.
const TURNED_ON: &str = "the vault is locked: it was turned on (perhaps by another copy of the app) since this one started, and the keychain's profiles and secrets moved into it; unlock it to use them";

/// The Argon2id cost of deriving the key from the master password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl Default for KdfParams {
    /// RFC 9106's second recommendation: 64 MiB, 3 passes, 4 lanes.
    fn default() -> Self {
        Self {
            memory_kib: 64 * 1024,
            iterations: 3,
            parallelism: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("there is no vault")]
    NoVault,
    #[error("a vault already exists")]
    AlreadyExists,
    /// Also what a header altered with its checksum made to fit gives: the
    /// key cannot open the check either way, so the message says both.
    #[error("the master password is not right (or the vault file was altered)")]
    WrongPassword,
    /// The file is there but cannot be what this app wrote: cut short,
    /// altered, or not a vault at all.
    #[error("the vault file is damaged: {0}")]
    Damaged(String),
    #[error("the vault is locked")]
    Locked,
    #[error("{0}")]
    Invalid(String),
    #[error("cannot use the vault file: {0}")]
    Io(String),
    #[error("{0}")]
    Store(#[from] StoreError),
    /// The record says the vault is on, but its file is gone (#98): the
    /// keychain is not used in its place without a word.
    #[error(
        "the vault file is missing ({0}): put it back and look again, or turn the vault off to \
         save logins in the keychain from now on"
    )]
    Missing(String),
    /// Turning off on a system without a keychain the app can use.
    #[error("this system has no keychain the app can use, so there is no other store to move the profiles and secrets to: the vault stays on")]
    NoKeychain,
}

/// The file as written.
#[derive(Serialize, Deserialize)]
struct Sealed {
    format: String,
    version: u32,
    kdf: Kdf,
    /// Hex, as are the next three.
    salt: String,
    /// Nonce and tag of an empty message: opens only with the right key.
    check: String,
    nonce: String,
    body: String,
    /// SHA-256 (hex) of everything above.
    checksum: String,
}

#[derive(Serialize, Deserialize)]
struct Kdf {
    algorithm: String,
    #[serde(flatten)]
    params: KdfParams,
}

impl Sealed {
    /// What the check and the body are bound to.
    fn header(&self) -> Vec<u8> {
        let KdfParams {
            memory_kib,
            iterations,
            parallelism,
        } = self.kdf.params;
        format!(
            "{}/{}/{}/{memory_kib}/{iterations}/{parallelism}/{}",
            self.format, self.version, self.kdf.algorithm, self.salt
        )
        .into_bytes()
    }

    fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.header());
        for part in [&self.check, &self.nonce, &self.body] {
            hash.update(b"/");
            hash.update(part.as_bytes());
        }
        hex(&hash.finalize())
    }
}

/// The opened contents: as in the memory store, by scope and lower-case
/// name. Wiped when dropped.
#[derive(Default)]
struct Body {
    profiles: BTreeMap<(String, String), CredentialProfile>,
    secrets: BTreeMap<(String, String), (String, SecretValue)>,
    /// The vault's id (none in a vault written before #98: one is made at
    /// its next save).
    vault: Option<String>,
    /// How many times the vault was saved (0 before #98).
    generation: u64,
}

/// The sealed body as written: the contents, the vault's id and counter.
#[derive(Serialize)]
struct PlainOut<'a> {
    vault: &'a str,
    generation: u64,
    #[serde(flatten)]
    contents: &'a StoreContents,
}

/// The sealed body as read; a body written before #98 has no id or counter.
#[derive(Deserialize)]
struct PlainIn {
    #[serde(default)]
    vault: Option<String>,
    #[serde(default)]
    generation: u64,
    #[serde(flatten)]
    contents: StoreContents,
}

impl Body {
    /// Takes in each of `contents` there is none of the same name of here.
    fn take_lacking(&mut self, contents: &StoreContents) {
        for entry in &contents.profiles {
            self.profiles
                .entry(key(&entry.scope, &entry.profile.name))
                .or_insert_with(|| entry.profile.clone());
        }
        for entry in &contents.secrets {
            self.secrets
                .entry(key(&entry.scope, &entry.name))
                .or_insert_with(|| (entry.name.clone(), entry.value.clone()));
        }
    }

    /// Ready to be saved once more: the counter raised, an id made if it has
    /// none.
    fn advance(&mut self) {
        self.generation += 1;
        if self.vault.is_none() {
            self.vault = Some(new_vault_id());
        }
    }
}

impl Body {
    fn from_contents(contents: StoreContents) -> Self {
        let mut body = Self::default();
        for ScopedProfile { scope, profile } in contents.profiles {
            body.profiles.insert(key(&scope, &profile.name), profile);
        }
        for ScopedSecret { scope, name, value } in contents.secrets {
            body.secrets.insert(key(&scope, &name), (name, value));
        }
        body
    }

    fn contents(&self) -> StoreContents {
        StoreContents {
            profiles: self
                .profiles
                .iter()
                .map(|((scope, _), profile)| ScopedProfile {
                    scope: scope.clone(),
                    profile: profile.clone(),
                })
                .collect(),
            secrets: self
                .secrets
                .iter()
                .map(|((scope, _), (name, value))| ScopedSecret {
                    scope: scope.clone(),
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
        }
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        for profile in self.profiles.values_mut() {
            profile.wipe();
        }
        for (_, value) in self.secrets.values_mut() {
            value.wipe();
        }
    }
}

/// An unlocked vault: a [`CredentialStore`] kept in its file.
///
/// Every change takes the lock between copies, reads the file again (so a
/// change written by another handle on the same file, in this process or
/// another, is kept), applies itself and writes the whole file.
pub struct Vault {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    kdf: KdfParams,
    salt: Vec<u8>,
    body: Mutex<Body>,
    /// Where its record is written at each save, if anywhere (#98).
    record: Option<PathBuf>,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("path", &self.path)
            .field("kdf", &self.kdf)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// Whether there is a vault file at `path`. A name missing (or
    /// refused) while another copy writes the vault is looked at again once
    /// it is done, never taken for no vault at once.
    pub fn exists(path: &Path) -> bool {
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        match fs::symlink_metadata(path) {
            Ok(_) => true,
            Err(error) if matches!(error.kind(), NotFound | PermissionDenied) => {
                wait_for_writer(path);
                present(path)
            }
            Err(_) => false,
        }
    }

    /// Checks the file at `path` as far as it can be without the master
    /// password: [`VaultError::Damaged`] for a file that cannot be the
    /// vault (cut short, altered, from a newer version), before anyone is
    /// asked for a password that would not help.
    pub fn check(path: &Path) -> Result<(), VaultError> {
        read_sealed(path, None).map(drop)
    }

    /// Creates an empty vault at `path` protected by `password`, with the
    /// default key-derivation cost. Refused if `path` exists.
    pub fn create(path: &Path, password: &str) -> Result<Self, VaultError> {
        Self::create_with(
            path,
            password,
            KdfParams::default(),
            StoreContents::default(),
        )
    }

    /// Creates a vault at `path` holding `contents`, its key derived with
    /// `kdf`. Refused if `path` exists; nothing is left behind on failure.
    pub fn create_with(
        path: &Path,
        password: &str,
        kdf: KdfParams,
        contents: StoreContents,
    ) -> Result<Self, VaultError> {
        // Held as a body first, so its secrets are wiped on any failure.
        let body = Body::from_contents(contents);
        usable_password(password)?;
        within_limits(&kdf).map_err(|_| {
            VaultError::Invalid("these key parameters are beyond the app's limits".into())
        })?;
        if Self::exists(path) {
            return Err(VaultError::AlreadyExists);
        }
        make_folder(path)?;
        let vault = Self::keyed(path, password, kdf)?;
        *vault.body() = body;
        let lock = WriteLock::take(path)?;
        vault.write_new(&lock)?;
        Ok(vault)
    }

    /// A vault for `path` with a new salt and the key `password` derives
    /// for it (the slow part, done before any lock is taken), holding
    /// nothing yet and written nowhere.
    fn keyed(path: &Path, password: &str, kdf: KdfParams) -> Result<Self, VaultError> {
        usable_password(password)?;
        let salt = Key::generate().to_vec();
        let key = derive_key(password, &kdf, &salt)?;
        Ok(Self {
            path: path.to_path_buf(),
            key,
            kdf,
            salt,
            body: Mutex::new(Body::default()),
            record: None,
        })
    }

    /// Writes this vault's file where there is none: refused if one is
    /// there (another copy turned the vault on first). Under `lock`, so no
    /// other copy can create one between the look and the write.
    fn write_new(&self, lock: &WriteLock) -> Result<(), VaultError> {
        if present(&self.path) {
            return Err(VaultError::AlreadyExists);
        }
        let mut body = self.body();
        body.advance();
        self.write(lock, &body)
    }

    /// Opens the vault at `path` with `password`.
    pub fn unlock(path: &Path, password: &str) -> Result<Self, VaultError> {
        private::tighten(path);
        let (sealed, salt) = read_sealed(path, None)?;
        let kdf = sealed.kdf.params;
        let key = derive_key(password, &kdf, &salt)?;
        let body = open(&sealed, &key)?;
        Ok(Self {
            path: path.to_path_buf(),
            key,
            kdf,
            salt,
            body: Mutex::new(body),
            record: None,
        })
    }

    /// The key-derivation cost this vault's file was written with.
    pub fn kdf(&self) -> KdfParams {
        self.kdf
    }

    fn body(&self) -> MutexGuard<'_, Body> {
        self.body.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file's contents as they are now, opened with this vault's key. A
    /// file sealed under another key (its master password changed, perhaps
    /// by another copy of the app) is [`VaultError::Invalid`] with
    /// [`REPLACED`], not damage: it opens with its own password.
    /// Read under `lock`, so that no write of another copy comes between
    /// this and the write that follows it.
    fn reread(&self, lock: &WriteLock) -> Result<Body, VaultError> {
        let (sealed, salt) = read_sealed(&self.path, Some(lock))?;
        if salt != self.salt || sealed.kdf.params != self.kdf {
            return Err(VaultError::Invalid(REPLACED.into()));
        }
        open(&sealed, &self.key).map_err(|error| match error {
            VaultError::WrongPassword => VaultError::Invalid(REPLACED.into()),
            other => other,
        })
    }

    /// Applies `edit` to the file's current contents and writes them,
    /// holding the lock between copies from the read to the write.
    fn change<T>(&self, edit: impl FnOnce(&mut Body) -> T) -> Result<T, StoreError> {
        let mut held = self.body();
        let lock = WriteLock::take(&self.path).map_err(store_error)?;
        let fresh = self.change_under(&lock, edit)?;
        *held = fresh.1;
        Ok(fresh.0)
    }

    /// [`change`](Self::change) under a lock already taken; the new body.
    fn change_under<T>(
        &self,
        lock: &WriteLock,
        edit: impl FnOnce(&mut Body) -> T,
    ) -> Result<(T, Body), StoreError> {
        let mut fresh = self.reread(lock).map_err(|error| match error {
            VaultError::NoVault => StoreError(TURNED_OFF.into()),
            other => store_error(other),
        })?;
        let result = edit(&mut fresh);
        fresh.advance();
        self.write(lock, &fresh).map_err(store_error)?;
        Ok((result, fresh))
    }

    /// Seals `body` and replaces the file with it. Only under the lock.
    fn write(&self, _lock: &WriteLock, body: &Body) -> Result<(), VaultError> {
        let contents = Wiping(body.contents());
        let vault = body.vault.as_deref().unwrap_or_default();
        let plain = super::encoded_exactly(&PlainOut {
            vault,
            generation: body.generation,
            contents: &contents.0,
        })
        .map_err(|error| VaultError::Io(format!("cannot encode the contents: {error}")))?;
        let mut sealed = Sealed {
            format: FORMAT.into(),
            version: VERSION,
            kdf: Kdf {
                algorithm: ALGORITHM.into(),
                params: self.kdf,
            },
            salt: hex(&self.salt),
            check: String::new(),
            nonce: String::new(),
            body: String::new(),
            checksum: String::new(),
        };
        let header = sealed.header();
        let cipher = cipher(&self.key);
        let seal = |nonce: &XNonce, message: &[u8], purpose: &[u8]| {
            let aad = [&header[..], purpose].concat();
            cipher
                .encrypt(
                    nonce,
                    Payload {
                        msg: message,
                        aad: &aad,
                    },
                )
                .map_err(|_| VaultError::Io("cannot seal the contents".into()))
        };
        let check_nonce = XNonce::generate();
        let check = seal(&check_nonce, b"", b"/check")?;
        let nonce = XNonce::generate();
        let ciphertext = seal(&nonce, &plain, b"/body")?;
        sealed.check = hex(&[&check_nonce[..], &check].concat());
        sealed.nonce = hex(&nonce);
        sealed.body = hex(&ciphertext);
        sealed.checksum = sealed.digest();
        let file = serde_json::to_vec_pretty(&sealed)
            .map_err(|error| VaultError::Io(format!("cannot encode the file: {error}")))?;
        // Before anything is written: the file on the disk stays as it was.
        if file.len() as u64 > MAX_FILE_BYTES {
            return Err(VaultError::Invalid(too_large(
                body,
                file.len(),
                present(&self.path),
            )));
        }
        write_atomically(&self.path, &file).map_err(|error| VaultError::Io(error.to_string()))?;
        if let Some(record) = &self.record {
            write_record(
                record,
                &Record {
                    vault: vault.to_owned(),
                    generation: body.generation,
                },
            );
        }
        Ok(())
    }

    /// This vault, keeping its record at `record` (written at every save).
    fn recorded(mut self, record: Option<PathBuf>) -> Self {
        self.record = record;
        self
    }

    /// The vault's id and counter as last read or written.
    fn recorded_as(&self) -> Record {
        let body = self.body();
        Record {
            vault: body.vault.clone().unwrap_or_default(),
            generation: body.generation,
        }
    }
}

/// A copy of store contents taken while moving them: its secrets are wiped
/// when it is dropped, whichever way the move ends.
#[derive(Default)]
struct Wiping(StoreContents);

impl Drop for Wiping {
    fn drop(&mut self) {
        for entry in &mut self.0.profiles {
            entry.profile.wipe();
        }
        for entry in &mut self.0.secrets {
            entry.value.wipe();
        }
    }
}

/// The vault in `state`, if it is unlocked.
fn unlocked_vault(state: &State) -> Result<&Vault, VaultError> {
    match state {
        State::Off | State::Missing => Err(VaultError::NoVault),
        State::Locked => Err(VaultError::Locked),
        State::Unlocked(vault) => Ok(vault),
    }
}

fn usable_password(password: &str) -> Result<(), VaultError> {
    if password.is_empty() {
        return Err(VaultError::Invalid(
            "the master password cannot be empty".into(),
        ));
    }
    // A copy of the file can be guessed at offline; the key derivation
    // slows each guess, but a password of a few letters falls anyway.
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(VaultError::Invalid(format!(
            "the master password needs at least {MIN_PASSWORD_CHARS} characters"
        )));
    }
    Ok(())
}

/// A new master password, typed twice.
fn check_new_password(password: &str, repeated: &str) -> Result<(), VaultError> {
    if password != repeated {
        return Err(VaultError::Invalid(
            "the two master passwords are not the same".into(),
        ));
    }
    usable_password(password)
}

fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(key).expect("the key has the cipher's length")
}

fn store_error(error: VaultError) -> StoreError {
    StoreError(error.to_string())
}

/// Why contents that would seal to `size` bytes are not saved: the bound,
/// and the largest secret (or how many entries there are).
fn too_large(body: &Body, size: usize, exists: bool) -> String {
    let mib = |bytes: f64| bytes / (1024.0 * 1024.0);
    let largest = body
        .secrets
        .iter()
        .map(|((scope, _), (name, value))| (value.expose().len(), scope, name))
        .max_by_key(|(len, _, _)| *len);
    let (what, remedy) = match largest {
        Some((len, scope, name)) if len >= 64 * 1024 => (
            format!(
                "its largest secret, {name:?} of workspace {scope}, is {:.1} MiB",
                mib(len as f64)
            ),
            "remove or shorten that secret, or another large one",
        ),
        _ => (
            format!(
                "it holds {} profiles and {} secrets",
                body.profiles.len(),
                body.secrets.len()
            ),
            "remove profiles or secrets you no longer use",
        ),
    };
    // Turning the vault on, there is no vault yet to leave as it was.
    let kept = if exists {
        "this change was not saved, and the vault is as it was"
    } else {
        "the vault was not made, and nothing was moved"
    };
    format!(
        "the vault would be {:.1} MiB, more than the {} MiB a vault may be ({what}); {kept}: \
         {remedy}, then try again",
        mib(size as f64),
        MAX_FILE_BYTES / (1024 * 1024)
    )
}

/// Whether a key derivation's cost is within what the app ever asks for;
/// `Err` says what is beyond it.
fn within_limits(kdf: &KdfParams) -> Result<(), &'static str> {
    if kdf.memory_kib > MAX_MEMORY_KIB {
        return Err("its key parameters ask for too much memory");
    }
    if kdf.iterations > MAX_ITERATIONS || kdf.parallelism > MAX_PARALLELISM {
        return Err("its key parameters ask for more passes or lanes than the app ever writes");
    }
    Ok(())
}

/// The file at `path`, read whole if it is no larger than
/// [`MAX_FILE_BYTES`]; `None` if it is larger (looked at before reading,
/// and read no further than one byte past the bound, should it grow).
fn read_bounded(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_FILE_BYTES).then_some(bytes))
}

fn derive_key(
    password: &str,
    kdf: &KdfParams,
    salt: &[u8],
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    within_limits(kdf).map_err(|why| VaultError::Damaged(why.into()))?;
    let params = Params::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, Some(32))
        .map_err(|error| VaultError::Damaged(format!("its key parameters are invalid: {error}")))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key[..])
        .map_err(|error| VaultError::Damaged(format!("cannot derive its key: {error}")))?;
    Ok(key)
}

/// The lock taken around every write of the vault at a path (see the
/// module's documentation): an exclusive lock on [`lock_file`], released
/// when dropped, and by the system if the process dies.
struct WriteLock(fs::File);

impl WriteLock {
    /// Waits for the lock of the vault at `vault` (holders keep it for
    /// milliseconds), making its lock file if there is none.
    fn take(vault: &Path) -> Result<Self, VaultError> {
        let path = lock_file(vault);
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        private::file(&mut options);
        let file = options.open(&path).map_err(|error| {
            VaultError::Io(format!("cannot open the vault's lock file: {error}"))
        })?;
        file.lock()
            .map_err(|error| VaultError::Io(format!("cannot lock the vault: {error}")))?;
        Ok(Self(file))
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        // Closing the file lets go too; Windows may take a moment for that.
        let _ = self.0.unlock();
    }
}

/// The lock file of the vault at `vault`: [`VAULT_LOCK_FILE`] for the
/// app's.
fn lock_file(vault: &Path) -> PathBuf {
    let mut path = vault.as_os_str().to_owned();
    path.push(".lock");
    PathBuf::from(path)
}

/// Makes the folder the vault at `path` goes in.
fn make_folder(path: &Path) -> Result<(), VaultError> {
    match path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => {
            fs::create_dir_all(parent).map_err(|error| VaultError::Io(error.to_string()))?;
            private::tighten(path);
            Ok(())
        }
        None => Ok(()),
    }
}

/// Keeping the vault to its user. On Unix a new file or folder gets the
/// umask's permissions (others may read, usually), and a copy of the vault
/// can be guessed at offline; so the vault, its temporary files and its
/// lock are made owner-only (0600) and its folder (the data folder) 0700,
/// and an existing vault and folder are tightened when unlocked or written.
/// On Windows the data folder is the user's own already.
mod private {
    use std::fs::OpenOptions;
    use std::path::Path;

    /// New files `options` opens are readable by their owner only.
    pub(super) fn file(options: &mut OpenOptions) {
        crate::private::new_file(options);
    }

    /// Takes others' access to the vault at `vault`, its lock and its
    /// folder, never following a link (best effort: a file the user does
    /// not own stays as it is).
    pub(super) fn tighten(vault: &Path) {
        if let Some(folder) = vault
            .parent()
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        {
            let _ = crate::private::private_folder(folder);
        }
        let _ = crate::private::tighten(vault);
        let _ = crate::private::tighten(&super::lock_file(vault));
    }
}

/// Whether the name `path` is there now (under the lock, nobody renames
/// over it).
fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Waits until no copy of the app holds the lock of the vault at `vault`
/// (it is writing it), taking it shared for a moment; returns at once if
/// nobody does, or if there is no lock file (nothing of this version ever
/// wrote there). Never called while holding the lock: it would wait for
/// itself.
fn wait_for_writer(vault: &Path) {
    if let Ok(file) = fs::File::open(lock_file(vault)) {
        if file.lock_shared().is_ok() {
            let _ = file.unlock();
        }
    }
}

/// Reads and checks the file at `path`: everything but what needs the key.
/// Under `held` (the lock), what is there is what is read; else a file
/// found missing (or refused) is read again once a writer is done.
fn read_sealed(path: &Path, held: Option<&WriteLock>) -> Result<(Sealed, Vec<u8>), VaultError> {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    let bytes = match (read_bounded(path), held) {
        // Windows, while another copy renames over the file: the name
        // missing, or the old file going away ("access denied") for a
        // moment.
        (Err(error), None) if matches!(error.kind(), NotFound | PermissionDenied) => {
            wait_for_writer(path);
            read_bounded(path)
        }
        (read, _) => read,
    };
    let bytes = bytes
        .map_err(|error| match error.kind() {
            NotFound => VaultError::NoVault,
            _ => VaultError::Io(error.to_string()),
        })?
        .ok_or_else(|| {
            VaultError::Damaged(format!(
                "it is larger than any vault ({} MiB at most)",
                MAX_FILE_BYTES / (1024 * 1024)
            ))
        })?;
    let sealed: Sealed = serde_json::from_slice(&bytes).map_err(|_| {
        VaultError::Damaged("it cannot be read (cut short, or not a vault file)".into())
    })?;
    if sealed.format != FORMAT && sealed.format != FORMAT_BEFORE_RENAME {
        return Err(VaultError::Damaged("it is not a vault file".into()));
    }
    if sealed.version > VERSION {
        return Err(VaultError::Damaged(format!(
            "it was written by a newer version of the app (format {})",
            sealed.version
        )));
    }
    if sealed.kdf.algorithm != ALGORITHM {
        return Err(VaultError::Damaged(format!(
            "it names an unknown key derivation ({})",
            sealed.kdf.algorithm
        )));
    }
    // Before any work: `check` (and so `enodix-cli`, before it asks for the
    // password), `unlock` and every reread refuse the same costs.
    if let Err(why) = within_limits(&sealed.kdf.params) {
        return Err(VaultError::Damaged(why.into()));
    }
    if sealed.digest() != sealed.checksum {
        return Err(VaultError::Damaged(
            "its contents do not match its checksum".into(),
        ));
    }
    let salt = unhex(&sealed.salt).filter(|salt| salt.len() >= MIN_SALT_LEN);
    let salt = salt.ok_or_else(|| VaultError::Damaged("its salt is invalid".into()))?;
    Ok((sealed, salt))
}

/// Opens the check (a wrong key fails here) and then the body.
fn open(sealed: &Sealed, key: &[u8; 32]) -> Result<Body, VaultError> {
    let damaged = |what: &str| VaultError::Damaged(what.into());
    let check = unhex(&sealed.check)
        .filter(|check| check.len() == NONCE_LEN + TAG_LEN)
        .ok_or_else(|| damaged("its password check is invalid"))?;
    let nonce = unhex(&sealed.nonce)
        .filter(|nonce| nonce.len() == NONCE_LEN)
        .ok_or_else(|| damaged("its nonce is invalid"))?;
    let body = unhex(&sealed.body).ok_or_else(|| damaged("its body is invalid"))?;
    let header = sealed.header();
    let cipher = cipher(key);
    let unseal = |nonce: &[u8], message: &[u8], purpose: &[u8]| {
        let aad = [&header[..], purpose].concat();
        let nonce = XNonce::try_from(nonce).map_err(|_| chacha20poly1305::Error)?;
        cipher.decrypt(
            &nonce,
            Payload {
                msg: message,
                aad: &aad,
            },
        )
    };
    unseal(&check[..NONCE_LEN], &check[NONCE_LEN..], b"/check")
        .map_err(|_| VaultError::WrongPassword)?;
    let plain = Zeroizing::new(
        unseal(&nonce, &body, b"/body").map_err(|_| damaged("its contents do not open"))?,
    );
    let read: PlainIn =
        serde_json::from_slice(&plain).map_err(|_| damaged("its contents cannot be read"))?;
    let mut body = Body::from_contents(read.contents);
    body.vault = read.vault;
    body.generation = read.generation;
    Ok(body)
}

/// Writes `bytes` to a temporary file beside `path`, flushes it to the disk
/// and renames it over `path`: a reader sees the old file or the new one,
/// never part of one. Each write has a temporary file of its own
/// (`<file>.<process>-<count>.tmp`), so that two copies of the app writing
/// at once never write into the same one.
pub(super) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = PathBuf::from(temporary);
    let written = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        private::file(&mut options);
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename_over(&temporary, path)?;
        sync_folder(path);
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// How long a rename over the vault waits for a program that holds the
/// file without letting it be replaced (Windows: an antivirus scanner
/// looking at it) before the write fails.
#[cfg(windows)]
const HELD_BY_ANOTHER: Duration = Duration::from_secs(3);

/// Renames `from` over `to`. On Windows a rename over a file another
/// program holds open without sharing its deletion is refused (access
/// denied, or a sharing violation) for as long as it holds it: tried again
/// until it lets go, for [`HELD_BY_ANOTHER`].
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        let until = std::time::Instant::now() + HELD_BY_ANOTHER;
        loop {
            match fs::rename(from, to) {
                Err(error)
                    if (error.kind() == std::io::ErrorKind::PermissionDenied
                        || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
                        && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => return other,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)
}

/// Flushes the rename of `path` to the disk where the system needs it
/// asked for (Linux: the folder's entry), so that a power cut after a write
/// reported done does not bring back the file before it. Best effort: the
/// write itself is already whole.
fn sync_folder(path: &Path) {
    #[cfg(unix)]
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(folder) = fs::File::open(folder) {
            let _ = folder.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Removes the temporary files beside the vault at `path` that writes which
/// stopped half way (a power cut, a crash) left: those not changed for
/// [`LEFTOVER_AGE`], so that another copy of the app writing now keeps its
/// own. Older versions named theirs `<file>.tmp`. They hold nothing the
/// vault does not (a write is only done once renamed) and are never read.
fn remove_leftovers(path: &Path) {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let prefix = format!("{}.", name.to_string_lossy());
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        if !(entry_name.starts_with(&prefix) && entry_name.ends_with(".tmp")) {
            continue;
        }
        let stopped = entry
            .metadata()
            .ok()
            .filter(fs::Metadata::is_file)
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= LEFTOVER_AGE);
        if stopped {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

impl CredentialStore for Vault {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        Ok(self
            .body()
            .profiles
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, profile)| profile.clone())
            .collect())
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        Ok(self.body().profiles.get(&key(scope, name)).cloned())
    }

    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        Ok(self
            .body()
            .profiles
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, profile)| ProfileSummary::from(profile))
            .collect())
    }

    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        Ok(self
            .body()
            .profiles
            .get(&key(scope, name))
            .map(ProfileSummary::from))
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.change(|body| {
            if let Some(mut old) = body
                .profiles
                .insert(key(scope, &profile.name), profile.clone())
            {
                old.wipe();
            }
        })
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.change(|body| match body.profiles.remove(&key(scope, name)) {
            Some(mut old) => {
                old.wipe();
                true
            }
            None => false,
        })
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        Ok(self
            .body()
            .secrets
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, (name, _))| name.clone())
            .collect())
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        Ok(self
            .body()
            .secrets
            .get(&key(scope, name))
            .map(|(_, value)| value.clone()))
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.change(|body| {
            if let Some((_, mut old)) = body
                .secrets
                .insert(key(scope, name), (name.to_owned(), value.clone()))
            {
                old.wipe();
            }
        })
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.change(|body| match body.secrets.remove(&key(scope, name)) {
            Some((_, mut old)) => {
                old.wipe();
                true
            }
            None => false,
        })
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        Ok(self.body().contents())
    }

    fn vault_status(&self) -> VaultStatus {
        VaultStatus::Unlocked
    }
}

/// Whether the app's credentials are in a vault, and whether it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultStatus {
    /// No vault file: the keychain is used.
    Off,
    /// A vault file, not unlocked yet: nothing can be read or stored.
    Locked,
    Unlocked,
    /// The vault was on, but its file is gone (#98): nothing can be read
    /// or stored until it is back or the vault is turned off.
    Missing,
}

/// How many logins the keychain holds that are not this copy's
/// ([`ActiveStore::others_in_keychain`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct OtherLogins {
    pub profiles: usize,
    pub secrets: usize,
}

impl OtherLogins {
    fn of(contents: &StoreContents) -> Self {
        Self {
            profiles: contents.profiles.len(),
            secrets: contents.secrets.len(),
        }
    }
}

/// How emptying the keychain went.
enum Emptied {
    All,
    /// A removal failed; the keychain was listed and has every entry.
    Restored(StoreError),
    /// A removal failed and some removed entries could not be put back, or
    /// the keychain does not say what it still has.
    NotRestored(StoreError),
}

/// Whether two profiles are one entry of a store: the same scope and name.
fn same_profile(a: &ScopedProfile, b: &ScopedProfile) -> bool {
    key(&a.scope, &a.profile.name) == key(&b.scope, &b.profile.name)
}

/// [`same_profile`] for named secrets.
fn same_secret(a: &ScopedSecret, b: &ScopedSecret) -> bool {
    key(&a.scope, &a.name) == key(&b.scope, &b.name)
}

/// Whether `all` has each of `some`, with the same value.
fn holds(all: &StoreContents, some: &StoreContents) -> bool {
    some.profiles
        .iter()
        .all(|entry| all.profiles.contains(entry))
        && some.secrets.iter().all(|entry| all.secrets.contains(entry))
}

/// The entries of `some` that `all` has with the same value.
fn held_by(all: &StoreContents, some: &StoreContents) -> Wiping {
    Wiping(StoreContents {
        profiles: some
            .profiles
            .iter()
            .filter(|entry| all.profiles.contains(entry))
            .cloned()
            .collect(),
        secrets: some
            .secrets
            .iter()
            .filter(|entry| all.secrets.contains(entry))
            .cloned()
            .collect(),
    })
}

/// The entries of `contents` that `there` has none of the same name for.
fn missing_from(there: &StoreContents, contents: &StoreContents) -> Wiping {
    Wiping(StoreContents {
        profiles: contents
            .profiles
            .iter()
            .filter(|entry| !there.profiles.iter().any(|kept| same_profile(kept, entry)))
            .cloned()
            .collect(),
        secrets: contents
            .secrets
            .iter()
            .filter(|entry| !there.secrets.iter().any(|kept| same_secret(kept, entry)))
            .cloned()
            .collect(),
    })
}

// One per store, kept in place behind its lock: the unlocked vault's size
// costs nothing.
#[allow(clippy::large_enum_variant)]
enum State {
    Off,
    Locked,
    Unlocked(Vault),
    /// The record says on, the file is gone.
    Missing,
}

/// The keychain of an [`ActiveStore`], and whether it is a real one.
enum Keychain {
    Decided(Box<dyn CredentialStore>, bool),
    /// Asked each time until it gives a keychain, which is then kept: a
    /// keychain that appears later in the run is used from then on (#356).
    Deciding {
        decide: DecideKeychain,
        decided: OnceLock<Box<dyn CredentialStore>>,
    },
}

/// What decides an [`ActiveStore`]'s keychain ([`ActiveStore::deciding`]).
type DecideKeychain = Box<dyn Fn() -> Option<Box<dyn CredentialStore>> + Send + Sync>;

impl Keychain {
    fn decided(store: Box<dyn CredentialStore>, real: bool) -> Self {
        Self::Decided(store, real)
    }

    fn get(&self) -> (&dyn CredentialStore, bool) {
        static NO_KEYCHAIN: NoKeychain = NoKeychain;
        match self {
            Self::Decided(store, real) => (store.as_ref(), *real),
            Self::Deciding { decide, decided } => {
                if let Some(store) = decided.get() {
                    return (store.as_ref(), true);
                }
                match decide() {
                    Some(store) => {
                        // Another thread may have kept one first: that one
                        // is used.
                        let _ = decided.set(store);
                        let store = decided.get().expect("a keychain was just kept");
                        (store.as_ref(), true)
                    }
                    None => (&NO_KEYCHAIN, false),
                }
            }
        }
    }
}

/// What a system without a keychain the app can use has instead: nothing
/// stored, and storing refused until the vault is turned on.
struct NoKeychain;

/// Why [`NoKeychain`] stores nothing.
const NEEDS_VAULT: &str =
    "this system has no keychain the app can use: turn on the vault to store profiles and secrets";

impl CredentialStore for NoKeychain {
    fn list(&self, _scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        Ok(Vec::new())
    }

    fn get(&self, _scope: &str, _name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        Ok(None)
    }

    fn put(&self, _scope: &str, _profile: &CredentialProfile) -> Result<(), StoreError> {
        Err(StoreError(NEEDS_VAULT.into()))
    }

    fn delete(&self, _scope: &str, _name: &str) -> Result<bool, StoreError> {
        Ok(false)
    }

    fn secret_names(&self, _scope: &str) -> Result<Vec<String>, StoreError> {
        Ok(Vec::new())
    }

    fn get_secret(&self, _scope: &str, _name: &str) -> Result<Option<SecretValue>, StoreError> {
        Ok(None)
    }

    fn put_secret(
        &self,
        _scope: &str,
        _name: &str,
        _value: &SecretValue,
    ) -> Result<(), StoreError> {
        Err(StoreError(NEEDS_VAULT.into()))
    }

    fn delete_secret(&self, _scope: &str, _name: &str) -> Result<bool, StoreError> {
        Ok(false)
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        Ok(StoreContents::default())
    }
}

/// The credential store the app uses: the keychain it is given while there
/// is no vault file, the vault once one exists. Owns the unlocked vault, so
/// everything that serves credentials goes through it. On a system without
/// a keychain ([`ActiveStore::without_keychain`]) the vault is the only
/// store: nothing is kept until it is turned on, and it cannot be turned
/// off.
pub struct ActiveStore {
    /// The keychain, or what decides it the first time it is needed
    /// ([`ActiveStore::deciding`]).
    keychain: Keychain,
    vault_file: PathBuf,
    state: RwLock<State>,
    /// The vault's record ([`ActiveStore::with_record`]), if it keeps one.
    record: Option<PathBuf>,
    /// How many times [`ActiveStore::lock`] was called: an unlock that a
    /// lock came in the middle of does not stand (#355).
    locks: AtomicU64,
}

impl fmt::Debug for ActiveStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveStore")
            .field("vault_file", &self.vault_file)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl ActiveStore {
    /// The store over `keychain`, with the vault kept at `vault_file`
    /// ([`vault_file`] of the data folder): locked if that file exists.
    /// Temporary files left beside it by a write that stopped half way are
    /// removed.
    pub fn new(keychain: Box<dyn CredentialStore>, vault_file: impl Into<PathBuf>) -> Self {
        let vault_file = vault_file.into();
        remove_leftovers(&vault_file);
        let state = if Vault::exists(&vault_file) {
            State::Locked
        } else {
            State::Off
        };
        Self {
            keychain: Keychain::decided(keychain, true),
            vault_file,
            state: RwLock::new(state),
            record: None,
            locks: AtomicU64::new(0),
        }
    }

    /// This store, keeping the vault's record at `record`
    /// ([`vault_record_file`] of the local data folder; #98). With no vault
    /// file while the record says the vault is on, the store is
    /// [`VaultStatus::Missing`]: it does not use the keychain in the
    /// vault's place without a word.
    pub fn with_record(mut self, record: impl Into<PathBuf>) -> Self {
        let record = record.into();
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        if matches!(state, State::Off) && matches!(read_record(&record), Recorded::Found(_)) {
            *state = State::Missing;
        }
        self.record = Some(record);
        self
    }

    /// The unlocked vault's file, if it is older than the one last saved on
    /// this computer (the record names the same vault with a higher
    /// counter): it is in use as it is, and the user is told (#98). A file
    /// saved elsewhere since (newer), no record, or a record of another
    /// vault is not older.
    pub fn older_vault_file(&self) -> Option<OlderVaultFile> {
        let record = self.record.as_ref()?;
        let state = self.state();
        let State::Unlocked(vault) = &*state else {
            return None;
        };
        let file = vault.recorded_as();
        match read_record(record) {
            Recorded::Found(here)
                if here.vault == file.vault && here.generation > file.generation =>
            {
                Some(OlderVaultFile {
                    file: file.generation,
                    saved_here: here.generation,
                })
            }
            _ => None,
        }
    }

    /// Takes the unlocked vault's file as the current one (#98): the record
    /// is set to it, so that it is no longer called older. Saving a change
    /// to the vault does the same.
    pub fn accept_vault_file(&self) -> Result<(), VaultError> {
        let state = self.state();
        let vault = unlocked_vault(&state)?;
        if let Some(record) = &self.record {
            write_record(record, &vault.recorded_as());
        }
        Ok(())
    }

    /// The vault turned off while its file is missing (#98): the record is
    /// removed and the keychain used from now on (where there is one).
    /// Refused unless the file is missing.
    pub fn forget_missing_vault(&self) -> Result<(), VaultError> {
        self.notice_vault_turned_on();
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*state, State::Missing) {
            return Err(VaultError::Invalid("the vault file is not missing".into()));
        }
        if let Some(record) = &self.record {
            remove_record(record);
        }
        *state = State::Off;
        Ok(())
    }

    /// After an unlock: the record follows the file unless the file is
    /// older than it (then it stays, and [`older_vault_file`] says so).
    ///
    /// [`older_vault_file`]: Self::older_vault_file
    fn follow_record(&self, vault: &Vault) {
        let Some(record) = &self.record else {
            return;
        };
        let file = vault.recorded_as();
        if let Recorded::Found(here) = read_record(record) {
            if here.vault == file.vault && here.generation > file.generation {
                return;
            }
        }
        if !file.vault.is_empty() {
            write_record(record, &file);
        }
    }

    fn missing(&self) -> VaultError {
        VaultError::Missing(self.vault_file.display().to_string())
    }

    /// The store of a system with no keychain the app can use (see
    /// [`KeychainStore::is_supported`](super::KeychainStore::is_supported)):
    /// the vault at `vault_file` only.
    pub fn without_keychain(vault_file: impl Into<PathBuf>) -> Self {
        Self {
            keychain: Keychain::decided(Box::new(NoKeychain), false),
            ..Self::new(Box::new(NoKeychain), vault_file)
        }
    }

    /// The store whose keychain is the one `decide` gives, or none (as
    /// [`without_keychain`](Self::without_keychain)) if it gives none.
    /// `decide` runs the first time the keychain is needed, not here: on
    /// Linux it looks for the Secret Service, which may take seconds, and
    /// the app's window must not wait for that (#97). Until it gives a
    /// keychain it is asked again each time one is needed, and the first
    /// it gives is kept: a keychain that appears later in the run (a
    /// keyring that started after the app) is used without a restart
    /// (#356). It should answer quickly when asked often (on Linux the
    /// reason for no keychain is kept for a while).
    pub fn deciding(
        decide: impl Fn() -> Option<Box<dyn CredentialStore>> + Send + Sync + 'static,
        vault_file: impl Into<PathBuf>,
    ) -> Self {
        Self {
            keychain: Keychain::Deciding {
                decide: Box::new(decide),
                decided: OnceLock::new(),
            },
            ..Self::new(Box::new(NoKeychain), vault_file)
        }
    }

    /// The keychain (a [`NoKeychain`] where there is none) and whether it
    /// is a real one. Read once per operation, before the state is held
    /// (#356): deciding may look for the Secret Service, which takes
    /// seconds, and the answer may change between two readings (a keychain
    /// that appeared), so an operation passes this one reading along.
    fn keychain(&self) -> (&dyn CredentialStore, bool) {
        self.keychain.get()
    }

    /// Whether there is a keychain to keep credentials while the vault is
    /// off (and to move them back to when it is turned off).
    pub fn has_keychain(&self) -> bool {
        self.keychain().1
    }

    /// Whether nothing can be stored until the vault is turned on: no
    /// keychain and no vault.
    pub fn needs_vault(&self) -> bool {
        !self.has_keychain() && self.status() == VaultStatus::Off
    }

    /// Off, locked or unlocked. A vault file that appeared while this store
    /// used the keychain (another copy of the app turned the vault on)
    /// makes it locked.
    pub fn status(&self) -> VaultStatus {
        self.notice_vault_turned_on();
        match &*self.state() {
            State::Off => VaultStatus::Off,
            State::Locked => VaultStatus::Locked,
            State::Unlocked(_) => VaultStatus::Unlocked,
            State::Missing => VaultStatus::Missing,
        }
    }

    fn state(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// While off: if a vault file is there now, another copy of the app
    /// turned the vault on and moved the keychain's entries into it, so this
    /// store is locked from now on rather than writing to (and reading from)
    /// a keychain nobody else uses. Whether it changed to locked now.
    ///
    /// A plain look, as it is made at every call while off (a planned job
    /// asks for each host's login): a name missing for the moment of
    /// another copy's write is only noticed at the next call, and a change
    /// looks again under the lock ([`with_change`](Self::with_change)).
    fn notice_vault_turned_on(&self) -> bool {
        if !matches!(*self.state(), State::Off | State::Missing) || !present(&self.vault_file) {
            return false;
        }
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*state, State::Off | State::Missing) || !present(&self.vault_file) {
            // This store's own turn on (or the file gone again) came first.
            return false;
        }
        *state = State::Locked;
        true
    }

    /// Unlocks the vault with `password`; it stays unlocked as long as this
    /// store lives. On an unlocked vault the password is still checked, and
    /// the file opened again with it (after another copy of the app changed
    /// the master password, the new one unlocks it here too).
    ///
    /// Then puts right what a turn on cut short left in the keychain (see
    /// [`ActiveStore::turn_on`]): with the vault on, the keychain holds
    /// nothing of this copy's. An entry the vault has too is the vault's
    /// (the copy is the older); one it lacks is moved into it. Only what the
    /// keychain could not give up stays there (said on the standard error;
    /// the unlock stands), to be tried again at the next unlock.
    ///
    /// The key is derived, and the keychain's copies taken back, before the
    /// store's state is held (#355): [`Self::status`] and every other call
    /// answer meanwhile. A [`Self::lock`] in the middle wins: the unlock is
    /// refused, and the vault stays locked.
    pub fn unlock(&self, password: &str) -> Result<(), VaultError> {
        self.notice_vault_turned_on();
        let locks = self.locks.load(Ordering::SeqCst);
        self.vault_to_open()?;
        let vault = Vault::unlock(&self.vault_file, password)?.recorded(self.record.clone());
        self.follow_record(&vault);
        if let Err(error) = self.take_back_keychain_copies(&vault) {
            eprintln!("the vault is unlocked, but the keychain still holds copies of profiles or secrets: {error}");
        }
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        // Looked at again: the vault may have been turned off, or locked,
        // while the key was derived.
        if !matches!(*state, State::Off | State::Missing)
            && self.locks.load(Ordering::SeqCst) != locks
        {
            return Err(VaultError::Invalid(
                "the vault was locked again while it was being unlocked: unlock it again".into(),
            ));
        }
        match *state {
            State::Off => Err(VaultError::NoVault),
            State::Missing => Err(self.missing()),
            State::Unlocked(_) | State::Locked => {
                *state = State::Unlocked(vault);
                // Under the state's lock, as a lock holds it (#355).
                crate::session::resume_remembering();
                Ok(())
            }
        }
    }

    /// Whether there is a vault to unlock (its state, not its file).
    fn vault_to_open(&self) -> Result<(), VaultError> {
        match *self.state() {
            State::Off => Err(VaultError::NoVault),
            State::Missing => Err(self.missing()),
            State::Unlocked(_) | State::Locked => Ok(()),
        }
    }

    /// Locks the unlocked vault again (#96): its key and every profile and
    /// secret read from it are wiped from memory (dropped, overwritten), and
    /// from now on every store call is refused as locked, the credential
    /// agent's included, until [`Self::unlock`]. Whether it was unlocked: a
    /// locked vault stays locked (`Ok(false)`); with the vault off or its
    /// file missing there is nothing to lock.
    pub fn lock(&self) -> Result<bool, VaultError> {
        self.notice_vault_turned_on();
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        // Under the state's lock: an unlock deriving its key now sees it.
        self.locks.fetch_add(1, Ordering::SeqCst);
        // Nothing is remembered until the next unlock (#355), held under
        // the same lock that unlock resumes it under.
        if matches!(*state, State::Locked | State::Unlocked(_)) {
            crate::session::hold_remembering();
        }
        match *state {
            State::Off => Err(VaultError::NoVault),
            State::Missing => Err(self.missing()),
            State::Locked => Ok(false),
            State::Unlocked(_) => {
                // The vault (key and body) is wiped as it is dropped here.
                *state = State::Locked;
                Ok(true)
            }
        }
    }

    /// Moves into `vault` whatever the keychain holds that it lacks, and
    /// empties the keychain: all under the lock, so that no other copy
    /// turns the vault off (filling the keychain) in between.
    fn take_back_keychain_copies(&self, vault: &Vault) -> Result<(), StoreError> {
        let (keychain, real) = self.keychain();
        if !real {
            return Ok(());
        }
        let lock = WriteLock::take(&self.vault_file).map_err(store_error)?;
        let copies = Wiping(keychain.contents()?);
        if copies.0.is_empty() {
            return Ok(());
        }
        let ((), fresh) = vault.change_under(&lock, |body| body.take_lacking(&copies.0))?;
        *vault.body() = fresh;
        Self::remove_moved(keychain, &copies.0)
    }

    /// What the keychain holds that is not this copy's, where that is known
    /// ([`CredentialStore::others`], #519): the logins of the installed app,
    /// seen from a copy with a data folder of its own. Those the copy saved
    /// itself before it had names of its own are among them. None for the
    /// installed app, whose keychain has no others it could tell of.
    pub fn others_in_keychain(&self) -> Result<OtherLogins, StoreError> {
        let (keychain, _) = self.keychain();
        match keychain.others() {
            Some(others) => Ok(OtherLogins::of(&Wiping(others.contents()?).0)),
            None => Ok(OtherLogins::default()),
        }
    }

    /// Moves those logins into the unlocked vault too, which the user asked
    /// for: whoever used them in the keychain finds them there no more. Each
    /// the vault lacks is written into it, and only then are those it holds
    /// removed from the keychain. One the vault has under the same name with
    /// another value is neither changed here nor removed there: which of the
    /// two is right only the user can tell. Returns how many stay for that.
    ///
    /// On a failure to remove, the vault holds them all, and some are still
    /// in the keychain.
    pub fn take_in_others(&self) -> Result<OtherLogins, VaultError> {
        let (keychain, _) = self.keychain();
        let Some(others) = keychain.others() else {
            return Ok(OtherLogins::default());
        };
        let state = self.state();
        let vault = unlocked_vault(&state)?;
        let lock = WriteLock::take(&self.vault_file)?;
        let there = Wiping(others.contents()?);
        if there.0.is_empty() {
            return Ok(OtherLogins::default());
        }
        let (held, fresh) = vault.change_under(&lock, |body| {
            body.take_lacking(&there.0);
            Wiping(body.contents())
        })?;
        *vault.body() = fresh;
        let moved = held_by(&held.0, &there.0);
        Self::remove_from_others(others, &moved.0).map_err(|error| {
            VaultError::Store(StoreError(format!(
                "the vault holds the other profiles and secrets of the keychain too, but some of them are still in the keychain: {error}"
            )))
        })?;
        let (all, taken) = (OtherLogins::of(&there.0), OtherLogins::of(&moved.0));
        Ok(OtherLogins {
            profiles: all.profiles - taken.profiles,
            secrets: all.secrets - taken.secrets,
        })
    }

    /// Removes each of `moved` from `others`, and again if it comes back
    /// ([`remove_moved`](Self::remove_moved)). Anything else there is left
    /// alone: one of the same name with another value was saved meanwhile.
    fn remove_from_others(
        others: &dyn CredentialStore,
        moved: &StoreContents,
    ) -> Result<(), StoreError> {
        let mut removal = super::Removal::from(others);
        let mut refused = None;
        loop {
            let there = Wiping(others.contents()?);
            let left = held_by(&there.0, moved);
            if left.0.is_empty() {
                return Ok(());
            }
            if !removal.again(left.0.profiles.len() + left.0.secrets.len()) {
                return refused.map_or_else(|| super::left_over(&left.0), Err);
            }
            refused = Self::remove_unchanged(others, &left.0).err();
            if let (Some(error), false) = (&refused, removal.retries()) {
                return Err(error.clone());
            }
            removal.settle();
        }
    }

    /// Removes each of `entries` from `others` that is still as it was
    /// listed: another copy of the app may save there at any time, and what
    /// it saves is nowhere else.
    fn remove_unchanged(
        others: &dyn CredentialStore,
        entries: &StoreContents,
    ) -> Result<(), StoreError> {
        for entry in &entries.profiles {
            let there = others.get(&entry.scope, &entry.profile.name)?;
            if there.as_ref() == Some(&entry.profile) {
                others.delete(&entry.scope, &entry.profile.name)?;
            }
        }
        for entry in &entries.secrets {
            let there = others.get_secret(&entry.scope, &entry.name)?;
            if there.as_ref() == Some(&entry.value) {
                others.delete_secret(&entry.scope, &entry.name)?;
            }
        }
        Ok(())
    }

    /// Removes `moved`, which the vault holds, from `keychain` and lists it
    /// again: it must be empty (a delete that says done is not taken at its
    /// word). Where a removal can be undone a moment later (Windows, #464)
    /// what came back is removed again, for a bounded time; an entry that
    /// is not one of `moved` never is: another program saved it meanwhile,
    /// and the vault does not have it.
    fn remove_moved(
        keychain: &dyn CredentialStore,
        moved: &StoreContents,
    ) -> Result<(), StoreError> {
        let mut removal = super::Removal::from(keychain);
        let mut left = Wiping(moved.clone());
        let mut refused = None;
        loop {
            let ours = holds(moved, &left.0);
            if !ours || !removal.again(left.0.profiles.len() + left.0.secrets.len()) {
                return refused.map_or_else(|| super::left_over(&left.0), Err);
            }
            refused = Self::remove_each(keychain, &left.0).err();
            if let (Some(error), false) = (&refused, removal.retries()) {
                return Err(error.clone());
            }
            removal.settle();
            left = Wiping(keychain.contents()?);
            if left.0.is_empty() {
                return Ok(());
            }
        }
    }

    /// Removes each of `entries` up to the first that is refused.
    fn remove_each(
        keychain: &dyn CredentialStore,
        entries: &StoreContents,
    ) -> Result<(), StoreError> {
        for entry in &entries.profiles {
            keychain.delete(&entry.scope, &entry.profile.name)?;
        }
        for entry in &entries.secrets {
            keychain.delete_secret(&entry.scope, &entry.name)?;
        }
        Ok(())
    }

    /// Turns the vault on: creates it with `password` (typed twice, the
    /// second time as `repeated`), copies every profile and secret of every
    /// scope this copy has in the keychain into it, reads them back, and
    /// only then removes them from the keychain. Those of other copies stay
    /// there ([`others_in_keychain`](Self::others_in_keychain)). On a
    /// failure the keychain keeps everything it had and there is no vault
    /// file; only if the keychain can neither remove nor take back its
    /// entries is the vault kept (and used), as the one place that has them
    /// all. The vault is unlocked afterwards.
    ///
    /// The order, and what a crash at each point leaves: the vault file is
    /// written whole beside its place, flushed to the disk and renamed into
    /// it, read back, and only then is anything removed from the keychain;
    /// afterwards the keychain is listed again and must be empty. A crash
    /// before the rename leaves the keychain in use with everything (and a
    /// temporary file, removed at a later start); after it, the vault with
    /// everything and copies still in the keychain, which the next unlock
    /// takes back ([`ActiveStore::unlock`]). The keychain is never emptied
    /// before the vault holding its entries is on the disk.
    ///
    /// Two copies turning it on at once make one vault: the second is
    /// refused with [`VaultError::AlreadyExists`] (and is locked).
    pub fn turn_on(&self, password: &str, repeated: &str) -> Result<(), VaultError> {
        check_new_password(password, repeated)?;
        let (keychain, _) = self.keychain();
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*state, State::Off) {
            return Err(VaultError::AlreadyExists);
        }
        make_folder(&self.vault_file)?;
        let vault = Vault::keyed(&self.vault_file, password, KdfParams::default())?
            .recorded(self.record.clone());
        let lock = WriteLock::take(&self.vault_file)?;
        if present(&self.vault_file) {
            return Err(VaultError::AlreadyExists);
        }
        let contents = Wiping(keychain.contents()?.sorted());
        *vault.body() = Body::from_contents(contents.0.clone());
        vault.write_new(&lock)?;
        let undo = |error: VaultError| {
            let _ = fs::remove_file(&self.vault_file);
            error
        };
        let read_back = Wiping(vault.reread(&lock).map_err(undo)?.contents().sorted());
        if read_back.0 != contents.0 {
            return Err(undo(VaultError::Io(
                "what was read back from the vault differs from what was written".into(),
            )));
        }
        match Self::empty_keychain(keychain, &contents.0) {
            Emptied::All => {}
            Emptied::Restored(error) => {
                return Err(undo(VaultError::Store(StoreError(format!(
                    "cannot remove the profiles and secrets from the keychain, so they stay there: {error}"
                )))))
            }
            Emptied::NotRestored(error) => {
                *state = State::Unlocked(vault);
                return Err(VaultError::Store(StoreError(format!(
                    "cannot remove every profile and secret from the keychain ({error}), nor make sure that those removed are back; the vault, which holds them all, is kept and in use, and some may still be in the keychain too"
                ))));
            }
        }
        *state = State::Unlocked(vault);
        Ok(())
    }

    /// Removes `contents` from `keychain` ([`remove_moved`](Self::remove_moved)).
    /// On a failure puts back what is not there any more, so that the
    /// keychain is complete again ([`put_back`](Self::put_back)).
    fn empty_keychain(keychain: &dyn CredentialStore, contents: &StoreContents) -> Emptied {
        match Self::remove_moved(keychain, contents) {
            Ok(()) => Emptied::All,
            Err(error) if Self::put_back(keychain, contents) => Emptied::Restored(error),
            Err(error) => Emptied::NotRestored(error),
        }
    }

    /// Puts each of `contents` that `keychain` does not list back into it,
    /// whatever its removal said, and lists it again once a change that is
    /// undone shows; whether every one is there. An entry that is there is
    /// left as it is: it came back, or another program saved it. Ends at the
    /// first call that fails: one that hangs takes seconds, and the vault is
    /// kept then, with everything.
    fn put_back(keychain: &dyn CredentialStore, contents: &StoreContents) -> bool {
        if contents.is_empty() {
            return true;
        }
        let Ok(there) = keychain.contents().map(Wiping) else {
            return false;
        };
        let gone = missing_from(&there.0, contents);
        if gone.0.is_empty() {
            return true;
        }
        let put = || {
            for entry in &gone.0.profiles {
                keychain.put(&entry.scope, &entry.profile)?;
            }
            for entry in &gone.0.secrets {
                keychain.put_secret(&entry.scope, &entry.name, &entry.value)?;
            }
            std::thread::sleep(keychain.settles_within());
            keychain.contents().map(Wiping)
        };
        // Those put back as they were put, not an older value of theirs.
        put().is_ok_and(|now| missing_from(&now.0, contents).0.is_empty() && holds(&now.0, &gone.0))
    }

    /// Changes the master password of the unlocked vault: `current` must
    /// open it, and the new one is typed twice (`password`, `repeated`).
    /// The file is sealed again with a new salt and key (the same
    /// key-derivation cost) and replaced atomically, so on a failure the
    /// old password still opens it. Afterwards only the new one does.
    pub fn change_password(
        &self,
        current: &str,
        password: &str,
        repeated: &str,
    ) -> Result<(), VaultError> {
        check_new_password(password, repeated)?;
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        let kdf = unlocked_vault(&state)?.kdf();
        // The keys first (the slow part), then the lock: what is sealed
        // again is the file as it is then, other copies' changes included.
        let opened = Vault::unlock(&self.vault_file, current)?;
        let renewed = Vault::keyed(&self.vault_file, password, kdf)?;
        let lock = WriteLock::take(&self.vault_file)?;
        let mut fresh = opened.reread(&lock)?;
        fresh.advance();
        let renewed = renewed.recorded(self.record.clone());
        renewed.write(&lock, &fresh)?;
        drop(lock);
        *renewed.body() = fresh;
        *state = State::Unlocked(renewed);
        Ok(())
    }

    /// Turns the vault off: refused with [`VaultError::NoKeychain`] without
    /// a keychain; `password` (the master password, asked again) must open
    /// it; every profile and secret of every scope is copied to
    /// the keychain, read back, and only then is the vault file removed.
    /// On a failure the vault stays, unlocked and in use, and the keychain
    /// is put back as it was (what it had of its own under the same names
    /// included); the error says if that could not be done in full. An
    /// entry the keychain cannot hold (a Windows credential holds 2,560
    /// bytes) is named before anything is moved.
    ///
    /// The order, and what a crash at each point leaves: the keychain is
    /// filled and read back, then the vault file removed. A crash before
    /// the removal leaves the vault on, with everything, and copies in the
    /// keychain, which the next unlock takes back; after it, the keychain
    /// with everything.
    pub fn turn_off(&self, password: &str) -> Result<(), VaultError> {
        let (keychain, real) = self.keychain();
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        unlocked_vault(&state)?;
        if !real {
            return Err(VaultError::NoKeychain);
        }
        let opened = Vault::unlock(&self.vault_file, password)?;
        let lock = WriteLock::take(&self.vault_file)?;
        let contents = Wiping(opened.reread(&lock)?.contents());
        keychain.check_fits(&contents.0).map_err(|error| {
            VaultError::Store(StoreError(format!(
                "{error}; nothing was moved, and the vault stays on"
            )))
        })?;
        let before = Wiping(keychain.contents()?);
        let mut undo = Wiping::default();
        let mut added = Wiping::default();
        let moved =
            Self::fill_keychain(keychain, &contents.0, &before.0, &mut undo.0, &mut added.0);
        let result = match moved {
            Ok(()) => match fs::remove_file(&self.vault_file) {
                Ok(()) => Ok(()),
                Err(error) => Err(format!("cannot remove the vault file: {error}")),
            },
            Err(error) => Err(format!(
                "cannot move the profiles and secrets back to the keychain: {error}"
            )),
        };
        let result = match result {
            Ok(()) => {
                if let Some(record) = &self.record {
                    remove_record(record);
                }
                *state = State::Off;
                Ok(())
            }
            Err(error) if Self::restore_keychain(keychain, &undo.0, &added.0) => Err(VaultError::Store(
                StoreError(format!("{error}; the vault stays on and the keychain is as it was")),
            )),
            Err(error) => Err(VaultError::Store(StoreError(format!(
                "{error}; the vault stays on, holding them all, but the keychain could not be put back as it was"
            )))),
        };
        result
    }

    /// Puts `contents` into the keychain and reads them back, once a change
    /// that is undone shows ([`CredentialStore::settles_within`]): the vault
    /// file goes after this. Notes, for each entry before putting it, the
    /// keychain's own of that name (from `before`) in `undo`, or the entry
    /// in `added` if it had none.
    fn fill_keychain(
        keychain: &dyn CredentialStore,
        contents: &StoreContents,
        before: &StoreContents,
        undo: &mut StoreContents,
        added: &mut StoreContents,
    ) -> Result<(), StoreError> {
        for entry in &contents.profiles {
            match before.profiles.iter().find(|old| same_profile(old, entry)) {
                Some(old) => undo.profiles.push(old.clone()),
                None => added.profiles.push(entry.clone()),
            }
            keychain.put(&entry.scope, &entry.profile)?;
        }
        for entry in &contents.secrets {
            match before.secrets.iter().find(|old| same_secret(old, entry)) {
                Some(old) => undo.secrets.push(old.clone()),
                None => added.secrets.push(entry.clone()),
            }
            keychain.put_secret(&entry.scope, &entry.name, &entry.value)?;
        }
        std::thread::sleep(keychain.settles_within());
        let now = Wiping(keychain.contents()?);
        if !holds(&now.0, contents) {
            return Err(StoreError(
                "what was read back from the keychain differs from what was written".into(),
            ));
        }
        Ok(())
    }

    /// Takes `added` out of the keychain and puts `undo` back; whether
    /// all of it worked.
    fn restore_keychain(
        keychain: &dyn CredentialStore,
        undo: &StoreContents,
        added: &StoreContents,
    ) -> bool {
        let mut restored = true;
        for entry in &added.profiles {
            restored &= keychain.delete(&entry.scope, &entry.profile.name).is_ok();
        }
        for entry in &added.secrets {
            restored &= keychain.delete_secret(&entry.scope, &entry.name).is_ok();
        }
        for entry in &undo.profiles {
            restored &= keychain.put(&entry.scope, &entry.profile).is_ok();
        }
        for entry in &undo.secrets {
            restored &= keychain
                .put_secret(&entry.scope, &entry.name, &entry.value)
                .is_ok();
        }
        restored
    }

    /// Starts over after a forgotten master password: deletes the locked
    /// vault, with every profile and secret in it, and goes back to the
    /// keychain. Refused while the vault is unlocked (turning it off keeps
    /// what it holds). Whatever the keychain still holds (copies a turn on
    /// cut short left) goes first, so that none comes back after a start
    /// over whose warning calls them all gone; if it cannot all go, the
    /// vault is not deleted either.
    pub fn start_over(&self) -> Result<(), VaultError> {
        let (keychain, _) = self.keychain();
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        match &*state {
            State::Off => return Err(VaultError::NoVault),
            State::Missing => return Err(self.missing()),
            State::Unlocked(_) => return Err(VaultError::Invalid(
                "the vault is unlocked: turn it off instead, which keeps its profiles and secrets"
                    .into(),
            )),
            State::Locked => {}
        }
        let _lock = WriteLock::take(&self.vault_file)?;
        keychain.remove_everything().map_err(|error| {
            VaultError::Store(StoreError(format!(
                "cannot remove the copies of profiles and secrets the keychain still holds ({error}), so the vault was not deleted"
            )))
        })?;
        match fs::remove_file(&self.vault_file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(VaultError::Io(error.to_string())),
        }
        if let Some(record) = &self.record {
            remove_record(record);
        }
        *state = State::Off;
        Ok(())
    }

    fn with<T>(
        &self,
        use_store: impl FnOnce(&dyn CredentialStore) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if self.notice_vault_turned_on() {
            return Err(StoreError(TURNED_ON.into()));
        }
        // Before the state is held: deciding may take seconds (#356).
        let (keychain, _) = self.keychain();
        match &*self.state() {
            State::Off => use_store(keychain),
            State::Locked => Err(StoreError(VaultError::Locked.to_string())),
            State::Unlocked(vault) => use_store(vault),
            State::Missing => Err(StoreError(self.missing().to_string())),
        }
    }

    /// [`with`](Self::with) for a change. While off, the keychain is
    /// changed under the vault's lock, the vault file looked for again
    /// first: another copy turning the vault on holds the lock from listing
    /// the keychain to emptying it, so a save in between would be left out
    /// of its move. (Where no lock file can be made, no vault can be
    /// written either, and the save goes ahead.)
    fn with_change<T>(
        &self,
        change: impl FnOnce(&dyn CredentialStore) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if self.notice_vault_turned_on() {
            return Err(StoreError(TURNED_ON.into()));
        }
        // Before the state is held, and once: deciding may take seconds,
        // and a keychain that appeared in between must not be written
        // without the lock (#356).
        let (keychain, real) = self.keychain();
        match &*self.state() {
            State::Off if real => {
                let _lock = WriteLock::take(&self.vault_file).ok();
                if present(&self.vault_file) {
                    return Err(StoreError(TURNED_ON.into()));
                }
                change(keychain)
            }
            State::Off => change(keychain),
            State::Locked => Err(StoreError(VaultError::Locked.to_string())),
            State::Unlocked(vault) => change(vault),
            State::Missing => Err(StoreError(self.missing().to_string())),
        }
    }
}

impl CredentialStore for ActiveStore {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.with(|store| store.list(scope))
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        self.with(|store| store.get(scope, name))
    }

    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        self.with(|store| store.summaries(scope))
    }

    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        self.with(|store| store.summary(scope, name))
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.with_change(|store| store.put(scope, profile))
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.with_change(|store| store.delete(scope, name))
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.with(|store| store.secret_names(scope))
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.with(|store| store.get_secret(scope, name))
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.with_change(|store| store.put_secret(scope, name, value))
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.with_change(|store| store.delete_secret(scope, name))
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        self.with(|store| store.contents())
    }

    fn vault_status(&self) -> VaultStatus {
        self.status()
    }
}
