//! A host's files (#103), through the shell's commands as the Files tab
//! calls them.

use std::fs;
use std::sync::mpsc::Receiver;

use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{Heard, TestApp, SESSION_WAIT};
use super::job_records::lines_with;
use super::support::{TestSshServer, PASSWORD, USERNAME};

/// The next event of `kind`, whatever comes before it.
pub(super) fn event(events: &Receiver<InvokeResponseBody>, kind: &str) -> Value {
    loop {
        let body = events
            .recv_timeout(SESSION_WAIT)
            .unwrap_or_else(|_| panic!("no {kind} event"));
        let InvokeResponseBody::Json(json) = body else {
            panic!("an event as bytes");
        };
        let event: Value = serde_json::from_str(&json).unwrap();
        if event["kind"] == kind {
            return event;
        }
        assert_ne!(event["kind"], "failed", "{event}");
    }
}

/// Trusts the device's key; whether the listing says the login is kept.
pub(super) fn listed(app: &TestApp, id: &Value, events: &Receiver<InvokeResponseBody>) -> Value {
    let key = event(events, "hostKey");
    app.call(
        "files_decide_host_key",
        json!({ "id": id, "question": key["question"]["id"], "decision": "trustOnce" }),
    );
    event(events, "connected")["kept"].clone()
}

/// A login typed in the tab connects again without being typed again, but
/// goes to a new address only once that is confirmed, as in a terminal
/// (#453); a host renamed meanwhile is still the same one, and the browser
/// before stays until it is replaced.
#[test]
fn a_typed_login_goes_to_a_new_address_only_once_confirmed() {
    let (server, other) =
        block_on(async { (TestSshServer::start().await, TestSshServer::start().await) });
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), "a").unwrap();
    server.serve_sftp(remote.path());
    other.serve_sftp(remote.path());
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    let host = |port: u16| format!("address: 127.0.0.1\nport: {port}\n");
    fs::write(root.join("typed.yaml"), host(server.port())).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);

    let (on_event, events) = app.channel();
    let id = app.call(
        "files_open",
        json!({
            "host": "typed.yaml",
            "credentials": { "username": USERNAME, "password": PASSWORD },
            "onEvent": on_event,
        }),
    );
    assert_eq!(listed(&app, &id, &events), json!(true));

    let renamed = app.call(
        "host_rename",
        json!({ "id": "typed.yaml", "name": "moved" }),
    );
    assert_eq!(renamed["result"], "moved.yaml", "{renamed}");
    fs::write(root.join("moved.yaml"), host(other.port())).unwrap();
    app.open_workspace(&root);

    let again = |confirmed: Value| {
        let (on_event, events) = app.channel();
        let opened = app.invoke(
            "files_open",
            json!({
                "host": "moved.yaml",
                "before": id,
                "confirmed": confirmed,
                "onEvent": on_event,
            }),
        );
        (opened, events)
    };
    // Asked each time, and nothing is sent; the browser goes on.
    for _ in 0..2 {
        let refused = again(json!([])).0.unwrap_err();
        let moved = &refused["confirm"]["changes"][0];
        assert_eq!(moved["was"]["port"], server.port(), "{refused}");
        assert_eq!(moved["now"]["port"], other.port(), "{refused}");
        assert_eq!(other.connections(), 0);
        let there = app.call("files_list", json!({ "id": id, "folder": "/", "path": "" }));
        assert_eq!(there["entries"][0]["name"], "a.cfg", "{there}");
    }
    let changes = again(json!([])).0.unwrap_err()["confirm"]["changes"].clone();
    let (opened, events) = again(changes);
    assert_eq!(listed(&app, &opened.unwrap(), &events), json!(true));
    assert_eq!(other.logins(), 1);
    app.workspace_answers();
}

/// What the Files tab changes on a device is in the record of the logs
/// (#616): the shell hands the browsers the record.
#[test]
fn what_the_files_tab_changes_is_in_the_record_of_the_logs() {
    let server = block_on(TestSshServer::start());
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), "a").unwrap();
    server.serve_sftp(remote.path());
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    let host = format!("address: 127.0.0.1\nport: {}\n", server.port());
    fs::write(root.join("r1.yaml"), host).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let (on_event, events) = app.channel();
    let id = app.call(
        "files_open",
        json!({
            "host": "r1.yaml",
            "credentials": { "username": USERNAME, "password": PASSWORD },
            "onEvent": on_event,
        }),
    );
    listed(&app, &id, &events);

    app.call(
        "files_rename",
        json!({ "id": id, "folder": "/", "from": "a.cfg", "to": "b.cfg" }),
    );

    let logs = app.data_folder().join("logs");
    let renamed = |line: &Value| line["kind"] == "fileChange";
    let lines = lines_with(&logs, renamed);
    let line = lines.iter().find(|line| renamed(line)).unwrap();
    assert_eq!(line["change"], "rename", "{line}");
    assert_eq!(line["path"], "/a.cfg", "{line}");
    assert_eq!(line["to"], "/b.cfg", "{line}");
    assert_eq!(line["device"]["host"], "r1.yaml", "{line}");
}

/// The Files tabs of the session windows follow a host that is renamed in
/// the main one (#463): each window is told, with the workspace that names
/// the host by its new id.
#[test]
fn a_session_window_is_told_that_its_files_tabs_host_was_renamed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let tab = app.files_tab_in_a_session_window("r1.yaml");
    let told = app.hears_saying("hosts-moved");

    app.call("host_rename", json!({ "id": "r1.yaml", "name": "core1" }));

    let told = told.recv_timeout(SESSION_WAIT).expect("the window is told");
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(
        told["moves"],
        json!([{ "from": "r1.yaml", "to": "core1.yaml" }])
    );
    let shows = &told["layout"]["kinds"][tab.to_string()];
    assert_eq!(shows["subject"], "core1.yaml", "{told}");
    assert_eq!(told["workspace"]["tree"]["hosts"][0]["id"], "core1.yaml");
    app.workspace_answers();
}

/// Waits until the windows are told of the session windows `wanted` and
/// their names.
fn told_of_the_session_windows(told: &Heard<String>, wanted: &[&str]) {
    let mut last = None;
    loop {
        let Ok(windows) = told.recv_timeout(SESSION_WAIT) else {
            panic!("never told of the session windows {wanted:?}; last: {last:?}");
        };
        let windows: Value = serde_json::from_str(&windows).unwrap();
        let names: Vec<_> = windows
            .as_array()
            .unwrap()
            .iter()
            .map(|window| window["name"].as_str().unwrap().to_owned())
            .collect();
        if names == wanted {
            return;
        }
        last = Some(names);
    }
}

/// A session window that closes because its only tab, the Files tab of a
/// deleted host, lost its id to a renamed one (#463) is no longer offered in
/// "Open in session window".
#[test]
fn a_session_window_that_a_rename_closes_is_no_longer_offered() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    app.files_tab_in_a_session_window("old.yaml");
    let offered = app.call("session_windows_list", json!({}));
    assert_eq!(offered.as_array().unwrap().len(), 1, "{offered}");
    let told = app.hears_saying("session-windows");

    app.call("host_rename", json!({ "id": "r1.yaml", "name": "old" }));

    told_of_the_session_windows(&told, &[]);
    app.workspace_answers();
}

/// A session window that keeps another tab after such a rename is offered
/// by the name of the session it shows now (#463).
#[test]
fn a_session_window_that_a_rename_leaves_on_another_tab_is_offered_by_its_name() {
    let server = block_on(TestSshServer::start());
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let r2 = format!("address: 127.0.0.1\nport: {}\n", server.port());
    fs::write(root.join("r2.yaml"), r2).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    // Its tab is called "test".
    let session = app.open_session(json!({
        "kind": "host",
        "id": "r2.yaml",
        "credentials": { "username": USERNAME, "password": PASSWORD },
    }));
    session.host_key_question();
    app.files_tab_over_the_sessions_in_a_session_window("old.yaml");
    let offered = app.call("session_windows_list", json!({}));
    assert_eq!(offered[0]["name"], "", "{offered}");
    let told = app.hears_saying("session-windows");

    app.call("host_rename", json!({ "id": "r1.yaml", "name": "old" }));

    told_of_the_session_windows(&told, &["test"]);
    app.workspace_answers();
}

/// A session window that a switch of workspace closes with its Files tabs
/// (#167) is no longer offered either (#463).
#[test]
fn a_session_window_that_a_workspace_switch_closes_is_no_longer_offered() {
    let app = TestApp::start();
    app.files_tab_in_a_session_window("r1.yaml");
    let told = app.hears_saying("session-windows");

    app.call("session_windows_close_files", json!({}));

    told_of_the_session_windows(&told, &[]);
}

/// A tab that closes names its last browser: the host may have been
/// renamed since the page read its id (#463).
#[test]
fn a_tab_closes_its_browser_though_its_host_was_renamed_meanwhile() {
    let server = block_on(TestSshServer::start());
    let remote = TempDir::new().unwrap();
    server.serve_sftp(remote.path());
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    let host = format!("address: 127.0.0.1\nport: {}\n", server.port());
    fs::write(root.join("r1.yaml"), host).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let (on_event, events) = app.channel();
    let id = app.call(
        "files_open",
        json!({
            "host": "r1.yaml",
            "credentials": { "username": USERNAME, "password": PASSWORD },
            "onEvent": on_event,
        }),
    );
    listed(&app, &id, &events);

    app.call("host_rename", json!({ "id": "r1.yaml", "name": "core1" }));
    app.call(
        "files_close_host",
        json!({ "host": "r1.yaml", "browser": id }),
    );

    let list = json!({ "id": id, "folder": "/", "path": "" });
    let gone = app.invoke("files_list", list).unwrap_err();
    assert!(gone.to_string().contains("not connected"), "{gone}");
}

/// The main page asks for its Files tabs to follow a rename (#463): the tab
/// of a deleted host whose id was taken closes, and the others stay.
#[test]
fn the_main_windows_files_tab_of_a_host_that_is_gone_closes_when_its_id_is_taken() {
    let app = TestApp::start();
    let edit = |edit: Value| app.call("layout_edit", json!({ "edit": edit }));
    let open = |host: &str| {
        let opened = edit(json!({ "kind": "openView", "view": "files", "subject": host }));
        opened["created"].to_string()
    };
    let (gone, r2) = (open("old.yaml"), open("r2.yaml"));

    let moves = json!([{ "from": "r1.yaml", "to": "old.yaml" }]);
    let changed = edit(json!({ "kind": "moveFiles", "moves": moves }));

    let kinds = &changed["layout"]["kinds"];
    assert_eq!(kinds.get(&gone), None, "{changed}");
    assert_eq!(kinds[&r2]["subject"], "r2.yaml", "{changed}");
}
