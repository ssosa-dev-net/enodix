//! The part of the system's keychain that belongs to one data folder
//! (#519).
//!
//! Every copy of the app on a computer uses one keychain. The installed app
//! names its entries after the app's identifier alone. A copy started with a
//! data folder of its own (`ENODIX_DATA_DIR`: a portable copy, a separate
//! profile) has names of its own, `<identifier>.data-<id>:...`: the id is
//! random, and kept in [`KEYCHAIN_NAMES_FILE`] in that folder. So whatever
//! one copy does with its logins (turning its vault on, starting over)
//! leaves those of the others where they are.
//!
//! What names a folder uses follows from the file in it, whoever asks (the
//! app, `enodix-cli`, a script): with none, those of the installed app. Only
//! the app gives a folder names ([`FolderKeychain::with_own_names`]);
//! `enodix-cli` looks only.
//!
//! **Logins from before.** Until this version every copy saved its logins
//! under the installed app's names. When a folder gets names of its own, the
//! logins of the workspaces used in it until then are copied to them, once,
//! and the installed app's stay as they are. A folder whose vault is on has
//! its logins there: nothing is copied. Which workspaces those are is
//! written down with the id, before any other is opened there, and the copy
//! is made the first time the keychain is used (on Linux it may answer
//! later than the app starts). Until it is done nothing is read or saved: a
//! copy cut short is made again.
//!
//! **A data folder that was copied** would have the id of the one it was
//! copied from. The file therefore says which folder it was written in: read
//! in another one while that one is still there with the same id, this
//! folder is a copy. It gets an id of its own, and copies of the other's
//! logins. A folder that was moved (or a stick with another drive letter)
//! keeps its id.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::places::LoginPlaces;
use super::{
    vault, CredentialProfile, CredentialStore, KeychainStore, ProfileSummary, SecretValue,
    StoreContents, StoreError,
};
use crate::app_state::{resolved_path, same_folder, AppState};
use crate::workspace::workspace_id_at;

/// The file in a data folder that holds its id in the keychain.
pub const KEYCHAIN_NAMES_FILE: &str = "keychain-names.json";
/// Held while a copy of the app gives the folder its names, beside it.
const LOCK_FILE: &str = "keychain-names.json.lock";

/// What [`KEYCHAIN_NAMES_FILE`] holds. No secret: whoever reads the id still
/// needs the user's keychain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Names {
    /// 32 hexadecimal digits.
    id: String,
    /// The data folder this was written in, which tells a folder that was
    /// copied from one that was moved.
    folder: String,
    /// The logins still to be copied to these names: until they are, the
    /// names are not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copying: Option<Copying>,
}

/// Which logins a folder's new names start with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Copying {
    /// Those under the installed app's names of the workspaces used in this
    /// folder: the scopes known, and the folders on the list of workspaces.
    Shared {
        scopes: BTreeSet<String>,
        workspaces: Vec<String>,
    },
    /// All those of the data folder with this id, which this one is a copy
    /// of.
    Folder { id: String },
}

impl Names {
    fn new(folder: &Path, copying: Option<Copying>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            folder: written(folder),
            copying,
        }
    }

    /// The names `folder` has; `None` if it has none. A file that cannot be
    /// read is an error, and never replaced: the logins would be out of
    /// sight.
    fn read(folder: &Path) -> Result<Option<Self>, StoreError> {
        let file = folder.join(KEYCHAIN_NAMES_FILE);
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(StoreError(format!(
                    "{} cannot be read ({error}), and it says under which names this data folder's logins are in the keychain",
                    file.display()
                )))
            }
        };
        serde_json::from_slice::<Self>(&bytes)
            .ok()
            .filter(|names| valid(&names.id))
            .map(Some)
            .ok_or_else(|| {
                StoreError(format!(
                    "{} is damaged, and it says under which names this data folder's logins are in the keychain: put it back from a backup, or remove it to set the logins up again",
                    file.display()
                ))
            })
    }

    fn write(&self, folder: &Path) -> Result<(), StoreError> {
        let file = folder.join(KEYCHAIN_NAMES_FILE);
        serde_json::to_vec_pretty(self)
            .map_err(io::Error::other)
            .and_then(|bytes| vault::write_atomically(&file, &bytes))
            .map_err(|error| cannot_keep(folder, &error))
    }
}

/// `folder` as [`Names`] keeps it.
fn written(folder: &Path) -> String {
    resolved_path(folder).display().to_string()
}

/// An id as [`Names::new`] makes it: anything else could name the entries of
/// something else.
fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn cannot_keep(folder: &Path, error: &io::Error) -> StoreError {
    StoreError(format!(
        "cannot keep this data folder's names in the keychain in {}: {error}",
        folder.display()
    ))
}

/// The lock held while a folder gets its names, let go when dropped (and by
/// the system if the process dies). The file stays: it is no lock itself.
struct Lock(fs::File);

impl Lock {
    fn take(folder: &Path) -> io::Result<Self> {
        crate::private::make_folders(folder)?;
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        crate::private::new_file(&mut options);
        let file = options.open(folder.join(LOCK_FILE))?;
        file.lock()?;
        Ok(Self(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// How long, and how often, [`copied_from`] tries the other folder's lock.
const OTHER_LOCK_TRIES: u32 = 20;
const OTHER_LOCK_WAIT: Duration = Duration::from_millis(50);

/// Whether `other`, the folder the id `id` was given in, is another folder
/// that still has it: this one, whose lock is held, is a copy of it then.
/// The same folder by another name (a mapped drive, a mount) is not another
/// one: its lock is the one held here, and cannot be had again.
fn copied_from(other: &Path, id: &str) -> bool {
    if !matches!(Names::read(other), Ok(Some(names)) if names.id == id) {
        return false;
    }
    let Ok(lock) = fs::File::open(other.join(LOCK_FILE)) else {
        return true;
    };
    for _ in 0..OTHER_LOCK_TRIES {
        match lock.try_lock() {
            Ok(()) => {
                let _ = lock.unlock();
                return true;
            }
            // Another copy of the app, for a moment, or this one.
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(OTHER_LOCK_WAIT),
            Err(fs::TryLockError::Error(_)) => return true,
        }
    }
    false
}

/// The keychain of the copy of the app whose data is in one folder (module
/// documentation).
#[derive(Debug, Clone)]
pub struct FolderKeychain {
    /// The installed app's names, and what those of a folder start with.
    shared: KeychainStore,
    folder: PathBuf,
    /// Whether a folder without names of its own is given some.
    gives: bool,
    /// The names in use, once settled: they stay for the run.
    settled: OnceLock<KeychainStore>,
}

impl FolderKeychain {
    /// The keychain of the data folder `folder`, looking only: the names it
    /// has, else (or until the app has copied its logins to them) those of
    /// the installed app, `<prefix>:...`.
    pub fn new(prefix: impl Into<String>, folder: impl Into<PathBuf>) -> Self {
        Self {
            shared: KeychainStore::new(prefix),
            folder: folder.into(),
            gives: false,
            settled: OnceLock::new(),
        }
    }

    /// The same, giving the folder names of its own if it has none: what the
    /// app does with a data folder it was given. Not one of `installed`, the
    /// installed app's own folders: a copy started from a terminal of the
    /// installed app is given those (`ENODIX_DATA_DIR`), and is the same
    /// copy.
    ///
    /// The id is made now, before any workspace is opened in the folder, and
    /// the workspaces used in it until now are noted; the keychain is not
    /// asked anything. What fails here is tried again, and said, when the
    /// keychain is used.
    pub fn with_own_names(mut self, installed: &[PathBuf]) -> Self {
        self.gives = !installed
            .iter()
            .any(|folder| same_folder(folder, &self.folder));
        if self.gives && matches!(Names::read(&self.folder), Ok(None)) {
            if let Ok(_lock) = Lock::take(&self.folder) {
                let _ = self.names();
            }
        }
        self
    }

    /// The names `folder` has of its own (one the app has begun to give
    /// some counts too), looking only: what `enodix-cli clear-keychain`
    /// empties there.
    pub fn own_names(prefix: &str, folder: &Path) -> Result<Option<KeychainStore>, StoreError> {
        Ok(Names::read(folder)?.map(|names| own(prefix, &names.id)))
    }

    /// The folder's names, made (under its lock) if it has none.
    fn names(&self) -> Result<Names, StoreError> {
        if let Some(names) = Names::read(&self.folder)? {
            return Ok(names);
        }
        let copying = if self.vault_is_on() {
            None
        } else {
            Some(self.used_until_now().map_err(|error| {
                StoreError(format!(
                    "cannot tell which workspaces were used in {}, whose logins are to be copied to its own names in the keychain: {error}",
                    self.folder.display()
                ))
            })?)
        };
        let names = Names::new(&self.folder, copying);
        names.write(&self.folder)?;
        Ok(names)
    }

    /// Whether this folder's logins are in its vault. (A data folder of its
    /// own holds the vault's record too.)
    fn vault_is_on(&self) -> bool {
        vault::is_on(
            &vault::vault_file(&self.folder),
            &vault::vault_record_file(&self.folder),
        )
    }

    /// The workspaces used in this folder until now, as it remembers them.
    fn used_until_now(&self) -> io::Result<Copying> {
        Ok(Copying::Shared {
            scopes: LoginPlaces::in_data_folder(&self.folder).workspaces()?,
            workspaces: AppState::load(&self.folder)
                .workspaces
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        })
    }

    /// The entries this folder's copy of the app uses. An error while they
    /// cannot be told, or its logins from before not copied yet: tried again
    /// at the next call.
    fn store(&self) -> Result<&KeychainStore, StoreError> {
        if let Some(store) = self.settled.get() {
            return Ok(store);
        }
        let store = if self.gives {
            self.settle()?
        } else {
            match Names::read(&self.folder)? {
                Some(names) if names.copying.is_none() => self.own(&names.id),
                _ => self.shared.clone(),
            }
        };
        Ok(self.settled.get_or_init(|| store))
    }

    fn own(&self, id: &str) -> KeychainStore {
        own(self.shared.prefix(), id)
    }

    /// Gives the folder names if it has none, or has another folder's, and
    /// copies to them the logins they start with. Other copies of the app
    /// with this folder wait.
    fn settle(&self) -> Result<KeychainStore, StoreError> {
        // Settled by an earlier start, as nearly always: nothing to write,
        // and no one to wait for.
        if let Some(names) = Names::read(&self.folder)? {
            if names.copying.is_none() && names.folder == written(&self.folder) {
                return Ok(self.own(&names.id));
            }
        }
        let _lock = Lock::take(&self.folder).map_err(|error| cannot_keep(&self.folder, &error))?;
        let mut names = self.names()?;
        let here = written(&self.folder);
        if names.folder != here {
            if copied_from(Path::new(&names.folder), &names.id) {
                let copying = if self.vault_is_on() {
                    None
                } else {
                    // Its own were not copied yet: the same ones are wanted.
                    names.copying.or(Some(Copying::Folder { id: names.id }))
                };
                names = Names::new(&self.folder, copying);
            } else {
                names.folder = here;
            }
            names.write(&self.folder)?;
        }
        let own = self.own(&names.id);
        if let Some(copying) = names.copying.take() {
            let copied = match copying {
                Copying::Shared { scopes, workspaces } => {
                    own.copy_scopes_from(&self.shared, &with_scopes_of(scopes, &workspaces))?
                }
                Copying::Folder { id } if valid(&id) => own.copy_entries_from(&self.own(&id))?,
                Copying::Folder { .. } => Default::default(),
            };
            names.write(&self.folder)?;
            if copied.copied > 0 {
                eprintln!(
                    "copied {} saved login(s) in the keychain to the names of the data folder {}",
                    copied.copied,
                    self.folder.display()
                );
            }
        }
        Ok(own)
    }
}

/// The entries of the data folder with the id `id`.
fn own(prefix: &str, id: &str) -> KeychainStore {
    KeychainStore::new(format!("{prefix}.data-{id}"))
}

/// `scopes`, and those of the workspaces in the folders `workspaces`: the
/// identifier of each that is there now, and its path (what profiles were
/// kept under before workspaces had identifiers).
fn with_scopes_of(mut scopes: BTreeSet<String>, workspaces: &[String]) -> BTreeSet<String> {
    for path in workspaces {
        scopes.extend(workspace_id_at(Path::new(path)));
        scopes.insert(written(Path::new(path)));
        scopes.insert(path.clone());
    }
    scopes
}

impl CredentialStore for FolderKeychain {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.store()?.list(scope)
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        self.store()?.get(scope, name)
    }

    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        self.store()?.summaries(scope)
    }

    fn summary(&self, scope: &str, name: &str) -> Result<Option<ProfileSummary>, StoreError> {
        self.store()?.summary(scope, name)
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.store()?.put(scope, profile)
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.store()?.delete(scope, name)
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.store()?.secret_names(scope)
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.store()?.get_secret(scope, name)
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.store()?.put_secret(scope, name, value)
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.store()?.delete_secret(scope, name)
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        self.store()?.contents()
    }

    fn check_fits(&self, contents: &StoreContents) -> Result<(), StoreError> {
        self.store()?.check_fits(contents)
    }

    fn remove_everything(&self) -> Result<(), StoreError> {
        self.store()?.remove_everything()
    }

    fn settles_within(&self) -> Duration {
        self.shared.settles_within()
    }

    fn others(&self) -> Option<&dyn CredentialStore> {
        let own = self.store().ok()?;
        (own.prefix() != self.shared.prefix()).then_some(&self.shared)
    }
}
