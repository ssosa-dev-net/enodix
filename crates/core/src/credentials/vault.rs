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
//!
//! **No older login wins over a newer one without a word** (#520):
//!
//! - An unlocked vault looks at its file before each login it gives out, and
//!   reads it again when another copy saved it since ([`Vault`]). A change is
//!   made to what the file holds then, under the lock, and to an entry as the
//!   file has it ([`CredentialStore::as_one_change`]). A file older than what
//!   is in memory (a backup put back meanwhile) is neither read from nor
//!   written to, until the user took it as the current one.
//! - With the vault on, the keychain should hold nothing of this copy's. What
//!   it still has is known to be the older copy only while a turn on that was
//!   cut short is under way (the record says so), or where it was kept beside
//!   an older file (below). In every other case (a vault file that came back,
//!   from a backup or another computer) the two may each be the newer one: a
//!   login that both have, with another value, stays in both, and is given to
//!   nobody until the user chose ([`ActiveStore::keep_logins`]).
//! - Beside a file older than the one last saved here, the keychain keeps what
//!   it has (#609): the newer file may come back, without what was moved into
//!   the older one. The older file lists what is kept ([`Body::kept`]) and the
//!   record names that list. Once the user takes that file as the current one, those
//!   in the keychain are the older copies, whatever became of them in the
//!   vault, and are removed; any other file has not that list, and is compared
//!   with them as ever.
//! - Where that comparison is still to be made because the keychain cannot be
//!   read, no login of such a vault is given out either
//!   ([`ActiveStore::withheld`]).
//!
//! A lock takes effect at once: a login is read from the file without holding
//! the store, as a share that stopped answering may keep that read waiting.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant, SystemTime};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::vault_offer::VaultOffer;
use super::{
    key, CredentialProfile, CredentialStore, MemoryStore, OneChange, ProfileAuth, ProfileSummary,
    ScopedProfile, ScopedSecret, SecretValue, StoreContents, StoreError,
};
use crate::data_folders::rename_patiently;
use crate::logging::hex;
use crate::policy::Forbidden;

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
    /// This vault holds everything the keychain had when it was turned on,
    /// and the keychain is not emptied yet (#520): what it still has is the
    /// older copy. Gone once the keychain is empty. A record without it says
    /// nothing of the keychain, so it is always safe to leave out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    turning_on: bool,
    /// The keychain keeps what the vault's file lists, as that file is an
    /// older one (#609): the id of that list ([`Body::kept`]). As safe to
    /// leave out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keeping: Option<String>,
    /// Whether the keychain here may have newer logins than this vault.
    #[serde(default, skip_serializing_if = "Compared::is_done")]
    compared: Compared,
}

/// Whether a vault was compared with the keychain (#520), which may have
/// newer logins if the vault's file came when no vault was on here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Compared {
    /// It was, and there is nothing left to choose; or the vault has been on
    /// here ever since it was turned on.
    #[default]
    Done,
    /// Not yet, or the two differ in what the user has yet to choose.
    Owed,
    /// Not yet, as there was no keychain. The vault's logins are used until
    /// there is one.
    NoKeychain,
}

impl Compared {
    fn is_done(&self) -> bool {
        *self == Self::Done
    }

    /// Once the two were compared, and there is something `to_choose` or not.
    fn leaving(to_choose: bool) -> Self {
        if to_choose {
            Self::Owed
        } else {
            Self::Done
        }
    }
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

/// The record at `path`, if it is of the vault with the id `vault`.
fn record_of(path: &Path, vault: &str) -> Option<Record> {
    match read_record(path) {
        Recorded::Found(record) if record.vault == vault => Some(record),
        _ => None,
    }
}

/// Writes at `path` that the vault with the id `vault` was saved for the
/// `generation`th time. What else its record says still holds.
fn record_save(path: &Path, vault: &str, generation: u64) {
    let before = record_of(path, vault);
    write_record(
        path,
        &Record {
            vault: vault.to_owned(),
            generation,
            turning_on: before.as_ref().is_some_and(|record| record.turning_on),
            keeping: before.as_ref().and_then(|record| record.keeping.clone()),
            compared: before.map_or(Compared::Done, |record| record.compared),
        },
    );
}

/// Removes the record. One that cannot be removed is emptied, which says as
/// little ([`Recorded::Unreadable`]).
fn remove_record(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            fs::write(path, b"").map_err(|_| {
                StoreError(format!(
                    "cannot remove the vault's record ({}): {error}",
                    path.display()
                ))
            })
        }
        _ => Ok(()),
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

/// A temporary file and a write take no longer than this to look different
/// from the file before them: some file systems keep times to two seconds.
const FILE_TIMES_TELL: Duration = Duration::from_secs(3);
/// A keychain that could not be read is asked again for the comparison with
/// the vault (#520) after this long, by whoever needs a login then.
const COMPARE_AGAIN: Duration = Duration::from_secs(30);

/// Why a change to an unlocked vault whose file was sealed again under
/// another key was refused.
const REPLACED: &str = "the vault's master password was changed (perhaps by another copy of the app) since it was unlocked here: this change was not saved; unlock it again with the master password it has now";
/// Why nothing is read from it either (#520): the file may hold newer logins
/// than were read here.
const LOCKED_AGAIN: &str = "the vault is locked: its master password was changed (perhaps by another copy of the app) since it was unlocked here; unlock it with the master password it has now";
/// Why a change to an unlocked vault whose file is gone was refused.
const TURNED_OFF: &str = "the vault was turned off (perhaps by another copy of the app) since it was unlocked here, and its profiles and secrets moved to the keychain: this change was not saved; save it again to keep it in the keychain";
/// Why a change to an unlocked vault whose file cannot be reached was refused.
const OUT_OF_REACH: &str = "the vault file cannot be found now (a drive or a share that is not there?): this change was not saved; make it again once the file is back";
/// Why nothing is read from an unlocked vault whose file is gone.
const TURNED_OFF_SINCE: &str = "the vault was turned off (perhaps by another copy of the app) since it was unlocked here, and its profiles and secrets moved to the keychain";
/// Why a change to an unlocked vault whose file is older than what was read
/// from it was refused (#520).
const PUT_BACK_OLDER: &str = "the vault file was replaced by an older one since it was unlocked here (a backup put back, or a copy that has not caught up): this change was not saved, as it would lose what was saved in between; lock the vault and unlock it to go on with the older file, or put the newer one back";
/// Why the vault is not turned off while there are logins to choose (#520).
const CHOOSE_FIRST: &str = "the vault and the system's keychain have different values for some logins: choose which to keep first; nothing was moved, and the vault stays on";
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
        hex(hash.finalize())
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
    /// How many times the vault was saved (0 before #98), without what was
    /// moved into an older file unasked ([`Vault::save_as_older`]).
    generation: u64,
    /// The file this was read from, if it is still that one as long as it
    /// looks the same ([`Seen::settled`]).
    seen: Option<Seen>,
    /// What the keychain has under a name of `profiles` or `secrets` with
    /// another value, until the user chose between the two (#520).
    undecided: Wiping,
    /// What the turn on of this vault moved into it. Of use while the
    /// keychain is not emptied ([`Record::turning_on`]): what it still has of
    /// these is the older copy, also of one deleted or renamed here since.
    moved: Names,
    /// What the keychain kept beside this file, an older one, which has it
    /// too ([`Record::keeping`]).
    kept: Option<Kept>,
}

/// What a keychain kept beside an older file (#609).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// Made for this list, and in the record of the computer whose keychain it
    /// is about: the file may be read on another one, or come back when the
    /// list no longer holds.
    id: String,
    names: Names,
}

impl Kept {
    /// Whether it is the list that `known`, the vault's record, speaks of.
    fn is_ours(&self, known: Option<&Record>) -> bool {
        known.is_some_and(|record| record.keeping.as_ref() == Some(&self.id))
    }
}

/// Names of profiles and secrets, as the contents' keys have them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Names {
    profiles: BTreeSet<(String, String)>,
    secrets: BTreeSet<(String, String)>,
}

impl Names {
    fn of(contents: &StoreContents) -> Self {
        Self {
            profiles: contents
                .profiles
                .iter()
                .map(|entry| key(&entry.scope, &entry.profile.name))
                .collect(),
            secrets: contents
                .secrets
                .iter()
                .map(|entry| key(&entry.scope, &entry.name))
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.profiles.is_empty() && self.secrets.is_empty()
    }

    /// Those of `contents` with one of these names.
    fn among(&self, contents: &StoreContents) -> Wiping {
        Wiping(StoreContents {
            profiles: contents
                .profiles
                .iter()
                .filter(|entry| {
                    self.profiles
                        .contains(&key(&entry.scope, &entry.profile.name))
                })
                .cloned()
                .collect(),
            secrets: contents
                .secrets
                .iter()
                .filter(|entry| self.secrets.contains(&key(&entry.scope, &entry.name)))
                .cloned()
                .collect(),
        })
    }
}

/// How the vault's file looked when it was read: while it still looks so,
/// nobody has saved it since, and it need not be read again (#520).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    modified: SystemTime,
    len: u64,
}

impl Seen {
    fn of(metadata: &fs::Metadata) -> Option<Self> {
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }

    /// None if the file was written so shortly before `now` that a later
    /// write could leave it looking the same: it is read again each time
    /// until it is old enough.
    fn settled(self, now: SystemTime) -> Option<Self> {
        let age = now.duration_since(self.modified).ok()?;
        (age > FILE_TIMES_TELL).then_some(self)
    }
}

/// The sealed body as written: the contents, the vault's id and counter.
#[derive(Serialize)]
struct PlainOut<'a> {
    vault: &'a str,
    generation: u64,
    #[serde(skip_serializing_if = "Names::is_empty")]
    moved: &'a Names,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept: Option<&'a Kept>,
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
    #[serde(default)]
    moved: Names,
    #[serde(default)]
    kept: Option<Kept>,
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
        // The file it was read from is replaced by the save.
        self.seen = None;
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

    /// Whether this is an older state than the one that `known`, this vault's
    /// record, says was last saved here.
    fn is_behind(&self, known: Option<&Record>) -> bool {
        known.is_some_and(|record| record.generation > self.generation)
    }

    /// The names of what the keychain is known to have the older copy of.
    fn known_older(&self, known: Option<&Record>) -> Vec<&Names> {
        let turning_on = known.is_some_and(|record| record.turning_on);
        // Not until the user took this file as the current one.
        let kept = self
            .kept
            .as_ref()
            .filter(|kept| kept.is_ours(known) && !self.is_behind(known));
        let moved = turning_on.then_some(&self.moved);
        moved
            .into_iter()
            .chain(kept.map(|kept| &kept.names))
            .collect()
    }

    /// Puts each of `contents` in, in the place of the one of its name.
    fn replace(&mut self, contents: &StoreContents) {
        for entry in &contents.profiles {
            self.profiles.insert(
                key(&entry.scope, &entry.profile.name),
                entry.profile.clone(),
            );
        }
        for entry in &contents.secrets {
            self.secrets.insert(
                key(&entry.scope, &entry.name),
                (entry.name.clone(), entry.value.clone()),
            );
        }
    }

    /// Those of `contents` that this has under the same name with another
    /// value: two logins of which one is the right one.
    fn differing(&self, contents: &StoreContents) -> Wiping {
        Wiping(StoreContents {
            profiles: contents
                .profiles
                .iter()
                .filter(|entry| {
                    self.profiles
                        .get(&key(&entry.scope, &entry.profile.name))
                        .is_some_and(|here| !same_login(here, &entry.profile))
                })
                .cloned()
                .collect(),
            secrets: contents
                .secrets
                .iter()
                .filter(|entry| {
                    self.secrets
                        .get(&key(&entry.scope, &entry.name))
                        .is_some_and(|(_, here)| *here != entry.value)
                })
                .cloned()
                .collect(),
        })
    }

    /// Refuses the profile or secret `name` while the user has yet to choose
    /// between the vault's and the keychain's.
    fn decided(&self, kind: LoginKind, scope: &str, name: &str) -> Result<(), StoreError> {
        let wanted = key(scope, name);
        let undecided = &self.undecided.0;
        let waits = match kind {
            LoginKind::Profile => undecided
                .profiles
                .iter()
                .any(|entry| key(&entry.scope, &entry.profile.name) == wanted),
            LoginKind::Secret => undecided
                .secrets
                .iter()
                .any(|entry| key(&entry.scope, &entry.name) == wanted),
        };
        if waits {
            return Err(StoreError(format!(
                "the {kind} {name} is in the vault and in the system's keychain with different values, and which one is right was not chosen yet: choose in the app (Settings, Vault)"
            )));
        }
        Ok(())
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
///
/// What is read is what the file holds (#520): before each read the file is
/// looked at, and read again if another handle saved it since. Its counter
/// tells: a file with a lower one (a backup put back) is not taken in, and a
/// change is refused rather than made to it, unless the user took that file
/// as the current one in another copy of the app (the record says so). A file
/// that cannot be read now, or is damaged, tells of nothing newer: what was
/// read before still counts.
/// A vault that was turned off, or sealed under another master password, ends
/// the reading: what it held last is out of sight.
///
/// The lock is taken before the contents' mutex, never while holding it.
pub struct Vault {
    path: PathBuf,
    /// None once it is closed ([`Vault::close`]).
    key: Mutex<Option<Zeroizing<[u8; 32]>>>,
    kdf: KdfParams,
    salt: Vec<u8>,
    body: Mutex<Body>,
    /// Where its record is written at each save, if anywhere (#98).
    record: Option<PathBuf>,
    comparison: Comparison,
}

/// The comparison of an unlocked vault with what the keychain still has
/// (#520), as far as it is still to be made.
#[derive(Default)]
struct Comparison {
    owed: AtomicBool,
    /// When it was last tried in vain. Held by whoever makes it, so that a
    /// login asked for meanwhile waits for the outcome.
    tried: Mutex<Option<Instant>>,
    /// Why no login is given out until it was made, if so.
    withheld: Mutex<Option<String>>,
    /// The keychain keeps something beside the older file in use (#609): to
    /// be compared again once that file is not the one in use any more, or is
    /// the current one.
    keeps: AtomicBool,
}

impl Comparison {
    fn tried(&self) -> MutexGuard<'_, Option<Instant>> {
        self.tried.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn withheld(&self) -> MutexGuard<'_, Option<String>> {
        self.withheld.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_owed(&self) -> bool {
        self.owed.load(Ordering::SeqCst)
    }

    /// Made, or not (with why, if no login is to be given out).
    fn note(&self, owed: bool, withheld: Option<String>) {
        self.owed.store(owed, Ordering::SeqCst);
        *self.withheld() = withheld;
    }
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
            key: Mutex::new(Some(key)),
            kdf,
            salt,
            body: Mutex::new(Body::default()),
            record: None,
            comparison: Comparison::default(),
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
        let file = read_sealed(path, None)?;
        let kdf = file.sealed.kdf.params;
        let key = derive_key(password, &kdf, &file.salt)?;
        let body = open(&file, &key)?;
        Ok(Self {
            path: path.to_path_buf(),
            key: Mutex::new(Some(key)),
            kdf,
            salt: file.salt,
            body: Mutex::new(body),
            record: None,
            comparison: Comparison::default(),
        })
    }

    /// The key-derivation cost this vault's file was written with.
    pub fn kdf(&self) -> KdfParams {
        self.kdf
    }

    fn body(&self) -> MutexGuard<'_, Body> {
        self.body.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn held_key(&self) -> MutexGuard<'_, Option<Zeroizing<[u8; 32]>>> {
        self.key.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of the key, wiped when dropped. [`VaultError::Locked`] once
    /// this vault is closed.
    fn key(&self) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.held_key().clone().ok_or(VaultError::Locked)
    }

    fn is_closed(&self) -> bool {
        self.held_key().is_none()
    }

    /// Wipes the key and all that was read, now, whoever may still be using
    /// this vault (waiting for its file, say): from here on it gives out
    /// nothing and saves nothing.
    fn close(&self) {
        // The key first: whoever puts contents in looks at it while holding
        // them, so none come in after they were wiped.
        *self.held_key() = None;
        *self.body() = Body::default();
    }

    /// The contents, with what another copy of the app saved since taken in:
    /// what every read is made on (#520).
    fn current(&self) -> Result<MutexGuard<'_, Body>, StoreError> {
        self.refresh().map_err(|error| match error {
            VaultError::NoVault => StoreError(TURNED_OFF_SINCE.into()),
            _ => StoreError(LOCKED_AGAIN.into()),
        })?;
        let body = self.body();
        if self.is_closed() {
            return Err(store_error(VaultError::Locked));
        }
        Ok(body)
    }

    /// Reads the file again if it is not as it was when last read, and takes
    /// its contents in unless they are older. An error only where the vault
    /// is not the one unlocked any more: turned off ([`VaultError::NoVault`]),
    /// or sealed under another master password ([`VaultError::Invalid`]).
    fn refresh(&self) -> Result<(), VaultError> {
        let seen = self.body().seen;
        let now = fs::metadata(&self.path).ok().as_ref().and_then(Seen::of);
        if seen.is_some() && seen == now {
            return Ok(());
        }
        // Without the contents' mutex: a file missing for a moment waits for
        // its writer, which may be another thread of this one.
        match self.reread(None) {
            Ok(fresh) => {
                let generation = fresh.generation;
                if self.take_in(fresh) {
                    self.note_seen(generation);
                }
                Ok(())
            }
            Err(VaultError::NoVault) if self.recorded_on() => Ok(()),
            Err(gone @ (VaultError::NoVault | VaultError::Invalid(_))) => Err(gone),
            Err(_) => Ok(()),
        }
    }

    /// Whether the record says that a vault is on. With the file gone it was
    /// not turned off on this computer then, which takes the record away
    /// too: a drive that is not there now, say.
    fn recorded_on(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|record| matches!(read_record(record), Recorded::Found(_)))
    }

    /// Takes in `fresh`, read from the file, unless what is held is newer:
    /// saved here since it was read, or the file is an older one. Whether it
    /// is one saved since what was held.
    fn take_in(&self, fresh: Body) -> bool {
        let held = self.body().generation;
        let accepted = held > fresh.generation && self.is_accepted(&fresh);
        let mut held = self.body();
        if self.is_closed() {
            return false;
        }
        let newer = fresh.generation > held.generation;
        if accepted || fresh.generation >= held.generation {
            Self::adopt(&mut held, fresh);
        }
        // An older one is read again each time: the user may take it as the
        // current one in another copy, which changes only the record (#591).
        newer
    }

    /// Whether `fresh`, an older state of this vault than the one held here,
    /// is the current one all the same: the record says that nothing newer
    /// was saved, so the user took the older file as it is, in another copy
    /// of the app ([`ActiveStore::accept_vault_file`]).
    fn is_accepted(&self, fresh: &Body) -> bool {
        let vault = fresh.vault.as_deref().unwrap_or_default();
        self.record
            .as_ref()
            .and_then(|record| record_of(record, vault))
            .is_some_and(|record| record.generation <= fresh.generation)
    }

    /// [`take_in`](Self::take_in) of what was read under the lock. The record
    /// then says that it was saved, or an older file put back later would pass
    /// for one that the user accepted ([`is_accepted`](Self::is_accepted)).
    fn take_in_under(&self, _lock: &WriteLock, fresh: Body) {
        let generation = fresh.generation;
        if self.take_in(fresh) {
            self.note(|record| record.generation = record.generation.max(generation));
        }
    }

    /// Notes what the keychain has beside this vault's, for the user to
    /// choose.
    fn set_undecided(&self, undecided: Wiping) {
        let mut held = self.body();
        if !self.is_closed() {
            held.undecided = undecided;
        }
    }

    /// `fresh` in the place of `held`. What the user has yet to choose is
    /// kept as long as the two still differ: another copy of the app may have
    /// asked first.
    fn adopt(held: &mut Body, mut fresh: Body) {
        fresh.undecided = fresh.differing(&held.undecided.0);
        *held = fresh;
    }

    /// The file's contents as they are now, opened with this vault's key. A
    /// file sealed under another key (its master password changed, perhaps
    /// by another copy of the app) is [`VaultError::Invalid`] with
    /// [`REPLACED`], not damage: it opens with its own password.
    /// Read under `held` (the lock) by a change, so that no write of another
    /// copy comes between this and the write that follows it.
    fn reread(&self, held: Option<&WriteLock>) -> Result<Body, VaultError> {
        let file = read_sealed(&self.path, held)?;
        if file.salt != self.salt || file.sealed.kdf.params != self.kdf {
            return Err(VaultError::Invalid(REPLACED.into()));
        }
        open(&file, &*self.key()?).map_err(|error| match error {
            VaultError::WrongPassword => VaultError::Invalid(REPLACED.into()),
            other => other,
        })
    }

    /// The file's contents under `lock`, to make a change to: refused if they
    /// are older than what is held here, as the change would then lose what
    /// was saved in between.
    fn reread_to_change(&self, lock: &WriteLock) -> Result<Body, StoreError> {
        let fresh = self.reread(Some(lock)).map_err(|error| match error {
            VaultError::NoVault if self.recorded_on() => StoreError(OUT_OF_REACH.into()),
            VaultError::NoVault => StoreError(TURNED_OFF.into()),
            other => store_error(other),
        })?;
        self.refuse_older(&fresh).map_err(store_error)?;
        Ok(fresh)
    }

    /// Refuses `fresh`, read from the file under the lock, if it is an older
    /// state of this vault than the one held here.
    fn refuse_older(&self, fresh: &Body) -> Result<(), VaultError> {
        let older = {
            let held = self.body();
            // One without an id is of a version before they had one, as the
            // vault held here was before its first save.
            let without_id = held.vault.is_some() && fresh.vault.is_none();
            without_id || (fresh.vault == held.vault && fresh.generation < held.generation)
        };
        if older && !self.is_accepted(fresh) {
            return Err(VaultError::Invalid(PUT_BACK_OLDER.into()));
        }
        Ok(())
    }

    /// Applies `edit` to the file's current contents and writes them,
    /// holding the lock between copies from the read to the write.
    fn change<T>(&self, edit: impl FnOnce(&mut Body) -> T) -> Result<T, StoreError> {
        let lock = WriteLock::take(&self.path).map_err(store_error)?;
        self.change_under(&lock, edit)
    }

    /// [`change`](Self::change) under a lock already taken.
    fn change_under<T>(
        &self,
        lock: &WriteLock,
        edit: impl FnOnce(&mut Body) -> T,
    ) -> Result<T, StoreError> {
        let mut fresh = self.reread_to_change(lock)?;
        let result = edit(&mut fresh);
        self.save(lock, fresh)?;
        Ok(result)
    }

    /// Writes `file`, the older file's contents (than the one last saved
    /// here) with a change made to them that the user did not ask for. It
    /// stays an older one (#591): neither its counter nor the record changes,
    /// as only a change of the user's takes such a file as the current one.
    fn save_as_older(&self, lock: &WriteLock, mut file: Body) -> Result<(), StoreError> {
        // The file it was read from is replaced, as by a save.
        file.seen = None;
        self.put_in_place(lock, file, Self::write_file)
    }

    /// Writes `fresh`, the file's contents with a change made to them, and
    /// holds them from now on.
    fn save(&self, lock: &WriteLock, mut fresh: Body) -> Result<(), StoreError> {
        let known = self.recorded_here();
        fresh.kept = fresh
            .kept
            .take()
            .filter(|kept| kept.is_ours(known.as_ref()));
        fresh.advance();
        self.put_in_place(lock, fresh, Self::write)
    }

    /// Writes `fresh` with `write`, and holds it from now on.
    fn put_in_place(
        &self,
        lock: &WriteLock,
        mut fresh: Body,
        write: fn(&Self, &WriteLock, &Body) -> Result<(), VaultError>,
    ) -> Result<(), StoreError> {
        if !fresh.moved.is_empty() && !self.is_turning_on() {
            fresh.moved = Names::default();
        }
        write(self, lock, &fresh).map_err(store_error)?;
        let mut held = self.body();
        if !self.is_closed() {
            Self::adopt(&mut held, fresh);
        }
        Ok(())
    }

    /// Compares this vault with what `keychain` still has of the same copy
    /// of the app (#520), without changing either: a login that both have,
    /// with another value, is given to nobody until the user chose between
    /// the two in the app, unless the vault's record at `record` says that
    /// the keychain's is the older one. No login at all is given out where
    /// the keychain may have newer ones and cannot be read, or, as `keychain`
    /// says why, is not there now. For `enodix-cli`, which opens the vault
    /// itself while the app is closed; the app's own [`ActiveStore::unlock`]
    /// does it too.
    pub fn compare_with(
        &self,
        keychain: Result<&dyn CredentialStore, String>,
        record: &Path,
    ) -> Result<(), StoreError> {
        let known = record_of(record, self.body().vault.as_deref().unwrap_or_default());
        let read = self.read_beside(keychain, known.as_ref())?;
        if let Some(there) = read {
            let found = {
                let held = self.body();
                let older = held.known_older(known.as_ref());
                Found::between(&held, &there.0, &older)
            };
            self.compared(found.differing);
        }
        Ok(())
    }

    /// The comparison is made, and the user has to choose between this
    /// vault's logins and `undecided`.
    fn compared(&self, undecided: Wiping) {
        // First, so that none of them is given out in between.
        self.set_undecided(undecided);
        self.comparison.note(false, None);
    }

    /// What `keychain` has, to be compared with this vault, of which the
    /// record says `known`; None without one. Where it cannot be read, the
    /// comparison is owed, and no login is given out until it was made if the
    /// keychain may have newer ones.
    fn read_beside(
        &self,
        keychain: Result<&dyn CredentialStore, String>,
        known: Option<&Record>,
    ) -> Result<Option<Wiping>, StoreError> {
        let newer_there = match known {
            Some(record) if record.turning_on => false,
            Some(record) => match record.compared {
                Compared::Done => false,
                Compared::Owed => true,
                Compared::NoKeychain => keychain.is_ok(),
            },
            // Not on here before, as far as this computer knows: there is
            // something to compare it with if there is a keychain.
            None => keychain.is_ok(),
        };
        let withheld = |why: String| newer_there.then_some(why);
        match keychain.map(CredentialStore::contents) {
            Ok(Ok(there)) => Ok(Some(Wiping(there))),
            Ok(Err(error)) => {
                self.comparison.note(true, withheld(error.to_string()));
                Err(error)
            }
            Err(why) => {
                self.comparison.note(true, withheld(why));
                Ok(None)
            }
        }
    }

    /// Refuses the profile or secret `name` of `held` while the user has yet
    /// to choose between the vault's and the keychain's, and every one while
    /// it is not known whether there is something to choose.
    fn decided(
        &self,
        held: &Body,
        kind: LoginKind,
        scope: &str,
        name: &str,
    ) -> Result<(), StoreError> {
        self.not_withheld()?;
        held.decided(kind, scope, name)
    }

    fn not_withheld(&self) -> Result<(), StoreError> {
        match &*self.comparison.withheld() {
            None => Ok(()),
            Some(why) => Err(StoreError(format!(
                "no login of the vault is used yet: the vault's file came back, the system's keychain may have newer ones, and it cannot be read ({why}); look again, or use the vault's, in the app (Settings, Vault)"
            ))),
        }
    }

    /// The logins the user has yet to choose, by scope and name.
    fn undecided(&self) -> Vec<UndecidedLogin> {
        let held = self.body();
        let profiles = held.undecided.0.profiles.iter().filter_map(|entry| {
            let here = held.profiles.get(&key(&entry.scope, &entry.profile.name))?;
            Some(UndecidedLogin {
                scope: entry.scope.clone(),
                name: here.name.clone(),
                kind: LoginKind::Profile,
                vault_username: Some(here.username.clone()),
                keychain_username: Some(entry.profile.username.clone()),
                differs: differences(here, &entry.profile),
            })
        });
        let secrets = held.undecided.0.secrets.iter().filter_map(|entry| {
            let (name, _) = held.secrets.get(&key(&entry.scope, &entry.name))?;
            Some(UndecidedLogin {
                scope: entry.scope.clone(),
                name: name.clone(),
                kind: LoginKind::Secret,
                vault_username: None,
                keychain_username: None,
                differs: vec!["value"],
            })
        });
        let mut undecided: Vec<_> = profiles.chain(secrets).collect();
        undecided.sort_by_cached_key(|login| {
            (
                login.scope.clone(),
                login.kind == LoginKind::Secret,
                login.name.to_lowercase(),
            )
        });
        undecided
    }

    /// Seals `body` and replaces the file with it, which the record then says
    /// is the one last saved. Only under the lock.
    fn write(&self, lock: &WriteLock, body: &Body) -> Result<(), VaultError> {
        self.write_file(lock, body)?;
        if let Some(record) = &self.record {
            let vault = body.vault.as_deref().unwrap_or_default();
            record_save(record, vault, body.generation);
        }
        Ok(())
    }

    /// [`write`](Self::write) without the record.
    fn write_file(&self, _lock: &WriteLock, body: &Body) -> Result<(), VaultError> {
        let contents = Wiping(body.contents());
        let vault = body.vault.as_deref().unwrap_or_default();
        let plain = super::encoded_exactly(&PlainOut {
            vault,
            generation: body.generation,
            moved: &body.moved,
            kept: body.kept.as_ref(),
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
        let cipher = cipher(&*self.key()?);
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
        sealed.check = hex([&check_nonce[..], &check].concat());
        sealed.nonce = hex(nonce);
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
        write_atomically(&self.path, &file).map_err(|error| VaultError::Io(error.to_string()))
    }

    /// This vault's record, if it has one here.
    fn recorded_here(&self) -> Option<Record> {
        let vault = self.body().vault.clone().unwrap_or_default();
        record_of(self.record.as_ref()?, &vault)
    }

    /// Whether what the keychain still has is the older copy, left by a turn
    /// on of this vault that was cut short ([`Record::turning_on`]).
    fn is_turning_on(&self) -> bool {
        self.recorded_here().is_some_and(|record| record.turning_on)
    }

    /// Whether what the keychain keeps beside an older file is to be compared
    /// again: that file is the current one now, or another one is there, the
    /// newer one or the same as it was before anything was moved into it.
    /// Said once.
    fn kept_is_due(&self) -> bool {
        let keeps = &self.comparison.keeps;
        if !keeps.load(Ordering::SeqCst) || self.refresh().is_err() {
            return false;
        }
        let (held, lists_none) = {
            let body = self.body();
            (body.generation, body.kept.is_none())
        };
        let newer = |record: Record| record.generation > held;
        let still_older = self.recorded_here().is_some_and(newer) && !lists_none;
        !still_older && !self.is_closed() && keeps.swap(false, Ordering::SeqCst)
    }

    /// Makes `change` to the record, and to nothing else of it: the counter
    /// stays the one last saved here, also with an older file in use. None is
    /// made where there is none: the vault may just have been turned off.
    /// Where it cannot be written nothing is lost: what differs is asked
    /// about.
    fn note(&self, change: impl FnOnce(&mut Record)) {
        let (Some(path), Some(before)) = (&self.record, self.recorded_here()) else {
            return;
        };
        let mut record = before.clone();
        change(&mut record);
        if record != before {
            write_record(path, &record);
        }
    }

    /// Raises the record to `generation`, as read from the file: saved on
    /// another computer, or it would say so already. Under the lock, so that
    /// it never says that a vault is on which is turned off meanwhile.
    fn note_seen(&self, generation: u64) {
        let behind = |record: Record| record.generation < generation;
        if self.recorded_here().is_some_and(behind) {
            self.note_beside(|record| record.generation = record.generation.max(generation));
        }
    }

    /// [`note`](Self::note) by whoever does not hold the lock: takes it, and
    /// changes nothing once the file is gone.
    fn note_beside(&self, change: impl FnOnce(&mut Record)) {
        if let Ok(_lock) = WriteLock::take(&self.path) {
            if present(&self.path) {
                self.note(change);
            }
        }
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
            turning_on: false,
            keeping: None,
            compared: Compared::Done,
        }
    }
}

/// A copy of store contents taken while moving them: its secrets are wiped
/// when it is dropped, whichever way the move ends.
#[derive(Default)]
pub(super) struct Wiping(pub(super) StoreContents);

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

/// What the keychain still has beside a vault that is on (#520).
struct Found {
    /// What the vault has none of.
    lacking: Wiping,
    /// What the vault has with another value: for the user to choose.
    differing: Wiping,
    /// What the vault has too, or is known to be the older copy: to be
    /// removed. Those lacking too, once the vault has them.
    settled: Wiping,
    /// Those of `settled` known to be the older copy.
    outdated: Wiping,
}

impl Found {
    /// `there` beside `held`. What has one of the names `older` is known to be
    /// the older copy, whatever the vault has now: it may have been changed,
    /// renamed or deleted since.
    fn between(held: &Body, there: &StoreContents, older: &[&Names]) -> Self {
        let mut outdated = Wiping::default();
        for names in older {
            let mut among = names.among(&without(there, &outdated.0).0);
            outdated.0.profiles.append(&mut among.0.profiles);
            outdated.0.secrets.append(&mut among.0.secrets);
        }
        let left = without(there, &outdated.0);
        let differing = held.differing(&left.0);
        Self {
            lacking: missing_from(&Wiping(held.contents()).0, &left.0),
            settled: without(there, &differing.0),
            differing,
            outdated,
        }
    }
}

/// The vault in `state`, if it is unlocked.
fn unlocked_vault(state: &State) -> Result<&Arc<Vault>, VaultError> {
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
/// and read no further than one byte past the bound, should it grow). With
/// how the file looked, once that tells it from a later one.
fn read_bounded(path: &Path) -> std::io::Result<Option<(Vec<u8>, Option<Seen>)>> {
    use std::io::Read;
    let now = SystemTime::now();
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if metadata.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let seen = Seen::of(&metadata).and_then(|seen| seen.settled(now));
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_FILE_BYTES).then_some((bytes, seen)))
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

/// The vault's file as read, still sealed.
struct SealedFile {
    sealed: Sealed,
    salt: Vec<u8>,
    seen: Option<Seen>,
}

/// Reads and checks the file at `path`: everything but what needs the key.
/// Under `held` (the lock), what is there is what is read; else a file
/// found missing (or refused) is read again once a writer is done.
fn read_sealed(path: &Path, held: Option<&WriteLock>) -> Result<SealedFile, VaultError> {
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
    let (bytes, seen) = bytes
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
    Ok(SealedFile { sealed, salt, seen })
}

/// Opens the check (a wrong key fails here) and then the body.
fn open(file: &SealedFile, key: &[u8; 32]) -> Result<Body, VaultError> {
    let sealed = &file.sealed;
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
    body.moved = read.moved;
    body.kept = read.kept;
    body.seen = file.seen;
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
        rename_patiently(&temporary, path, HELD_BY_ANOTHER)?;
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
const HELD_BY_ANOTHER: Duration = Duration::from_secs(3);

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
            .current()?
            .profiles
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, profile)| profile.clone())
            .collect())
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        let body = self.current()?;
        self.decided(&body, LoginKind::Profile, scope, name)?;
        Ok(body.profiles.get(&key(scope, name)).cloned())
    }

    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        Ok(self
            .current()?
            .profiles
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, profile)| ProfileSummary::from(profile))
            .collect())
    }

    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        Ok(self
            .current()?
            .profiles
            .get(&key(scope, name))
            .map(ProfileSummary::from))
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.decided(&self.body(), LoginKind::Profile, scope, &profile.name)?;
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
        self.decided(&self.body(), LoginKind::Profile, scope, name)?;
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
            .current()?
            .secrets
            .iter()
            .filter(|((s, _), _)| s == scope)
            .map(|(_, (name, _))| name.clone())
            .collect())
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        let body = self.current()?;
        self.decided(&body, LoginKind::Secret, scope, name)?;
        Ok(body
            .secrets
            .get(&key(scope, name))
            .map(|(_, value)| value.clone()))
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.decided(&self.body(), LoginKind::Secret, scope, name)?;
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
        self.decided(&self.body(), LoginKind::Secret, scope, name)?;
        self.change(|body| match body.secrets.remove(&key(scope, name)) {
            Some((_, mut old)) => {
                old.wipe();
                true
            }
            None => false,
        })
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        Ok(self.current()?.contents())
    }

    /// The file is read, changed in memory and written once, all under the
    /// lock between copies; not at all if `work` fails or changes nothing.
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        let lock = WriteLock::take(&self.path).map_err(store_error)?;
        let fresh = self.reread_to_change(&lock)?;
        let before = Wiping(fresh.contents());
        let copy = MemoryStore::holding(&before.0);
        work(&copy)?;
        let mut after = Wiping(copy.contents()?);
        if after.0 == before.0 {
            self.take_in_under(&lock, fresh);
            return Ok(());
        }
        let mut changed = Body::from_contents(std::mem::take(&mut after.0));
        changed.vault = fresh.vault.clone();
        changed.generation = fresh.generation;
        changed.moved = fresh.moved.clone();
        changed.kept = fresh.kept.clone();
        self.refuse_undecided(&fresh, &changed)?;
        self.save(&lock, changed)
    }

    fn vault_status(&self) -> VaultStatus {
        VaultStatus::Unlocked
    }
}

impl Vault {
    /// Refuses `changed` if it changes a login of `before` that the user has
    /// yet to choose.
    fn refuse_undecided(&self, before: &Body, changed: &Body) -> Result<(), StoreError> {
        self.not_withheld()?;
        let held = self.body();
        for entry in &held.undecided.0.profiles {
            let key = key(&entry.scope, &entry.profile.name);
            if before.profiles.get(&key) != changed.profiles.get(&key) {
                held.decided(LoginKind::Profile, &entry.scope, &entry.profile.name)?;
            }
        }
        for entry in &held.undecided.0.secrets {
            let key = key(&entry.scope, &entry.name);
            if before.secrets.get(&key) != changed.secrets.get(&key) {
                held.decided(LoginKind::Secret, &entry.scope, &entry.name)?;
            }
        }
        Ok(())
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

/// What of the two kinds of entries a store keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginKind {
    /// A credential profile.
    Profile,
    /// A named secret.
    Secret,
}

impl fmt::Display for LoginKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Profile => "profile",
            Self::Secret => "secret",
        })
    }
}

/// A profile or secret that the unlocked vault and the keychain both have,
/// with another value (#520): which one is right only the user can tell.
/// Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndecidedLogin {
    pub scope: String,
    /// As the vault has it.
    pub name: String,
    pub kind: LoginKind,
    /// The username each has, for a profile.
    pub vault_username: Option<String>,
    pub keychain_username: Option<String>,
    /// In what the two differ, in words ("password").
    pub differs: Vec<&'static str>,
}

/// The user's choice for one [`UndecidedLogin`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginChoice {
    pub scope: String,
    pub name: String,
    pub kind: LoginKind,
    pub keep: KeptLogin,
}

/// Which of the two logins stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeptLogin {
    Vault,
    Keychain,
}

/// Whether two profiles log in alike, however their names are written.
fn same_login(a: &CredentialProfile, b: &CredentialProfile) -> bool {
    a.username == b.username && a.auth == b.auth && a.enable_secret == b.enable_secret
}

/// In what two profiles that do not log in alike differ, in words.
fn differences(a: &CredentialProfile, b: &CredentialProfile) -> Vec<&'static str> {
    let mut differs = Vec::new();
    let mut note = |what, here| {
        if here {
            differs.push(what);
        }
    };
    note("username", a.username != b.username);
    match (a.auth.kind(), b.auth.kind()) {
        (ProfileAuth::Password { password }, ProfileAuth::Password { password: other }) => {
            note("password", password != other);
        }
        (
            ProfileAuth::PrivateKey {
                key_file,
                passphrase,
            },
            ProfileAuth::PrivateKey {
                key_file: other_file,
                passphrase: other,
            },
        ) => {
            note("key file", key_file != other_file);
            note("passphrase", passphrase != other);
        }
        (ProfileAuth::Agent { .. }, ProfileAuth::Agent { .. }) => {
            note("key of the SSH agent", a.auth.kind() != b.auth.kind());
        }
        _ => note("way to log in", true),
    }
    let managed = |profile: &CredentialProfile| {
        profile
            .auth
            .managed()
            .map(|login| (login.secret.clone(), login.enable_secret.clone()))
    };
    note("secret manager", managed(a) != managed(b));
    note("enable secret", a.enable_secret != b.enable_secret);
    differs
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

/// Those of `contents` that are not among `these`.
fn without(contents: &StoreContents, these: &StoreContents) -> Wiping {
    Wiping(StoreContents {
        profiles: contents
            .profiles
            .iter()
            .filter(|entry| !these.profiles.contains(entry))
            .cloned()
            .collect(),
        secrets: contents
            .secrets
            .iter()
            .filter(|entry| !these.secrets.contains(entry))
            .cloned()
            .collect(),
    })
}

enum State {
    Off,
    Locked,
    /// Shared with whoever is reading from it: they do not hold the state
    /// while they wait for the file ([`ActiveStore::with`]).
    Unlocked(Arc<Vault>),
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

    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        work(self)
    }
}

/// The keychain where the policy requires the vault (#176) and it is off: it
/// says what is there and removes it, but gives out no login and takes none.
struct KeychainNotUsed<'a> {
    keychain: &'a dyn CredentialStore,
    why: StoreError,
}

impl KeychainNotUsed<'_> {
    fn refused<T>(&self) -> Result<T, StoreError> {
        Err(self.why.clone())
    }
}

impl CredentialStore for KeychainNotUsed<'_> {
    fn list(&self, _scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.refused()
    }

    fn get(&self, _scope: &str, _name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        self.refused()
    }

    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        self.keychain.summaries(scope)
    }

    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        self.keychain.summary(scope, name)
    }

    fn put(&self, _scope: &str, _profile: &CredentialProfile) -> Result<(), StoreError> {
        self.refused()
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.keychain.delete(scope, name)
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.keychain.secret_names(scope)
    }

    fn get_secret(&self, _scope: &str, _name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.refused()
    }

    fn put_secret(
        &self,
        _scope: &str,
        _name: &str,
        _value: &SecretValue,
    ) -> Result<(), StoreError> {
        self.refused()
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.keychain.delete_secret(scope, name)
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        self.refused()
    }

    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        work(self)
    }
}

/// Calls `use_store` with what stands for `keychain` while the vault is off:
/// itself, unless the policy requires the vault.
fn while_off<T>(
    keychain: &dyn CredentialStore,
    use_store: impl FnOnce(&dyn CredentialStore) -> T,
) -> T {
    match crate::policy::in_force().logins_in_keychain() {
        Ok(_permit) => use_store(keychain),
        Err(why) => use_store(&KeychainNotUsed {
            keychain,
            why: why.into(),
        }),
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
    /// Whether the user was offered the vault, if this store offers it
    /// ([`ActiveStore::offering_vault`]).
    offer: Option<VaultOffer>,
    /// How many times [`ActiveStore::lock`] was called: an unlock that a
    /// lock came in the middle of does not stand (#355).
    locks: AtomicU64,
    /// Told when the vault is not what it was because of another copy of the
    /// app ([`ActiveStore::on_noticed`]).
    noticed: OnceLock<Noticed>,
}

/// What [`ActiveStore::on_noticed`] calls.
type Noticed = Box<dyn Fn(VaultStatus) + Send + Sync>;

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
            offer: None,
            locks: AtomicU64::new(0),
            noticed: OnceLock::new(),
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

    /// This store, which offers the vault once to somebody who has no
    /// profiles yet (#509), keeping whether it did at `file`
    /// ([`vault_offer_file`](super::vault_offer_file) of the local data
    /// folder). To be called last: a vault that is on already was chosen.
    pub fn offering_vault(mut self, file: impl Into<PathBuf>) -> Self {
        let offer = VaultOffer::at(file);
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        if !matches!(state, State::Off) {
            offer.settle();
        }
        self.offer = Some(offer);
        self
    }

    /// Whether to ask the user where logins should be kept, before a
    /// password is stored (#509): there is a keychain and no vault, and
    /// neither was chosen yet. Somebody whose profiles were there before the
    /// question existed is not asked. Without a keychain there is nothing to
    /// choose, nor is there where the policy requires the vault (#176; both:
    /// [`needs_vault`](Self::needs_vault)); one that cannot be read refuses
    /// the save itself, saying why.
    pub fn offers_vault(&self) -> bool {
        let Some(offer) = &self.offer else {
            return false;
        };
        let (keychain, real) = self.keychain();
        real && self.status() == VaultStatus::Off
            && crate::policy::in_force().logins_in_keychain().is_ok()
            && offer.is_open(keychain)
    }

    /// The user chose the keychain: they are not asked again.
    pub fn decline_vault(&self) {
        if let Some(offer) = &self.offer {
            offer.settle();
        }
    }

    /// Calls `tell` with what the vault is now, whenever it is found that
    /// another copy of the app turned it on or off, or changed its master
    /// password (#520); with [`VaultStatus::Unlocked`] when the vault could be
    /// compared with the keychain only some time after the unlock, so that
    /// there may be logins to choose now. The call that found it is still
    /// under way: `tell` must not wait for this store. The first one given
    /// counts.
    pub fn on_noticed(&self, tell: impl Fn(VaultStatus) + Send + Sync + 'static) {
        let _ = self.noticed.set(Box::new(tell));
    }

    fn tell_noticed(&self, now: VaultStatus) {
        if let Some(tell) = self.noticed.get() {
            tell(now);
        }
    }

    /// The unlocked vault's file, if it is older than the one last saved on
    /// this computer (the record names the same vault with a higher
    /// counter): it is in use as it is, and the user is told (#98). A file
    /// saved elsewhere since (newer), no record, or a record of another
    /// vault is not older.
    pub fn older_vault_file(&self) -> Option<OlderVaultFile> {
        let record = self.record.as_ref()?;
        // Another copy's save raised the record and the file alike.
        self.follow_vault_file().ok()?;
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
        self.follow_vault_file()?;
        {
            let state = self.state();
            let vault = unlocked_vault(&state)?;
            let _lock = WriteLock::take(&self.vault_file).ok();
            let file = vault.recorded_as();
            vault.note(|record| record.generation = file.generation);
        }
        let (keychain, real) = self.keychain();
        self.settle_kept(keychain, real);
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
            remove_record(record)?;
        }
        *state = State::Off;
        Ok(())
    }

    /// After an unlock: the record follows the file unless the file is
    /// older than it (then it stays, and [`older_vault_file`] says so). Of a
    /// vault it said nothing of it says that the keychain (if there is one)
    /// may have newer logins, until the two were compared (#520). Under the
    /// lock and beside the file: another copy may have turned the vault off
    /// while the key was derived, and a record written then would say that
    /// the vault is missing.
    ///
    /// [`older_vault_file`]: Self::older_vault_file
    fn follow_record(&self, vault: &Vault, keychain: bool) {
        // Where no lock file can be made the vault cannot be turned off.
        let _lock = WriteLock::take(&self.vault_file).ok();
        if !present(&self.vault_file) {
            return;
        }
        let file = vault.recorded_as();
        if vault.recorded_here().is_some() {
            vault.note(|record| record.generation = record.generation.max(file.generation));
        } else if let Some(path) = self.record.as_ref().filter(|_| !file.vault.is_empty()) {
            let compared = if keychain {
                Compared::Owed
            } else {
                Compared::NoKeychain
            };
            write_record(path, &Record { compared, ..file });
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

    /// Whether nothing can be stored until the vault is turned on: no vault,
    /// and no keychain or a policy that requires the vault (#176).
    pub fn needs_vault(&self) -> bool {
        self.withholds_logins().is_some()
            || (self.status() == VaultStatus::Off && !self.has_keychain())
    }

    /// Whether a scheduled run gets no login: the vault is on, and nobody is
    /// there to unlock it, or the policy requires it (#176).
    pub fn closed_to_schedules(&self) -> bool {
        self.status() != VaultStatus::Off || crate::policy::in_force().logins_in_keychain().is_err()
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
        // As a lock does (#355): nothing is remembered until the unlock.
        crate::session::hold_remembering();
        *state = State::Locked;
        drop(state);
        self.tell_noticed(VaultStatus::Locked);
        true
    }

    /// While unlocked: takes in what another copy of the app saved to the
    /// vault since (#520), so that what is read next is what the file holds.
    /// A vault that is no longer the one unlocked here gives out nothing
    /// more, as what it held last may be out of date: turned off by the other
    /// copy, it is off here too (the keychain has the logins); sealed under
    /// another master password, it is locked, an error.
    fn follow_vault_file(&self) -> Result<(), StoreError> {
        // Without holding the state: the file may be on a share that does
        // not answer, and a lock must not wait for it.
        match self.open_vault() {
            Some(vault) => match vault.refresh() {
                Ok(()) => Ok(()),
                Err(gone) => self.vault_is_gone(&vault, &gone),
            },
            None => Ok(()),
        }
    }

    /// The vault, if it is unlocked.
    fn open_vault(&self) -> Option<Arc<Vault>> {
        unlocked_vault(&self.state()).ok().cloned()
    }

    /// `vault`, found not to be the one on the disk any more
    /// ([`Vault::refresh`] gave `gone`), is no longer the one unlocked here.
    fn vault_is_gone(&self, vault: &Arc<Vault>, gone: &VaultError) -> Result<(), StoreError> {
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        if !unlocked_vault(&state).is_ok_and(|now| Arc::ptr_eq(now, vault)) {
            // Another thread's call, or this copy's own change of the master
            // password, came first.
            return Ok(());
        }
        let now = if matches!(gone, VaultError::NoVault) {
            *state = State::Off;
            VaultStatus::Off
        } else {
            self.locks.fetch_add(1, Ordering::SeqCst);
            crate::session::hold_remembering();
            vault.close();
            *state = State::Locked;
            VaultStatus::Locked
        };
        drop(state);
        self.tell_noticed(now);
        if now == VaultStatus::Locked {
            return Err(StoreError(LOCKED_AGAIN.into()));
        }
        Ok(())
    }

    /// Unlocks the vault with `password`; it stays unlocked as long as this
    /// store lives. On an unlocked vault the password is still checked, and
    /// the file opened again with it (after another copy of the app changed
    /// the master password, the new one unlocks it here too).
    ///
    /// Then puts right what the keychain still holds of this copy's: with the
    /// vault on, nothing. An entry the vault lacks is moved into it, and one
    /// it has with the same value is removed. One it has with another value
    /// is removed too if a turn on that was cut short left it (see
    /// [`ActiveStore::turn_on`]): then it is the older copy. In every other
    /// case, a vault file that came back from a backup or another computer,
    /// either may be the newer one (#520): both stay where they are, neither
    /// is given out, and the user is asked ([`ActiveStore::undecided`]). With
    /// the keychain not to be read just then, they are compared once it can
    /// be ([`ActiveStore::withheld`]). Beside a file older than the one last
    /// saved here the keychain keeps its own until the user took that file as
    /// the current one, or the newer one is back and has them too (#609).
    /// What it could not give up stays there
    /// (said on the standard error; the unlock stands), to be tried again at
    /// the next unlock.
    ///
    /// The key is derived, and the keychain's copies taken back, before the
    /// store's state is held (#355): [`Self::status`] and every other call
    /// answer meanwhile. A [`Self::lock`] in the middle wins: the unlock is
    /// refused, and the vault stays locked.
    pub fn unlock(&self, password: &str) -> Result<(), VaultError> {
        self.notice_vault_turned_on();
        let locks = self.locks.load(Ordering::SeqCst);
        self.vault_to_open()?;
        let vault =
            Arc::new(Vault::unlock(&self.vault_file, password)?.recorded(self.record.clone()));
        let (keychain, real) = self.keychain();
        self.follow_record(&vault, real);
        vault.comparison.note(true, None);
        self.settle_keychain(&vault, keychain, real, true);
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
                if let State::Unlocked(before) = &*state {
                    before.close();
                }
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
        // Nothing is remembered until the next unlock or start over (#355),
        // held under the same lock that those resume it under.
        if matches!(*state, State::Locked | State::Unlocked(_)) {
            crate::session::hold_remembering();
        }
        match *state {
            State::Off => Err(VaultError::NoVault),
            State::Missing => Err(self.missing()),
            State::Locked => Ok(false),
            State::Unlocked(ref vault) => {
                // Key and contents, whoever is waiting for the file with it.
                vault.close();
                *state = State::Locked;
                Ok(true)
            }
        }
    }

    /// Compares `vault` with what the keychain still holds, if that is still
    /// to be done: at once, or not sooner than [`COMPARE_AGAIN`] after it
    /// could not be read. A keychain that is there only now (a keyring that
    /// started after the app) is compared with at the next login. Never
    /// called with the state held: the keychain may take seconds.
    fn settle_keychain(
        &self,
        vault: &Vault,
        keychain: &dyn CredentialStore,
        real: bool,
        at_once: bool,
    ) {
        let due = real && vault.kept_is_due();
        if due {
            vault.comparison.owed.store(true, Ordering::SeqCst);
        }
        if !vault.comparison.is_owed() || !(real || at_once) {
            return;
        }
        let mut tried = vault.comparison.tried();
        let waits = !(at_once || due) && tried.is_some_and(|tried| tried.elapsed() < COMPARE_AGAIN);
        // Another thread may have made it while this one waited.
        if waits || !vault.comparison.is_owed() {
            return;
        }
        let compared = if real {
            *tried = Some(Instant::now());
            let appeared = |record: Record| record.compared == Compared::NoKeychain;
            if vault.recorded_here().is_some_and(appeared) {
                vault.note_beside(|record| record.compared = Compared::Owed);
            }
            Self::take_back_keychain_copies(vault, keychain)
        } else {
            let known = vault.recorded_here();
            let none = Err("there is no keychain now that the app can use".into());
            vault.read_beside(none, known.as_ref()).map(drop)
        };
        if let Err(error) = compared {
            eprintln!("the vault is unlocked, but the keychain may still hold copies of its profiles or secrets: {error}");
        }
        if !at_once && !vault.comparison.is_owed() {
            self.tell_noticed(VaultStatus::Unlocked);
        }
    }

    /// Puts right what the keychain still holds ([`unlock`](Self::unlock)):
    /// all under the lock, so that no other copy turns the vault off (filling
    /// the keychain) in between.
    fn take_back_keychain_copies(
        vault: &Vault,
        keychain: &dyn CredentialStore,
    ) -> Result<(), StoreError> {
        // Read without the lock first: a keychain that does not answer holds
        // up no other copy then.
        vault.read_beside(Ok(keychain), vault.recorded_here().as_ref())?;
        let lock = WriteLock::take(&vault.path);
        let known = vault.recorded_here();
        let Some(copies) = vault.read_beside(Ok(keychain), known.as_ref())? else {
            return Ok(());
        };
        if copies.0.is_empty() {
            vault.compared(Wiping::default());
            let _lock = lock.map_err(store_error)?;
            vault.note(|record| {
                record.compared = Compared::Done;
                record.turning_on = false;
                record.keeping = None;
            });
            return Ok(());
        }
        // As the file is now: another copy of the app may have saved it while
        // its key was made.
        let read = lock.and_then(|lock| {
            let file = vault.reread(Some(&lock))?;
            // An older one put back lacks what is held here: the keychain's
            // copy of it may then be the only one saved.
            vault.refuse_older(&file)?;
            Ok((lock, file))
        });
        let (lock, mut file) = match read {
            Ok(read) => read,
            Err(error) => {
                // Without the lock, or the file, nothing is changed, here or
                // there. What differs is not used all the same.
                let differing = {
                    let held = vault.body();
                    let older = held.known_older(known.as_ref());
                    Found::between(&held, &copies.0, &older).differing
                };
                vault.compared(differing);
                return Err(store_error(error));
            }
        };
        // From here on by what was read, whatever comes to the file, or to
        // this vault (a lock), meanwhile.
        let behind = file.is_behind(known.as_ref());
        let Found {
            lacking,
            differing,
            settled,
            outdated,
        } = Found::between(&file, &copies.0, &file.known_older(known.as_ref()));
        let to_choose = !differing.0.is_empty();
        // First, so that whatever fails below, none of them is used.
        vault.compared(differing);
        vault.note(|record| record.compared = Compared::leaving(to_choose));
        file.take_lacking(&lacking.0);
        if !behind {
            if lacking.0.is_empty() {
                vault.take_in_under(&lock, file);
            } else {
                vault.save(&lock, file)?;
            }
            Self::take_out(keychain, &settled.0)?;
            vault.note(|record| {
                record.turning_on = false;
                record.keeping = None;
            });
            return Ok(());
        }
        // Beside an older file the keychain keeps what is not known to be the
        // older copy (#609). The file says of what first: until the record
        // names its list, that list says nothing.
        let names = Names::of(&without(&settled.0, &outdated.0).0);
        let listed = file.kept.as_ref();
        let stands = match listed {
            Some(kept) => kept.is_ours(known.as_ref()) && kept.names == names,
            None => names.is_empty(),
        };
        let keeping = if stands {
            listed.map(|kept| kept.id.clone())
        } else {
            (!names.is_empty()).then(new_vault_id)
        };
        if lacking.0.is_empty() && stands {
            vault.take_in_under(&lock, file);
        } else {
            file.kept = keeping.clone().map(|id| Kept { id, names });
            vault.save_as_older(&lock, file)?;
        }
        let keeps = keeping.is_some();
        vault.note(|record| record.keeping = keeping);
        vault.comparison.keeps.store(keeps, Ordering::SeqCst);
        Self::take_out(keychain, &outdated.0)?;
        vault.note(|record| record.turning_on = false);
        Ok(())
    }

    /// After a change that may have taken an older file as the current one:
    /// the keychain gives up what it kept beside it (#609). Without the store's
    /// state held, as the keychain may take seconds.
    fn settle_kept(&self, keychain: &dyn CredentialStore, real: bool) {
        if let Some(vault) = self.open_vault() {
            if vault.comparison.keeps.load(Ordering::SeqCst) {
                self.settle_keychain(&vault, keychain, real, false);
            }
        }
    }

    /// The logins that the unlocked vault and the keychain both have, with
    /// another value (#520): found at the unlock, and given to nobody until
    /// the user chose with [`keep_logins`](Self::keep_logins). None while the
    /// vault is not unlocked.
    pub fn undecided(&self) -> Vec<UndecidedLogin> {
        self.compared(false)
            .map_or_else(Vec::new, |vault| vault.undecided())
    }

    /// Why no login of the unlocked vault is given out at all, if so (#520):
    /// its file came when no vault was on here, so the keychain may have
    /// newer logins, and it cannot be read. Until it can be
    /// ([`compare_again`](Self::compare_again)), or the user takes the
    /// vault's ([`use_without_comparing`](Self::use_without_comparing)).
    pub fn withheld(&self) -> Option<String> {
        self.compared(false)?.comparison.withheld().clone()
    }

    /// Reads the keychain again, if the vault is still to be compared with
    /// what it has.
    pub fn compare_again(&self) {
        self.compared(true);
    }

    /// Gives out the vault's logins without knowing what the keychain has:
    /// the user's choice while it cannot be read ([`withheld`](Self::withheld)).
    /// Nothing is deleted: once the keychain can be read, what differs is
    /// asked about.
    pub fn use_without_comparing(&self) -> Result<(), VaultError> {
        self.follow_vault_file()?;
        let state = self.state();
        let vault = unlocked_vault(&state)?;
        vault.note_beside(|record| record.compared = Compared::Done);
        *vault.comparison.withheld() = None;
        Ok(())
    }

    /// The unlocked vault as its file is now, compared with the keychain
    /// where that is still to be done.
    fn compared(&self, at_once: bool) -> Option<Arc<Vault>> {
        let _ = self.follow_vault_file();
        let vault = self.open_vault()?;
        let (keychain, real) = self.keychain();
        self.settle_keychain(&vault, keychain, real, at_once);
        Some(vault)
    }

    /// Settles each of `choices` as the user chose: the vault's file holds the
    /// login kept, and only then is the other removed from the keychain. What
    /// another copy of the app settled meanwhile (the keychain has it no
    /// more, or with another value than the one the user was asked about) is
    /// left as it is. Returns what is still to be chosen.
    ///
    /// On a failure to remove, the vault holds what was chosen; what is still
    /// in the keychain is asked about again at the next unlock, unless it is
    /// the same.
    pub fn keep_logins(&self, choices: &[LoginChoice]) -> Result<Vec<UndecidedLogin>, VaultError> {
        self.follow_vault_file()?;
        let (keychain, real) = self.keychain();
        let vault = Arc::clone(unlocked_vault(&self.state())?);
        let lock = WriteLock::take(&self.vault_file)?;
        // Read again for a login of the vault's too: with its file out of
        // reach, the keychain's may be the only one that is still saved.
        let mut fresh = vault.reread_to_change(&lock)?;
        let there = Wiping(keychain.contents()?);
        let asked = held_by(&there.0, &vault.body().undecided.0);
        let chosen = |keep: KeptLogin| {
            let chose = |kind: LoginKind, scope: &str, name: &str| {
                choices.iter().any(|choice| {
                    choice.keep == keep
                        && choice.kind == kind
                        && key(&choice.scope, &choice.name) == key(scope, name)
                })
            };
            let mut chosen = Wiping(asked.0.clone());
            chosen
                .0
                .profiles
                .retain(|entry| chose(LoginKind::Profile, &entry.scope, &entry.profile.name));
            chosen
                .0
                .secrets
                .retain(|entry| chose(LoginKind::Secret, &entry.scope, &entry.name));
            chosen
        };
        let taken = chosen(KeptLogin::Keychain);
        let given_up = chosen(KeptLogin::Vault);
        if taken.0.is_empty() {
            vault.take_in_under(&lock, fresh);
        } else {
            fresh.replace(&taken.0);
            vault.save(&lock, fresh)?;
        }
        let left = vault.body().differing(&there.0);
        let left = without(&left.0, &given_up.0);
        let to_choose = !left.0.is_empty();
        vault.set_undecided(left);
        vault.note(|record| record.compared = Compared::leaving(to_choose));
        for settled in [&taken, &given_up] {
            Self::take_out(keychain, &settled.0).map_err(|error| {
                VaultError::Store(StoreError(format!(
                    "the vault holds the logins as you chose, but some of the others are still in the keychain: {error}"
                )))
            })?;
        }
        drop(lock);
        self.settle_kept(keychain, real);
        Ok(vault.undecided())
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
        let (keychain, real) = self.keychain();
        let Some(others) = keychain.others() else {
            return Ok(OtherLogins::default());
        };
        let vault = Arc::clone(unlocked_vault(&self.state())?);
        let lock = WriteLock::take(&self.vault_file)?;
        let there = Wiping(others.contents()?);
        if there.0.is_empty() {
            return Ok(OtherLogins::default());
        }
        let held = vault.change_under(&lock, |body| {
            body.take_lacking(&there.0);
            Wiping(body.contents())
        })?;
        let moved = held_by(&held.0, &there.0);
        Self::take_out(others, &moved.0).map_err(|error| {
            VaultError::Store(StoreError(format!(
                "the vault holds the other profiles and secrets of the keychain too, but some of them are still in the keychain: {error}"
            )))
        })?;
        drop(lock);
        self.settle_kept(keychain, real);
        let (all, taken) = (OtherLogins::of(&there.0), OtherLogins::of(&moved.0));
        Ok(OtherLogins {
            profiles: all.profiles - taken.profiles,
            secrets: all.secrets - taken.secrets,
        })
    }

    /// Removes each of `entries` from `store`, and again if it comes back
    /// ([`remove_moved`](Self::remove_moved)). Anything else there is left
    /// alone: one of the same name with another value was saved meanwhile.
    fn take_out(store: &dyn CredentialStore, entries: &StoreContents) -> Result<(), StoreError> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut removal = super::Removal::from(store);
        let mut refused = None;
        loop {
            let there = Wiping(store.contents()?);
            let left = held_by(&there.0, entries);
            if left.0.is_empty() {
                return Ok(());
            }
            if !removal.again(left.0.profiles.len() + left.0.secrets.len()) {
                return refused.map_or_else(|| super::left_over(&left.0), Err);
            }
            refused = Self::remove_unchanged(store, &left.0).err();
            if let (Some(error), false) = (&refused, removal.retries()) {
                return Err(error.clone());
            }
            removal.settle();
        }
    }

    /// Removes each of `entries` from `store` that is still as it was
    /// listed: another copy of the app may save there at any time, and what
    /// it saves is nowhere else.
    fn remove_unchanged(
        store: &dyn CredentialStore,
        entries: &StoreContents,
    ) -> Result<(), StoreError> {
        for entry in &entries.profiles {
            let there = store.get(&entry.scope, &entry.profile.name)?;
            if there.as_ref() == Some(&entry.profile) {
                store.delete(&entry.scope, &entry.profile.name)?;
            }
        }
        for entry in &entries.secrets {
            let there = store.get_secret(&entry.scope, &entry.name)?;
            if there.as_ref() == Some(&entry.value) {
                store.delete_secret(&entry.scope, &entry.name)?;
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
    /// before the vault holding its entries is on the disk. The record says
    /// that the turn on is under way from before the first removal until the
    /// keychain is empty: until then what is there is the older copy, even if
    /// the vault is changed meanwhile (#520).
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
        let mut body = Body::from_contents(contents.0.clone());
        body.moved = Names::of(&contents.0);
        *vault.body() = body;
        let vault = Arc::new(vault);
        vault.write_new(&lock)?;
        vault.note(|record| record.turning_on = true);
        let undo = |error: VaultError| match self.remove_vault() {
            Ok(()) => error,
            Err(still) => VaultError::Store(StoreError(format!("{error}; {still}"))),
        };
        let read_back = Wiping(vault.reread(Some(&lock)).map_err(undo)?.contents().sorted());
        if read_back.0 != contents.0 {
            return Err(undo(VaultError::Io(
                "what was read back from the vault differs from what was written".into(),
            )));
        }
        match Self::empty_keychain(keychain, &contents.0) {
            Emptied::All => {}
            Emptied::Restored(error) => {
                let refused = format!(
                    "cannot remove the profiles and secrets from the keychain, so they stay there: {error}"
                );
                if let Err(still) = self.remove_vault() {
                    *state = State::Unlocked(vault);
                    self.decline_vault();
                    return Err(VaultError::Store(StoreError(format!(
                        "{refused}; {still}, so the vault, which holds them too, is kept and in use"
                    ))));
                }
                return Err(VaultError::Store(StoreError(refused)));
            }
            Emptied::NotRestored(error) => {
                *state = State::Unlocked(vault);
                self.decline_vault();
                return Err(VaultError::Store(StoreError(format!(
                    "cannot remove every profile and secret from the keychain ({error}), nor make sure that those removed are back; the vault, which holds them all, is kept and in use, and some may still be in the keychain too"
                ))));
            }
        }
        vault.note(|record| record.turning_on = false);
        *state = State::Unlocked(vault);
        // Turned off again later, it is not offered.
        self.decline_vault();
        Ok(())
    }

    /// Removes the vault: its record first, and then its file. The other way
    /// round, whatever stops the app in between would leave a record without
    /// a file, which says at the next start that the vault is on and missing,
    /// and refuses every login (#520); a file without a record is a vault like
    /// any other. On a failure both stay.
    fn remove_vault(&self) -> Result<(), StoreError> {
        let before = self.record.as_ref().map(|path| (path, read_record(path)));
        if let Some((path, _)) = &before {
            remove_record(path)?;
        }
        match fs::remove_file(&self.vault_file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                if let Some((path, Recorded::Found(record))) = &before {
                    write_record(path, record);
                }
                Err(StoreError(format!("cannot remove the vault file: {error}")))
            }
            _ => Ok(()),
        }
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
        let vault = unlocked_vault(&state)?;
        let kdf = vault.kdf();
        // The keys first (the slow part), then the lock: what is sealed
        // again is the file as it is then, other copies' changes included.
        let opened = Vault::unlock(&self.vault_file, current)?;
        let renewed = Vault::keyed(&self.vault_file, password, kdf)?;
        let lock = WriteLock::take(&self.vault_file)?;
        let mut fresh = opened.reread(Some(&lock))?;
        vault.refuse_older(&fresh)?;
        fresh.advance();
        let renewed = renewed.recorded(self.record.clone());
        renewed.write(&lock, &fresh)?;
        drop(lock);
        // What the user has yet to choose is still to be chosen.
        renewed.body().undecided = std::mem::take(&mut vault.body().undecided);
        Vault::adopt(&mut renewed.body(), fresh);
        renewed.comparison.note(
            vault.comparison.is_owed(),
            vault.comparison.withheld().clone(),
        );
        let keeps = vault.comparison.keeps.load(Ordering::SeqCst);
        renewed.comparison.keeps.store(keeps, Ordering::SeqCst);
        // Whoever still reads from it goes on with the other
        // ([`with`](Self::with)): a lock would close that one only.
        vault.close();
        *state = State::Unlocked(Arc::new(renewed));
        drop(state);
        let (keychain, real) = self.keychain();
        self.settle_kept(keychain, real);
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
    /// bytes) is named before anything is moved. Refused where the policy
    /// requires the vault (#176), and while the keychain has another value
    /// under a name of the vault's: the move would write over it, and the
    /// user has not chosen between the two (#520).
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
        if let Err(why) = crate::policy::in_force().logins_in_keychain() {
            return Err(VaultError::Invalid(why.vault_stays_on().into()));
        }
        let opened = Vault::unlock(&self.vault_file, password)?;
        let lock = WriteLock::take(&self.vault_file)?;
        let file = opened.reread(Some(&lock))?;
        let vault = unlocked_vault(&state)?;
        vault.refuse_older(&file)?;
        let contents = Wiping(file.contents());
        keychain.check_fits(&contents.0).map_err(|error| {
            VaultError::Store(StoreError(format!(
                "{error}; nothing was moved, and the vault stays on"
            )))
        })?;
        let before = Wiping(keychain.contents()?);
        if !vault.is_turning_on() {
            let known = vault.recorded_here();
            let older = file.known_older(known.as_ref());
            let differing = Found::between(&file, &before.0, &older).differing;
            if !differing.0.is_empty() {
                vault.take_in_under(&lock, file);
                vault.set_undecided(differing);
                vault.note(|record| record.compared = Compared::Owed);
                return Err(VaultError::Invalid(CHOOSE_FIRST.into()));
            }
        }
        let mut undo = Wiping::default();
        let mut added = Wiping::default();
        let moved =
            Self::fill_keychain(keychain, &contents.0, &before.0, &mut undo.0, &mut added.0);
        let result = match moved {
            Ok(()) => self.remove_vault().map_err(|error| error.to_string()),
            Err(error) => Err(format!(
                "cannot move the profiles and secrets back to the keychain: {error}"
            )),
        };
        let result = match result {
            Ok(()) => {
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
    /// what it holds). Copies that a turn on cut short left in the keychain
    /// (the record says so) go first, so that none comes back after a start
    /// over whose warning calls them all gone; if they cannot all go, the
    /// vault is not deleted either. In every other case what the keychain
    /// holds is not the vault's: a vault file came back beside it, and it
    /// stays, to be used from then on (#520).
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
        // Which vault it says that of cannot be told while this one is locked.
        let copies = self.record.as_ref().is_some_and(
            |record| matches!(read_record(record), Recorded::Found(found) if found.turning_on),
        );
        if copies {
            keychain.remove_everything().map_err(|error| {
                VaultError::Store(StoreError(format!(
                    "cannot remove the copies of profiles and secrets the keychain still holds ({error}), so the vault was not deleted"
                )))
            })?;
        }
        self.remove_vault()?;
        *state = State::Off;
        // No unlock will come to resume it (#615).
        crate::session::resume_remembering();
        Ok(())
    }

    /// What `use_store` gives with the store in use now. The unlocked vault
    /// is read from without holding the state, as its file may be on a share
    /// that does not answer: a [`lock`](Self::lock) meanwhile takes effect at
    /// once, and this gives nothing then.
    fn with<T>(
        &self,
        use_store: impl Fn(&dyn CredentialStore) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if self.notice_vault_turned_on() {
            return Err(StoreError(TURNED_ON.into()));
        }
        // Before the state is held: deciding may take seconds (#356).
        let (keychain, real) = self.keychain();
        let unless_unlocked = |state: &State| match state {
            State::Off if real => Some(while_off(keychain, &use_store)),
            State::Off => Some(use_store(keychain)),
            State::Locked => Some(Err(store_error(VaultError::Locked))),
            State::Missing => Some(Err(store_error(self.missing()))),
            State::Unlocked(_) => None,
        };
        if let Some(given) = unless_unlocked(&self.state()) {
            return given;
        }
        let Some(vault) = self.open_vault() else {
            // Locked or turned off in between.
            return unless_unlocked(&self.state())
                .unwrap_or_else(|| Err(store_error(VaultError::Locked)));
        };
        self.settle_keychain(&vault, keychain, real, false);
        let given = use_store(&*vault);
        if given.is_err() {
            let gone = vault.refresh();
            if let Err(gone) = &gone {
                self.vault_is_gone(&vault, gone)?;
            }
            if gone.is_err() || vault.is_closed() {
                // Turned off by another copy: the keychain has the logins.
                // Or this copy just locked the vault, unlocked it again or
                // changed the master password.
                if let Some(given) = unless_unlocked(&self.state()) {
                    return given;
                }
                if let Some(vault) = self.open_vault() {
                    return use_store(&*vault);
                }
            }
        }
        given
    }

    /// [`with`](Self::with) for a change. While off, the keychain is
    /// changed under the vault's lock, the vault file looked for again
    /// first: another copy turning the vault on holds the lock from listing
    /// the keychain to emptying it, so a save in between would be left out
    /// of its move. (Where no lock file can be made, no vault can be
    /// written either, and the save goes ahead.) While unlocked, the vault
    /// makes the change to its file as it is then, and refuses it, saying
    /// why, if the file is not the one unlocked here any more: from then on
    /// this store goes by that ([`follow_vault_file`](Self::follow_vault_file)).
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
        if let Some(vault) = self.open_vault() {
            self.settle_keychain(&vault, keychain, real, false);
        }
        let changed = match &*self.state() {
            State::Off if real => {
                let _lock = WriteLock::take(&self.vault_file).ok();
                if present(&self.vault_file) {
                    return Err(StoreError(TURNED_ON.into()));
                }
                // Before the first change: later the profiles found could be
                // ones saved since.
                if let Some(offer) = &self.offer {
                    offer.decide(keychain);
                }
                return while_off(keychain, change);
            }
            State::Off => return change(keychain),
            State::Locked => return Err(StoreError(VaultError::Locked.to_string())),
            State::Missing => return Err(StoreError(self.missing().to_string())),
            State::Unlocked(vault) => change(&**vault),
        };
        if changed.is_err() {
            let _ = self.follow_vault_file();
        } else {
            self.settle_kept(keychain, real);
        }
        changed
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

    /// With the keychain in use, other copies of the app wait meanwhile, as
    /// for any change to it.
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        self.with_change(|store| store.as_one_change(work))
    }

    fn vault_status(&self) -> VaultStatus {
        self.status()
    }

    fn withholds_logins(&self) -> Option<Forbidden> {
        let why = crate::policy::in_force().logins_in_keychain().err()?;
        (self.status() == VaultStatus::Off && self.has_keychain()).then_some(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of a version before vaults had an id (and a counter), put in
    /// the place of the one in use, is an older one.
    #[test]
    fn nothing_is_saved_to_a_file_without_an_id_put_back_while_unlocked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(VAULT_FILE);
        let kdf = KdfParams {
            memory_kib: 8,
            iterations: 1,
            parallelism: 1,
        };
        let vault = Vault::create_with(&path, "master password", kdf, StoreContents::default());
        let vault = vault.unwrap();
        {
            let lock = WriteLock::take(&path).unwrap();
            let mut body = vault.body();
            (body.vault, body.generation) = (None, 0);
            vault.write(&lock, &body).unwrap();
        }
        let backup = fs::read(&path).unwrap();
        // Used as it is until then, and given an id by its first save.
        vault
            .put_secret("lab", "one", &SecretValue::new("1"))
            .unwrap();
        fs::write(&path, &backup).unwrap();
        let refused = vault.put_secret("lab", "two", &SecretValue::new("2"));
        assert!(refused.unwrap_err().0.contains("older"));
        assert_eq!(fs::read(&path).unwrap(), backup);
    }
}
