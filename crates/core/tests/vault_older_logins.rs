//! No older login wins over a newer one without a word (#520). A vault file
//! that comes back (a restored backup, a roaming folder) beside newer logins
//! in the keychain: both stay until the user chose. Two copies of the app on
//! one vault: the second uses what the first saved, and never writes an old
//! password back. A turn on that failed: the next start uses the keychain.
//! Temporary folders and the memory store only.

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use enodix_core::credentials::{
    vault_missing, vault_record_file, ActiveStore, AuthDraft, CredentialProfile, CredentialStore,
    KeptLogin, LoginChoice, LoginKind, ProfileAuth, ProfileDraft, Profiles, SecretValue,
    UndecidedLogin, Vault, VaultError, VaultStatus, VAULT_FILE,
};
use enodix_core::workspace::Workspace;
use support::credentials::{FailingStore, Failures};
use tempfile::TempDir;

const MASTER: &str = "correct horse battery staple";
const SCOPE: &str = "workspace-a";

/// One computer: a folder for the vault, a local one for its record, and a
/// keychain.
struct Computer {
    _temp: TempDir,
    vault: PathBuf,
    record: PathBuf,
    keychain: FailingStore,
}

impl Computer {
    fn new() -> Self {
        Self::with_keychain(FailingStore::new(Failures::default()))
    }

    fn with_keychain(keychain: FailingStore) -> Self {
        let temp = TempDir::new().unwrap();
        let vault = temp.path().join("Roaming").join(VAULT_FILE);
        fs::create_dir_all(vault.parent().unwrap()).unwrap();
        Self {
            vault,
            record: vault_record_file(&temp.path().join("Local")),
            keychain,
            _temp: temp,
        }
    }

    /// A copy of the app as it starts.
    fn started(&self) -> ActiveStore {
        ActiveStore::new(Box::new(self.keychain.clone()), &self.vault).with_record(&self.record)
    }

    /// A copy of the app with the vault unlocked.
    fn unlocked(&self) -> ActiveStore {
        let store = self.started();
        store.unlock(MASTER).unwrap();
        store
    }

    /// What the vault's file holds.
    fn file(&self) -> Vault {
        Vault::unlock(&self.vault, MASTER).unwrap()
    }

    /// The vault turned on with `core`, `edge` and the secret `token`, a copy
    /// of its file kept, turned off, `core` and `token` changed in the
    /// keychain, and the vault's old file put back.
    fn with_a_vault_that_came_back() -> Self {
        let computer = Self::new();
        let store = computer.started();
        store.put(SCOPE, &profile("Core", "old")).unwrap();
        store.put(SCOPE, &profile("edge", "same")).unwrap();
        store
            .put_secret(SCOPE, "Token", &SecretValue::new("old token"))
            .unwrap();
        store.turn_on(MASTER, MASTER).unwrap();
        let backup = fs::read(&computer.vault).unwrap();
        store.turn_off(MASTER).unwrap();
        store.put(SCOPE, &profile("core", "new")).unwrap();
        store
            .put_secret(SCOPE, "token", &SecretValue::new("new token"))
            .unwrap();
        store.put(SCOPE, &profile("later", "l")).unwrap();
        drop(store);
        fs::write(&computer.vault, backup).unwrap();
        computer
    }
}

fn profile(name: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: None,
    }
}

fn password(store: &dyn CredentialStore, name: &str) -> Option<String> {
    let profile = store.get(SCOPE, name).unwrap()?;
    match &profile.auth {
        ProfileAuth::Password { password } => Some(password.clone()),
        other => panic!("{other:?}"),
    }
}

fn secret(store: &dyn CredentialStore, name: &str) -> Option<String> {
    let value = store.get_secret(SCOPE, name).unwrap()?;
    Some(value.expose().to_owned())
}

fn choice(name: &str, kind: LoginKind, keep: KeptLogin) -> LoginChoice {
    LoginChoice {
        scope: SCOPE.into(),
        name: name.into(),
        kind,
        keep,
    }
}

fn names(undecided: &[UndecidedLogin]) -> Vec<&str> {
    undecided.iter().map(|login| login.name.as_str()).collect()
}

/// The file looks as if it was saved a while ago, so that a store that reads
/// it now need not read it again until it changes.
fn saved_a_while_ago(path: &PathBuf) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(60))
        .unwrap();
}

#[test]
fn a_vault_that_came_back_leaves_both_logins_until_the_user_chose() {
    let computer = Computer::with_a_vault_that_came_back();
    // However often it is unlocked.
    for _ in 0..2 {
        let store = computer.unlocked();
        assert_eq!(
            store.undecided(),
            [
                UndecidedLogin {
                    scope: SCOPE.into(),
                    name: "Core".into(),
                    kind: LoginKind::Profile,
                    vault_username: Some("noc".into()),
                    keychain_username: Some("noc".into()),
                    differs: vec!["password"],
                },
                UndecidedLogin {
                    scope: SCOPE.into(),
                    name: "Token".into(),
                    kind: LoginKind::Secret,
                    vault_username: None,
                    keychain_username: None,
                    differs: vec!["value"],
                },
            ]
        );
        assert_eq!(password(&computer.file(), "core").as_deref(), Some("old"));
        assert_eq!(
            password(&computer.keychain, "core").as_deref(),
            Some("new"),
            "the newer login is still in the keychain"
        );
        assert_eq!(
            secret(&computer.keychain, "token").as_deref(),
            Some("new token")
        );
        // Neither is used meanwhile, and the refusal says why.
        for refused in [
            store.get(SCOPE, "core").unwrap_err(),
            store.get_secret(SCOPE, "token").unwrap_err(),
            store.put(SCOPE, &profile("core", "third")).unwrap_err(),
            store.delete(SCOPE, "CORE").unwrap_err(),
            store.delete_secret(SCOPE, "token").unwrap_err(),
            store
                .put_secret(SCOPE, "token", &SecretValue::new("third"))
                .unwrap_err(),
        ] {
            assert!(
                refused.0.contains("keychain") && refused.0.contains("choose"),
                "{refused}"
            );
            for secret in ["old", "new", "third"] {
                assert!(!refused.0.contains(secret), "{refused}");
            }
        }
        // It is listed all the same: it is not gone.
        assert_eq!(store.summaries(SCOPE).unwrap().len(), 3);
        // The others: the same in both, or only in the keychain.
        assert_eq!(password(&store, "edge").as_deref(), Some("same"));
        assert_eq!(password(&store, "later").as_deref(), Some("l"));
        let left = computer.keychain.held();
        assert_eq!((left.profiles.len(), left.secrets.len()), (1, 1));
    }
}

#[test]
fn the_login_the_user_chose_is_the_one_that_stays() {
    for (keep, core, token) in [
        (KeptLogin::Keychain, "new", "new token"),
        (KeptLogin::Vault, "old", "old token"),
    ] {
        let computer = Computer::with_a_vault_that_came_back();
        let store = computer.unlocked();
        // One at a time: the other is still to be chosen.
        let left = store
            .keep_logins(&[choice("core", LoginKind::Profile, keep)])
            .unwrap();
        assert_eq!(names(&left), ["Token"]);
        assert_eq!(password(&store, "core").as_deref(), Some(core));
        assert!(store.get_secret(SCOPE, "token").is_err());
        assert_eq!(
            secret(&computer.keychain, "token").as_deref(),
            Some("new token")
        );

        let left = store
            .keep_logins(&[choice("token", LoginKind::Secret, keep)])
            .unwrap();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(secret(&store, "token").as_deref(), Some(token));
        assert!(computer.keychain.held().is_empty());

        // And after the next start.
        drop(store);
        let store = computer.unlocked();
        assert!(store.undecided().is_empty());
        assert_eq!(password(&store, "core").as_deref(), Some(core));
        assert_eq!(secret(&store, "token").as_deref(), Some(token));
    }
}

#[test]
fn a_login_the_keychain_cannot_give_up_after_the_choice_is_said_and_not_lost() {
    let mut computer = Computer::with_a_vault_that_came_back();
    let working = computer.keychain.clone();
    computer.keychain = working.failing(Failures {
        deletes_after: Some(0),
        ..Failures::default()
    });
    let store = computer.unlocked();
    let error = store
        .keep_logins(&[choice("core", LoginKind::Profile, KeptLogin::Vault)])
        .unwrap_err();
    assert!(
        error.to_string().contains("still in the keychain"),
        "{error}"
    );
    assert_eq!(password(&store, "core").as_deref(), Some("old"));
    assert_eq!(password(&working, "core").as_deref(), Some("new"));
    // The next unlock finds the two again.
    let store = computer.unlocked();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
}

#[test]
fn a_choice_another_copy_made_first_stands() {
    let computer = Computer::with_a_vault_that_came_back();
    let (first, second) = (computer.unlocked(), computer.unlocked());
    assert_eq!(second.undecided().len(), 2);
    first
        .keep_logins(&[choice("core", LoginKind::Profile, KeptLogin::Keychain)])
        .unwrap();
    // The second still shows the question it asked: what is chosen there now
    // finds nothing left to settle in the keychain.
    let left = second
        .keep_logins(&[choice("core", LoginKind::Profile, KeptLogin::Vault)])
        .unwrap();
    assert_eq!(names(&left), ["Token"]);
    for store in [&first, &second] {
        assert_eq!(password(store, "core").as_deref(), Some("new"));
    }
}

/// What the keychain holds after a turn on that was cut short is the older
/// copy, known by the record: nobody is asked.
#[test]
fn a_turn_on_cut_short_still_leaves_the_older_copies_in_the_keychain() {
    // The first removal is made, the second refused, and nothing can be put
    // back.
    let mut computer = Computer::with_keychain(FailingStore::new(Failures {
        deletes_after: Some(1),
        puts_after: Some(3),
        ..Failures::default()
    }));
    for name in ["core", "dist", "edge"] {
        computer.keychain.put(SCOPE, &profile(name, "old")).unwrap();
    }
    let store = computer.started();
    store.turn_on(MASTER, MASTER).unwrap_err();
    assert_eq!(store.status(), VaultStatus::Unlocked);
    assert_eq!(computer.keychain.held().profiles.len(), 2);
    for name in ["core", "dist", "edge"] {
        store.put(SCOPE, &profile(name, "new")).unwrap();
    }
    drop(store);

    computer.keychain = computer.keychain.mended();
    let store = computer.unlocked();
    assert!(store.undecided().is_empty());
    assert!(computer.keychain.held().is_empty());
    for name in ["core", "dist", "edge"] {
        assert_eq!(password(&store, name).as_deref(), Some("new"));
    }
    // That is over: what turns up in the keychain from now on is asked about.
    computer
        .keychain
        .put(SCOPE, &profile("core", "newer"))
        .unwrap();
    assert_eq!(names(&computer.unlocked().undecided()), ["core"]);
}

/// Turning the vault off moves its logins into the keychain: over nothing the
/// user has not chosen against.
#[test]
fn the_vault_is_not_turned_off_over_another_login_in_the_keychain() {
    let computer = Computer::with_a_vault_that_came_back();
    let store = computer.unlocked();
    let error = store.turn_off(MASTER).unwrap_err();
    assert!(error.to_string().contains("choose"), "{error}");
    assert_eq!(store.status(), VaultStatus::Unlocked);
    assert_eq!(password(&computer.keychain, "core").as_deref(), Some("new"));
    store
        .keep_logins(&[
            choice("core", LoginKind::Profile, KeptLogin::Keychain),
            choice("token", LoginKind::Secret, KeptLogin::Vault),
        ])
        .unwrap();
    // One that got there since the unlock is found then, and asked about.
    computer
        .keychain
        .put(SCOPE, &profile("edge", "another"))
        .unwrap();
    store.turn_off(MASTER).unwrap_err();
    assert_eq!(names(&store.undecided()), ["edge"]);
    store
        .keep_logins(&[choice("edge", LoginKind::Profile, KeptLogin::Vault)])
        .unwrap();
    store.turn_off(MASTER).unwrap();
    assert_eq!(password(&computer.keychain, "core").as_deref(), Some("new"));
    assert_eq!(
        password(&computer.keychain, "edge").as_deref(),
        Some("same")
    );
    assert_eq!(
        secret(&computer.keychain, "token").as_deref(),
        Some("old token")
    );
}

/// What is still to be chosen outlives a change of the master password.
#[test]
fn a_new_master_password_leaves_the_choice_open() {
    let computer = Computer::with_a_vault_that_came_back();
    let store = computer.unlocked();
    store
        .change_password(MASTER, "another master", "another master")
        .unwrap();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
    assert!(store.get(SCOPE, "core").is_err());
}

/// The headless binary opens the vault itself while the app is closed: it
/// uses neither of two logins either.
#[test]
fn a_vault_opened_without_the_app_gives_out_no_login_to_be_chosen() {
    let computer = Computer::with_a_vault_that_came_back();
    let vault = computer.file();
    vault
        .compare_with(&computer.keychain, &computer.record)
        .unwrap();
    assert!(vault.get(SCOPE, "core").is_err());
    assert_eq!(password(&vault, "edge").as_deref(), Some("same"));
    // Nothing moved.
    assert_eq!(computer.keychain.held().profiles.len(), 3);
    assert_eq!(vault.get(SCOPE, "later").unwrap(), None);
}

#[test]
fn a_password_another_copy_saved_is_used_at_once() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "old")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let second = computer.unlocked();
    assert_eq!(password(&second, "core").as_deref(), Some("old"));

    first.put(SCOPE, &profile("core", "new")).unwrap();
    assert_eq!(password(&second, "core").as_deref(), Some("new"));

    // Also where the file was last read long after it was saved, and is not
    // read each time.
    saved_a_while_ago(&computer.vault);
    assert_eq!(password(&second, "core").as_deref(), Some("new"));
    first.put(SCOPE, &profile("core", "newer")).unwrap();
    assert_eq!(password(&second, "core").as_deref(), Some("newer"));
    first.delete(SCOPE, "core").unwrap();
    assert_eq!(second.get(SCOPE, "core").unwrap(), None);
    assert!(second.summaries(SCOPE).unwrap().is_empty());
}

#[test]
fn a_new_username_keeps_the_password_another_copy_saved() {
    let folder = TempDir::new().unwrap();
    let mut workspace = Workspace::open(folder.path()).unwrap();
    workspace.ensure_id().unwrap();
    let computer = Computer::new();
    let (first, second) = {
        computer.started().turn_on(MASTER, MASTER).unwrap();
        (computer.unlocked(), computer.unlocked())
    };
    let first = Profiles::new(&first, &workspace);
    let second = Profiles::new(&second, &workspace);
    let draft = |name: &str, username: &str, password: Option<&str>| ProfileDraft {
        name: name.into(),
        username: username.into(),
        auth: AuthDraft::Password {
            password: password.map(str::to_owned),
        },
        enable_secret: None,
    };
    first
        .save(None, &draft("core", "noc", Some("old")))
        .unwrap();
    // The second copy shows the profile, and the first changes its password.
    assert!(second.profile_summary("core").unwrap().is_some());
    first
        .save(Some("core"), &draft("core", "noc", Some("new")))
        .unwrap();
    second
        .save(Some("core"), &draft("core", "admin", None))
        .unwrap();
    for profiles in [&first, &second] {
        let core = profiles.profile("core").unwrap().unwrap();
        assert_eq!(core.username, "admin");
        assert_eq!(
            core.auth,
            ProfileAuth::Password {
                password: "new".into()
            }
        );
    }
    // Renamed by one and saved by the other under its old name: said, and
    // not made again.
    first
        .save(Some("core"), &draft("backbone", "admin", None))
        .unwrap();
    let error = second
        .save(Some("core"), &draft("core", "noc", None))
        .unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    assert_eq!(first.list().unwrap().len(), 1);
}

/// A change made in several steps is one save: a rename leaves no file with
/// both names, or neither.
#[test]
fn a_change_of_several_steps_is_saved_once_or_not_at_all() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    let saves = || {
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(&computer.record).unwrap()).unwrap();
        record["generation"].as_u64().unwrap()
    };
    let before = saves();
    store
        .as_one_change(&mut |store| {
            store.put(SCOPE, &profile("backbone", "pw"))?;
            store.delete(SCOPE, "core").map(drop)
        })
        .unwrap();
    assert_eq!(saves(), before + 1);
    store
        .as_one_change(&mut |store| {
            store.delete(SCOPE, "backbone")?;
            store.put(SCOPE, &profile("half", "pw"))?;
            Err(enodix_core::credentials::StoreError("no".into()))
        })
        .unwrap_err();
    assert_eq!(saves(), before + 1);
    assert_eq!(password(&store, "backbone").as_deref(), Some("pw"));
    assert_eq!(store.get(SCOPE, "half").unwrap(), None);
}

/// An older file put in the place of the one in use (a backup, a roaming
/// folder that lags): what was read stays in use, and nothing is saved over
/// what the newer file had.
#[test]
fn nothing_is_read_from_or_saved_to_an_older_file_put_back_while_unlocked() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "old")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    store.put(SCOPE, &profile("core", "new")).unwrap();
    fs::write(&computer.vault, &backup).unwrap();

    assert_eq!(password(&store, "core").as_deref(), Some("new"));
    let refused = store.put(SCOPE, &profile("edge", "e")).unwrap_err();
    assert!(
        refused.0.contains("older") && refused.0.contains("not saved"),
        "{refused}"
    );
    for refused in [
        store.change_password(MASTER, "another master", "another master"),
        store.turn_off(MASTER),
    ] {
        assert!(refused.unwrap_err().to_string().contains("older"));
    }
    assert_eq!(fs::read(&computer.vault).unwrap(), backup);
    assert_eq!(password(&store, "core").as_deref(), Some("new"));

    // Unlocked again the older file is the one in use, and said to be older.
    store.lock().unwrap();
    store.unlock(MASTER).unwrap();
    assert!(store.older_vault_file().is_some());
    assert_eq!(password(&store, "core").as_deref(), Some("old"));
    store.put(SCOPE, &profile("edge", "e")).unwrap();
}

/// The file out of reach for a while (a drive that is gone) is not a vault
/// turned off: what was read stays in use, and a change is refused.
#[test]
fn a_vault_file_out_of_reach_leaves_the_unlocked_vault_readable() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    let away = computer.vault.with_extension("away");
    fs::rename(&computer.vault, &away).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("pw"));
    assert!(store.put(SCOPE, &profile("edge", "e")).is_err());
    assert_eq!(store.status(), VaultStatus::Unlocked);
    fs::rename(&away, &computer.vault).unwrap();
    store.put(SCOPE, &profile("edge", "e")).unwrap();
}

/// Notes what a store says another copy did.
fn noticed_by(store: &ActiveStore) -> Arc<Mutex<Vec<VaultStatus>>> {
    let noticed = Arc::new(Mutex::new(Vec::new()));
    let told = noticed.clone();
    store.on_noticed(move |now| told.lock().unwrap().push(now));
    noticed
}

#[test]
fn a_vault_turned_off_by_another_copy_is_off_here_too() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "old")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let second = computer.unlocked();
    let noticed = noticed_by(&second);
    first.turn_off(MASTER).unwrap();
    first.put(SCOPE, &profile("core", "new")).unwrap();

    assert_eq!(password(&second, "core").as_deref(), Some("new"));
    assert_eq!(second.status(), VaultStatus::Off);
    assert_eq!(*noticed.lock().unwrap(), [VaultStatus::Off]);
    second.put(SCOPE, &profile("edge", "e")).unwrap();
    assert!(password(&computer.keychain, "edge").is_some());
    assert!(!computer.vault.exists(), "no vault written back");

    // Turned on again by the first, it is locked here.
    first.turn_on(MASTER, MASTER).unwrap();
    assert!(second.get(SCOPE, "core").is_err());
    assert_eq!(
        *noticed.lock().unwrap(),
        [VaultStatus::Off, VaultStatus::Locked]
    );
}

#[test]
fn a_master_password_changed_by_another_copy_locks_this_one() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "old")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let second = computer.unlocked();
    let noticed = noticed_by(&second);
    first
        .change_password(MASTER, "another master", "another master")
        .unwrap();
    first.put(SCOPE, &profile("core", "new")).unwrap();

    let refused = second.get(SCOPE, "core").unwrap_err();
    assert!(refused.0.contains("master password"), "{refused}");
    assert_eq!(second.status(), VaultStatus::Locked);
    assert_eq!(*noticed.lock().unwrap(), [VaultStatus::Locked]);
    second.unlock("another master").unwrap();
    assert_eq!(password(&second, "core").as_deref(), Some("new"));
}

/// The turn on fails (the keychain gives nothing up) and is undone: the next
/// start uses the keychain, instead of refusing every login for a vault that
/// is missing.
#[test]
fn after_a_failed_turn_on_the_next_start_uses_the_keychain() {
    let computer = Computer::with_keychain(FailingStore::new(Failures {
        deletes_after: Some(0),
        ..Failures::default()
    }));
    let store = computer.started();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    let error = store.turn_on(MASTER, MASTER).unwrap_err();
    assert!(matches!(error, VaultError::Store(_)), "{error}");
    assert_eq!(store.status(), VaultStatus::Off);
    assert_eq!(password(&store, "core").as_deref(), Some("pw"));
    assert!(!computer.record.exists());
    assert!(!vault_missing(&computer.vault, &computer.record));

    let next = computer.started();
    assert_eq!(next.status(), VaultStatus::Off);
    assert_eq!(password(&next, "core").as_deref(), Some("pw"));
}
