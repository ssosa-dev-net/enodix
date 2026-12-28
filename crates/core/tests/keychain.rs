//! The keychain credential store against the real keychain: Windows'
//! Credential Manager, or on Linux the Secret Service of the session
//! (#97; without one these tests say so and pass, unless
//! `ENODIX_REQUIRE_KEYCHAIN` is set, as in CI, which starts one). Every
//! entry these tests write is named with a throwaway `enodix-test-<random>`
//! prefix and deleted when the test ends, pass or fail; nothing else in the
//! user's keychain is read or changed.
//!
//! Several processes using the keychain at once (#138) are played by this
//! test binary run again as helpers (`support/processes.rs`); what killed
//! test processes left in Credential Manager is swept at the start
//! (`support/keychain.rs`).
#![cfg(any(windows, target_os = "linux"))]

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    vault_file, vault_record_file, ActiveStore, AuthDraft, CredentialProfile, CredentialStore,
    KeychainStore, ProfileAuth, ProfileDraft, Profiles, RemovedEntries, SecretValue, Secrets,
    StoreContents, Vault,
};
use enodix_core::workspace::Workspace;
use support::credentials::cut_the_turn_on_short;
#[cfg(windows)]
use support::keychain::{entries_out_of_turn, UndeletableEntry, LEFTOVER_AGE};
use support::keychain::{keychain_here, prefix_of, sweep_leftovers, TEST_PREFIX};
use support::processes;

const SCOPE_A: &str = r"C:\enodix-test\customer-a";
const SCOPE_B: &str = r"C:\enodix-test\customer-b";

/// A keychain store under a fresh test prefix that deletes every entry
/// (profiles and secrets) of the test scopes when dropped.
struct TestKeychain {
    store: KeychainStore,
    prefix: String,
}

impl TestKeychain {
    fn new() -> Self {
        let suffix: u64 = rand::random();
        Self::with_prefix(format!("{TEST_PREFIX}{suffix:016x}"))
    }

    fn with_prefix(prefix: String) -> Self {
        assert!(prefix.starts_with(TEST_PREFIX));
        sweep_leftovers();
        Self {
            store: KeychainStore::new(prefix.clone()),
            prefix,
        }
    }
}

impl Drop for TestKeychain {
    fn drop(&mut self) {
        for scope in [SCOPE_A, SCOPE_B] {
            clear(&self.store, scope);
        }
        // Whatever else a test that failed part-way left under the prefix,
        // readable or not: leftovers fill Credential Manager until it
        // refuses every write ("not enough memory resources").
        let _ = self.store.remove_all();
    }
}

fn clear(store: &KeychainStore, scope: &str) {
    for profile in store.list(scope).unwrap_or_default() {
        let _ = store.delete(scope, &profile.name);
    }
    for name in store.secret_names(scope).unwrap_or_default() {
        let _ = store.delete_secret(scope, &name);
    }
}

fn password_profile(name: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: Some("en4ble".into()),
    }
}

#[test]
fn profiles_are_written_read_listed_and_deleted() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    let key_profile = CredentialProfile {
        name: "Backbone Key".into(),
        username: "ops".into(),
        auth: ProfileAuth::PrivateKey {
            key_file: PathBuf::from(r"C:\keys\id_ed25519"),
            passphrase: Some("pässphrase".into()),
        },
        enable_secret: None,
    };

    store
        .put(SCOPE_A, &password_profile("lab-admin", "pw1"))
        .unwrap();
    store.put(SCOPE_A, &key_profile).unwrap();

    assert_eq!(
        store.get(SCOPE_A, "lab-admin").unwrap(),
        Some(password_profile("lab-admin", "pw1"))
    );
    // Names match ignoring case.
    assert_eq!(
        store.get(SCOPE_A, "backbone key").unwrap(),
        Some(key_profile.clone())
    );
    let mut names: Vec<String> = store
        .list(SCOPE_A)
        .unwrap()
        .into_iter()
        .map(|p| p.name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["Backbone Key", "lab-admin"]);

    // Writing the same name again replaces it.
    store
        .put(SCOPE_A, &password_profile("LAB-ADMIN", "pw2"))
        .unwrap();
    assert_eq!(
        store.get(SCOPE_A, "lab-admin").unwrap(),
        Some(password_profile("LAB-ADMIN", "pw2"))
    );
    assert_eq!(store.list(SCOPE_A).unwrap().len(), 2);

    assert!(store.delete(SCOPE_A, "lab-admin").unwrap());
    assert!(!store.delete(SCOPE_A, "lab-admin").unwrap());
    assert_eq!(store.get(SCOPE_A, "lab-admin").unwrap(), None);
    assert_eq!(store.list(SCOPE_A).unwrap(), [key_profile]);
}

#[test]
fn each_scope_keeps_its_own_profiles() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;

    store
        .put(SCOPE_A, &password_profile("shared-name", "a"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("shared-name", "b"))
        .unwrap();

    assert_eq!(
        store.get(SCOPE_A, "shared-name").unwrap(),
        Some(password_profile("shared-name", "a"))
    );
    assert_eq!(
        store.get(SCOPE_B, "shared-name").unwrap(),
        Some(password_profile("shared-name", "b"))
    );
    assert_eq!(store.list(SCOPE_B).unwrap().len(), 1);
    assert!(store.list(r"C:\enodix-test\nobody").unwrap().is_empty());
}

/// Credential Manager does not tell letter cases apart: a scope that differs
/// from another only in them neither replaces nor deletes the other's logins.
#[cfg(windows)]
#[test]
fn a_scope_in_other_letters_leaves_the_logins_alone() {
    const THEIRS: &str = "3F2B8C4E-TEST";
    const OURS: &str = "3f2b8c4e-test";
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    store.put(OURS, &password_profile("core", "pw")).unwrap();
    store
        .put_secret(OURS, "token", &SecretValue::new("t"))
        .unwrap();
    for refused in [
        store.put(THEIRS, &password_profile("core", "x")).err(),
        store
            .put_secret(THEIRS, "token", &SecretValue::new("x"))
            .err(),
        store.delete(THEIRS, "core").err(),
        store.delete_secret(THEIRS, "token").err(),
    ] {
        assert!(refused.unwrap().0.contains("letter case"));
    }
    assert!(store.get(OURS, "core").unwrap().is_some());
    assert!(store.get_secret(OURS, "token").unwrap().is_some());
    store.delete(OURS, "core").unwrap();
    store.delete_secret(OURS, "token").unwrap();
}

#[cfg(windows)]
#[test]
fn a_profile_too_large_for_the_keychain_is_refused() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;

    let result = store.put(SCOPE_A, &password_profile("huge", &"x".repeat(4000)));

    assert!(result.is_err());
    assert_eq!(store.get(SCOPE_A, "huge").unwrap(), None);
}

/// Deletes every profile of the scopes when dropped.
struct Cleanup<'a> {
    store: &'a KeychainStore,
    scopes: Vec<String>,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for scope in &self.scopes {
            clear(self.store, scope);
        }
    }
}

#[test]
fn two_workspaces_with_a_profile_of_the_same_name_do_not_collide_in_the_keychain() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    let parent = tempfile::TempDir::new().unwrap();
    let acme = Workspace::create(parent.path().join("acme")).unwrap();
    let globex = Workspace::create(parent.path().join("globex")).unwrap();
    let _cleanup = Cleanup {
        store,
        scopes: vec![acme.credential_scope(), globex.credential_scope()],
    };
    let draft = |username: &str| ProfileDraft {
        name: "core".into(),
        username: username.into(),
        auth: AuthDraft::Password {
            password: Some("pw".into()),
        },
        enable_secret: None,
    };

    Profiles::new(store, &acme)
        .save(None, &draft("acme-admin"))
        .unwrap();
    Profiles::new(store, &globex)
        .save(None, &draft("globex-admin"))
        .unwrap();

    let username = |workspace: &Workspace| {
        Profiles::new(store, workspace)
            .profile("core")
            .unwrap()
            .map(|profile| profile.username.clone())
    };
    assert_eq!(username(&acme).as_deref(), Some("acme-admin"));
    assert_eq!(username(&globex).as_deref(), Some("globex-admin"));
}

#[test]
fn secrets_are_written_read_listed_and_deleted_beside_profiles() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    let value = |scope: &str, name: &str| {
        store
            .get_secret(scope, name)
            .unwrap()
            .map(|value| value.expose().to_owned())
    };

    store
        .put_secret(SCOPE_A, "NetBox-Token", &SecretValue::new("t0kén"))
        .unwrap();
    store
        .put_secret(SCOPE_A, "backup.key", &SecretValue::new("k3y"))
        .unwrap();
    store
        .put_secret(SCOPE_B, "netbox-token", &SecretValue::new("other"))
        .unwrap();
    // A profile of the same name is another entry.
    store
        .put(SCOPE_A, &password_profile("netbox-token", "pw"))
        .unwrap();

    assert_eq!(value(SCOPE_A, "netbox-token").as_deref(), Some("t0kén"));
    assert_eq!(value(SCOPE_B, "NETBOX-TOKEN").as_deref(), Some("other"));
    let mut names = store.secret_names(SCOPE_A).unwrap();
    names.sort();
    assert_eq!(names, ["NetBox-Token", "backup.key"]);
    assert_eq!(store.list(SCOPE_A).unwrap().len(), 1);

    store
        .put_secret(SCOPE_A, "NetBox-Token", &SecretValue::new("r0tated"))
        .unwrap();
    assert_eq!(value(SCOPE_A, "netbox-token").as_deref(), Some("r0tated"));

    assert!(store.delete_secret(SCOPE_A, "netbox-token").unwrap());
    assert!(!store.delete_secret(SCOPE_A, "netbox-token").unwrap());
    assert_eq!(value(SCOPE_A, "netbox-token"), None);
    assert_eq!(store.secret_names(SCOPE_A).unwrap(), ["backup.key"]);
    assert_eq!(
        store.get(SCOPE_A, "netbox-token").unwrap(),
        Some(password_profile("netbox-token", "pw"))
    );
    assert!(store.delete(SCOPE_A, "netbox-token").unwrap());
    assert_eq!(value(SCOPE_B, "netbox-token").as_deref(), Some("other"));
}

#[test]
fn a_workspace_keeps_its_secrets_in_the_keychain_and_leaves_nothing_behind() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    let parent = tempfile::TempDir::new().unwrap();
    let acme = Workspace::create(parent.path().join("acme")).unwrap();
    let scope = acme.credential_scope();
    {
        let _cleanup = Cleanup {
            store,
            scopes: vec![scope.clone()],
        };
        let secrets = Secrets::new(store, &acme);
        secrets.add("api-token", "s3cret").unwrap();
        secrets.replace("API-TOKEN", "r0tated").unwrap();

        assert_eq!(secrets.list().unwrap(), ["api-token"]);
        assert_eq!(
            secrets
                .get("api-token")
                .unwrap()
                .map(|v| v.expose().to_owned()),
            Some("r0tated".into())
        );
    }
    assert!(store.secret_names(&scope).unwrap().is_empty());
    assert!(store.list(&scope).unwrap().is_empty());
}

#[test]
fn everything_is_listed_across_scopes_and_only_under_the_prefix() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let other = TestKeychain::new();
    let store = &keychain.store;
    store
        .put(SCOPE_A, &password_profile("core", "pw-a"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("core", "pw-b"))
        .unwrap();
    store
        .put_secret(SCOPE_B, "Token", &SecretValue::new("t0ken"))
        .unwrap();
    other
        .store
        .put(SCOPE_A, &password_profile("elsewhere", "x"))
        .unwrap();

    let everything = store.contents().unwrap().sorted();
    let profiles: Vec<_> = everything
        .profiles
        .iter()
        .map(|p| (p.scope.as_str(), p.profile.name.as_str()))
        .collect();
    assert_eq!(profiles, [(SCOPE_A, "core"), (SCOPE_B, "core")]);
    let secrets: Vec<_> = everything
        .secrets
        .iter()
        .map(|s| (s.scope.as_str(), s.name.as_str(), s.value.expose()))
        .collect();
    assert_eq!(secrets, [(SCOPE_B, "Token", "t0ken")]);
}

// The vault's moves over the real Credential Manager (#125): what was only
// tested on the memory stand-in.

const MASTER: &str = "correct horse battery staple";

/// Two profiles and a secret in two scopes; what the keychain then holds.
fn fill(store: &KeychainStore) -> StoreContents {
    store
        .put(SCOPE_A, &password_profile("core", "pw-a"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("core", "pw-b"))
        .unwrap();
    store
        .put_secret(SCOPE_B, "Token", &SecretValue::new("t0ken"))
        .unwrap();
    store.contents().unwrap().sorted()
}

fn nothing_left(store: &KeychainStore) {
    assert_eq!(store.count_all().unwrap(), RemovedEntries::default());
}

#[test]
fn the_vault_moves_everything_out_of_the_real_keychain_and_back() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let everything = fill(&keychain.store);
    let data = tempfile::TempDir::new().unwrap();
    let store = ActiveStore::new(Box::new(keychain.store.clone()), vault_file(data.path()));

    store.turn_on(MASTER, MASTER).unwrap();
    nothing_left(&keychain.store);
    assert_eq!(store.contents().unwrap().sorted(), everything);
    let vault = Vault::unlock(&vault_file(data.path()), MASTER).unwrap();
    assert_eq!(vault.contents().unwrap().sorted(), everything);

    store.turn_off(MASTER).unwrap();
    assert!(!vault_file(data.path()).exists());
    assert_eq!(keychain.store.contents().unwrap().sorted(), everything);
}

#[cfg(windows)]
#[test]
fn turning_off_with_a_profile_too_large_for_a_windows_credential_names_it_and_moves_nothing() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let data = tempfile::TempDir::new().unwrap();
    let store = ActiveStore::new(Box::new(keychain.store.clone()), vault_file(data.path()));
    store.turn_on(MASTER, MASTER).unwrap();
    store
        .put(SCOPE_A, &password_profile("core", "pw-a"))
        .unwrap();
    // A pasted private key, say: more than a credential's 2,560 bytes.
    store
        .put(SCOPE_B, &password_profile("Huge Key", &"k".repeat(3000)))
        .unwrap();

    let error = store.turn_off(MASTER).unwrap_err().to_string();
    assert!(error.contains("\"Huge Key\""), "{error}");
    assert!(error.contains("2560"), "{error}");
    assert!(error.contains("nothing was moved"), "{error}");
    nothing_left(&keychain.store);
    assert_eq!(
        store.status(),
        enodix_core::credentials::VaultStatus::Unlocked
    );
    assert_eq!(store.contents().unwrap().profiles.len(), 2);
}

#[test]
fn copies_left_in_the_real_keychain_go_at_the_next_unlock_and_with_a_start_over() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let everything = fill(&keychain.store);
    let data = tempfile::TempDir::new().unwrap();
    let path = vault_file(data.path());
    // A turn on cut short after its vault was written.
    drop(Vault::create(&path, MASTER).unwrap());
    let vault = Vault::unlock(&path, MASTER).unwrap();
    for entry in &everything.profiles {
        vault.put(&entry.scope, &entry.profile).unwrap();
    }
    drop(vault);

    let store = ActiveStore::new(Box::new(keychain.store.clone()), &path);
    store.unlock(MASTER).unwrap();
    nothing_left(&keychain.store);
    // The secret only the keychain had is in the vault now.
    assert_eq!(store.contents().unwrap().sorted(), everything);
    drop(store);

    // A turn on cut short again, and the master password forgotten:
    // starting over leaves no profile to come back.
    fs::remove_file(&path).unwrap();
    fill(&keychain.store);
    let record = vault_record_file(&data.path().join("local"));
    let start = || ActiveStore::new(Box::new(keychain.store.clone()), &path).with_record(&record);
    start().turn_on(MASTER, MASTER).unwrap();
    cut_the_turn_on_short(&record);
    fill(&keychain.store);
    let store = start();
    store.start_over().unwrap();
    nothing_left(&keychain.store);
    assert!(store.contents().unwrap().is_empty());
}

#[test]
fn everything_under_the_prefix_is_removed_and_nothing_else() {
    if !keychain_here() {
        return;
    }
    let suffix: u64 = rand::random();
    let prefix = format!("enodix-test-{suffix:016x}");
    let keychain = TestKeychain::with_prefix(prefix.clone());
    // Names that start like the prefix's own but are another prefix's.
    let longer = TestKeychain::with_prefix(format!("{prefix}x"));
    let other = TestKeychain::new();
    let store = &keychain.store;
    store
        .put(SCOPE_A, &password_profile("core", "pw-a"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("core", "pw-b"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("edge", "pw-e"))
        .unwrap();
    store
        .put_secret(SCOPE_A, "Token", &SecretValue::new("t0ken"))
        .unwrap();
    for kept in [&longer.store, &other.store] {
        kept.put(SCOPE_A, &password_profile("core", "x")).unwrap();
        kept.put_secret(SCOPE_A, "Token", &SecretValue::new("y"))
            .unwrap();
    }

    // Counted first, removing nothing.
    let counted = store.count_all().unwrap();
    assert_eq!((counted.profiles, counted.secrets), (3, 1));
    assert_eq!(store.contents().unwrap().profiles.len(), 3);

    let removed = store.remove_all().unwrap();

    assert_eq!(removed, counted);
    assert!(store.contents().unwrap().is_empty());
    for kept in [&longer.store, &other.store] {
        assert_eq!(kept.list(SCOPE_A).unwrap().len(), 1);
        assert_eq!(kept.secret_names(SCOPE_A).unwrap(), ["Token"]);
    }
    // Nothing left: nothing more to remove.
    let again = store.remove_all().unwrap();
    assert_eq!((again.profiles, again.secrets), (0, 0));
    assert_eq!(store.count_all().unwrap(), again);
}

/// An entry that no removal takes away is not said to be gone: removing
/// goes on for a few seconds, then says how many stay (#464).
#[cfg(windows)]
#[test]
fn an_entry_that_stays_is_said_after_a_few_seconds() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    put_logins(&keychain.store);
    let stays = UndeletableEntry::written(&keychain.prefix);
    let started = Instant::now();
    let error = keychain.store.remove_all().unwrap_err();
    let took = started.elapsed();
    assert!(
        error
            .to_string()
            .contains("1 profile and 0 secrets are still there after being removed"),
        "{error}"
    );
    assert!(took >= Duration::from_secs(3), "gave up after {took:?}");
    assert_eq!(keychain.store.remove_everything().unwrap_err(), error);
    assert_eq!(
        keychain.store.count_all().unwrap(),
        RemovedEntries {
            profiles: 1,
            secrets: 0
        }
    );
    drop(stays);
    assert_eq!(
        keychain.store.count_all().unwrap(),
        RemovedEntries::default()
    );
}

/// A login saved while everything is being removed is not one of those the
/// user was told would go (another copy of the app, with another data
/// folder, saves into the same keychain): it is kept, and said.
#[test]
fn a_login_saved_while_everything_is_removed_is_kept() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    store.put(SCOPE_A, &password_profile("core", "pw")).unwrap();
    let removed = std::thread::scope(|scope| {
        let removing = scope.spawn(|| store.remove_everything());
        let until = Instant::now() + Duration::from_secs(120);
        while store.get(SCOPE_A, "core").unwrap().is_some() {
            assert!(Instant::now() < until, "nothing was removed");
        }
        store
            .put(SCOPE_B, &password_profile("late", "pw-late"))
            .unwrap();
        removing.join().unwrap()
    });
    // Saved before the last look, it is said; after it, all had gone.
    if let Err(error) = removed {
        assert!(error.to_string().contains("saved meanwhile"), "{error}");
    }
    assert_eq!(
        store.get(SCOPE_B, "late").unwrap(),
        Some(password_profile("late", "pw-late"))
    );
}

// What killed test processes leave (#138).

#[test]
fn a_test_entry_is_named_after_its_prefix_and_nothing_else_is_one() {
    assert_eq!(
        prefix_of(r"enodix-test-0a1b:C:\ws:core"),
        Some("enodix-test-0a1b")
    );
    assert_eq!(
        prefix_of("enodix-test-0a1b.secret:ws:token"),
        Some("enodix-test-0a1b")
    );
    assert_eq!(
        prefix_of("enodix-test-0a1bx:ws:core"),
        Some("enodix-test-0a1bx")
    );
    let app_names = enodix_core::data_folders::FORMER_IDENTIFIERS
        .iter()
        .flat_map(|name| [format!("{name}:ws:core"), format!("{name}.secret:ws:token")])
        .collect::<Vec<_>>();
    for other in app_names.iter().map(String::as_str).chain([
        "ENODIX-TEST-0a1b:ws:core",
        "enodix-test-:ws:core",
        "enodix-test-no-colon",
        "x-enodix-test-0a1b:ws:core",
    ]) {
        assert_eq!(prefix_of(other), None, "{other}");
    }
}

#[cfg(windows)]
#[test]
fn the_sweep_keeps_what_a_running_test_wrote() {
    if !keychain_here() {
        return;
    }
    let keychain = TestKeychain::new();
    keychain
        .store
        .put(SCOPE_A, &password_profile("core", "pw"))
        .unwrap();
    keychain
        .store
        .put_secret(SCOPE_A, "Token", &SecretValue::new("t0ken"))
        .unwrap();

    support::keychain::sweep(LEFTOVER_AGE).unwrap();

    assert_eq!(
        keychain.store.count_all().unwrap(),
        RemovedEntries {
            profiles: 1,
            secrets: 1
        }
    );
}

/// An entry the app's own removal cannot take is swept too, and the
/// prefixes after it are.
#[cfg(windows)]
#[test]
fn the_sweep_takes_an_entry_the_app_cannot_remove() {
    if !keychain_here() {
        return;
    }
    let whole = TestKeychain::new();
    let first = TestKeychain::with_prefix(format!("{}-a", whole.prefix));
    let second = TestKeychain::with_prefix(format!("{}-b", whole.prefix));
    let _stays = UndeletableEntry::written(&first.prefix);
    second
        .store
        .put(SCOPE_A, &password_profile("core", "pw"))
        .unwrap();
    // Written more than no whole second ago.
    std::thread::sleep(Duration::from_millis(1100));

    let swept = support::keychain::sweep_under(&whole.prefix, Duration::ZERO);

    assert_eq!(swept, Ok(2));
    for keychain in [&first, &second] {
        assert_eq!(
            keychain.store.count_all().unwrap(),
            RemovedEntries::default()
        );
    }
}

// Several processes using the keychain at once (#138).

/// The role of a helper that uses the keychain under its own prefix.
const KEYCHAIN_USER: &str = "keychain-user";
/// The role of a helper that lists Credential Manager without taking
/// turns, as any other program does, until it is ended.
#[cfg(windows)]
const OTHER_PROGRAM: &str = "other-program";
/// The helper's prefix and how many rounds it plays.
const PREFIX_VARIABLE: &str = "ENODIX_TEST_KEYCHAIN_PREFIX";
const ROUNDS_VARIABLE: &str = "ENODIX_TEST_KEYCHAIN_ROUNDS";
/// What a helper prints for each answer that is not what it just did, and
/// at the end.
const INCONSISTENT: &str = "inconsistent";
const REFUSED: &str = "refused";
const FINISHED: &str = "finished";
/// What it prints when removed entries went from the list only a moment
/// after they were removed, with how long that took.
const LATE: &str = "late";
/// How long removed entries may still be listed (#464): what stays longer
/// was not removed.
const LATE_AT_MOST: Duration = Duration::from_secs(2);

#[test]
fn helper() {
    processes::play();
    if processes::role().as_deref() == Some(KEYCHAIN_USER) {
        let prefix = std::env::var(PREFIX_VARIABLE).unwrap();
        let rounds = std::env::var(ROUNDS_VARIABLE).unwrap().parse().unwrap();
        let keychain = TestKeychain::with_prefix(prefix);
        use_the_keychain(&keychain.store, rounds);
        drop(keychain);
        std::process::exit(0);
    }
    #[cfg(windows)]
    if processes::role().as_deref() == Some(OTHER_PROGRAM) {
        let prefix = std::env::var(PREFIX_VARIABLE).unwrap();
        // Bounded, should the test that ends it be killed.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) {
            let _ = entries_out_of_turn(&format!("{prefix}*"));
        }
        std::process::exit(0);
    }
}

/// Rounds of what the app does with a profile and a secret: saved, read
/// back, changed, read back, listed, deleted, looked for, listed. Every
/// answer that is not what this process itself just did is printed
/// (`inconsistent <what>: expected …, got …`), and every call that failed
/// (`refused <what>: <error>`).
fn use_the_keychain(store: &KeychainStore, rounds: usize) {
    let mut inconsistent = 0;
    let mut refused = 0;
    let mut check = |what: &str, expected: String, got: Result<String, String>| match got {
        Ok(got) if got == expected => {}
        Ok(got) => {
            inconsistent += 1;
            println!("{INCONSISTENT} {what}: expected {expected}, got {got}");
        }
        Err(error) => {
            refused += 1;
            println!("{REFUSED} {what}: {error}");
        }
    };
    let password = |profile: Option<CredentialProfile>| match profile.as_ref().map(|p| &p.auth) {
        Some(ProfileAuth::Password { password }) => password.clone(),
        Some(_) => "another kind of login".into(),
        None => "nothing".into(),
    };
    let done = |result: Result<(), _>| result.map(|()| "done".to_owned());
    for round in 0..rounds {
        let first = format!("first-{round}");
        let second = format!("second-{round}");
        let token = format!("token-{round}");
        check(
            "save",
            "done".into(),
            done(
                store
                    .put(SCOPE_A, &password_profile("core", &first))
                    .map_err(|e| e.to_string()),
            ),
        );
        check(
            "read after saving",
            first,
            store
                .get(SCOPE_A, "core")
                .map(password)
                .map_err(|e| e.to_string()),
        );
        check(
            "change",
            "done".into(),
            done(
                store
                    .put(SCOPE_A, &password_profile("core", &second))
                    .map_err(|e| e.to_string()),
            ),
        );
        check(
            "read after changing",
            second.clone(),
            store
                .get(SCOPE_A, "core")
                .map(password)
                .map_err(|e| e.to_string()),
        );
        check(
            "secret saved",
            "done".into(),
            done(
                store
                    .put_secret(SCOPE_B, "Token", &SecretValue::new(token.clone()))
                    .map_err(|e| e.to_string()),
            ),
        );
        check(
            "everything listed",
            format!("[{second}] [{token}]"),
            store
                .contents()
                .map(|everything| {
                    let passwords: Vec<String> = everything
                        .profiles
                        .into_iter()
                        .map(|entry| password(Some(entry.profile)))
                        .collect();
                    let values: Vec<String> = everything
                        .secrets
                        .iter()
                        .map(|entry| entry.value.expose().to_owned())
                        .collect();
                    format!("[{}] [{}]", passwords.join(", "), values.join(", "))
                })
                .map_err(|e| e.to_string()),
        );
        check(
            "delete",
            "true true".into(),
            store
                .delete(SCOPE_A, "core")
                .and_then(|profile| Ok((profile, store.delete_secret(SCOPE_B, "Token")?)))
                .map(|(profile, secret)| format!("{profile} {secret}"))
                .map_err(|e| e.to_string()),
        );
        check(
            "read after deleting",
            "nothing".into(),
            store
                .get(SCOPE_A, "core")
                .map(password)
                .map_err(|e| e.to_string()),
        );
        // A program that takes no turns can hold up a removal for a moment
        // (#464): then how long it took is said; an entry that stays fails.
        let removed = Instant::now();
        let mut left = store.count_all();
        while left.as_ref().is_ok_and(|l| *l != RemovedEntries::default())
            && removed.elapsed() < LATE_AT_MOST
        {
            std::thread::sleep(Duration::from_millis(5));
            left = store.count_all();
            if left == Ok(RemovedEntries::default()) {
                println!(
                    "{LATE} listed after deleting for {} ms",
                    removed.elapsed().as_millis()
                );
            }
        }
        check(
            "listed after deleting",
            "0 0".into(),
            left.map(|left| format!("{} {}", left.profiles, left.secrets))
                .map_err(|e| e.to_string()),
        );
    }
    println!("{FINISHED} {rounds} rounds, {inconsistent} inconsistent, {refused} refused");
}

/// `processes` helpers at once, each [`use_the_keychain`] for `rounds`
/// under a prefix of its own; every line they printed about an answer
/// that was not what they had just done.
fn several_processes_use_the_keychain(processes: usize, rounds: usize) -> Vec<String> {
    let pids = tempfile::TempDir::new().unwrap();
    let keychains: Vec<TestKeychain> = (0..processes).map(|_| TestKeychain::new()).collect();
    let started = Instant::now();
    let children: Vec<_> = keychains
        .iter()
        .map(|keychain| {
            processes::helper(KEYCHAIN_USER, pids.path())
                .env(PREFIX_VARIABLE, &keychain.prefix)
                .env(ROUNDS_VARIABLE, rounds.to_string())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut problems = Vec::new();
    let mut finished = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        let printed = String::from_utf8_lossy(&output.stdout);
        for line in printed.lines() {
            if line.starts_with(INCONSISTENT) || line.starts_with(REFUSED) {
                problems.push(line.to_owned());
            } else if line.starts_with(LATE) {
                eprintln!("{line}");
            } else if line.starts_with(FINISHED) {
                finished += 1;
                eprintln!("{line}");
            }
        }
        assert!(output.status.success(), "a helper failed: {printed}");
    }
    assert_eq!(finished, processes, "every helper played every round");
    eprintln!(
        "{processes} processes x {rounds} rounds in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    problems
}

#[test]
fn several_processes_using_the_keychain_at_once_each_read_back_what_they_wrote() {
    if !keychain_here() {
        return;
    }
    let problems = several_processes_use_the_keychain(4, 10);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The reproduction of #138, minutes of load on Credential Manager: run
/// by hand (`cargo test -p enodix-core --test keychain under_load --
/// --ignored --nocapture`; `ENODIX_TEST_KEYCHAIN_PROCESSES` and
/// `ENODIX_TEST_KEYCHAIN_STRESS_ROUNDS` change its 16 processes and 100
/// rounds). Before every call took turns, 16 processes saw old values,
/// missing entries and lost changes in about one round in a hundred.
#[test]
#[ignore = "minutes of load on Credential Manager: run by hand"]
fn several_processes_using_the_keychain_at_once_each_read_back_what_they_wrote_under_load() {
    if !keychain_here() {
        return;
    }
    let number = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let problems = several_processes_use_the_keychain(
        number("ENODIX_TEST_KEYCHAIN_PROCESSES", 16),
        number("ENODIX_TEST_KEYCHAIN_STRESS_ROUNDS", 100),
    );
    assert!(
        problems.is_empty(),
        "{} problems: {problems:#?}",
        problems.len()
    );
}

/// The reproduction of #464: while other programs list Credential Manager
/// without taking turns, Windows undoes some removals, a moment later or for
/// good. What [`KeychainStore::remove_all`] says is gone is gone, and stays
/// gone. Run by hand (`cargo test -p enodix-core --test keychain
/// other_programs_list -- --ignored --nocapture`): the load also undoes
/// changes of whatever else uses Credential Manager meanwhile.
#[cfg(windows)]
#[test]
#[ignore = "undoes other programs' changes in Credential Manager: run by hand"]
fn what_is_removed_stays_removed_while_other_programs_list() {
    let keychain = TestKeychain::new();
    let store = &keychain.store;
    let pids = tempfile::TempDir::new().unwrap();
    let mut others: Vec<_> = (0..4)
        .map(|_| {
            processes::helper(OTHER_PROGRAM, pids.path())
                .env(PREFIX_VARIABLE, &keychain.prefix)
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut problems = Vec::new();
    let mut slowest = Duration::ZERO;
    let rounds = 60;
    for round in 0..rounds {
        // A save can be undone as well, and then says so.
        for scope in [SCOPE_A, SCOPE_B] {
            let _ = store.put(scope, &password_profile("core", "pw"));
            let _ = store.put_secret(scope, "Token", &SecretValue::new("t0ken"));
        }
        let started = Instant::now();
        if let Err(error) = store.remove_all() {
            problems.push(format!("round {round}: {error}"));
        }
        slowest = slowest.max(started.elapsed());
        for after in [0, 200] {
            std::thread::sleep(Duration::from_millis(after));
            let left = store.count_all().unwrap();
            if left != RemovedEntries::default() {
                problems.push(format!("round {round}, {after} ms later: {left:?}"));
            }
        }
    }
    for other in &mut others {
        other.kill().unwrap();
        other.wait().unwrap();
    }
    eprintln!("{rounds} rounds, the slowest removal {slowest:?}");
    assert!(
        problems.is_empty(),
        "{} problems: {problems:#?}",
        problems.len()
    );
}

// The app's identifier renamed (#185): the entries under the former name
// move to the current one. Both names are test prefixes, the former one
// the current one with `.app` after it, as the app's are.

/// The current name's folders, in a temporary folder (the app's current
/// identifier is the shell's; the core never needs to know it).
const CURRENT_NAME: &str = "enodix-current";

/// A test keychain under a fresh prefix, and one under the same prefix
/// with `.app` after it (as the app's former name is its current one with
/// `.app`).
fn renamed_keychains() -> (TestKeychain, TestKeychain) {
    let current = TestKeychain::new();
    let former = TestKeychain::with_prefix(format!("{}.app", current.prefix));
    (former, current)
}

fn put_logins(store: &KeychainStore) {
    store
        .put(SCOPE_A, &password_profile("Core", "pw-a"))
        .unwrap();
    store
        .put(SCOPE_B, &password_profile("edge", "pw-b"))
        .unwrap();
    store
        .put_secret(SCOPE_A, "NetBox-Token", &SecretValue::new("t0ken"))
        .unwrap();
}

fn logins_of(store: &KeychainStore) -> StoreContents {
    let mut contents = store.contents().unwrap();
    contents
        .profiles
        .sort_by(|a, b| (&a.scope, &a.profile.name).cmp(&(&b.scope, &b.profile.name)));
    contents
}

#[test]
fn a_former_prefix_and_the_current_one_never_share_an_entry() {
    if !keychain_here() {
        return;
    }
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    assert_eq!(
        current.store.count_all().unwrap(),
        RemovedEntries::default()
    );
    assert!(current.store.list(SCOPE_A).unwrap().is_empty());
    current
        .store
        .put(SCOPE_A, &password_profile("core", "new"))
        .unwrap();
    assert_eq!(
        former.store.count_all().unwrap(),
        RemovedEntries {
            profiles: 2,
            secrets: 1
        }
    );
}

/// Each entry is written under the current name and read back; the former
/// ones stay until the copies are there, then go; nothing is changed on
/// the way (the profile, its user name, the secret, the name as written).
#[test]
fn the_entries_are_copied_read_back_then_removed_under_the_former_name() {
    if !keychain_here() {
        return;
    }
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    let before = logins_of(&former.store);

    let copied = current.store.copy_entries_from(&former.store).unwrap();
    assert_eq!(copied.copied, 3);
    assert!(copied.kept.is_empty() && copied.unreadable.is_empty());
    assert_eq!(logins_of(&current.store), before);
    assert_eq!(logins_of(&former.store), before);
    assert_eq!(
        current.store.get_secret(SCOPE_A, "netbox-token").unwrap(),
        Some(SecretValue::new("t0ken"))
    );
    assert_eq!(
        current.store.secret_names(SCOPE_A).unwrap(),
        ["NetBox-Token"]
    );

    // Again (a move cut short): nothing more is written.
    let again = current.store.copy_entries_from(&former.store).unwrap();
    assert_eq!((again.copied, again.already), (0, 3));

    assert_eq!(current.store.remove_copied_from(&former.store).unwrap(), 3);
    assert_eq!(former.store.count_all().unwrap(), RemovedEntries::default());
    assert_eq!(logins_of(&current.store), before);
}

/// An entry under the current name that holds something else is kept, and
/// the former one is neither copied over it nor removed.
#[test]
fn an_entry_already_under_the_current_name_is_kept() {
    if !keychain_here() {
        return;
    }
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    current
        .store
        .put(SCOPE_A, &password_profile("core", "newer"))
        .unwrap();
    let copied = current.store.copy_entries_from(&former.store).unwrap();
    assert_eq!(copied.copied, 2);
    assert_eq!(copied.kept.len(), 1, "{:?}", copied.kept);
    assert_eq!(current.store.remove_copied_from(&former.store).unwrap(), 2);
    assert_eq!(
        current.store.get(SCOPE_A, "core").unwrap(),
        Some(password_profile("core", "newer"))
    );
    assert_eq!(
        former.store.get(SCOPE_A, "core").unwrap(),
        Some(password_profile("Core", "pw-a"))
    );
}

/// A move given up removes the copies it made, and only those: the former
/// entries stay as they were, an entry of the current name's own stays.
#[test]
fn a_move_given_up_removes_only_its_copies() {
    if !keychain_here() {
        return;
    }
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    let before = logins_of(&former.store);
    current.store.copy_entries_from(&former.store).unwrap();
    current
        .store
        .put(SCOPE_B, &password_profile("other", "own"))
        .unwrap();
    assert_eq!(current.store.remove_copies_of(&former.store).unwrap(), 3);
    assert_eq!(logins_of(&former.store), before);
    assert_eq!(
        current.store.count_all().unwrap(),
        RemovedEntries {
            profiles: 1,
            secrets: 0
        }
    );
}

/// At the app's start, the move of the name takes the saved logins along
/// with the folders: after it, every login is under the current name only.
#[test]
fn the_move_of_the_name_takes_the_saved_logins_along() {
    if !keychain_here() {
        return;
    }
    use enodix_core::data_folders::{
        take_over, Former, NameFolders, NameInUse, Takeover, FORMER_IDENTIFIERS,
    };
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    let before = logins_of(&former.store);
    let temp = tempfile::TempDir::new().unwrap();
    let (roaming, local) = (temp.path().join("Roaming"), temp.path().join("Local"));
    let names = |identifier| NameFolders::named(&roaming, &local, identifier);
    std::fs::create_dir_all(names(FORMER_IDENTIFIERS[0]).settings).unwrap();
    std::fs::write(
        names(FORMER_IDENTIFIERS[0]).settings.join("known_hosts"),
        "k\n",
    )
    .unwrap();

    let taken = take_over(Takeover {
        formers: vec![Former {
            folders: names(FORMER_IDENTIFIERS[0]),
            keychain: Some(former.store.clone()),
        }],
        current: names(CURRENT_NAME),
        keychain: Some(current.store.clone()),
        product: "enodix",
        version: "0.9.0",
        watch: &mut |_| {},
    });
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    assert_eq!(logins_of(&current.store), before);
    assert_eq!(former.store.count_all().unwrap(), RemovedEntries::default());
    assert_eq!(
        std::fs::read_to_string(names(CURRENT_NAME).settings.join("known_hosts")).unwrap(),
        "k\n"
    );
}

/// Saved logins alone (no folder: a user who never changed a setting)
/// move too.
#[test]
fn saved_logins_alone_move_too() {
    if !keychain_here() {
        return;
    }
    use enodix_core::data_folders::{
        take_over, Former, NameFolders, NameInUse, Takeover, FORMER_IDENTIFIERS,
    };
    let (former, current) = renamed_keychains();
    put_logins(&former.store);
    let before = logins_of(&former.store);
    let temp = tempfile::TempDir::new().unwrap();
    let names = |identifier| NameFolders::named(temp.path(), temp.path(), identifier);
    let taken = take_over(Takeover {
        formers: vec![Former {
            folders: names(FORMER_IDENTIFIERS[0]),
            keychain: Some(former.store.clone()),
        }],
        current: names(CURRENT_NAME),
        keychain: Some(current.store.clone()),
        product: "enodix",
        version: "0.9.0",
        watch: &mut |_| {},
    });
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    assert_eq!(logins_of(&current.store), before);
    assert_eq!(former.store.count_all().unwrap(), RemovedEntries::default());
}

// The Secret Service's items carry the app's own attribute (#97 review):
// an item of another program with the same name is not the app's, and an
// item written before the attribute is still read, and gets it.

#[cfg(target_os = "linux")]
mod secret_service_items {
    use std::collections::HashMap;

    use secret_service::blocking::SecretService;
    use secret_service::EncryptionType;

    use super::*;

    fn service() -> SecretService<'static> {
        SecretService::connect(EncryptionType::Dh).unwrap()
    }

    /// Every item named `target` under `prefix`, with its attributes.
    fn items(prefix: &str, target: &str) -> Vec<HashMap<String, String>> {
        let service = service();
        let found = service
            .search_items(HashMap::from([("service", prefix), ("username", target)]))
            .unwrap();
        found
            .unlocked
            .iter()
            .map(|item| item.get_attributes().unwrap())
            .collect()
    }

    fn write_item(attributes: HashMap<&str, &str>, secret: &[u8]) {
        let service = service();
        service
            .get_default_collection()
            .unwrap()
            .create_item("enodix test", attributes, secret, false, "text/plain")
            .unwrap();
    }

    fn remove_items(prefix: &str, target: &str) {
        let service = service();
        let found = service
            .search_items(HashMap::from([("service", prefix), ("username", target)]))
            .unwrap();
        for item in found.unlocked {
            item.delete().unwrap();
        }
    }

    #[test]
    fn an_item_of_another_program_with_the_same_name_is_not_the_apps() {
        if !keychain_here() {
            return;
        }
        let keychain = TestKeychain::new();
        let prefix = keychain.prefix.clone();
        let target = format!("{prefix}:{SCOPE_A}:core");
        let theirs = serde_json::json!({
            "scope": SCOPE_A,
            "profile": password_profile("core", "theirs"),
        })
        .to_string();
        write_item(
            HashMap::from([
                ("service", prefix.as_str()),
                ("username", target.as_str()),
                ("application", "another-program"),
            ]),
            theirs.as_bytes(),
        );

        assert_eq!(keychain.store.get(SCOPE_A, "core").unwrap(), None);
        assert!(keychain.store.list(SCOPE_A).unwrap().is_empty());
        assert_eq!(
            keychain.store.count_all().unwrap(),
            RemovedEntries::default()
        );

        keychain
            .store
            .put(SCOPE_A, &password_profile("core", "ours"))
            .unwrap();
        assert_eq!(
            keychain.store.get(SCOPE_A, "core").unwrap(),
            Some(password_profile("core", "ours"))
        );
        let mut by: Vec<String> = items(&prefix, &target)
            .iter()
            .map(|attributes| attributes["application"].clone())
            .collect();
        by.sort();
        assert_eq!(by, ["another-program", "enodix-core"]);
        remove_items(&prefix, &target);
    }

    #[test]
    fn an_older_item_beside_the_apps_own_is_listed_once_and_goes_with_it() {
        if !keychain_here() {
            return;
        }
        let keychain = TestKeychain::new();
        let prefix = keychain.prefix.clone();
        let target = format!("{prefix}:{SCOPE_A}:core");
        keychain
            .store
            .put(SCOPE_A, &password_profile("core", "current"))
            .unwrap();
        let older = serde_json::json!({
            "scope": SCOPE_A,
            "profile": password_profile("core", "older"),
        })
        .to_string();
        write_item(
            HashMap::from([("service", prefix.as_str()), ("username", target.as_str())]),
            older.as_bytes(),
        );
        assert_eq!(items(&prefix, &target).len(), 2);

        assert_eq!(
            keychain.store.get(SCOPE_A, "core").unwrap(),
            Some(password_profile("core", "current"))
        );
        assert_eq!(keychain.store.list(SCOPE_A).unwrap().len(), 1);

        // A write keeps the app's own item only.
        keychain
            .store
            .put(SCOPE_A, &password_profile("core", "again"))
            .unwrap();
        assert_eq!(items(&prefix, &target).len(), 1);

        // A delete removes them all.
        write_item(
            HashMap::from([("service", prefix.as_str()), ("username", target.as_str())]),
            older.as_bytes(),
        );
        assert!(keychain.store.delete(SCOPE_A, "core").unwrap());
        assert!(items(&prefix, &target).is_empty());
        assert_eq!(keychain.store.get(SCOPE_A, "core").unwrap(), None);
    }

    #[test]
    fn an_item_written_before_the_apps_attribute_is_read_and_then_gets_it() {
        if !keychain_here() {
            return;
        }
        let keychain = TestKeychain::new();
        let prefix = keychain.prefix.clone();
        let target = format!("{prefix}:{SCOPE_A}:core");
        let older = serde_json::json!({
            "scope": SCOPE_A,
            "profile": password_profile("core", "pw1"),
        })
        .to_string();
        write_item(
            HashMap::from([("service", prefix.as_str()), ("username", target.as_str())]),
            older.as_bytes(),
        );

        assert_eq!(
            keychain.store.get(SCOPE_A, "core").unwrap(),
            Some(password_profile("core", "pw1"))
        );
        assert_eq!(keychain.store.list(SCOPE_A).unwrap().len(), 1);

        keychain
            .store
            .put(SCOPE_A, &password_profile("core", "pw2"))
            .unwrap();
        let written = items(&prefix, &target);
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0]["application"], "enodix-core");
        assert_eq!(
            keychain.store.get(SCOPE_A, "core").unwrap(),
            Some(password_profile("core", "pw2"))
        );
    }
}
