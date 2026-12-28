//! Several copies of the app on one keychain (#519): each data folder of its
//! own (`ENODIX_DATA_DIR`) has names of its own there, so what one copy does
//! with its logins leaves those of the others where they are.
//!
//! Against the real keychain, as `keychain.rs`: under a throwaway
//! `enodix-test-<random>` prefix that stands for the installed app's names,
//! removed when the test ends with every folder's own; skipped, saying so,
//! where there is none.
#![cfg(any(windows, target_os = "linux"))]

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::app_state::AppState;
use enodix_core::credentials::{
    vault_file, vault_record_file, ActiveStore, CredentialProfile, CredentialStore, FolderKeychain,
    KeychainStore, LoginPlaces, OtherLogins, ProfileAuth, SecretValue, StoreContents, VaultStatus,
    KEYCHAIN_NAMES_FILE,
};
use enodix_core::workspace::Workspace;
use support::keychain::{keychain_here, sweep_leftovers, TEST_PREFIX};
use tempfile::TempDir;

const MASTER: &str = "correct horse battery staple";
const SCOPE: &str = "11111111-aaaa-4bbb-8ccc-222222222222";
const OTHER_SCOPE: &str = "33333333-aaaa-4bbb-8ccc-444444444444";

/// One computer: a keychain, the installed app's data folder and those of
/// other copies.
struct Computer {
    prefix: String,
    temp: TempDir,
}

impl Computer {
    fn new() -> Self {
        let suffix: u64 = rand::random();
        Self {
            prefix: format!("{TEST_PREFIX}{suffix:016x}"),
            temp: TempDir::new().unwrap(),
        }
    }

    /// The data folder `name`, made if it is not there.
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.temp.path().join(name);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn installed_folder(&self) -> PathBuf {
        self.folder("installed")
    }

    /// The keychain of the data folder `folder`, looking only.
    fn looking(&self, folder: PathBuf) -> FolderKeychain {
        FolderKeychain::new(&self.prefix, folder, &[self.installed_folder()])
            .taken_for(&self.prefix)
    }

    /// The keychain of the installed app, given no data folder.
    fn installed(&self) -> FolderKeychain {
        self.looking(self.installed_folder())
    }

    /// The keychain of a copy started with the data folder `name`.
    fn copy(&self, name: &str) -> FolderKeychain {
        self.looking(self.folder(name)).with_own_names()
    }

    /// The store of a copy whose keychain is `keychain`, started now.
    fn started(&self, name: &str, keychain: FolderKeychain) -> ActiveStore {
        let folder = self.folder(name);
        ActiveStore::new(Box::new(keychain), vault_file(&folder))
            .with_record(vault_record_file(&folder))
    }

    fn own_names(&self, name: &str) -> Option<KeychainStore> {
        FolderKeychain::own_names(&self.prefix, &self.folder(name)).unwrap()
    }

    fn names_file(&self, name: &str) -> PathBuf {
        self.folder(name).join(KEYCHAIN_NAMES_FILE)
    }

    /// A workspace, and that it was used with the data folder `data`.
    fn workspace(&self, name: &str, data: &str) -> Workspace {
        let root = self.temp.path().join("workspaces").join(name);
        let workspace = if root.exists() {
            Workspace::open(&root).unwrap()
        } else {
            Workspace::create(&root).unwrap()
        };
        LoginPlaces::in_data_folder(&self.folder(data))
            .note_folder(&workspace)
            .unwrap();
        workspace
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = KeychainStore::new(&self.prefix).remove_all();
        for entry in fs::read_dir(self.temp.path()).into_iter().flatten() {
            let folder = entry.unwrap().path();
            if let Ok(Some(own)) = FolderKeychain::own_names(&self.prefix, &folder) {
                let _ = own.remove_all();
            }
        }
    }
}

/// Whether to run: there is a keychain to test against.
fn ready() -> bool {
    keychain_here() && {
        sweep_leftovers();
        true
    }
}

fn login(name: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: None,
    }
}

/// The passwords `store` holds, as `<scope>/<name>=<password>`, sorted; a
/// secret as `<scope>/<name>:<value>`.
fn logins(store: &dyn CredentialStore) -> Vec<String> {
    said(&store.contents().unwrap())
}

fn said(contents: &StoreContents) -> Vec<String> {
    let profiles = contents.profiles.iter().map(|entry| {
        let ProfileAuth::Password { password } = &entry.profile.auth else {
            panic!("only passwords here");
        };
        format!("{}/{}={password}", entry.scope, entry.profile.name)
    });
    let secrets = contents
        .secrets
        .iter()
        .map(|entry| format!("{}/{}:{}", entry.scope, entry.name, entry.value.expose()));
    let mut all: Vec<String> = profiles.chain(secrets).collect();
    all.sort();
    all
}

/// The issue as it was reported: a copy turned its vault on, and the
/// installed app's logins went into it, then again at each unlock.
#[test]
fn a_vault_turned_on_in_one_data_folder_leaves_the_logins_of_the_others() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let installed = computer.started("installed", computer.installed());
    installed.put(SCOPE, &login("core", "installed")).unwrap();
    installed
        .put_secret(OTHER_SCOPE, "token", &SecretValue::new("t0k"))
        .unwrap();
    let customer = computer.started("customer", computer.copy("customer"));
    customer.put(OTHER_SCOPE, &login("edge", "cust")).unwrap();

    let stick = computer.started("stick", computer.copy("stick"));
    // A new copy starts with none, and the same name is another login.
    assert_eq!(logins(&stick), [] as [&str; 0]);
    stick.put(SCOPE, &login("core", "stick")).unwrap();
    let installeds = [
        format!("{SCOPE}/core=installed"),
        format!("{OTHER_SCOPE}/token:t0k"),
    ];
    let customers = [format!("{OTHER_SCOPE}/edge=cust")];
    let untouched = |when: &str| {
        assert_eq!(logins(&installed), installeds, "{when}");
        assert_eq!(logins(&customer), customers, "{when}");
    };
    untouched("before");

    stick.turn_on(MASTER, MASTER).unwrap();
    assert_eq!(logins(&stick), [format!("{SCOPE}/core=stick")]);
    untouched("after turning the vault on");

    // A login saved since, by either, is not taken at the next unlock.
    installed.put(SCOPE, &login("since", "new")).unwrap();
    let again = computer.started("stick", computer.copy("stick"));
    assert_eq!(again.status(), VaultStatus::Locked);
    again.unlock(MASTER).unwrap();
    assert_eq!(logins(&again), [format!("{SCOPE}/core=stick")]);
    assert_eq!(
        installed.get(SCOPE, "since").unwrap(),
        Some(login("since", "new"))
    );
    assert!(installed.delete(SCOPE, "since").unwrap());
    untouched("after an unlock");

    // Turned off, its own go back under its own names.
    again.turn_off(MASTER).unwrap();
    assert_eq!(logins(&again), [format!("{SCOPE}/core=stick")]);
    untouched("after turning it off");

    // And started over after a forgotten password.
    again.turn_on(MASTER, MASTER).unwrap();
    let forgotten = computer.started("stick", computer.copy("stick"));
    forgotten.start_over().unwrap();
    assert_eq!(logins(&forgotten), [] as [&str; 0]);
    untouched("after starting over");

    // The other way round too.
    forgotten.put(SCOPE, &login("core", "stick")).unwrap();
    installed.turn_on(MASTER, MASTER).unwrap();
    assert_eq!(logins(&installed), installeds);
    assert_eq!(logins(&forgotten), [format!("{SCOPE}/core=stick")]);
    assert_eq!(logins(&customer), customers);
}

/// While the list of workspaces used until now cannot be read (here a link
/// to itself), the folder is given no names: they would be written down as
/// starting with no logins.
#[cfg(unix)]
#[test]
fn a_copy_gets_no_names_while_its_list_of_workspaces_cannot_be_read() {
    let computer = Computer::new();
    let state = computer.folder("stick").join("state.yaml");
    std::os::unix::fs::symlink(&state, &state).unwrap();

    computer.copy("stick");
    assert!(!computer.names_file("stick").exists());

    fs::remove_file(&state).unwrap();
    computer.copy("stick");
    assert!(computer.names_file("stick").exists());
}

/// A copy in use before copies had names of their own finds the logins of
/// the workspaces used in it, and only those; the installed app's stay.
#[test]
fn a_copy_in_use_before_keeps_the_logins_of_its_workspaces() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let installed = computer.installed();
    let used = computer.workspace("used", "stick").credential_scope();
    // On the list of workspaces only, as a file of before kept nothing else.
    let listed = Workspace::create(computer.temp.path().join("workspaces/listed")).unwrap();
    let mut state = AppState::load(&computer.folder("stick"));
    state.remember(listed.root());
    state.save(&computer.folder("stick")).unwrap();
    let by_path = listed.path_credential_scope();
    let listed = listed.credential_scope();
    let never = computer.workspace("never", "installed").credential_scope();
    for scope in [&used, &listed, &by_path, &never] {
        installed.put(scope, &login("core", "before")).unwrap();
        installed
            .put_secret(scope, "Token", &SecretValue::new("t0k"))
            .unwrap();
    }
    let before = logins(&installed);

    let stick = computer.copy("stick");
    let mut expected: Vec<String> = [&used, &listed, &by_path]
        .iter()
        .flat_map(|scope| [format!("{scope}/core=before"), format!("{scope}/Token:t0k")])
        .collect();
    expected.sort();
    assert_eq!(logins(&stick), expected);
    assert_eq!(logins(&installed), before);

    // Copied once: from now on they are two logins, and one removed here
    // does not come back.
    stick.put(&used, &login("core", "changed")).unwrap();
    assert!(stick.delete(&listed, "core").unwrap());
    let again = computer.copy("stick");
    assert_eq!(
        again.get(&used, "core").unwrap(),
        Some(login("core", "changed"))
    );
    assert_eq!(again.get(&listed, "core").unwrap(), None);
    assert_eq!(logins(&installed), before);
}

/// The workspaces used "until now" are those of before the start: one opened
/// in a new copy does not bring the installed app's logins with it.
#[test]
fn a_new_copy_takes_no_logins_with_the_first_workspace_opened_in_it() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let stick = computer.copy("stick");
    let scope = computer.workspace("shared", "stick").credential_scope();
    computer
        .installed()
        .put(&scope, &login("core", "installed"))
        .unwrap();
    assert_eq!(logins(&stick), [] as [&str; 0]);
}

/// With the vault on, the logins are in it: none is copied beside it.
#[test]
fn a_copy_whose_vault_is_on_copies_nothing() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let scope = computer.workspace("used", "stick").credential_scope();
    computer
        .installed()
        .put(&scope, &login("core", "installed"))
        .unwrap();
    // As an older version of the app left it.
    let folder = computer.folder("stick");
    let older = ActiveStore::without_keychain(vault_file(&folder));
    older.turn_on(MASTER, MASTER).unwrap();
    older.put(&scope, &login("core", "vault")).unwrap();

    let stick = computer.started("stick", computer.copy("stick"));
    stick.unlock(MASTER).unwrap();
    assert_eq!(logins(&stick), [format!("{scope}/core=vault")]);
    stick.turn_off(MASTER).unwrap();
    assert_eq!(logins(&stick), [format!("{scope}/core=vault")]);
    assert_eq!(
        logins(&computer.installed()),
        [format!("{scope}/core=installed")]
    );
}

/// The user can have the installed app's logins moved into the vault too.
#[test]
fn the_logins_of_the_installed_app_move_into_the_vault_when_asked_for() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let installed = computer.installed();
    installed.put(SCOPE, &login("core", "installed")).unwrap();
    installed.put(SCOPE, &login("same", "equal")).unwrap();
    installed
        .put_secret(OTHER_SCOPE, "token", &SecretValue::new("t0k"))
        .unwrap();
    installed.put(SCOPE, &login("differs", "theirs")).unwrap();
    let stick = computer.started("stick", computer.copy("stick"));
    stick.put(SCOPE, &login("same", "equal")).unwrap();
    stick.put(SCOPE, &login("differs", "ours")).unwrap();
    let there = |profiles, secrets| OtherLogins { profiles, secrets };
    assert_eq!(stick.others_in_keychain().unwrap(), there(3, 1));
    // The installed app has no others to tell of.
    let own = computer.started("installed", computer.installed());
    assert_eq!(own.others_in_keychain().unwrap(), there(0, 0));

    stick.turn_on(MASTER, MASTER).unwrap();
    assert_eq!(stick.others_in_keychain().unwrap(), there(3, 1));
    // The one both have with another value stays with each.
    assert_eq!(stick.take_in_others().unwrap(), there(1, 0));
    let mut expected = [
        format!("{SCOPE}/core=installed"),
        format!("{SCOPE}/differs=ours"),
        format!("{SCOPE}/same=equal"),
        format!("{OTHER_SCOPE}/token:t0k"),
    ];
    expected.sort();
    assert_eq!(logins(&stick), expected);
    assert_eq!(logins(&installed), [format!("{SCOPE}/differs=theirs")]);
    // In the file too, not only in memory.
    let again = computer.started("stick", computer.copy("stick"));
    again.unlock(MASTER).unwrap();
    assert_eq!(logins(&again), expected);
}

/// A data folder copied for another customer is another copy of the app,
/// with the logins of the first as they are then; one that is moved stays
/// the same.
#[test]
fn a_copied_data_folder_gets_names_of_its_own_and_a_moved_one_keeps_them() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let first = computer.copy("first");
    first.put(SCOPE, &login("core", "first")).unwrap();
    let copied = |from: &str, to: &str| {
        fs::copy(computer.names_file(from), computer.names_file(to)).unwrap();
    };
    copied("first", "second");
    let second = computer.started("second", computer.copy("second"));
    assert_eq!(logins(&second), [format!("{SCOPE}/core=first")]);
    second.turn_on(MASTER, MASTER).unwrap();
    assert_eq!(logins(&first), [format!("{SCOPE}/core=first")]);
    let prefix = |name: &str| computer.own_names(name).unwrap().prefix().to_owned();
    assert_ne!(prefix("first"), prefix("second"));

    let before = prefix("first");
    let moved = computer.temp.path().join("moved");
    fs::rename(computer.folder("first"), &moved).unwrap();
    assert_eq!(
        logins(&computer.copy("moved")),
        [format!("{SCOPE}/core=first")]
    );
    assert_eq!(prefix("moved"), before);
    // Moved for good: a folder made where it was is a new copy.
    assert_eq!(logins(&computer.copy("first")), [] as [&str; 0]);
    assert_eq!(logins(&computer.copy("moved")).len(), 1);
}

/// The same folder by another name is not a copy of itself.
#[cfg(unix)]
#[test]
fn a_data_folder_reached_by_a_link_is_the_same_one() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let stick = computer.copy("stick");
    stick.put(SCOPE, &login("core", "stick")).unwrap();
    std::os::unix::fs::symlink(
        computer.folder("stick"),
        computer.temp.path().join("by-link"),
    )
    .unwrap();
    let before = computer.own_names("stick").unwrap().prefix().to_owned();
    assert_eq!(
        logins(&computer.copy("by-link")),
        [format!("{SCOPE}/core=stick")]
    );
    assert_eq!(computer.own_names("stick").unwrap().prefix(), before);
}

/// Two copies of the app starting at once in one new data folder.
#[test]
fn copies_starting_at_once_in_one_folder_use_the_same_names() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let scope = computer.workspace("used", "stick").credential_scope();
    computer
        .installed()
        .put(&scope, &login("core", "before"))
        .unwrap();
    std::thread::scope(|threads| {
        for n in 0..4 {
            let (computer, scope) = (&computer, &scope);
            threads.spawn(move || {
                computer
                    .copy("stick")
                    .put(scope, &login(&format!("n{n}"), "pw"))
                    .unwrap();
            });
        }
    });
    let mut names: Vec<String> = computer
        .copy("stick")
        .list(&scope)
        .unwrap()
        .iter()
        .map(|profile| profile.name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["core", "n0", "n1", "n2", "n3"]);
}

/// Whoever looks only (`enodix-cli`) reads the installed app's names until
/// the app has copied the folder's logins, then the folder's own.
#[test]
fn looking_only_uses_a_folders_names_once_its_logins_are_there() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let scope = computer.workspace("used", "stick").credential_scope();
    computer
        .installed()
        .put(&scope, &login("core", "before"))
        .unwrap();
    let looking = || computer.looking(computer.folder("stick"));
    assert!(looking().get(&scope, "core").unwrap().is_some());
    assert!(
        computer.own_names("stick").is_none(),
        "looking gives no names"
    );

    // The app has started, and not used the keychain yet.
    let app = computer.copy("stick");
    assert!(computer.own_names("stick").is_some());
    assert!(looking().get(&scope, "core").unwrap().is_some());

    app.put(&scope, &login("core", "app")).unwrap();
    assert_eq!(
        looking().get(&scope, "core").unwrap(),
        Some(login("core", "app"))
    );
}

/// The installed app's own folder, given to a copy started from one of its
/// terminals, is the installed app's.
#[test]
fn the_installed_apps_folder_gets_no_names_of_its_own() {
    let computer = Computer::new();
    let given = computer
        .looking(computer.installed_folder().join("."))
        .with_own_names();
    assert!(computer.own_names("installed").is_none());
    if ready() {
        computer
            .installed()
            .put(SCOPE, &login("core", "installed"))
            .unwrap();
        assert_eq!(logins(&given), [format!("{SCOPE}/core=installed")]);
    }
}

/// The files of another data folder put in the installed app's do not make
/// the two share their logins.
#[test]
fn a_names_file_in_the_installed_apps_folder_counts_for_nothing() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    computer
        .installed()
        .put(SCOPE, &login("core", "installed"))
        .unwrap();
    let stick = computer.copy("stick");
    stick.put(SCOPE, &login("core", "stick")).unwrap();
    fs::copy(
        computer.names_file("stick"),
        computer.names_file("installed"),
    )
    .unwrap();
    let installed = computer.started("installed", computer.installed());
    installed.turn_on(MASTER, MASTER).unwrap();
    assert_eq!(logins(&installed), [format!("{SCOPE}/core=installed")]);
    assert_eq!(logins(&stick), [format!("{SCOPE}/core=stick")]);
    fs::remove_file(computer.names_file("installed")).unwrap();
}

/// A stick used on two computers before, each with its own keychain: on
/// each the logins of its workspaces are copied, once.
#[test]
fn a_stick_used_on_two_computers_finds_its_logins_on_each() {
    if !ready() {
        return;
    }
    let (office, home) = (Computer::new(), Computer::new());
    let scope = office.workspace("used", "stick").credential_scope();
    let stick = |computer: &Computer| {
        computer
            .looking(office.folder("stick"))
            .with_own_names()
            .taken_for(&computer.prefix)
    };
    for (computer, password) in [(&office, "office"), (&home, "home")] {
        computer
            .installed()
            .put(&scope, &login("core", password))
            .unwrap();
        computer
            .installed()
            .put(OTHER_SCOPE, &login("else", password))
            .unwrap();
    }
    let there = |password: &str| [format!("{scope}/core={password}")];
    assert_eq!(logins(&stick(&office)), there("office"));
    // `enodix-cli` finds them before the app has started there.
    let looking = home.looking(office.folder("stick"));
    assert_eq!(
        looking.get(&scope, "core").unwrap(),
        Some(login("core", "home"))
    );
    assert_eq!(logins(&stick(&home)), there("home"));

    // Once: what is removed on one stays removed there, and only there.
    assert!(stick(&home).delete(&scope, "core").unwrap());
    assert_eq!(logins(&stick(&home)), [] as [&str; 0]);
    assert_eq!(logins(&stick(&office)), there("office"));
    let names = fs::read_to_string(office.names_file("stick")).unwrap();
    assert!(!names.contains(&office.prefix) && !names.contains(&home.prefix));
    let own = FolderKeychain::own_names(&home.prefix, &office.folder("stick"));
    own.unwrap().unwrap().remove_all().unwrap();
}

/// A copy is one also while the app is busy in the folder it was copied
/// from.
#[test]
fn a_copied_data_folder_is_told_while_the_first_is_in_use() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let first = computer.copy("first");
    first.put(SCOPE, &login("core", "first")).unwrap();
    let mut lock = computer.names_file("first").into_os_string();
    lock.push(".lock");
    let busy = fs::File::open(lock).unwrap();
    busy.lock().unwrap();
    fs::copy(computer.names_file("first"), {
        computer.folder("second");
        computer.names_file("second")
    })
    .unwrap();

    let second = computer.copy("second");
    second.put(SCOPE, &login("core", "second")).unwrap();
    assert_eq!(logins(&first), [format!("{SCOPE}/core=first")]);
    assert_eq!(logins(&second), [format!("{SCOPE}/core=second")]);
    assert!(computer.own_names("second").is_some());
    let mut left: Vec<_> = fs::read_dir(computer.folder("second"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, [KEYCHAIN_NAMES_FILE, "keychain-names.json.lock"]);
}

/// Whose logins a folder names is only known once the app has started with
/// it where it is now: until then nobody may remove them. A backup of a
/// stick that is not plugged in names the stick's.
#[test]
fn a_folder_that_is_not_where_it_got_its_names_gives_none_to_remove() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let stick = computer.copy("stick");
    stick.put(SCOPE, &login("core", "stick")).unwrap();
    computer.folder("backup");
    fs::copy(computer.names_file("stick"), computer.names_file("backup")).unwrap();
    let unplugged = computer.temp.path().join("unplugged");
    for there in [true, false] {
        if !there {
            fs::rename(computer.folder("stick"), &unplugged).unwrap();
        }
        let refused = FolderKeychain::own_names(&computer.prefix, &computer.folder("backup"));
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("was moved or copied from"), "{refused}");
    }
    // Moved for good: one start settles it.
    let moved = FolderKeychain::own_names(&computer.prefix, &unplugged);
    assert!(moved.is_err());
    assert_eq!(
        logins(&computer.copy("unplugged")),
        [format!("{SCOPE}/core=stick")]
    );
    assert!(computer.own_names("unplugged").is_some());
}

/// A copy has the logins of the first folder as they were, on whichever
/// computer it is used later.
#[test]
fn a_copied_data_folder_takes_the_logins_of_the_first_once() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let first = computer.copy("first");
    first.put(SCOPE, &login("core", "first")).unwrap();
    computer.folder("second");
    fs::copy(computer.names_file("first"), computer.names_file("second")).unwrap();
    let second = [format!("{SCOPE}/core=first")];
    assert_eq!(logins(&computer.copy("second")), second);
    first.put(SCOPE, &login("since", "first")).unwrap();
    assert_eq!(logins(&computer.copy("second")), second);
    let elsewhere = computer.copy("second").taken_for("another keychain");
    assert_eq!(logins(&elsewhere), second);
}

/// A names file that cannot be read is said, and left as it is: new names
/// would put the logins out of sight.
#[test]
fn a_damaged_names_file_is_said_and_never_replaced() {
    let computer = Computer::new();
    let whole = {
        computer.copy("stick");
        fs::read_to_string(computer.names_file("stick")).unwrap()
    };
    let id = whole
        .split('"')
        .find(|part| part.len() == 32)
        .expect("the id");
    // Cut short, not ours, and an id that would name something else.
    for damaged in [
        &whole[..whole.len() / 2],
        "",
        &whole.replace(id, "x:installed"),
        &whole.replace(id, &id.to_uppercase().replace(char::is_numeric, "A")),
    ] {
        fs::write(computer.names_file("stick"), damaged).unwrap();
        for keychain in [
            computer.copy("stick"),
            computer.looking(computer.folder("stick")),
        ] {
            let error = keychain.list(SCOPE).unwrap_err().to_string();
            assert!(error.contains("is damaged"), "{error}");
            assert!(error.contains(KEYCHAIN_NAMES_FILE), "{error}");
            assert!(keychain.contents().is_err());
        }
        assert_eq!(
            fs::read_to_string(computer.names_file("stick")).unwrap(),
            damaged
        );
    }
}

/// What the file holds: an id, the folder, and nothing of the logins.
#[test]
fn the_names_file_holds_no_login() {
    if !ready() {
        return;
    }
    let computer = Computer::new();
    let stick = computer.copy("stick");
    stick.put(SCOPE, &login("core", "s3cret")).unwrap();
    let text = fs::read_to_string(computer.names_file("stick")).unwrap();
    for secret in ["s3cret", "core", "noc", SCOPE] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(!Path::new(&computer.folder("stick"))
        .join("credentials.vault")
        .exists());
}
