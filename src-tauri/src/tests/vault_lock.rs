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
