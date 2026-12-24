//! Whether the user was offered the vault (#509). With the vault off, logins
//! go to the system's keychain, which every program that runs as the user can
//! read, and a new user hardly hears of the vault. So the app asks once where
//! logins should be kept, before the first password is stored
//! ([`ActiveStore::offers_vault`](super::ActiveStore::offers_vault)), and
//! keeps that it did in a small file of the local data folder, which does not
//! roam with the settings: the keychain is a computer's own. (A data folder
//! given with `ENODIX_DATA_DIR` has logins of its own, and its own answer,
//! which goes where the folder goes.)
//!
//! Somebody who had profiles before the question existed is not asked. Which
//! of the two a user is, is decided and kept before their first change to the
//! keychain: a profile without a password (an SSH agent's, an import's) comes
//! before the first password for many, and must not pass for an old one.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::vault::{write_atomically, Wiping};
use super::CredentialStore;

/// The name of the file that says whether the vault was offered.
pub const VAULT_OFFER_FILE: &str = "vault-offer";

/// Where that file lives in the local data folder `local_folder`.
pub fn vault_offer_file(local_folder: &Path) -> PathBuf {
    local_folder.join(VAULT_OFFER_FILE)
}

/// What the file says. It holds nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Offer {
    /// The user had no profiles, and was not asked yet.
    Open,
    /// The user chose, or had profiles before there was a question.
    Settled,
}

/// The file, read afresh each time: other copies of the app share it.
pub(super) struct VaultOffer {
    file: PathBuf,
}

impl VaultOffer {
    pub(super) fn at(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into() }
    }

    /// What was kept; one that cannot be read counts as none.
    fn kept(&self) -> Option<Offer> {
        serde_json::from_slice(&fs::read(&self.file).ok()?).ok()
    }

    /// What to go by while nothing is kept: whether `keychain` has profiles.
    /// `None` while it cannot be read.
    fn told_by(keychain: &dyn CredentialStore) -> Option<Offer> {
        let contents = Wiping(keychain.contents().ok()?);
        Some(if contents.0.profiles.is_empty() {
            Offer::Open
        } else {
            Offer::Settled
        })
    }

    /// Whether the user is still to be asked.
    pub(super) fn is_open(&self, keychain: &dyn CredentialStore) -> bool {
        self.kept().or_else(|| Self::told_by(keychain)) == Some(Offer::Open)
    }

    /// Keeps what is so now, if nothing is kept: to be called before the
    /// keychain is changed.
    pub(super) fn decide(&self, keychain: &dyn CredentialStore) {
        if self.kept().is_none() {
            if let Some(offer) = Self::told_by(keychain) {
                self.keep(offer);
            }
        }
    }

    /// The user chose: never asked again.
    pub(super) fn settle(&self) {
        if self.kept() != Some(Offer::Settled) {
            self.keep(Offer::Settled);
        }
    }

    /// A failure is only said: the login itself is still saved.
    fn keep(&self, offer: Offer) {
        let kept = serde_json::to_vec(&offer)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                if let Some(folder) = self.file.parent() {
                    fs::create_dir_all(folder)?;
                }
                write_atomically(&self.file, &bytes)
            });
        if let Err(error) = kept {
            eprintln!(
                "whether the vault was offered ({}) could not be written: {error}",
                self.file.display()
            );
        }
    }
}
