//! Layouts kept for later (#104), through the shell commands as the
//! interface calls them: a layout is saved by name and opened again, with
//! its tabs closed. A production host is not connected by "Connect all", by
//! the preference that connects at once, or by a window that asks for a
//! session in its tab: the core decides, and `session_open` asks it again.

use std::fs;
use std::path::PathBuf;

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

/// A workspace of r1 (plain) and r2 (production), open in a new app, with
/// both hosts' tabs saved as "Both".
fn saved() -> (TempDir, PathBuf, TestApp) {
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
    app.call("layout_save_named", json!({ "name": "Both" }));
    app.call("layout_reset", json!({}));
    (temp, root, app)
}

fn restore(app: &TestApp) -> Value {
    app.call(
        "layout_restore",
        json!({ "source": { "kind": "named", "name": "Both" } }),
    )
}

fn local() -> Value {
    json!({ "kind": "local", "shell": null })
}

#[test]
fn a_named_layout_opens_again_with_closed_tabs_that_connect_nothing_by_themselves() {
    let (_temp, _root, app) = saved();
    assert_eq!(app.call("layout_names", json!({})), json!(["Both"]));

    let restored = restore(&app);

    let tabs = restored["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0]["saved"]["host"], "r1.yaml");
    assert_eq!(tabs[0]["production"], false);
    assert_eq!(tabs[1]["saved"]["host"], "r2.yaml");
    assert_eq!(tabs[1]["production"], true);
    // The preference is off: nothing is released.
    assert_eq!(restored["released"], json!([]));
    assert_eq!(restored["dropped"], 0);
    // A session cannot open in a tab that was not released, whatever the
    // window sends.
    for tab in tabs {
        let refused = app
            .try_open_session_in(local(), tab["tab"].as_u64().unwrap())
            .unwrap_err();
        assert!(
            refused.as_str().unwrap().contains("not connected yet"),
            "{refused}"
        );
    }
    // The workspace still answers: nothing held it.
    app.workspace_answers();
}

#[test]
fn connect_all_releases_every_tab_but_the_production_one_and_says_how_many_it_left() {
    let (_temp, _root, app) = saved();
    let restored = restore(&app);
    let tabs = restored["tabs"].as_array().unwrap();
    let (plain, production) = (
        tabs[0]["tab"].as_u64().unwrap(),
        tabs[1]["tab"].as_u64().unwrap(),
    );

    let result = app.call(
        "layout_connect_restored",
        json!({ "restored": [plain, production], "named": null }),
    );

    assert_eq!(result, json!({ "released": [plain], "leftProduction": 1 }));
    // The released tab takes a session, the other still does not.
    assert!(app.try_open_session_in(local(), production).is_err());
    assert!(
        app.try_open_session_in(local(), plain)
            .err()
            .is_none_or(|error| !error
                .as_str()
                .unwrap_or_default()
                .contains("not connected yet")),
        "the released tab is no longer held back"
    );
    // A window that names the production tab among others gets nothing.
    let result = app.call(
        "layout_connect_restored",
        json!({ "restored": [production, plain], "named": production }),
    );
    assert_eq!(result["released"], json!([]));
    assert!(app.try_open_session_in(local(), production).is_err());
    // Its own button, alone, releases it.
    let result = app.call(
        "layout_connect_restored",
        json!({ "restored": [production], "named": production }),
    );
    assert_eq!(
        result,
        json!({ "released": [production], "leftProduction": 0 })
    );
}

#[test]
fn the_production_host_is_not_released_at_once_even_when_the_user_chose_that() {
    let (_temp, _root, app) = saved();
    let mut chosen = app.call("preferences_get", json!({}));
    chosen["reconnectRestoredTabs"] = Value::Bool(true);
    app.call("preferences_save", json!({ "preferences": chosen }));

    let restored = restore(&app);

    let tabs = restored["tabs"].as_array().unwrap();
    assert_eq!(restored["released"], json!([tabs[0]["tab"]]));
}

#[test]
fn a_host_marked_production_after_the_restore_is_not_released_by_connect_all() {
    let (_temp, root, app) = saved();
    let restored = restore(&app);
    let tabs = restored["tabs"].as_array().unwrap();
    let plain = tabs[0]["tab"].as_u64().unwrap();
    // Restored while r1 was not production; marked production meanwhile.
    fs::write(
        root.join("r1.yaml"),
        "address: 127.0.0.1\nenvironment: production\n",
    )
    .unwrap();
    // The workspace is read again, as it is after a change to its files.
    app.open_workspace(&root);

    let result = app.call(
        "layout_connect_restored",
        json!({ "restored": [plain, tabs[1]["tab"]], "named": null }),
    );

    assert_eq!(result, json!({ "released": [], "leftProduction": 2 }));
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
