//! A host's files (#103), through the shell's commands as the Files tab
//! calls them.

use std::fs;
use std::sync::mpsc::Receiver;

use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{TestApp, SESSION_WAIT};
use super::support::{TestSshServer, PASSWORD, USERNAME};

/// The next event of `kind`, whatever comes before it.
fn event(events: &Receiver<InvokeResponseBody>, kind: &str) -> Value {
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
fn listed(app: &TestApp, id: &Value, events: &Receiver<InvokeResponseBody>) -> Value {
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
