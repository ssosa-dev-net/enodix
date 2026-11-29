//! Layouts kept for later (#104), through the shell commands as the
//! interface calls them: a layout is saved by name and opened again, with
//! its tabs closed, and a production host is left out of what reconnects
//! together.

use std::fs;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

fn describe(app: &TestApp, tab: u64, host: &str) {
    app.call(
        "layout_edit",
        json!({ "edit": { "kind": "describeTab", "tab": tab, "saved": {
            "kind": "host", "host": host, "protocol": "own", "name": host
        } } }),
    );
}

#[test]
fn a_named_layout_opens_again_with_closed_tabs_and_no_production_host_in_reconnect_all() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    fs::write(
        root.join("r2.yaml"),
        "address: 127.0.0.2\nenvironment: production\n",
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    describe(&app, app.open_tab(), "r1.yaml");
    describe(&app, app.open_tab(), "r2.yaml");
    app.call("layout_save_named", json!({ "name": "Core routers" }));
    assert_eq!(app.call("layout_names", json!({})), json!(["Core routers"]));

    app.call("layout_reset", json!({}));
    let restored = app.call(
        "layout_restore",
        json!({ "source": { "kind": "named", "name": "Core routers" } }),
    );

    let tabs = restored["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0]["saved"]["host"], "r1.yaml");
    assert_eq!(tabs[0]["production"], false);
    assert_eq!(tabs[1]["saved"]["host"], "r2.yaml");
    assert_eq!(tabs[1]["production"], true);
    // One action reconnects all but the production host; nothing connects
    // by itself, as the preference is off.
    assert_eq!(restored["reconnect"], json!([tabs[0]["tab"]]));
    assert_eq!(restored["connectNow"], json!([]));
    assert_eq!(restored["dropped"], 0);
    // The workspace still answers: nothing held it.
    app.workspace_answers();
}

#[test]
fn the_production_host_is_not_connected_at_once_even_when_the_user_chose_that() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    fs::write(
        root.join("r2.yaml"),
        "address: 127.0.0.2\nenvironment: production\n",
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let mut chosen = app.call("preferences_get", json!({}));
    chosen["reconnectRestoredTabs"] = Value::Bool(true);
    app.call("preferences_save", json!({ "preferences": chosen }));
    describe(&app, app.open_tab(), "r1.yaml");
    describe(&app, app.open_tab(), "r2.yaml");
    app.call("layout_save_named", json!({ "name": "Both" }));

    let restored = app.call(
        "layout_restore",
        json!({ "source": { "kind": "named", "name": "Both" } }),
    );

    let tabs = restored["tabs"].as_array().unwrap();
    assert_eq!(restored["connectNow"], json!([tabs[0]["tab"]]));
}

#[test]
fn a_layout_cannot_be_saved_or_opened_without_a_workspace_or_a_name() {
    let app = TestApp::start();

    assert!(app
        .invoke("layout_save_named", json!({ "name": "x" }))
        .is_err());
    assert!(app
        .invoke(
            "layout_restore",
            json!({ "source": { "kind": "named", "name": "x" } })
        )
        .is_err());
    assert_eq!(app.call("layout_names", json!({})), json!([]));
}
