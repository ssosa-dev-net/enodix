//! The vault's record (#98): kept in the local data folder, apart from the
//! vault, it says the vault is on, which vault it is and how many times it
//! was saved here. With it a vault file put back older than the last one
//! saved here is used but named, and a vault file gone is not replaced by
//! the keychain without a word. Temporary folders and the memory store
//! only.

use std::fs;
use std::path::PathBuf;

use enodix_core::credentials::{
    vault_missing, vault_record_file, ActiveStore, CredentialProfile, CredentialStore, MemoryStore,
    OlderVaultFile, ProfileAuth, VaultStatus, VAULT_FILE,
};
use tempfile::TempDir;

const MASTER: &str = "correct horse battery staple";
const SCOPE: &str = "workspace-a";

/// A roaming settings folder (the vault) and a local one (the record), as
/// on Windows.
struct Folders {
    _temp: TempDir,
    vault: PathBuf,
    record: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let vault = temp.path().join("Roaming").join(VAULT_FILE);
        let record = vault_record_file(&temp.path().join("Local"));
        fs::create_dir_all(vault.parent().unwrap()).unwrap();
        Self {
            _temp: temp,
            vault,
            record,
        }
    }

    /// The store the app makes at start, over `keychain`.
    fn store(&self, keychain: MemoryStore) -> ActiveStore {
        ActiveStore::new(Box::new(keychain), &self.vault).with_record(&self.record)
    }

    /// A store with the vault turned on and unlocked.
    fn turned_on(&self) -> ActiveStore {
        let store = self.store(MemoryStore::new());
        store.turn_on(MASTER, MASTER).unwrap();
        store
    }

    /// The app started again, the vault unlocked.
    fn restarted(&self) -> ActiveStore {
        let store = self.store(MemoryStore::new());
        store.unlock(MASTER).unwrap();
        store
    }

    fn record(&self) -> serde_json::Value {
        serde_json::from_slice(&fs::read(&self.record).unwrap()).unwrap()
    }
}

fn profile(name: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "admin".into(),
        auth: ProfileAuth::Password {
            password: format!("{name}-secret"),
        },
        enable_secret: None,
    }
}

fn names(store: &dyn CredentialStore) -> Vec<String> {
    let mut names: Vec<String> = store
        .list(SCOPE)
        .unwrap()
        .into_iter()
        .map(|profile| profile.name.clone())
        .collect();
    names.sort();
    names
}

/// The record holds the vault's id and its counter, nothing else: no
/// secret, nothing derived from the master password.
#[test]
fn turning_the_vault_on_writes_its_record_and_each_save_raises_it() {
    let folders = Folders::new();
    let store = folders.turned_on();
    let first = folders.record();
    assert_eq!(first["generation"], 1, "{first}");
    let id = first["vault"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 32);
    store.put(SCOPE, &profile("core")).unwrap();
    let second = folders.record();
    assert_eq!(second["generation"], 2);
    assert_eq!(second["vault"], id.as_str());
    let keys: Vec<&String> = second.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["generation", "vault"]);
    let text = fs::read_to_string(&folders.record).unwrap();
    assert!(
        !text.contains(MASTER) && !text.contains("core-secret"),
        "{text}"
    );
}

/// A file older than the one last saved here (a backup put back): it
/// unlocks and is in use as it is, and the store says it is older; once
/// accepted, it is not.
#[test]
fn a_vault_file_put_back_older_is_used_and_named_until_accepted() {
    let folders = Folders::new();
    let store = folders.turned_on();
    store.put(SCOPE, &profile("core")).unwrap();
    let backup = fs::read(&folders.vault).unwrap();
    store.put(SCOPE, &profile("edge")).unwrap();
    drop(store);
    fs::write(&folders.vault, &backup).unwrap();

    let store = folders.restarted();
    assert_eq!(names(&store), ["core"]);
    assert_eq!(
        store.older_vault_file(),
        Some(OlderVaultFile {
            file: 2,
            saved_here: 3
        })
    );
    // Every start says so, until the file is accepted.
    drop(store);
    let store = folders.restarted();
    assert!(store.older_vault_file().is_some());
    store.accept_vault_file().unwrap();
    assert_eq!(store.older_vault_file(), None);
    assert_eq!(folders.record()["generation"], 2);
    drop(store);
    assert_eq!(folders.restarted().older_vault_file(), None);
}

/// Saving a change to the older file takes it as the current one too.
#[test]
fn a_change_saved_to_an_older_file_takes_it_as_current() {
    let folders = Folders::new();
    let store = folders.turned_on();
    let backup = fs::read(&folders.vault).unwrap();
    store.put(SCOPE, &profile("core")).unwrap();
    drop(store);
    fs::write(&folders.vault, &backup).unwrap();
    let store = folders.restarted();
    assert!(store.older_vault_file().is_some());
    store.put(SCOPE, &profile("edge")).unwrap();
    assert_eq!(store.older_vault_file(), None);
}

/// A roaming profile: the vault saved on another computer is newer than
/// this one's record. No warning, and the record follows it.
#[test]
fn a_vault_file_saved_elsewhere_is_newer_and_raises_the_record() {
    let folders = Folders::new();
    let store = folders.turned_on();
    let here = fs::read(&folders.record).unwrap();
    store.put(SCOPE, &profile("core")).unwrap();
    store.put(SCOPE, &profile("edge")).unwrap();
    drop(store);
    // This computer's record is as it was before the other's two saves.
    fs::write(&folders.record, &here).unwrap();
    let store = folders.restarted();
    assert_eq!(store.older_vault_file(), None);
    assert_eq!(folders.record()["generation"], 3);
}

/// No record (a second computer, the first start after an upgrade), a
/// record that cannot be read, or a record of another vault: no warning,
/// and a record of this vault is made at the unlock.
#[test]
fn no_record_an_unreadable_one_or_another_vault_s_warns_of_nothing() {
    for record in [
        None,
        Some("not json".to_owned()),
        Some(r#"{"vault":"0123456789abcdef0123456789abcdef","generation":99}"#.to_owned()),
    ] {
        let folders = Folders::new();
        let store = folders.turned_on();
        store.put(SCOPE, &profile("core")).unwrap();
        let id = folders.record()["vault"].clone();
        drop(store);
        match &record {
            None => fs::remove_file(&folders.record).unwrap(),
            Some(text) => fs::write(&folders.record, text).unwrap(),
        }
        let store = folders.restarted();
        assert_eq!(store.older_vault_file(), None, "{record:?}");
        assert_eq!(store.status(), VaultStatus::Unlocked);
        assert_eq!(folders.record()["vault"], id, "{record:?}");
        assert_eq!(folders.record()["generation"], 2, "{record:?}");
    }
}

/// The vault file gone while the record says the vault is on: the store
/// is missing, reads and saves nothing (never the keychain in its place),
/// and says why. Put back, it is locked again; turned off instead, the
/// keychain is used.
#[test]
fn a_vault_file_gone_is_missing_not_the_keychain_in_its_place() {
    let folders = Folders::new();
    let store = folders.turned_on();
    store.put(SCOPE, &profile("core")).unwrap();
    drop(store);
    let kept = fs::read(&folders.vault).unwrap();
    fs::remove_file(&folders.vault).unwrap();
    assert!(vault_missing(&folders.vault, &folders.record));

    // What the keychain still holds (from before the vault) is not read.
    let keychain = MemoryStore::new();
    keychain.put(SCOPE, &profile("stale")).unwrap();
    let store = folders.store(keychain);
    assert_eq!(store.status(), VaultStatus::Missing);
    let error = store.list(SCOPE).unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
    assert!(store.put(SCOPE, &profile("new")).is_err());
    assert!(store.unlock(MASTER).is_err());

    // Looked for again once it is back: locked.
    fs::write(&folders.vault, &kept).unwrap();
    assert_eq!(store.status(), VaultStatus::Locked);
    assert!(!vault_missing(&folders.vault, &folders.record));
    drop(store);
    // (Unlocking moves what the keychain still holds into the vault, as
    // ever: an empty keychain here, so the vault is seen as it is.)
    assert_eq!(names(&folders.restarted()), ["core"]);

    // Turned off while missing: the record goes, the keychain is used.
    fs::remove_file(&folders.vault).unwrap();
    let keychain = MemoryStore::new();
    keychain.put(SCOPE, &profile("stale")).unwrap();
    let store = folders.store(keychain);
    store.forget_missing_vault().unwrap();
    assert_eq!(store.status(), VaultStatus::Off);
    assert_eq!(names(&store), ["stale"]);
    assert!(!folders.record.exists());
    assert!(!vault_missing(&folders.vault, &folders.record));
}

/// Turning the vault off, or starting over, removes the record: a vault
/// file gone afterwards is no vault, not a missing one.
#[test]
fn turning_the_vault_off_removes_its_record() {
    let folders = Folders::new();
    let store = folders.turned_on();
    store.turn_off(MASTER).unwrap();
    assert!(!folders.record.exists());
    assert_eq!(folders.store(MemoryStore::new()).status(), VaultStatus::Off);

    let store = folders.turned_on();
    drop(store);
    let store = folders.store(MemoryStore::new());
    store.start_over().unwrap();
    assert!(!folders.record.exists());
}

/// Without a record kept (a store not given one), a file gone is no vault,
/// as before.
#[test]
fn a_store_without_a_record_is_as_before() {
    let folders = Folders::new();
    let store = ActiveStore::new(Box::new(MemoryStore::new()), &folders.vault);
    store.turn_on(MASTER, MASTER).unwrap();
    assert!(!folders.record.exists());
    drop(store);
    fs::remove_file(&folders.vault).unwrap();
    let store = ActiveStore::new(Box::new(MemoryStore::new()), &folders.vault);
    assert_eq!(store.status(), VaultStatus::Off);
}
