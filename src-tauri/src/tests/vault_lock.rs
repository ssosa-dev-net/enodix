//! Locking the vault while the app runs (#96), through the shell's
//! commands: every window is told, an open session stays connected, and its
//! reconnect with a stored login is refused as locked until the master
//! password unlocks the vault.

use std::fs;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::TestApp;
use super::support::{TestSshServer, PASSWORD, PROMPT, USERNAME};
use crate::computer_lock::ComputerEvent;

const MASTER: &str = "correct horse battery staple";

#[test]
fn a_locked_vault_keeps_the_session_and_its_reconnect_waits_for_the_master_password() {
    let server = block_on(TestSshServer::start());
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            server.port()
        ),
    )
    .unwrap();
    // Locking forgets the key passphrases the process remembers: no other
    // test's app relies on them meanwhile.
    let (app, _saver) = TestApp::owning_saver();
    app.open_workspace(&root);
    app.call(
        "vault_turn_on",
        json!({ "password": MASTER, "repeated": MASTER }),
    );
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "lab",
                "username": USERNAME,
                "auth": { "kind": "password", "password": PASSWORD },
            },
        }),
    );
    let mut session = app.open_session(json!({ "kind": "host", "id": "r1.yaml" }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));

    let changed = app.hears("vault-changed");
    assert_eq!(app.call("vault_lock", json!({})), "locked");
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the windows are told");
    assert_eq!(app.call("vault_status", json!({})), "locked");
    // The profiles wait for the master password.
    let refused = app.invoke("profiles_list", json!({})).unwrap_err();
    assert!(refused.to_string().contains("locked"), "{refused}");

    // Still connected.
    session.type_text("echo still here\r");
    session.output_showing("still here");
    session.type_text("exit\r");
    session.closed();

    let refused: Value = session.reconnect().unwrap_err();
    assert_eq!(refused["locked"], true, "{refused}");
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .contains("vault is locked"));

    app.call("vault_unlock", json!({ "password": MASTER }));
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the windows are told");
    session.reconnect().expect("the profile is read again");
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    app.workspace_answers();
    session.close();
}

#[test]
fn input_from_a_window_is_taken_and_the_vault_off_cannot_be_locked() {
    let app = TestApp::start();
    assert_eq!(app.call("vault_user_input", json!({})), Value::Null);
    let refused = app.invoke("vault_lock", json!({})).unwrap_err();
    assert_eq!(refused["kind"], "failed", "{refused}");
    assert_eq!(app.call("vault_status", json!({})), "off");
}

/// The vault turned on in a fresh app, unlocked.
fn app_with_the_vault_on() -> (TestApp, std::sync::RwLockWriteGuard<'static, ()>) {
    // Locking forgets the key passphrases the process remembers: no other
    // test's app relies on them meanwhile.
    let (app, saver) = TestApp::owning_saver();
    app.call(
        "vault_turn_on",
        json!({ "password": MASTER, "repeated": MASTER }),
    );
    assert_eq!(app.call("vault_status", json!({})), "unlocked");
    (app, saver)
}

fn lock_with_the_computer(app: &TestApp, on: bool) {
    let mut preferences = app.call("preferences_get", json!({}));
    preferences["vaultLockWithComputer"] = json!(on);
    let saved = app.call("preferences_save", json!({ "preferences": preferences }));
    assert_eq!(saved["vaultLockWithComputer"], on);
}

#[test]
fn the_computer_locking_or_sleeping_locks_the_vault_as_it_starts() {
    let (app, _saver) = app_with_the_vault_on();
    assert_eq!(
        app.call("preferences_get", json!({}))["vaultLockWithComputer"],
        true,
        "on by default"
    );
    let changed = app.hears("vault-changed");

    assert!(app.computer_event(ComputerEvent::Locked));
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the windows are told");
    assert_eq!(app.call("vault_status", json!({})), "locked");
    // Sleep right after the lock: locked already, nothing more.
    assert!(!app.computer_event(ComputerEvent::Sleeping));

    app.call("vault_unlock", json!({ "password": MASTER }));
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the windows are told");
    assert!(app.computer_event(ComputerEvent::Sleeping));
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the windows are told");
    assert_eq!(app.call("vault_status", json!({})), "locked");
}

#[test]
fn with_the_preference_off_the_computer_locking_or_sleeping_changes_nothing() {
    let (app, _saver) = app_with_the_vault_on();
    lock_with_the_computer(&app, false);
    let changed = app.hears("vault-changed");

    assert!(!app.computer_event(ComputerEvent::Locked));
    assert!(!app.computer_event(ComputerEvent::Sleeping));
    assert_eq!(app.call("vault_status", json!({})), "unlocked");
    assert!(
        changed.recv_timeout(Duration::from_millis(300)).is_err(),
        "no window is told anything"
    );

    // Turned on again, it takes effect at once.
    lock_with_the_computer(&app, true);
    assert!(app.computer_event(ComputerEvent::Locked));
    assert_eq!(app.call("vault_status", json!({})), "locked");
    app.workspace_answers();
}

#[test]
fn with_the_vault_off_the_computer_locking_does_nothing() {
    let app = TestApp::start();
    assert!(!app.computer_event(ComputerEvent::Locked));
    assert!(!app.computer_event(ComputerEvent::Sleeping));
    assert_eq!(app.call("vault_status", json!({})), "off");
}

/// GNOME and KDE lock the screen themselves and only set logind's
/// `LockedHint`: that change, read as the Linux watcher reads it, locks.
#[test]
fn the_session_s_locked_hint_becoming_true_locks_the_vault() {
    let (app, _saver) = app_with_the_vault_on();
    let session = "org.freedesktop.login1.Session";

    // Unlocking the screen, or another property, is nothing.
    assert_eq!(
        crate::computer_lock::session_properties_event(session, Some(false)),
        None
    );
    assert_eq!(app.call("vault_status", json!({})), "unlocked");

    let event =
        crate::computer_lock::session_properties_event(session, Some(true)).expect("a lock");
    assert!(app.computer_event(event));
    assert_eq!(app.call("vault_status", json!({})), "locked");
}

/// A copy started with a data folder of its own gives it names of its own in
/// the keychain, before anything is opened in it (#519). (What they are for
/// is tested in the core: these tests never open the keychain.)
#[test]
fn a_data_folder_the_app_is_given_gets_names_of_its_own_in_the_keychain() {
    let app = TestApp::start();
    let names = enodix_core::credentials::KEYCHAIN_NAMES_FILE;
    let read = || fs::read_to_string(app.data_folder().join(names)).unwrap();
    let names: Value = serde_json::from_str(&read()).unwrap();
    assert_eq!(names["id"].as_str().unwrap().len(), 32, "{names}");
    assert!(names.get("start_with").is_none(), "{names}");
}

/// The logins of other copies of the app in the keychain (#519): the store
/// of these tests is this app's alone, so there are none, and none move.
#[test]
fn a_store_no_other_copy_uses_has_no_logins_of_others() {
    let none = json!({ "profiles": 0, "secrets": 0 });
    let (app, _saver) = app_with_the_vault_on();
    assert_eq!(app.call("vault_other_logins", json!({})), none);
    assert_eq!(app.call("vault_take_in_others", json!({})), none);
}
