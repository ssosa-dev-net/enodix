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
//! `enodix-cli` looks only. The installed app's own folders never have names
//! of their own: a file that got there (with the files of another data
//! folder) counts for nothing.
//!
//! **Logins from before.** Until this version every copy saved its logins
//! under the installed app's names. When a folder gets names of its own, the
//! logins of the workspaces used in it until then are copied to them, once
//! on each computer (a stick is used on several, each with a keychain of its
//! own), and the installed app's stay as they are. A folder whose vault is on
//! has its logins there: nothing is copied. Which workspaces those are is
//! written down with the id, before any other is opened there, and the copy
//! is made the first time the keychain is used (on Linux it may answer
//! later than the app starts). Until it is done nothing is read or saved: a
//! copy cut short is made again.
//!
//! **A data folder that was copied** would have the id of the one it was
//! copied from. The file therefore says which folder it was written in: read
//! in another one while that one is still there with the same id, this
//! folder is a copy. The app gives it an id of its own, and copies of the
//! other's logins. A folder that was moved (or a stick with another drive
//! letter) keeps its id.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::places::LoginPlaces;
use super::{
    vault, CopiedEntries, CredentialProfile, CredentialStore, KeychainStore, ProfileSummary,
    SecretValue, StoreContents, StoreError,
};
use crate::app_state::{resolved_path, same_folder, AppState};
use crate::logging::this_computer;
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
    /// The logins these names start with on a computer. None for a folder
    /// nothing was used in before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_with: Option<StartWith>,
    /// The computers ([`Names::mark`]) whose keychain has got those: on
    /// another the names are not used yet.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    copied_on: BTreeSet<String>,
}

/// Which logins a folder's new names start with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StartWith {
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
    fn new(folder: &Path, start_with: Option<StartWith>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            folder: written(folder),
            start_with,
            copied_on: BTreeSet::new(),
        }
    }

    /// What stands for `computer` in [`copied_on`](Self::copied_on): not its
    /// name, which whoever finds a stick has no need of.
    fn mark(&self, computer: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(self.id.as_bytes());
        hash.update(computer.as_bytes());
        hash.finalize()[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Whether `computer`'s keychain has the logins these names start with.
    fn ready_on(&self, computer: &str) -> bool {
        self.start_with.is_none() || self.copied_on.contains(&self.mark(computer))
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

/// Whether `folder`, whose names say they were written in `other` with the id
/// `id`, is a copy of that one: it is another folder, there now, and still
/// has the id. The same folder by another name (a mapped drive, a mount) is
/// not another one: a file made in this one shows up in it.
fn is_copy_of(folder: &Path, other: &Path, id: &str) -> io::Result<bool> {
    if !matches!(Names::read(other), Ok(Some(names)) if names.id == id) {
        return Ok(false);
    }
    let name = format!(
        "{KEYCHAIN_NAMES_FILE}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    );
    let made = folder.join(&name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    crate::private::new_file(&mut options);
    drop(options.open(&made)?);
    let there = other.join(&name).exists();
    let _ = fs::remove_file(&made);
    Ok(!there)
}

/// The keychain of the copy of the app whose data is in one folder (module
/// documentation).
#[derive(Debug, Clone)]
pub struct FolderKeychain {
    /// The installed app's names, and what those of a folder start with.
    shared: KeychainStore,
    folder: PathBuf,
    /// The name of this computer, whose keychain it is.
    computer: String,
    /// Whether a folder without names of its own is given some.
    gives: bool,
    /// The names in use, once settled: they stay for the run.
    settled: OnceLock<KeychainStore>,
}

impl FolderKeychain {
    /// The keychain of the data folder `folder`, looking only: the names it
    /// has, else (or until the app has copied its logins to them) those of
    /// the installed app, `<prefix>:...`. Always those for a folder that is
    /// one of `installed`, the installed app's own: a copy started from a
    /// terminal of the installed app is given it (`ENODIX_DATA_DIR`), and is
    /// the same copy.
    pub fn new(
        prefix: impl Into<String>,
        folder: impl Into<PathBuf>,
        installed: &[PathBuf],
    ) -> Self {
        let (shared, folder) = (KeychainStore::new(prefix), folder.into());
        let settled = OnceLock::new();
        if installed.iter().any(|one| same_folder(one, &folder)) {
            let _ = settled.set(shared.clone());
        }
        Self {
            shared,
            folder,
            computer: this_computer(),
            gives: false,
            settled,
        }
    }

    /// The same on the computer named `computer`, for tests: each has a
    /// keychain of its own, and a stick goes from one to the other.
    pub fn on_computer(self, computer: &str) -> Self {
        Self {
            computer: computer.into(),
            ..self
        }
    }

    /// The same, giving the folder names of its own if it has none: what the
    /// app does with a data folder it was given.
    ///
    /// The id is made now, before any workspace is opened in the folder, and
    /// the workspaces used in it until now are noted; the keychain is not
    /// asked anything. What fails here is tried again, and said, when the
    /// keychain is used.
    pub fn with_own_names(mut self) -> Self {
        if self.settled.get().is_some() {
            return self;
        }
        self.gives = true;
        if matches!(Names::read(&self.folder), Ok(None)) {
            if let Ok(_lock) = Lock::take(&self.folder) {
                let _ = self.names();
            }
        }
        self
    }

    /// The names `folder` has of its own (one the app has begun to give
    /// some counts too): what `enodix-cli clear-keychain` empties there. An
    /// error for a copy of another data folder the app was not started with
    /// yet: the names it has are the other's.
    pub fn own_names(prefix: &str, folder: &Path) -> Result<Option<KeychainStore>, StoreError> {
        let Some(names) = Names::read(folder)? else {
            return Ok(None);
        };
        if names.folder != written(folder) {
            let copy = is_copy_of(folder, Path::new(&names.folder), &names.id)
                .map_err(|error| cannot_keep(folder, &error))?;
            if copy {
                return Err(StoreError(format!(
                    "{} is a copy of the data folder {} and has no logins of its own in the keychain: those its names stand for are the other's. It gets its own when the app starts with it",
                    folder.display(),
                    names.folder
                )));
            }
        }
        Ok(Some(own(prefix, &names.id)))
    }

    /// The folder's names, made (under its lock) if it has none.
    fn names(&self) -> Result<Names, StoreError> {
        if let Some(names) = Names::read(&self.folder)? {
            return Ok(names);
        }
        let start_with = match self.used_until_now() {
            Ok(used) => used,
            // Its logins are in the vault: nothing needs to be copied.
            Err(_) if self.vault_is_on() => None,
            Err(error) => {
                return Err(StoreError(format!(
                    "cannot tell which workspaces were used in the data folder {}, whose logins are to be copied to its own names in the keychain: its {} cannot be read: {error}",
                    self.folder.display(),
                    super::places::FILE_NAME,
                )))
            }
        };
        let names = Names::new(&self.folder, start_with);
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

    /// The workspaces used in this folder until now, as it remembers them;
    /// `None` for none.
    fn used_until_now(&self) -> io::Result<Option<StartWith>> {
        let scopes = LoginPlaces::in_data_folder(&self.folder).workspaces()?;
        let workspaces: Vec<String> = AppState::load(&self.folder)
            .workspaces
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        Ok((!scopes.is_empty() || !workspaces.is_empty())
            .then_some(StartWith::Shared { scopes, workspaces }))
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
                Some(names) if names.ready_on(&self.computer) => self.own(&names.id),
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
        let here = written(&self.folder);
        // Settled by an earlier start, as nearly always: nothing to write,
        // and no one to wait for.
        if let Some(names) = Names::read(&self.folder)? {
            if names.folder == here && names.ready_on(&self.computer) {
                return Ok(self.own(&names.id));
            }
        }
        let cannot_keep = |error: &io::Error| cannot_keep(&self.folder, error);
        let _lock = Lock::take(&self.folder).map_err(|error| cannot_keep(&error))?;
        let mut names = self.names()?;
        if names.folder != here {
            let other = Path::new(&names.folder);
            if is_copy_of(&self.folder, other, &names.id).map_err(|error| cannot_keep(&error))? {
                // If the other's own were not copied here yet, the same ones
                // are wanted.
                let start_with = if names.ready_on(&self.computer) {
                    Some(StartWith::Folder { id: names.id })
                } else {
                    names.start_with
                };
                names = Names::new(&self.folder, start_with);
            } else {
                names.folder = here;
            }
            names.write(&self.folder)?;
        }
        let own = self.own(&names.id);
        if !names.ready_on(&self.computer) {
            let copied = if self.vault_is_on() {
                Default::default()
            } else {
                self.copy_to(&own, &mut names)?
            };
            names.copied_on.insert(names.mark(&self.computer));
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

    /// Copies to `own` the logins `names` start with, and notes the
    /// workspaces' identifiers found on the way: their folders may not be
    /// there on the next computer.
    fn copy_to(&self, own: &KeychainStore, names: &mut Names) -> Result<CopiedEntries, StoreError> {
        match &mut names.start_with {
            Some(StartWith::Shared { scopes, workspaces }) => {
                scopes.extend(scopes_of(workspaces));
                own.copy_scopes_from(&self.shared, scopes)
            }
            Some(StartWith::Folder { id }) if valid(id) => own.copy_entries_from(&self.own(id)),
            _ => Ok(CopiedEntries::default()),
        }
    }
}

/// The entries of the data folder with the id `id`.
fn own(prefix: &str, id: &str) -> KeychainStore {
    KeychainStore::new(format!("{prefix}.data-{id}"))
}

/// The scopes of the workspaces in the folders `workspaces`: the identifier
/// of each that is there now, and its path (what profiles were kept under
/// before workspaces had identifiers).
fn scopes_of(workspaces: &[String]) -> BTreeSet<String> {
    let mut scopes = BTreeSet::new();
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
