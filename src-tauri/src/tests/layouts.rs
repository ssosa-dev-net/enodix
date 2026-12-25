//! Layouts kept for later (#104), through the shell commands as the
//! interface calls them: a layout is saved by name and opened again, with
//! its tabs closed. A production host is not connected by "Connect all", by
//! the preference that connects at once, or by a window that asks for a
//! session in its tab: the core decides, and `session_open` asks it again.
//! The session windows are kept and opened again with it (#233), and the
//! same holds in them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::{answer_of, TestApp, SESSION_WAIT};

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
    read_and_restore(app, json!({ "kind": "named", "name": "Both" }))
}

/// Opens the layout `source` as the main page does: read first.
pub fn read_and_restore(app: &TestApp, source: Value) -> Value {
    app.call("layout_read", json!({ "source": source }));
    app.call("layout_restore", json!({ "source": source }))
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
        json!({ "restored": [production, plain], "named": { "tab": production, "production": true } }),
    );
    assert_eq!(result["released"], json!([]));
    assert!(app.try_open_session_in(local(), production).is_err());
    // Its own button, alone, releases it.
    let result = app.call(
        "layout_connect_restored",
        json!({ "restored": [production], "named": { "tab": production, "production": true } }),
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

/// What an import does that marks r1 production while the user opens the
/// layout: it opens once that is done, and r1 is not connected at once.
#[test]
fn a_layout_waits_for_a_change_that_marks_its_host_production() {
    let (_temp, root, app) = saved();
    let mut chosen = app.call("preferences_get", json!({}));
    chosen["reconnectRestoredTabs"] = Value::Bool(true);
    app.call("preferences_save", json!({ "preferences": chosen }));
    let source = json!({ "source": { "kind": "named", "name": "Both" } });

    let main = app.main_thread();
    let (sent, reading) = channel();
    app.change_workspace(|workspace| {
        let reading = main.send("layout_read", source.clone());
        assert_eq!(
            reading.recv_timeout(Duration::from_millis(500)).err(),
            Some(RecvTimeoutError::Timeout),
            "the layout waits for the change under way"
        );
        let r1 = "address: 127.0.0.1\nenvironment: production\n";
        fs::write(root.join("r1.yaml"), r1).unwrap();
        workspace.as_mut().unwrap().refresh().unwrap();
        sent.send(reading).unwrap();
    });
    answer_of("layout_read", &reading.recv().unwrap()).expect("it is read");
    let restored = main.call("layout_restore", source);

    assert_eq!(restored["tabs"][0]["production"], true, "{restored}");
    assert_eq!(restored["released"], json!([]));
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
    let source = json!({ "source": { "kind": "named", "name": "x" } });
    assert!(app.invoke("layout_read", source.clone()).is_err());
    assert!(app.invoke("layout_restore", source).is_err());
    assert_eq!(app.call("layout_names", json!({})), json!([]));
}

fn place() -> Value {
    json!({ "x": -1800, "y": 240, "width": 900.0, "height": 600.0 })
}

/// A workspace of r1 and r2 (production), open in an app on the data folder
/// `data`: r1 in the main window, r1 and r2 in a session window at `place`.
fn with_session_window(data: &TempDir, root: &Path) -> (TestApp, u64) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    fs::write(
        root.join("r2.yaml"),
        "address: 127.0.0.2\nenvironment: production\n",
    )
    .unwrap();
    let app = start_on(data);
    app.open_workspace(root);
    describe_for(&app, app.open_tab(), "r1.yaml", root);
    let moved = app.open_tab();
    describe_for(&app, moved, "r2.yaml", root);
    let window = app.tab_to_a_window(moved, place());
    let second = app.open_tab();
    describe_for(&app, second, "r1.yaml", root);
    app.tab_into_window(second, window);
    (app, window)
}

fn start_on(data: &TempDir) -> TestApp {
    let folder = data.path().to_path_buf();
    TestApp::with_launch(|launch| launch.data_folder = Some(folder))
}

/// [`describe`], saying the workspace as the interface does.
fn describe_for(app: &TestApp, tab: u64, host: &str, root: &Path) {
    let workspace = app.workspace_answers()["root"].clone();
    assert!(workspace.is_string(), "{} is open", root.display());
    app.call(
        "layout_edit",
        json!({ "edit": { "kind": "describeTab", "tab": tab, "workspace": workspace, "saved": {
            "kind": "host", "host": host, "protocol": "own", "name": host
        } } }),
    );
}

/// Restores the layout `source` and opens its session windows, as the main
/// page does.
fn restore_with_windows(app: &TestApp, source: Value) -> (Value, Vec<u64>) {
    let restored = read_and_restore(app, source);
    let windows = restored["windows"].clone();
    app.call("layout_open_windows", json!({ "windows": windows }));
    let windows = serde_json::from_value(windows).unwrap();
    (restored, windows)
}

#[test]
fn the_next_start_offers_the_session_windows_and_opens_them_with_closed_tabs() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    // The app closes: its windows go one by one, and what is kept stays.
    app.main_window_goes();
    app.call("layout_reset", json!({}));
    app.call(
        "layout_edit",
        json!({ "edit": { "kind": "openTab", "saved": {
        "kind": "local", "shell": null
    } } }),
    );
    app.all_written();
    drop(app);

    let app = start_on(&data);
    app.open_workspace(&root);
    let offer = app.call("layout_offer", json!({}));
    assert_eq!(
        (&offer["tabs"], &offer["windows"]),
        (&json!(3), &json!(1)),
        "{offer}"
    );
    let (restored, windows) = restore_with_windows(&app, json!({ "kind": "last" }));

    assert_eq!(restored["tabs"].as_array().unwrap().len(), 1);
    let [window] = windows[..] else {
        panic!("one session window: {windows:?}");
    };
    assert!(app.session_window(window).is_some(), "a real window opened");
    let taken = app
        .invoke_from(window, "session_window_take", json!({}))
        .unwrap();
    assert_eq!(taken["sessions"], json!([]));
    assert_eq!(taken["closed"]["released"], json!([]));
    let tabs = taken["closed"]["tabs"].as_array().unwrap().clone();
    let hosts: Vec<_> = tabs.iter().map(|tab| &tab["saved"]["host"]).collect();
    assert_eq!(hosts, ["r2.yaml", "r1.yaml"]);
    let (production, plain) = (&tabs[0]["tab"], &tabs[1]["tab"]);
    assert_eq!(tabs[0]["production"], true);
    // Offered to move tabs into, by the name of the tab it shows.
    let listed = app.call("session_windows_list", json!({}));
    assert_eq!(listed, json!([{ "window": window, "name": "r1.yaml" }]));
    // Nothing its page sends connects a tab the core has not released.
    let open = |tab: &Value| app.try_open_session_from(window, local(), tab.as_u64().unwrap());
    for tab in [production, plain] {
        let refused = open(tab).unwrap_err();
        assert!(
            refused.as_str().unwrap().contains("not connected yet"),
            "{refused}"
        );
    }
    // Connect all, in that window.
    let result = app
        .invoke_from(
            window,
            "layout_connect_restored",
            json!({ "restored": [production, plain], "named": null }),
        )
        .unwrap();
    assert_eq!(result, json!({ "released": [plain], "leftProduction": 1 }));
    assert!(open(production).is_err());
    app.workspace_answers();
}

#[test]
fn a_layout_saved_by_name_keeps_its_session_windows() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, first) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let named = json!({ "kind": "named", "name": "Both" });

    let (_, windows) = restore_with_windows(&app, named.clone());
    let [second] = windows[..] else {
        panic!("one session window: {windows:?}");
    };
    assert_ne!(second, first);
    // Opened again, the one nobody connected anything in is replaced.
    let (_, windows) = restore_with_windows(&app, named);
    let [third] = windows[..] else {
        panic!("one session window: {windows:?}");
    };
    let listed = app.call("session_windows_list", json!({}));
    let open: Vec<_> = listed.as_array().unwrap().iter().collect();
    // The first holds tabs that were never closed ones.
    assert_eq!(open.len(), 2, "{listed}");
    assert_eq!(
        (&open[0]["window"], &open[1]["window"]),
        (&json!(first), &json!(third))
    );
    // The place it was at is kept with it (the test's windows have none).
    app.all_written();
    let kept = fs::read_to_string(data.path().join("layouts.json")).unwrap();
    let kept: Value = serde_json::from_str(&kept).unwrap();
    let named = kept["named"].as_object().unwrap().values().next().unwrap();
    assert_eq!(named["Both"]["windows"][0]["place"], place());
    let last = kept["last"].as_object().unwrap().values().next().unwrap();
    assert_eq!(last["windows"].as_array().unwrap().len(), 2);
    assert_eq!(last["windows"][1]["place"], place());
}

#[test]
fn the_preference_connects_at_once_in_session_windows_too_but_no_production_host() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let mut chosen = app.call("preferences_get", json!({}));
    chosen["reconnectRestoredTabs"] = Value::Bool(true);
    app.call("preferences_save", json!({ "preferences": chosen }));

    let (restored, windows) =
        restore_with_windows(&app, json!({ "kind": "named", "name": "Both" }));
    let taken = app
        .invoke_from(windows[0], "session_window_take", json!({}))
        .unwrap();

    let closed = &taken["closed"];
    assert_eq!(closed["released"], json!([closed["tabs"][1]["tab"]]));
    // One lot with the main window's, for the login gate.
    assert!(restored["together"].is_u64());
    assert_eq!(closed["together"], restored["together"]);
    let production = closed["tabs"][0]["tab"].as_u64().unwrap();
    let refused = app
        .try_open_session_from(windows[0], local(), production)
        .unwrap_err();
    assert!(
        refused.as_str().unwrap().contains("not connected yet"),
        "{refused}"
    );
}

#[test]
fn a_production_host_renamed_while_its_tab_is_closed_still_waits_for_its_own_button() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let (_, windows) = restore_with_windows(&app, json!({ "kind": "named", "name": "Both" }));

    app.call("host_rename", json!({ "id": "r2.yaml", "name": "core2" }));

    let taken = app
        .invoke_from(windows[0], "session_window_take", json!({}))
        .unwrap();
    let production = &taken["closed"]["tabs"][0];
    assert_eq!(production["saved"]["host"], "core2.yaml");
    assert_eq!(production["production"], true);
    let result = app
        .invoke_from(
            windows[0],
            "layout_connect_restored",
            json!({ "restored": [production["tab"]], "named": null }),
        )
        .unwrap();
    assert_eq!(result, json!({ "released": [], "leftProduction": 1 }));
}

#[test]
fn switching_workspace_closes_the_session_windows_of_closed_tabs() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let (_, windows) = restore_with_windows(&app, json!({ "kind": "named", "name": "Both" }));
    let other = temp.path().join("other");
    fs::create_dir_all(&other).unwrap();

    app.open_workspace(&other);
    app.call("session_windows_close_files", json!({}));

    let listed = app.call("session_windows_list", json!({}));
    assert!(
        !listed
            .to_string()
            .contains(&format!("\"window\":{}", windows[0])),
        "{listed}"
    );
    // And the workspace left still has its layout, windows and all.
    app.open_workspace(&root);
    let (_, windows) = restore_with_windows(&app, json!({ "kind": "named", "name": "Both" }));
    assert_eq!(windows.len(), 1);
}

#[test]
fn only_the_main_window_opens_a_layout() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let named = json!({ "source": { "kind": "named", "name": "Both" } });
    let (_, windows) = restore_with_windows(&app, named["source"].clone());

    for (command, args) in [
        ("layout_restore", named),
        ("layout_open_windows", json!({ "windows": windows })),
    ] {
        let refused = app.invoke_from(windows[0], command, args).unwrap_err();
        assert!(
            refused.as_str().unwrap().contains("not allowed"),
            "{refused}"
        );
    }
    // A window that is open, or one the core does not have, opens nothing.
    app.call(
        "layout_open_windows",
        json!({ "windows": [windows[0], 99, 0] }),
    );
    assert!(app.session_window(99).is_none());
}

#[test]
fn the_closed_tabs_of_a_window_that_stopped_answering_come_to_the_main_window() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let (_, windows) = restore_with_windows(&app, json!({ "kind": "named", "name": "Both" }));

    let told = app.hears_saying("closed-arrived");

    app.call("session_window_take_back", json!({ "target": windows[0] }));

    let told: Value = serde_json::from_str(&told.recv_timeout(SESSION_WAIT).unwrap()).unwrap();
    let tabs = told["closed"]["tabs"].as_array().unwrap();
    // The main window's own closed tab is among them.
    assert_eq!(tabs.len(), 3, "{told}");
    assert_eq!(told["closed"]["released"], json!([]));

    let listed = app.call("session_windows_list", json!({}));
    assert!(
        !listed
            .to_string()
            .contains(&format!("\"window\":{}", windows[0])),
        "{listed}"
    );
    // Kept as the main window's from now on, beside its own.
    app.all_written();
    let kept = fs::read_to_string(data.path().join("layouts.json")).unwrap();
    let kept: Value = serde_json::from_str(&kept).unwrap();
    let last = kept["last"].as_object().unwrap().values().next().unwrap();
    let main = last["root"]["tabs"].to_string();
    assert!(
        main.contains("r1.yaml") && main.contains("r2.yaml"),
        "{main}"
    );
}

#[test]
fn no_session_window_opens_once_the_main_window_has_closed() {
    let data = TempDir::new().unwrap();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (app, _) = with_session_window(&data, &root);
    app.call("layout_save_named", json!({ "name": "Both" }));
    let source = json!({ "kind": "named", "name": "Both" });
    let restored = read_and_restore(&app, source);
    let window = restored["windows"][0].as_u64().unwrap();

    app.main_window_goes();
    app.call("layout_open_windows", json!({ "windows": [window] }));

    assert!(app.session_window(window).is_none());
}
