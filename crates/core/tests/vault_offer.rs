//! Where logins should be kept is asked once, before the first password is
//! stored (#509), and not of somebody who has profiles already. Temporary
//! folders and the memory store only.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use enodix_core::credentials::{
    vault_offer_file, vault_record_file, ActiveStore, CredentialProfile, CredentialStore,
    MemoryStore, OneChange, ProfileAuth, ProfileSummary, SecretValue, StoreContents, StoreError,
    VaultStatus, VAULT_FILE,
};
use tempfile::TempDir;

const MASTER: &str = "correct horse battery staple";
const SCOPE: &str = "workspace-a";

/// The computer's keychain, which stays while the app starts again.
#[derive(Clone, Default)]
struct Keychain(Arc<MemoryStore>, Arc<AtomicBool>);

impl Keychain {
    /// Refuses while the keyring is locked, as the second field says.
    fn open(&self) -> Result<&MemoryStore, StoreError> {
        if self.1.load(Ordering::SeqCst) {
            return Err(StoreError("the keyring is locked".into()));
        }
        Ok(&self.0)
    }
}

impl CredentialStore for Keychain {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.open()?.list(scope)
    }
    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        self.open()?.get(scope, name)
    }
    fn summaries(&self, scope: &str) -> Result<Vec<ProfileSummary>, StoreError> {
        self.open()?.summaries(scope)
    }
    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.open()?.put(scope, profile)
    }
    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.open()?.delete(scope, name)
    }
    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.open()?.secret_names(scope)
    }
    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.open()?.get_secret(scope, name)
    }
    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.open()?.put_secret(scope, name, value)
    }
    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.open()?.delete_secret(scope, name)
    }
    fn contents(&self) -> Result<StoreContents, StoreError> {
        self.open()?.contents()
    }
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        self.open()?.as_one_change(work)
    }
}

struct Computer {
    temp: TempDir,
    keychain: Keychain,
}

impl Computer {
    fn new() -> Self {
        Self {
            temp: TempDir::new().unwrap(),
            keychain: Keychain::default(),
        }
    }

    fn vault(&self) -> PathBuf {
        self.temp.path().join(VAULT_FILE)
    }

    fn offer(&self) -> PathBuf {
        vault_offer_file(&self.temp.path().join("local"))
    }

    /// The store the app makes at a start.
    fn start(&self) -> ActiveStore {
        ActiveStore::new(Box::new(self.keychain.clone()), self.vault())
            .with_record(vault_record_file(&self.temp.path().join("local")))
            .offering_vault(self.offer())
    }

    /// The same of a version that did not ask yet.
    fn start_older_version(&self) -> ActiveStore {
        ActiveStore::new(Box::new(self.keychain.clone()), self.vault())
            .with_record(vault_record_file(&self.temp.path().join("local")))
    }
}

fn password(name: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "admin".into(),
        auth: ProfileAuth::Password {
            password: "s3cret".into(),
        },
        enable_secret: None,
    }
}

fn agent(name: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "admin".into(),
        auth: ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        enable_secret: None,
    }
}

#[test]
fn a_new_user_is_asked_until_they_choose_the_keychain() {
    let computer = Computer::new();
    let store = computer.start();
    assert!(store.offers_vault());
    // Asked and not answered: asked again, also after a restart.
    assert!(store.offers_vault());
    assert!(computer.start().offers_vault());

    store.decline_vault();
    assert!(!store.offers_vault());
    store.put(SCOPE, &password("core")).unwrap();
    assert!(computer.keychain.get(SCOPE, "core").unwrap().is_some());

    // Not again after a restart, nor once every profile is gone.
    let store = computer.start();
    assert!(!store.offers_vault());
    store.delete(SCOPE, "core").unwrap();
    assert!(!store.offers_vault());
}

#[test]
fn a_new_user_who_chooses_the_vault_is_not_asked_again() {
    let computer = Computer::new();
    let store = computer.start();
    store.turn_on(MASTER, MASTER).unwrap();
    assert!(!store.offers_vault());
    store.put(SCOPE, &password("core")).unwrap();
    assert!(computer.keychain.get(SCOPE, "core").unwrap().is_none());

    // Nor when they turn it off, with nothing left to keep.
    store.delete(SCOPE, "core").unwrap();
    store.turn_off(MASTER).unwrap();
    assert!(!store.offers_vault());
    assert!(!computer.start().offers_vault());
}

#[test]
fn somebody_with_profiles_already_is_not_asked() {
    let computer = Computer::new();
    computer
        .start_older_version()
        .put("another-workspace", &agent("agent"))
        .unwrap();
    let store = computer.start();
    assert!(!store.offers_vault());
    // Deleting the last of them does not make them a new user.
    store.delete("another-workspace", "agent").unwrap();
    assert!(!store.offers_vault());
}

#[test]
fn a_vault_from_before_the_question_was_chosen() {
    let computer = Computer::new();
    computer
        .start_older_version()
        .turn_on(MASTER, MASTER)
        .unwrap();
    let store = computer.start();
    assert_eq!(store.status(), VaultStatus::Locked);
    assert!(!store.offers_vault());
    store.unlock(MASTER).unwrap();
    store.turn_off(MASTER).unwrap();
    assert!(!store.offers_vault());
}

#[test]
fn a_profile_without_a_password_does_not_use_up_the_question() {
    let computer = Computer::new();
    let store = computer.start();
    store.put(SCOPE, &agent("imported")).unwrap();
    assert!(store.offers_vault());
    assert!(computer.start().offers_vault());

    // The vault takes in what was saved before.
    store.turn_on(MASTER, MASTER).unwrap();
    assert!(store.get(SCOPE, "imported").unwrap().is_some());
}

#[test]
fn there_is_nothing_to_choose_without_a_keychain() {
    let computer = Computer::new();
    let store = ActiveStore::without_keychain(computer.vault()).offering_vault(computer.offer());
    assert!(store.needs_vault());
    assert!(!store.offers_vault());
}

#[test]
fn a_store_that_was_not_told_to_offer_the_vault_does_not() {
    assert!(!Computer::new().start_older_version().offers_vault());
}

#[test]
fn a_damaged_file_is_as_none() {
    let computer = Computer::new();
    computer.start().decline_vault();
    fs::write(computer.offer(), b"\0").unwrap();
    assert!(computer.start().offers_vault());

    computer.keychain.put(SCOPE, &password("core")).unwrap();
    assert!(!computer.start().offers_vault());
}

#[test]
fn copies_of_the_app_share_the_answer() {
    let computer = Computer::new();
    let (one, other) = (computer.start(), computer.start());
    assert!(one.offers_vault() && other.offers_vault());
    one.decline_vault();
    assert!(!other.offers_vault());
}

#[test]
fn a_keychain_that_cannot_be_read_refuses_the_save_and_asks_nothing() {
    let computer = Computer::new();
    computer.keychain.1.store(true, Ordering::SeqCst);
    let store = computer.start();
    assert!(!store.offers_vault());
    let error = store.put(SCOPE, &password("core")).unwrap_err();
    assert!(error.to_string().contains("the keyring is locked"));

    // Unlocked, it is found that the question is still to be asked.
    computer.keychain.1.store(false, Ordering::SeqCst);
    assert!(store.offers_vault());
}
