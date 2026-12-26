//! The network tools (#685) through the shell's commands, as the Network
//! tools tab calls them. What they answer is the core's
//! (`crates/core/tests/network_tools.rs`).

use std::fs;

use serde_json::{json, Value};
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{TestApp, SESSION_WAIT};

#[test]
fn a_host_is_traced_from_its_address_and_the_run_tells_its_end() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    fs::write(
        temp.path().join("r2.yaml"),
        "name: r2\naddress: 127.0.0.2\njump_host: r1.yaml\n",
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(temp.path());

    let far = app.call("probe_host", json!({ "host": "r2.yaml" }));
    assert_eq!(far["address"], "127.0.0.2");
    let warning = far["warning"].as_str().unwrap();
    assert!(warning.contains("through the jump host r1"), "{warning}");
    let gone = app.invoke("probe_host", json!({ "host": "r3.yaml" }));
    assert_eq!(
        gone.unwrap_err(),
        json!("r3.yaml is not in the open workspace")
    );

    let near = app.call("probe_host", json!({ "host": "r1.yaml" }));
    assert_eq!(near, json!({ "address": "127.0.0.1", "warning": null }));
    // A traceroute: it needs no leave of the system anywhere.
    let (on_event, events) = app.channel();
    let id = app.call(
        "probe_start",
        json!({
            "request": { "target": near["address"], "family": "any", "kind": "trace" },
            "onEvent": on_event,
        }),
    );
    assert!(id.is_u64(), "{id}");
    let mut heard: Vec<Value> = Vec::new();
    while heard.last().is_none_or(|event| event["kind"] != "finished") {
        let InvokeResponseBody::Json(event) = events.recv_timeout(SESSION_WAIT).unwrap() else {
            panic!("an event as bytes");
        };
        heard.push(serde_json::from_str(&event).unwrap());
    }
    assert_eq!(heard[0]["kind"], "started");
    assert_eq!(heard[0]["address"], "127.0.0.1");
    assert_eq!(heard[1]["answer"]["kind"], "reply", "{heard:?}");
    let end = heard.last().unwrap();
    assert_eq!(end["summary"], "Reached 127.0.0.1 in 1 hop.");
    assert_eq!(end["failed"], false);
    // Over already: nothing to stop.
    app.call("probe_stop", json!({ "id": id }));

    let (on_event, _events) = app.channel();
    let refused = app.invoke(
        "probe_start",
        json!({
            "request": { "target": "", "family": "v4", "kind": "ping", "count": 5 },
            "onEvent": on_event,
        }),
    );
    assert_eq!(
        refused.unwrap_err(),
        json!("Type an address or a name first.")
    );
}

#[test]
fn the_calculators_answer_as_the_tab_reads_them() {
    let app = TestApp::start();
    let subnet = app.call("subnet_describe", json!({ "text": "10.1.2.3/24" }));
    assert_eq!(subnet["cidr"], "10.1.2.0/24");
    assert_eq!(subnet["usable"], "254");
    let split = app.call(
        "subnet_split",
        json!({ "text": "10.1.2.3/24", "prefix": 25 }),
    );
    assert_eq!(split["networks"][1]["cidr"], "10.1.2.128/25");

    let found = app.call("mac_look_up", json!({ "text": "0000.0c12.3456" }));
    assert_eq!(found["addresses"][0]["vendor"], "Cisco Systems, Inc");
    assert_eq!(found["listDate"], app.call("mac_list_date", json!({})));
}
