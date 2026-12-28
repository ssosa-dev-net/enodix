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
//! in each keychain (a stick is used on several computers, each with its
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
    vault, CopiedEntries, CredentialProfile, CredentialStore, KeychainStore, OneChange,
    ProfileSummary, SecretValue, StoreContents, StoreError,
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
    /// The logins these names start with on a computer. None for a folder
    /// nothing was used in before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_with: Option<StartWith>,
    /// The keychains ([`Names::mark`]) that have got those: with another the
    /// names are not used yet.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    copied_into: BTreeSet<String>,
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
    /// of: as they were when the copy was first used, so once in all.
    Folder { id: String },
}

impl Names {
    fn new(folder: &Path, start_with: Option<StartWith>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            folder: written(folder),
            start_with,
            copied_into: BTreeSet::new(),
        }
    }

    /// What stands for `keychain` ([`this_keychain`]) in
    /// [`copied_into`](Self::copied_into): not what the system calls it,
    /// which whoever finds a stick has no need of.
    fn mark(&self, keychain: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(self.id.as_bytes());
        hash.update(keychain.as_bytes());
        crate::logging::hex(&hash.finalize()[..8])
    }

    /// Whether `keychain` has got the logins these names start with.
    fn ready_in(&self, keychain: &str) -> bool {
        match &self.start_with {
            None => true,
            Some(StartWith::Folder { .. }) => !self.copied_into.is_empty(),
            Some(StartWith::Shared { .. }) => self.copied_into.contains(&self.mark(keychain)),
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

/// Which keychain this is: the user's on this computer, by what the system
/// identifies the two with. Not by their names: a renamed computer has the
/// same keychain, and two can have one name. Where the system does not say,
/// always the same answer: better to copy no logins to a second computer
/// than to copy them again to the first.
fn this_keychain() -> String {
    let (computer, user) = (computer_id(), user_id());
    format!(
        "{} {}",
        computer.unwrap_or_default().trim(),
        user.unwrap_or_default()
    )
}

/// What the system made up for this computer when it was installed.
#[cfg(unix)]
fn computer_id() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|file| fs::read_to_string(file).ok())
}

#[cfg(unix)]
fn user_id() -> Option<String> {
    // SAFETY: always succeeds.
    Some(unsafe { libc::geteuid() }.to_string())
}

/// What the system made up for this computer when it was installed.
#[cfg(windows)]
fn computer_id() -> Option<String> {
    use windows_sys::core::w;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let mut value = [0u16; 128];
    let mut bytes = std::mem::size_of_val(&value) as u32;
    // SAFETY: the names are null-terminated constants, `value` holds
    // `bytes` bytes, and the type written to is optional (null).
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|unit| *unit == 0)?;
    Some(String::from_utf16_lossy(&value[..end]))
}

#[cfg(windows)]
fn user_id() -> Option<String> {
    super::agent::current_user_sid().ok()
}

/// The keychain of the copy of the app whose data is in one folder (module
/// documentation).
#[derive(Debug, Clone)]
pub struct FolderKeychain {
    /// The installed app's names, and what those of a folder start with.
    shared: KeychainStore,
    folder: PathBuf,
    /// Which keychain it is ([`this_keychain`]).
    keychain: String,
    /// Whether the folder is the installed app's own.
    installed: bool,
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
        let installed = installed.iter().any(|one| same_folder(one, &folder));
        if installed {
            let _ = settled.set(shared.clone());
        }
        Self {
            shared,
            folder,
            keychain: this_keychain(),
            installed,
            gives: false,
            settled,
        }
    }

    /// The same, taking the keychain for the one `keychain` names, for
    /// tests: each computer has its own, and a stick goes from one to the
    /// other.
    pub fn taken_for(self, keychain: &str) -> Self {
        Self {
            keychain: keychain.into(),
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

    /// Whether the entries are those of this folder's copy of the app: not
    /// where they are the installed app's only because the folder has no
    /// names of its own yet.
    pub fn is_the_folders(&self) -> bool {
        self.installed
            || self
                .store()
                .is_ok_and(|store| store.prefix() != self.shared.prefix())
    }

    /// The names `folder` has of its own (one the app has begun to give
    /// some counts too): what `enodix-cli clear-keychain` empties there. An
    /// error where the names were given in another folder, there now or not:
    /// only the app tells whether this one was moved or is a copy, whose
    /// names are the other's until the app starts with it.
    pub fn own_names(prefix: &str, folder: &Path) -> Result<Option<KeychainStore>, StoreError> {
        let Some(names) = Names::read(folder)? else {
            return Ok(None);
        };
        if names.folder != written(folder) {
            return Err(StoreError(format!(
                "the data folder {} was moved or copied from {}, and the app was not started with it since. If it is a copy or a backup, just delete it: the logins it names in the keychain are the other folder's. If you moved it, start the app with it once, then try again",
                folder.display(),
                names.folder
            )));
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
                    "cannot tell which workspaces were used in the data folder {}, whose logins are to be copied to its own names in the keychain: its {} or {} cannot be read: {error}",
                    self.folder.display(),
                    super::places::FILE_NAME,
                    crate::app_state::FILE_NAME,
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
        let workspaces: Vec<String> = AppState::try_load(&self.folder)?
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
                Some(names) if names.ready_in(&self.keychain) => self.own(&names.id),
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
            if names.folder == here && names.ready_in(&self.keychain) {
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
                let start_with = if names.ready_in(&self.keychain) {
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
        if !names.ready_in(&self.keychain) {
            let copied = if self.vault_is_on() {
                Default::default()
            } else {
                self.copy_to(&own, &mut names)?
            };
            names.copied_into.insert(names.mark(&self.keychain));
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
                let places = LoginPlaces::in_data_folder(&self.folder);
                let found = scopes_of(workspaces, &places)
                    .map_err(|error| cannot_keep(&self.folder, &error))?;
                scopes.extend(found);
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
/// before workspaces had identifiers). Not the identifier of a folder that
/// `places` knows under the one it had when it was used: whoever writes the
/// workspace could name another one's by now.
fn scopes_of(workspaces: &[String], places: &LoginPlaces) -> io::Result<BTreeSet<String>> {
    let mut scopes = BTreeSet::new();
    for path in workspaces {
        if !places.knows_folder(Path::new(path))? {
            scopes.extend(workspace_id_at(Path::new(path)));
        }
        scopes.insert(written(Path::new(path)));
        scopes.insert(path.clone());
    }
    Ok(scopes)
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

    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        self.store()?.as_one_change(work)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace used here before keeps the identifier it had then; one
    /// that is only on the list is read.
    #[test]
    fn an_identifier_changed_since_brings_no_logins() {
        let temp = tempfile::TempDir::new().unwrap();
        let write = |folder: &str, id: &str| {
            let folder = temp.path().join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("_workspace.yaml"), format!("id: {id}\n")).unwrap();
            folder
        };
        let used = write("used", "mine");
        let places = LoginPlaces::in_memory();
        places
            .note_folder(&crate::workspace::Workspace::open(&used).unwrap())
            .unwrap();
        write("used", "another");
        let listed = write("listed", "listed-only");
        let paths = [used, listed].map(|path| path.display().to_string());
        let scopes = scopes_of(&paths, &places).unwrap();
        assert!(scopes.contains("listed-only"));
        assert!(!scopes.contains("another"));
    }

    /// What the system identifies the computer and the user with: a renamed
    /// computer still has the same keychain.
    #[test]
    fn a_keychain_is_known_by_the_ids_of_the_computer_and_the_user() {
        let keychain = this_keychain();
        assert_eq!(keychain, this_keychain());
        let user = user_id().expect("the system knows who runs this");
        assert!(keychain.ends_with(&format!(" {user}")), "{keychain}");
        // Not every Linux container has an id.
        let computer = computer_id();
        assert!(computer.is_some() || cfg!(not(windows)));
        #[cfg(target_os = "linux")]
        assert_eq!(
            computer,
            fs::read_to_string("/etc/machine-id")
                .or_else(|_| fs::read_to_string("/var/lib/dbus/machine-id"))
                .ok()
        );
        let computer = computer.unwrap_or_default();
        assert!(keychain.starts_with(computer.trim()), "{keychain}");
    }
}
