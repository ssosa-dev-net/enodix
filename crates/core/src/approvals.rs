//! What the user has approved, on this computer, of what a workspace asks
//! to send out of sight (#89).
//!
//! A workspace is files: whoever can write them (a colleague, a shared
//! repository, a workspace from elsewhere) decides what is in them. Two
//! things in it would otherwise have commands sent where the user does not
//! see them:
//!
//! - a platform definition it defines or changes ([`PlatformSource`] other
//!   than built in): its disable-paging, privilege and show-config commands
//!   drive jobs and backups on login, and the enable secret of the user's
//!   own credential profile is typed when its privilege prompt pattern
//!   matches;
//! - a host's `backup_on_login` setting: it sends those commands on a
//!   second channel at every login.
//!
//! Neither is used until the user has said so on this computer. A
//! definition is approved by its [digest](PlatformDefinition::digest), so
//! any change to it (a command, a pattern, a name) asks again; the same
//! definition in another workspace needs no second approval, as it sends
//! the same. A backup on login is approved per host of a workspace
//! ([`LoginBackupKey`]). Built-in definitions need no approval.
//!
//! The approvals are kept in [`FILE_NAME`] in the per-user application data
//! folder, never in a workspace, as the "always" of agent forwarding is.
//! The file is read on every check, so an approval given in another window
//! (or removed by hand) counts at once. A file that cannot be read counts
//! as no approval, and is never overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::platform::{PlatformDefinition, PlatformInUse, PlatformSource};

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "approvals.json";

/// A platform definition the user approved: its digest, and its name then
/// (for the user reading the file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedPlatform {
    pub digest: String,
    pub name: String,
}

/// What an approval of a backup on login covers: this host of this
/// workspace. Another host, a moved host (its id changes) or the same
/// files opened as another workspace ask again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginBackupKey {
    /// The workspace's id (`_workspace.yaml`).
    pub workspace: String,
    /// The host's id in that workspace.
    pub host: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    platforms: Vec<ApprovedPlatform>,
    #[serde(default)]
    login_backups: Vec<LoginBackupKey>,
}

enum Store {
    File(PathBuf),
    Memory(Kept),
}

/// The user's approvals on this computer. Cloning gives another handle to
/// the same approvals.
#[derive(Clone)]
pub struct Approvals {
    store: Arc<Mutex<Store>>,
}

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Approvals")
    }
}

impl Default for Approvals {
    /// None, kept in memory ([`Self::in_memory`]).
    fn default() -> Self {
        Self::in_memory()
    }
}

impl Approvals {
    /// The approvals kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is given.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::with(Store::File(data_folder.join(FILE_NAME)))
    }

    /// Approvals kept only as long as this value (and its clones) lives;
    /// none at first.
    pub fn in_memory() -> Self {
        Self::with(Store::Memory(Kept::default()))
    }

    fn with(store: Store) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is approved now; nothing when the file cannot be read.
    fn kept(&self) -> Kept {
        match &*self.lock() {
            Store::Memory(kept) => kept.clone(),
            Store::File(file) => read(file).unwrap_or_default(),
        }
    }

    /// Changes the approvals with `change`, keeping the result.
    fn update(&self, change: impl FnOnce(&mut Kept)) -> io::Result<()> {
        match &mut *self.lock() {
            Store::Memory(kept) => {
                change(kept);
                Ok(())
            }
            Store::File(file) => {
                let mut kept = match read(file) {
                    Ok(kept) => kept,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Kept::default(),
                    // Never overwrite a file that cannot be read.
                    Err(error) => return Err(error),
                };
                change(&mut kept);
                let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other)?;
                crate::known_hosts::write_atomically(file, &text)
            }
        }
    }

    /// Whether `platform` may be used for what is sent out of sight: it is
    /// built in, or the user approved this very definition (its digest,
    /// worked out again from the definition itself).
    pub fn trusts(&self, platform: &PlatformInUse) -> bool {
        trusted(platform.source, &platform.definition, &self.kept())
    }

    /// Whether the definition whose digest is `digest` is approved.
    pub fn platform_approved(&self, digest: &str) -> bool {
        self.kept().platforms.iter().any(|p| p.digest == digest)
    }

    /// Approves `definition` as it is now: a change to it asks again.
    pub fn approve_platform(&self, definition: &PlatformDefinition) -> io::Result<()> {
        let digest = definition.digest();
        self.update(|kept| {
            if !kept.platforms.iter().any(|p| p.digest == digest) {
                kept.platforms.push(ApprovedPlatform {
                    digest,
                    name: definition.name.clone(),
                });
            }
        })
    }

    /// The definitions approved, in the order they were.
    pub fn approved_platforms(&self) -> Vec<ApprovedPlatform> {
        self.kept().platforms
    }

    /// Whether backups on login of `key`'s host are approved.
    pub fn login_backup_approved(&self, key: &LoginBackupKey) -> bool {
        self.kept().login_backups.contains(key)
    }

    /// Approves backups on login of `key`'s host from now on.
    pub fn approve_login_backup(&self, key: LoginBackupKey) -> io::Result<()> {
        self.update(|kept| {
            if !kept.login_backups.contains(&key) {
                kept.login_backups.push(key);
            }
        })
    }
}

fn trusted(source: PlatformSource, definition: &PlatformDefinition, kept: &Kept) -> bool {
    if !source.from_workspace() {
        // Only as built in: a definition said to be built in that is not
        // the app's own counts as the workspace's.
        if crate::platform::built_in_platform(&definition.name)
            .is_some_and(|built_in| built_in.definition() == *definition)
        {
            return true;
        }
    }
    let digest = definition.digest();
    kept.platforms.iter().any(|p| p.digest == digest)
}

fn read(file: &Path) -> io::Result<Kept> {
    let text = fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
