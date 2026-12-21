//! A host's port forwards opened without a terminal (#126), through the
//! shell's commands as the Port forwards tab calls them.

use std::fs;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{TestApp, SESSION_WAIT};
use super::support::{TestSshServer, PASSWORD, USERNAME};

/// The app on a workspace with the host `r1.yaml` (the server, its SOCKS
/// forward `web` on a free port), a raw one and one with no forwards.
fn app_with(server: &TestSshServer) -> (TestApp, TempDir) {
    let temp = TempDir::new().unwrap();
    let root: PathBuf = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    let address = format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
        server.port()
    );
    let write = |name: &str, text: String| fs::write(root.join(name), text).unwrap();
    write("r1.yaml", format!("{address}forwards:\n  web: D 0\n"));
    write("raw.yaml", format!("{address}protocol: raw\n"));
    write("none.yaml", address.clone());
    let app = TestApp::start();
    let view = app.open_workspace(&root);
    assert!(
        view["problems"].as_array().is_none_or(Vec::is_empty),
        "{view}"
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
    (app, temp)
}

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

/// Opens `r1.yaml`'s forwards, answering its two questions: the id, the
/// events and the port its proxy listens on.
fn open(app: &TestApp) -> (Value, Receiver<InvokeResponseBody>, u16) {
    let (on_event, events) = app.channel();
    let id = app.call(
        "host_forwards_open",
        json!({ "host": "r1.yaml", "onEvent": on_event }),
    );
    let asked = event(&events, "forward");
    let question = &asked["question"];
    assert_eq!(question["spec"], "D 0", "{asked}");
    app.call(
        "host_forwards_decide",
        json!({
            "id": id,
            "question": question["id"],
            "spec": question["spec"],
            "decision": "openThisSession",
        }),
    );
    let key = event(&events, "hostKey");
    app.call(
        "host_forwards_decide_host_key",
        json!({ "id": id, "question": key["question"]["id"], "decision": "trustOnce" }),
    );
    let listed = event(&events, "forwards");
    event(&events, "connected");
    let web = &listed["forwards"][0];
    assert_eq!(web["name"], "web", "{listed}");
    assert_eq!(web["state"], "listening", "{listed}");
    let port = u16::try_from(web["port"].as_u64().unwrap()).unwrap();
    (id, events, port)
}

fn listens(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[test]
fn a_hosts_forwards_open_stop_and_close_with_no_session() {
    let server = block_on(TestSshServer::start());
    let (app, _temp) = app_with(&server);
    let planned = app.call("host_forwards_planned", json!({ "host": "r1.yaml" }));
    assert_eq!(planned[0]["name"], "web", "{planned}");
    assert_eq!(planned[0]["state"], "stopped", "{planned}");

    let (id, events, port) = open(&app);
    assert!(listens(port));
    // It is no session: nothing of it shows among theirs.
    assert_eq!(app.call("forwards_list", json!({})), json!([]));

    let stopped = app.call("host_forwards_stop", json!({ "id": id, "name": "web" }));
    assert_eq!(stopped, json!(true));
    assert!(!listens(port));
    // Started again on another free port, with no question: it was
    // approved in this tab.
    app.call("host_forwards_start", json!({ "id": id, "name": "web" }));
    let port = loop {
        let listed = event(&events, "forwards");
        if listed["forwards"][0]["state"] == "listening" {
            break u16::try_from(listed["forwards"][0]["port"].as_u64().unwrap()).unwrap();
        }
    };
    assert!(listens(port));

    app.call("host_forwards_close", json!({ "id": id }));
    assert!(!listens(port));
    app.workspace_answers();
}

#[test]
fn the_ports_close_when_the_window_starts_afresh() {
    // A page loaded again has no tab for them.
    let server = block_on(TestSshServer::start());
    let (app, _temp) = app_with(&server);
    let (_id, _events, port) = open(&app);
    app.call("layout_reset", json!({}));
    let started = std::time::Instant::now();
    while listens(port) {
        assert!(started.elapsed() < SESSION_WAIT, "it still listens");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_host_with_no_forwards_or_over_raw_tcp_is_refused() {
    let server = block_on(TestSshServer::start());
    let (app, _temp) = app_with(&server);
    assert_eq!(
        app.call("host_forwards_planned", json!({ "host": "none.yaml" })),
        json!([])
    );
    let refused = app
        .invoke("host_forwards_planned", json!({ "host": "raw.yaml" }))
        .unwrap_err();
    assert!(refused.to_string().contains("raw TCP"), "{refused}");
    for (host, reason) in [
        ("none.yaml", "no port forwards"),
        ("raw.yaml", "port forwards go over SSH"),
    ] {
        let (on_event, _events) = app.channel();
        let refused = app
            .invoke(
                "host_forwards_open",
                json!({ "host": host, "onEvent": on_event }),
            )
            .unwrap_err();
        assert!(refused.to_string().contains(reason), "{refused}");
    }
    app.workspace_answers();
}
