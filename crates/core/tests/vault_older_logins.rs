//! No older login wins over a newer one without a word (#520). A vault file
//! that comes back (a restored backup, a roaming folder) beside newer logins
//! in the keychain: both stay until the user chose. Two copies of the app on
//! one vault: the second uses what the first saved, and never writes an old
//! password back. A turn on that failed: the next start uses the keychain.
//! Temporary folders and the memory store only.

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use enodix_core::credentials::{
    vault_missing, vault_record_file, ActiveStore, AuthDraft, CredentialProfile, CredentialStore,
    KeptLogin, LoginChoice, LoginKind, OlderVaultFile, OneChange, ProfileAuth, ProfileDraft,
    Profiles, SecretValue, StoreContents, StoreError, UndecidedLogin, Vault, VaultError,
    VaultStatus, VAULT_FILE,
};
use enodix_core::workspace::Workspace;
use support::credentials::{FailingStore, Failures, Gate, READ_REFUSED};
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

    /// A copy of the app that looks for its keychain when it needs it. With
    /// `meanwhile` run then: in an unlock, after the vault's file was read.
    fn looking_for_a_keychain(
        &self,
        there: &Arc<AtomicBool>,
        meanwhile: impl Fn() + Send + Sync + 'static,
    ) -> ActiveStore {
        let (there, keychain) = (there.clone(), self.keychain.clone());
        let decide = move || {
            meanwhile();
            there
                .load(Ordering::SeqCst)
                .then(|| Box::new(keychain.clone()) as Box<dyn CredentialStore>)
        };
        ActiveStore::deciding(decide, &self.vault).with_record(&self.record)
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
        .compare_with(Ok(&computer.keychain), &computer.record)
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
    let refused = store.put(SCOPE, &profile("edge", "e")).unwrap_err();
    assert!(
        refused.0.contains("cannot be found") && !refused.0.contains("turned off"),
        "{refused}"
    );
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

/// A master password forgotten, of a vault file that came back: what the
/// keychain has is not a copy of the vault's, and stays.
#[test]
fn starting_over_beside_a_vault_that_came_back_keeps_the_logins_of_the_keychain() {
    let computer = Computer::with_a_vault_that_came_back();
    let store = computer.started();
    assert_eq!(store.status(), VaultStatus::Locked);
    store.start_over().unwrap();
    for store in [&store, &computer.started()] {
        assert_eq!(store.status(), VaultStatus::Off);
        assert_eq!(password(store, "core").as_deref(), Some("new"));
        assert_eq!(password(store, "later").as_deref(), Some("l"));
        assert_eq!(secret(store, "token").as_deref(), Some("new token"));
    }
    assert!(!computer.vault.exists());
}

/// The keychain cannot be read just when a vault file came back: it may have
/// newer logins, so none of the vault's is used until it is known, or the user
/// says so.
#[test]
fn while_the_keychain_cannot_be_read_no_login_of_a_vault_that_came_back_is_used() {
    let computer = Computer::with_a_vault_that_came_back();
    computer.keychain.refuse_reads(true);
    // At the next start too.
    for _ in 0..2 {
        let store = computer.unlocked();
        assert!(store.withheld().unwrap().contains(READ_REFUSED));
        assert!(store.undecided().is_empty());
        for refused in [
            store.get(SCOPE, "core").unwrap_err(),
            store.get(SCOPE, "edge").unwrap_err(),
            store.get_secret(SCOPE, "token").unwrap_err(),
            store.put(SCOPE, &profile("core", "third")).unwrap_err(),
            store.delete(SCOPE, "core").unwrap_err(),
            store
                .as_one_change(&mut |store| store.delete(SCOPE, "core").map(drop))
                .unwrap_err(),
        ] {
            assert!(
                refused.0.contains("keychain") && refused.0.contains(READ_REFUSED),
                "{refused}"
            );
        }
        assert_eq!(store.summaries(SCOPE).unwrap().len(), 2);
    }

    // It can be read again: now it is known what differs.
    let store = computer.unlocked();
    computer.keychain.refuse_reads(false);
    store.compare_again();
    assert_eq!(store.withheld(), None);
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
    assert_eq!(password(&store, "edge").as_deref(), Some("same"));
    assert!(store.get(SCOPE, "core").is_err());
}

#[test]
fn the_user_can_take_the_vaults_logins_while_the_keychain_cannot_be_read() {
    let computer = Computer::with_a_vault_that_came_back();
    computer.keychain.refuse_reads(true);
    let store = computer.unlocked();
    assert!(store.withheld().is_some());
    store.use_without_comparing().unwrap();
    assert_eq!(store.withheld(), None);
    assert_eq!(password(&store, "core").as_deref(), Some("old"));
    // It holds: not asked at each unlock.
    let store = computer.unlocked();
    assert_eq!(store.withheld(), None);
    assert_eq!(password(&store, "core").as_deref(), Some("old"));
    // Nothing was deleted: what differs is asked about once it is known.
    computer.keychain.refuse_reads(false);
    store.compare_again();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
    assert_eq!(password(&computer.keychain, "core").as_deref(), Some("new"));
}

/// The question put off, the vault locked and unlocked again while the
/// keychain cannot be read: the older login is not used then either.
#[test]
fn a_question_put_off_is_not_forgotten_with_a_keychain_that_cannot_be_read() {
    let computer = Computer::with_a_vault_that_came_back();
    let store = computer.unlocked();
    assert_eq!(store.undecided().len(), 2);
    store.lock().unwrap();
    computer.keychain.refuse_reads(true);
    store.unlock(MASTER).unwrap();
    assert!(store.withheld().is_some());
    assert!(store.get(SCOPE, "core").is_err());
    computer.keychain.refuse_reads(false);
    store.compare_again();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
}

/// A vault that has been on here all the while has the newest logins: a
/// keychain that cannot be read holds nothing up.
#[test]
fn a_vault_in_use_here_all_the_while_needs_no_keychain() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    computer.keychain.refuse_reads(true);
    let store = computer.unlocked();
    assert_eq!(store.withheld(), None);
    assert_eq!(password(&store, "core").as_deref(), Some("pw"));
    store.put(SCOPE, &profile("core", "new")).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("new"));
}

/// The keyring starts after the app: what it has is compared before the next
/// login is given out.
#[test]
fn a_keychain_that_appears_after_the_unlock_is_compared_with_the_vault() {
    let computer = Computer::with_a_vault_that_came_back();
    let started = Arc::new(AtomicBool::new(false));
    let store = computer.looking_for_a_keychain(&started, || {});
    let noticed = noticed_by(&store);
    store.unlock(MASTER).unwrap();
    // A system without a keychain has nothing to compare the vault with.
    assert_eq!(store.withheld(), None);
    assert_eq!(password(&store, "core").as_deref(), Some("old"));
    started.store(true, Ordering::SeqCst);
    assert!(store.get(SCOPE, "core").is_err());
    // Whoever shows the question is told that there is one now.
    assert_eq!(*noticed.lock().unwrap(), [VaultStatus::Unlocked]);
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
    // And gone again with the question still open: nothing is used.
    started.store(false, Ordering::SeqCst);
    let vault = computer.file();
    vault
        .compare_with(Err("no keyring".into()), &computer.record)
        .unwrap();
    assert!(vault.get(SCOPE, "core").is_err());
}

/// The keyring starts after the app, still locked: that there was none at the
/// unlock does not say that it has nothing newer.
#[test]
fn a_keychain_that_appears_and_cannot_be_read_holds_the_vaults_logins_back() {
    let computer = Computer::with_a_vault_that_came_back();
    let started = Arc::new(AtomicBool::new(false));
    let store = computer.looking_for_a_keychain(&started, || {});
    store.unlock(MASTER).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("old"));

    computer.keychain.refuse_reads(true);
    let vault = computer.file();
    let there: &dyn CredentialStore = &computer.keychain;
    vault.compare_with(Ok(there), &computer.record).unwrap_err();
    assert!(vault.get(SCOPE, "core").is_err(), "without the app");
    started.store(true, Ordering::SeqCst);
    let next = computer.unlocked();
    for store in [&store, &next] {
        assert!(store.get(SCOPE, "core").is_err());
        assert!(store.withheld().unwrap().contains(READ_REFUSED));
    }

    computer.keychain.refuse_reads(false);
    store.compare_again();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
}

/// The headless binary with a keychain it cannot read.
#[test]
fn a_vault_opened_without_the_app_gives_out_nothing_while_the_keychain_may_be_newer() {
    let computer = Computer::with_a_vault_that_came_back();
    let vault = computer.file();
    // No keychain at all, as far as is known here: the vault is all there is.
    vault
        .compare_with(Err("no keyring".into()), &computer.record)
        .unwrap();
    assert_eq!(password(&vault, "core").as_deref(), Some("old"));
    computer.keychain.refuse_reads(true);
    let error = vault
        .compare_with(Ok(&computer.keychain), &computer.record)
        .unwrap_err();
    assert!(error.0.contains(READ_REFUSED), "{error}");
    assert!(vault.get(SCOPE, "core").is_err());
    assert!(vault.get(SCOPE, "edge").is_err());
}

/// A login deleted or renamed in the vault after a turn on that was cut short
/// does not come back with the copy the keychain still has.
#[test]
fn what_was_deleted_since_a_turn_on_cut_short_does_not_come_back() {
    let mut computer = Computer::with_keychain(FailingStore::new(Failures {
        deletes_after: Some(1),
        puts_after: Some(4),
        ..Failures::default()
    }));
    for name in ["core", "dist", "edge"] {
        computer.keychain.put(SCOPE, &profile(name, "old")).unwrap();
    }
    let token = SecretValue::new("old token");
    computer
        .keychain
        .put_secret(SCOPE, "token", &token)
        .unwrap();
    let store = computer.started();
    store.turn_on(MASTER, MASTER).unwrap_err();
    assert_eq!(store.status(), VaultStatus::Unlocked);
    store.delete(SCOPE, "dist").unwrap();
    store.delete_secret(SCOPE, "token").unwrap();
    store
        .as_one_change(&mut |store| {
            store.put(SCOPE, &profile("edge-new", "new"))?;
            store.delete(SCOPE, "edge").map(drop)
        })
        .unwrap();
    drop(store);

    computer.keychain = computer.keychain.mended();
    // Saved there by another program meanwhile: the vault never had it.
    computer
        .keychain
        .put(SCOPE, &profile("another", "a"))
        .unwrap();
    let store = computer.unlocked();
    let mut there: Vec<_> = store
        .summaries(SCOPE)
        .unwrap()
        .into_iter()
        .map(|profile| profile.name)
        .collect();
    there.sort();
    assert_eq!(there, ["another", "core", "edge-new"]);
    assert!(store.secret_names(SCOPE).unwrap().is_empty());
    assert!(store.undecided().is_empty());
    assert!(computer.keychain.held().is_empty());
}

/// Finishing a turn on that was cut short says nothing of the vault's file: an
/// older one put back is still said to be older.
#[test]
fn an_older_file_is_said_to_be_older_after_a_turn_on_cut_short_too() {
    let mut computer = Computer::with_keychain(FailingStore::new(Failures {
        deletes_after: Some(1),
        puts_after: Some(2),
        ..Failures::default()
    }));
    for name in ["core", "edge"] {
        computer.keychain.put(SCOPE, &profile(name, "old")).unwrap();
    }
    let store = computer.started();
    store.turn_on(MASTER, MASTER).unwrap_err();
    let backup = fs::read(&computer.vault).unwrap();
    store.put(SCOPE, &profile("core", "new")).unwrap();
    drop(store);
    fs::write(&computer.vault, backup).unwrap();
    computer.keychain = computer.keychain.mended();
    let store = computer.unlocked();
    assert!(computer.keychain.held().is_empty());
    assert!(store.older_vault_file().is_some());
}

/// The vault's login kept while its file is out of reach: the keychain's may
/// be the only one that is saved, and stays.
#[test]
fn the_vaults_login_is_kept_only_if_its_file_has_it() {
    let computer = Computer::with_a_vault_that_came_back();
    let store = computer.unlocked();
    let away = computer.vault.with_extension("away");
    fs::rename(&computer.vault, &away).unwrap();
    let keep = [choice("core", LoginKind::Profile, KeptLogin::Vault)];
    store.keep_logins(&keep).unwrap_err();
    assert_eq!(password(&computer.keychain, "core").as_deref(), Some("new"));
    fs::rename(&away, &computer.vault).unwrap();
    assert_eq!(names(&store.undecided()), ["Core", "Token"]);
    assert_eq!(names(&store.keep_logins(&keep).unwrap()), ["Token"]);
    assert_eq!(password(&computer.keychain, "core"), None);
}

/// The record is taken away before the file: whatever stops the app in
/// between leaves a vault that opens, not one that is missing.
#[test]
fn a_record_that_cannot_be_removed_keeps_the_vault_in_use() {
    let mut computer = Computer::with_keychain(FailingStore::new(Failures {
        deletes_after: Some(0),
        ..Failures::default()
    }));
    computer
        .keychain
        .put(SCOPE, &profile("core", "pw"))
        .unwrap();
    // A folder in its place can neither be removed nor written over.
    fs::create_dir_all(computer.record.join("in the way")).unwrap();
    let store = computer.started();
    let error = store.turn_on(MASTER, MASTER).unwrap_err();
    assert!(error.to_string().contains("kept and in use"), "{error}");
    assert_eq!(store.status(), VaultStatus::Unlocked);
    assert_eq!(password(&store, "core").as_deref(), Some("pw"));
    assert!(computer.vault.exists());
    drop(store);

    computer.keychain = computer.keychain.mended();
    let store = computer.unlocked();
    let error = store.turn_off(MASTER).unwrap_err();
    assert!(error.to_string().contains("record"), "{error}");
    assert_eq!(store.status(), VaultStatus::Unlocked);
    assert_eq!(password(&store, "core").as_deref(), Some("pw"));
    assert!(computer.vault.exists());
    assert!(computer.keychain.held().is_empty(), "as it was");
}

/// What a turn off stopped between the record and the file leaves.
#[test]
fn a_turn_off_cut_short_leaves_a_vault_that_opens() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    let file = fs::read(&computer.vault).unwrap();
    store.turn_off(MASTER).unwrap();
    fs::write(&computer.vault, file).unwrap();
    let next = computer.unlocked();
    assert!(next.undecided().is_empty());
    assert_eq!(password(&next, "core").as_deref(), Some("pw"));
    assert!(computer.keychain.held().is_empty());
}

/// An older file that the user took as the current one in one copy of the app
/// is the current one for the other too.
#[test]
fn an_older_file_accepted_in_one_copy_is_followed_by_the_other() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "old")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    for newer in ["newer", "newest"] {
        first.put(SCOPE, &profile("core", newer)).unwrap();
    }
    let second = computer.unlocked();
    fs::write(&computer.vault, backup).unwrap();
    assert_eq!(password(&second, "core").as_deref(), Some("newest"));

    first.lock().unwrap();
    first.unlock(MASTER).unwrap();
    assert!(first.older_vault_file().is_some());
    first.accept_vault_file().unwrap();
    first.put(SCOPE, &profile("core", "accepted")).unwrap();
    assert_eq!(password(&second, "core").as_deref(), Some("accepted"));
    second.put(SCOPE, &profile("edge", "e")).unwrap();
    assert_eq!(password(&first, "edge").as_deref(), Some("e"));
}

/// A file saved on another computer and taken in here counts as seen here: an
/// older one put back after it is not taken for one that was accepted.
#[test]
fn a_file_seen_from_another_computer_is_newer_than_the_ones_before_it() {
    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "old")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    // Elsewhere: the record here says nothing of these saves.
    let elsewhere = computer.file();
    elsewhere.put(SCOPE, &profile("core", "newer")).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    elsewhere.put(SCOPE, &profile("core", "newest")).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("newest"));
    fs::write(&computer.vault, backup).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("newest"));
}

/// The same where the newer file is first read by something else than a
/// login: a profile saved as it was, a turn off that is refused, or the
/// comparison with the keychain at the unlock.
#[test]
fn whatever_reads_a_newer_file_first_it_counts_as_seen() {
    type Look = fn(&Computer, &ActiveStore);
    let saved_as_it_was: Look = |_, store| {
        store
            .as_one_change(&mut |store| store.get(SCOPE, "core").map(drop))
            .unwrap();
    };
    let not_turned_off: Look = |computer, store| {
        let other = profile("edge", "other");
        computer.keychain.put(SCOPE, &other).unwrap();
        store.turn_off(MASTER).unwrap_err();
    };
    for look in [saved_as_it_was, not_turned_off] {
        let computer = Computer::new();
        let store = computer.started();
        store.put(SCOPE, &profile("edge", "e")).unwrap();
        store.put(SCOPE, &profile("core", "old")).unwrap();
        store.turn_on(MASTER, MASTER).unwrap();
        let backup = fs::read(&computer.vault).unwrap();
        let elsewhere = computer.file();
        elsewhere.put(SCOPE, &profile("core", "new")).unwrap();
        look(&computer, &store);
        fs::write(&computer.vault, backup).unwrap();
        assert_eq!(password(&store, "core").as_deref(), Some("new"));
        store.put(SCOPE, &profile("late", "l")).unwrap_err();
    }

    let computer = Computer::new();
    let store = computer.started();
    store.put(SCOPE, &profile("core", "old")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    drop(store);
    computer.keychain.put(SCOPE, &profile("own", "o")).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    let elsewhere = computer.file();
    let there = Arc::new(AtomicBool::new(true));
    let store = computer.looking_for_a_keychain(&there, move || {
        elsewhere.put(SCOPE, &profile("core", "new")).unwrap();
    });
    store.unlock(MASTER).unwrap();
    fs::write(&computer.vault, backup).unwrap();
    assert_eq!(password(&store, "core").as_deref(), Some("new"));
}

/// An older file put back before the keychain could be read: the copy it has
/// of a login that the file lacks may be the only one that is saved.
#[test]
fn a_late_comparison_with_an_older_file_put_back_loses_no_login() {
    let computer = Computer::new();
    let store = computer.started();
    store.turn_on(MASTER, MASTER).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    store.put(SCOPE, &profile("late", "l")).unwrap();
    drop(store);
    computer.keychain.put(SCOPE, &profile("late", "l")).unwrap();
    computer.keychain.refuse_reads(true);
    let store = computer.unlocked();
    assert_eq!(password(&store, "late").as_deref(), Some("l"));
    fs::write(&computer.vault, backup).unwrap();
    computer.keychain.refuse_reads(false);
    store.compare_again();
    assert_eq!(password(&computer.keychain, "late").as_deref(), Some("l"));
    assert_eq!(password(&computer.unlocked(), "late").as_deref(), Some("l"));
}

/// An older file put back beside a keychain with a login of its own: the
/// unlock moves that login into the file, and the user is still told that the
/// file is an older one, at every start until they take it as the current one
/// (#591). Also of a file only one save older, which one more would hide.
#[test]
fn a_login_taken_from_the_keychain_leaves_an_older_file_an_older_one() {
    for saves in 1..=3 {
        let computer = Computer::new();
        let store = computer.started();
        store.put(SCOPE, &profile("core", "old")).unwrap();
        store.turn_on(MASTER, MASTER).unwrap();
        let backup = fs::read(&computer.vault).unwrap();
        for save in 1..=saves {
            let newer = profile("core", &format!("newer {save}"));
            store.put(SCOPE, &newer).unwrap();
        }
        drop(store);
        fs::write(&computer.vault, backup).unwrap();

        let older = Some(OlderVaultFile {
            file: 1,
            saved_here: 1 + saves,
        });
        for own in ["own", "another"] {
            computer.keychain.put(SCOPE, &profile(own, "o")).unwrap();
            let store = computer.unlocked();
            assert_eq!(store.older_vault_file(), older, "{own}, {saves} saves");
            assert_eq!(password(&store, own).as_deref(), Some("o"));
            assert_eq!(password(&computer.file(), own).as_deref(), Some("o"));
            // Kept there too, as the newer file has none of it (#609).
            assert_eq!(password(&computer.keychain, own).as_deref(), Some("o"));
        }
        let store = computer.unlocked();
        assert_eq!(store.older_vault_file(), older, "{saves} saves");
        store.put(SCOPE, &profile("edge", "e")).unwrap();
        assert_eq!(store.older_vault_file(), None);
        assert!(computer.keychain.held().is_empty());
        assert_eq!(computer.unlocked().older_vault_file(), None);
    }
}

impl Computer {
    /// The vault with `core` saved twice, the file of the first save put back
    /// beside a keychain with `own` and the secret `pin`, which neither file
    /// has. Returns the newer file.
    fn with_an_older_file(&self) -> Vec<u8> {
        let store = self.started();
        store.put(SCOPE, &profile("core", "old")).unwrap();
        store.turn_on(MASTER, MASTER).unwrap();
        let older = fs::read(&self.vault).unwrap();
        store.put(SCOPE, &profile("core", "new")).unwrap();
        drop(store);
        let newer = fs::read(&self.vault).unwrap();
        fs::write(&self.vault, older).unwrap();
        self.keychain.put(SCOPE, &profile("own", "o")).unwrap();
        self.keychain
            .put_secret(SCOPE, "pin", &SecretValue::new("p"))
            .unwrap();
        newer
    }
}

/// The newer file is put back after an unlock of the older one took a login
/// from the keychain into it (#609): the login is still there, in the newer
/// file now, and only there.
#[test]
fn a_login_taken_into_an_older_file_is_there_when_the_newer_one_is_back() {
    // Unlocked anew, once or twice beside the older file, or open all along.
    for unlocks in [0, 1, 2] {
        let computer = Computer::new();
        let newer = computer.with_an_older_file();
        let mut store = computer.unlocked();
        assert_eq!(password(&store, "own").as_deref(), Some("o"));
        for _ in 1..unlocks {
            store = computer.unlocked();
        }
        fs::write(&computer.vault, &newer).unwrap();
        if unlocks > 0 {
            store = computer.unlocked();
        }
        assert_eq!(password(&store, "own").as_deref(), Some("o"), "{unlocks}");
        assert_eq!(secret(&store, "pin").as_deref(), Some("p"));
        assert_eq!(password(&store, "core").as_deref(), Some("new"));
        assert_eq!(store.older_vault_file(), None);
        assert_eq!(password(&computer.file(), "own").as_deref(), Some("o"));
        assert!(computer.keychain.held().is_empty(), "{unlocks}");
        assert!(store.undecided().is_empty());
    }
}

/// The same older file copied over itself while the app is open: the login
/// moved into it is not lost.
#[test]
fn a_login_taken_into_an_older_file_outlasts_the_same_file_put_back_again() {
    let computer = Computer::new();
    computer.with_an_older_file();
    let older = fs::read(&computer.vault).unwrap();
    let store = computer.unlocked();
    assert_eq!(password(&store, "own").as_deref(), Some("o"));
    fs::write(&computer.vault, older).unwrap();
    assert_eq!(password(&store, "own").as_deref(), Some("o"));
    assert_eq!(password(&computer.file(), "own").as_deref(), Some("o"));
    assert!(store.older_vault_file().is_some());
}

/// Once the user takes the older file as the current one, by saying so or by
/// changing something, the keychain gives up what it kept beside it. A login
/// changed or deleted by that change is not asked about, and stays deleted.
#[test]
fn an_older_file_taken_as_the_current_one_empties_the_keychain() {
    type Take = fn(&ActiveStore);
    let accepts: Take = |store| store.accept_vault_file().unwrap();
    let edits: Take = |store| store.put(SCOPE, &profile("own", "edited")).unwrap();
    let deletes: Take = |store| assert!(store.delete(SCOPE, "own").unwrap());
    let renews: Take = |store| {
        store
            .change_password(MASTER, "another master", "another master")
            .unwrap();
        store
            .change_password("another master", MASTER, MASTER)
            .unwrap();
    };
    for (take, left) in [
        (accepts, Some("o")),
        (edits, Some("edited")),
        (deletes, None),
        (renews, Some("o")),
    ] {
        let computer = Computer::new();
        computer.with_an_older_file();
        let store = computer.unlocked();
        assert!(!computer.keychain.held().is_empty());
        take(&store);
        assert_eq!(store.older_vault_file(), None);
        assert!(computer.keychain.held().is_empty());
        for store in [store, computer.unlocked()] {
            assert_eq!(password(&store, "own").as_deref(), left);
            assert_eq!(secret(&store, "pin").as_deref(), Some("p"));
            assert!(store.undecided().is_empty());
        }
    }
}

/// The newer file comes back just before the user saves something: what the
/// keychain kept is moved into that one, not removed.
#[test]
fn a_change_saved_to_the_newer_file_that_is_back_loses_no_login_kept_beside_the_older() {
    let computer = Computer::new();
    let newer = computer.with_an_older_file();
    let store = computer.unlocked();
    fs::write(&computer.vault, newer).unwrap();
    store.put(SCOPE, &profile("edge", "e")).unwrap();
    for store in [store, computer.unlocked()] {
        assert_eq!(password(&store, "own").as_deref(), Some("o"));
        assert_eq!(password(&store, "core").as_deref(), Some("new"));
    }
    assert!(computer.keychain.held().is_empty());
}

/// Nor does a copy of the app that has the newer logins open take such a file
/// for one that the user accepted.
#[test]
fn a_login_taken_from_the_keychain_does_not_make_another_copy_follow_an_older_file() {
    let computer = Computer::new();
    let open = computer.started();
    open.put(SCOPE, &profile("core", "old")).unwrap();
    open.turn_on(MASTER, MASTER).unwrap();
    let backup = fs::read(&computer.vault).unwrap();
    open.put(SCOPE, &profile("core", "new")).unwrap();
    fs::write(&computer.vault, backup).unwrap();
    computer.keychain.put(SCOPE, &profile("own", "o")).unwrap();

    let unlocked = computer.unlocked();
    assert_eq!(password(&unlocked, "own").as_deref(), Some("o"));
    // Accepting changes only the record, not how the file looks.
    saved_a_while_ago(&computer.vault);
    assert_eq!(password(&open, "core").as_deref(), Some("new"));
    open.put(SCOPE, &profile("edge", "e")).unwrap_err();

    unlocked.accept_vault_file().unwrap();
    assert_eq!(password(&open, "core").as_deref(), Some("old"));
    assert_eq!(password(&open, "own").as_deref(), Some("o"));
}

/// The master password is changed while a login is being read: the read goes
/// on with the vault as it is sealed now, and is not told that it is locked.
/// The keychain that appears holds the read between the two.
#[test]
fn a_login_read_while_the_master_password_changes_is_given_out() {
    let gate = Gate::default();
    let computer = Computer::with_keychain(FailingStore::gated(Failures::default(), gate.clone()));
    let started = Arc::new(AtomicBool::new(false));
    let store = computer.looking_for_a_keychain(&started, || {});
    store.turn_on(MASTER, MASTER).unwrap();
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.lock().unwrap();
    store.unlock(MASTER).unwrap();

    started.store(true, Ordering::SeqCst);
    std::thread::scope(|scope| {
        let read = scope.spawn(|| password(&store, "core"));
        let reached = gate.wait_reached(Duration::from_secs(10));
        let changed = store.change_password(MASTER, "another master", "another master");
        gate.open();
        assert!(reached, "the read asks the keychain first");
        changed.unwrap();
        assert_eq!(read.join().unwrap().as_deref(), Some("pw"));
    });
    assert_eq!(store.status(), VaultStatus::Unlocked);
}

/// Another copy turns the vault off just as this one is to remove what the
/// keychain kept: that is where the logins are now, so it stays.
#[test]
fn a_vault_turned_off_before_the_keychain_gives_up_what_it_kept_loses_no_login() {
    type Take = fn(&ActiveStore);
    let accepts: Take = |store| store.accept_vault_file().unwrap();
    let edits: Take = |store| store.put(SCOPE, &profile("edge", "e")).unwrap();
    for take in [accepts, edits] {
        let gate = Gate::default();
        gate.open();
        let computer =
            Computer::with_keychain(FailingStore::gated(Failures::default(), gate.clone()));
        computer.with_an_older_file();
        let store = computer.unlocked();
        let other = ActiveStore::new(Box::new(computer.keychain.mended()), &computer.vault)
            .with_record(&computer.record);
        other.unlock(MASTER).unwrap();

        gate.close();
        std::thread::scope(|scope| {
            let taking = scope.spawn(|| take(&store));
            let reached = gate.wait_reached(Duration::from_secs(10));
            let off = other.turn_off(MASTER);
            gate.open();
            assert!(reached, "the keychain is asked again");
            off.unwrap();
            taking.join().unwrap();
        });
        assert_eq!(password(&other, "own").as_deref(), Some("o"));
        assert_eq!(password(&store, "own").as_deref(), Some("o"));
        assert_eq!(store.status(), VaultStatus::Off);
    }
}

/// The keychain refuses to give up what it kept when the user deletes one
/// login and changes another: neither is brought back or asked about, by
/// another copy that is open or at the next unlock, and the keychain is
/// emptied then.
#[test]
fn what_was_deleted_from_an_older_file_does_not_come_back_from_the_keychain() {
    for open_elsewhere in [true, false] {
        let computer = Computer::new();
        computer.with_an_older_file();
        let more = profile("more", "m");
        computer.keychain.put(SCOPE, &more).unwrap();
        let other = open_elsewhere.then(|| computer.unlocked());
        let refusing = computer.keychain.failing(Failures {
            deletes_after: Some(0),
            ..Failures::default()
        });
        let store =
            ActiveStore::new(Box::new(refusing), &computer.vault).with_record(&computer.record);
        store.unlock(MASTER).unwrap();
        assert!(store.delete(SCOPE, "own").unwrap());
        store.put(SCOPE, &profile("more", "changed")).unwrap();
        assert!(password(&computer.keychain, "own").is_some());

        let next = other.unwrap_or_else(|| computer.unlocked());
        assert_eq!(password(&next, "own"), None, "{open_elsewhere}");
        assert_eq!(password(&next, "more").as_deref(), Some("changed"));
        assert!(next.undecided().is_empty());
        assert!(computer.keychain.held().is_empty(), "{open_elsewhere}");
        assert_eq!(password(&computer.file(), "own"), None);
    }
}

/// Logins read all the while the user deletes one do not bring it back.
#[test]
fn a_login_deleted_from_an_older_file_stays_deleted_while_others_are_read() {
    for _ in 0..10 {
        let computer = Computer::new();
        computer.with_an_older_file();
        let store = computer.unlocked();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while !done.load(Ordering::SeqCst) {
                        let _ = store.get(SCOPE, "core");
                    }
                });
            }
            let deleted = store.delete(SCOPE, "own");
            done.store(true, Ordering::SeqCst);
            assert!(deleted.unwrap());
        });
        assert_eq!(password(&store, "own"), None);
        assert!(computer.keychain.held().is_empty());
        assert_eq!(password(&computer.unlocked(), "own"), None);
    }
}

/// The vault is locked while a late comparison with the keychain writes to the
/// older file: the keychain keeps its own all the same.
#[test]
fn a_lock_during_a_late_comparison_beside_an_older_file_loses_no_login() {
    for _ in 0..5 {
        let computer = Computer::new();
        let newer = computer.with_an_older_file();
        computer.keychain.refuse_reads(true);
        let store = computer.unlocked();
        computer.keychain.refuse_reads(false);
        let compared = AtomicBool::new(false);
        let writing = || {
            let folder = fs::read_dir(computer.vault.parent().unwrap()).unwrap();
            folder
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|end| end == "tmp"))
        };
        std::thread::scope(|scope| {
            scope.spawn(|| {
                store.compare_again();
                compared.store(true, Ordering::SeqCst);
            });
            while !writing() && !compared.load(Ordering::SeqCst) {
                std::hint::spin_loop();
            }
            store.lock().unwrap();
        });
        assert!(!computer.keychain.held().is_empty());
        fs::write(&computer.vault, newer).unwrap();
        store.unlock(MASTER).unwrap();
        assert_eq!(password(&store, "own").as_deref(), Some("o"));
        assert_eq!(password(&store, "core").as_deref(), Some("new"));
    }
}

/// Two computers share the vault's file, both beside the older one. What the
/// one's keychain kept says nothing of the other's: a login that has another
/// value there is still asked about once the file is the current one.
#[test]
fn what_another_computer_kept_beside_an_older_file_is_not_taken_for_ours() {
    let elsewhere = Computer::new();
    elsewhere.with_an_older_file();
    drop(elsewhere.unlocked());
    let computer = Computer::new();
    for (from, to) in [
        (&elsewhere.vault, &computer.vault),
        (&elsewhere.record, &computer.record),
    ] {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from, to).unwrap();
    }
    for login in [profile("own", "newer"), profile("more", "m")] {
        computer.keychain.put(SCOPE, &login).unwrap();
    }
    let store = computer.unlocked();
    assert_eq!(names(&store.undecided()), ["own"]);
    fs::copy(&elsewhere.vault, &computer.vault).unwrap();
    store.accept_vault_file().unwrap();
    for store in [store, computer.unlocked()] {
        assert_eq!(names(&store.undecided()), ["own"]);
        assert_eq!(password(&store, "more").as_deref(), Some("m"));
    }
    assert_eq!(
        password(&computer.keychain, "own").as_deref(),
        Some("newer")
    );
}

/// The keychain would not give up what it kept: that is known to be the older
/// copy, so turning the vault off asks nothing and moves the vault's there.
#[test]
fn a_login_the_keychain_still_kept_is_replaced_when_the_vault_is_turned_off() {
    let computer = Computer::new();
    computer.with_an_older_file();
    let refusing = computer.keychain.failing(Failures {
        deletes_after: Some(0),
        ..Failures::default()
    });
    let store = ActiveStore::new(Box::new(refusing), &computer.vault).with_record(&computer.record);
    store.unlock(MASTER).unwrap();
    store.put(SCOPE, &profile("own", "edited")).unwrap();
    store.turn_off(MASTER).unwrap();
    assert_eq!(password(&store, "own").as_deref(), Some("edited"));
}

/// Another copy turns the vault off while this one unlocks it: nothing says
/// afterwards that a vault is on.
#[test]
fn a_vault_turned_off_during_an_unlock_is_not_said_to_be_missing() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "pw")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let there = Arc::new(AtomicBool::new(true));
    let second = computer.looking_for_a_keychain(&there, move || {
        first.turn_off(MASTER).unwrap();
        first.put(SCOPE, &profile("core", "new")).unwrap();
    });
    second.unlock(MASTER).unwrap();
    assert!(!vault_missing(&computer.vault, &computer.record));
    for store in [&second, &computer.started()] {
        assert_eq!(password(store, "core").as_deref(), Some("new"));
        assert_eq!(store.status(), VaultStatus::Off);
    }
}

/// Two saves that leave the file looking the same, as on a file system that
/// keeps times to two seconds: the second is seen too.
#[test]
fn a_save_that_leaves_the_file_looking_the_same_is_seen() {
    let computer = Computer::new();
    let first = computer.started();
    first.put(SCOPE, &profile("core", "one")).unwrap();
    first.turn_on(MASTER, MASTER).unwrap();
    let second = computer.unlocked();
    let looks = || {
        let metadata = fs::metadata(&computer.vault).unwrap();
        (metadata.len(), metadata.modified().unwrap())
    };
    first.put(SCOPE, &profile("core", "two")).unwrap();
    let before = looks();
    assert_eq!(password(&second, "core").as_deref(), Some("two"));
    first.put(SCOPE, &profile("core", "six")).unwrap();
    fs::File::options()
        .write(true)
        .open(&computer.vault)
        .unwrap()
        .set_modified(before.1)
        .unwrap();
    assert_eq!(looks(), before);
    assert_eq!(password(&second, "core").as_deref(), Some("six"));
}

/// Another copy of the app that saves in the middle of a change made here: the
/// moment between reading a profile and saving it changed.
struct SavedMeanwhile<'a> {
    here: &'a ActiveStore,
    save: Box<dyn Fn() + Send + Sync + 'a>,
    saved: AtomicBool,
}

impl SavedMeanwhile<'_> {
    fn save_once(&self) {
        if !self.saved.swap(true, Ordering::SeqCst) {
            (self.save)();
        }
    }
}

impl CredentialStore for SavedMeanwhile<'_> {
    fn list(&self, scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        self.here.list(scope)
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        let read = self.here.get(scope, name);
        self.save_once();
        read
    }

    fn put(&self, scope: &str, profile: &CredentialProfile) -> Result<(), StoreError> {
        self.here.put(scope, profile)
    }

    fn delete(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.here.delete(scope, name)
    }

    fn secret_names(&self, scope: &str) -> Result<Vec<String>, StoreError> {
        self.here.secret_names(scope)
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        self.here.get_secret(scope, name)
    }

    fn put_secret(&self, scope: &str, name: &str, value: &SecretValue) -> Result<(), StoreError> {
        self.here.put_secret(scope, name, value)
    }

    fn delete_secret(&self, scope: &str, name: &str) -> Result<bool, StoreError> {
        self.here.delete_secret(scope, name)
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        self.here.contents()
    }

    /// The other copy starts its save while the change is under way, which
    /// has to wait for it.
    fn as_one_change(&self, work: OneChange<'_>) -> Result<(), StoreError> {
        std::thread::scope(|threads| {
            self.here.as_one_change(&mut |store| {
                threads.spawn(|| self.save_once());
                std::thread::sleep(Duration::from_millis(200));
                work(store)
            })
        })
    }
}

#[test]
fn a_password_another_copy_saves_in_the_middle_of_a_change_is_kept() {
    let folder = TempDir::new().unwrap();
    let mut workspace = Workspace::open(folder.path()).unwrap();
    workspace.ensure_id().unwrap();
    let computer = Computer::new();
    computer.started().turn_on(MASTER, MASTER).unwrap();
    let (here, there) = (computer.unlocked(), computer.unlocked());
    let draft = |username: &str, password: Option<&str>| ProfileDraft {
        name: "core".into(),
        username: username.into(),
        auth: AuthDraft::Password {
            password: password.map(str::to_owned),
        },
        enable_secret: None,
    };
    Profiles::new(&here, &workspace)
        .save(None, &draft("noc", Some("old")))
        .unwrap();
    let changed = Profiles::new(&there, &workspace)
        .profile("core")
        .unwrap()
        .unwrap();
    let scope = workspace.credential_scope();
    let meanwhile = SavedMeanwhile {
        here: &here,
        save: Box::new(|| {
            there
                .as_one_change(&mut |store| {
                    let mut core = store.get(&scope, "core")?.unwrap_or(changed.clone());
                    core.auth = ProfileAuth::Password {
                        password: "new".into(),
                    };
                    store.put(&scope, &core)
                })
                .unwrap();
        }),
        saved: AtomicBool::new(false),
    };
    Profiles::new(&meanwhile, &workspace)
        .save(Some("core"), &draft("admin", None))
        .unwrap();
    let core = Profiles::new(&here, &workspace)
        .profile("core")
        .unwrap()
        .unwrap();
    assert_eq!(core.username, "admin");
    assert_eq!(
        core.auth,
        ProfileAuth::Password {
            password: "new".into()
        }
    );
}

/// The app saves a profile in several steps as one change: refused too while
/// the user has yet to choose which login is the right one.
#[test]
fn a_profile_still_to_be_chosen_cannot_be_edited() {
    let folder = TempDir::new().unwrap();
    let mut workspace = Workspace::open(folder.path()).unwrap();
    workspace.ensure_id().unwrap();
    let scope = workspace.credential_scope();
    let computer = Computer::new();
    let store = computer.started();
    store.turn_on(MASTER, MASTER).unwrap();
    store.put(&scope, &profile("core", "old")).unwrap();
    computer
        .keychain
        .put(&scope, &profile("core", "new"))
        .unwrap();
    let store = computer.unlocked();
    assert_eq!(names(&store.undecided()), ["core"]);
    let profiles = Profiles::new(&store, &workspace);
    let draft = |name: &str| ProfileDraft {
        name: name.into(),
        username: "admin".into(),
        auth: AuthDraft::Password {
            password: Some("third".into()),
        },
        enable_secret: None,
    };
    for name in ["core", "backbone"] {
        let error = profiles.save(Some("core"), &draft(name)).unwrap_err();
        assert!(error.to_string().contains("choose"), "{error}");
    }
    assert_eq!(profiles.list().unwrap().len(), 1);
    // Others can.
    profiles.save(None, &draft("edge")).unwrap();
}

/// The vault's file on a share that stopped answering: a read waits for it,
/// and locking the vault does not.
#[cfg(unix)]
#[test]
fn a_file_that_does_not_answer_holds_up_no_lock() {
    use std::sync::mpsc;
    use std::time::Instant;

    let computer = Computer::new();
    let store = Arc::new(computer.started());
    store.put(SCOPE, &profile("core", "pw")).unwrap();
    store.turn_on(MASTER, MASTER).unwrap();
    // Opening a pipe that nobody writes to waits.
    fs::remove_file(&computer.vault).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&computer.vault)
        .status()
        .unwrap();
    assert!(made.success());
    let (reading, read) = mpsc::channel();
    let reader = {
        let store = store.clone();
        std::thread::spawn(move || {
            reading.send(None).unwrap();
            reading.send(Some(store.get(SCOPE, "core"))).unwrap();
        })
    };
    assert!(read.recv().unwrap().is_none());
    assert!(
        read.recv_timeout(Duration::from_millis(300)).is_err(),
        "the read waits"
    );

    let (locked, lock) = mpsc::channel();
    let locker = {
        let store = store.clone();
        std::thread::spawn(move || {
            let was_open = store.lock().unwrap();
            locked.send((was_open, store.status())).unwrap();
        })
    };
    let outcome = lock.recv_timeout(Duration::from_secs(10));
    // Let the read go on, whatever came of it.
    let until = Instant::now() + Duration::from_secs(10);
    let given = loop {
        drop(fs::File::options().write(true).open(&computer.vault));
        match read.recv_timeout(Duration::from_millis(50)) {
            Ok(given) => break given.unwrap(),
            Err(_) => assert!(Instant::now() < until, "the read never ended"),
        }
    };
    assert_eq!(outcome.unwrap(), (true, VaultStatus::Locked));
    let refused = given.unwrap_err();
    assert!(refused.0.contains("locked"), "{refused}");
    reader.join().unwrap();
    locker.join().unwrap();
}
