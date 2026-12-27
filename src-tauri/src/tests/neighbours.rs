//! The neighbour list through the shell (#684): a search the user starts,
//! the hosts the user adds, and a refresh that is off until it is turned
//! on and never changes the workspace.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::known_hosts::KnownHosts;
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::TestApp;
use super::support::{TestSshServer, PASSWORD, USERNAME};

const CDP: &str = "\
-------------------------
Device ID: leaf1.lab.example
Entry address(es): 
  IP address: 10.0.0.11
Platform: cisco CSR1000V,  Capabilities: Router Switch IGMP 
Interface: GigabitEthernet2,  Port ID (outgoing port): Ethernet3
Holdtime : 138 sec

Version :
Cisco IOS Software, Version 17.3.8

advertisement version: 2

Total cdp entries displayed : 1
";

/// The files of the workspace with what is in them.
fn files(root: &Path) -> BTreeMap<String, String> {
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&path).unwrap())
        })
        .collect()
}

fn runs(app: &TestApp) -> Vec<Value> {
    let listed = app.call("job_runs", json!({}));
    listed["runs"].as_array().unwrap().clone()
}

/// Waits until `count` runs are kept, all ended.
fn until_ended(app: &TestApp, count: usize) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let runs = runs(app);
        if runs.len() == count && runs.iter().all(|run| !run["ended"].is_null()) {
            return runs;
        }
        assert!(Instant::now() < end, "{runs:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn list(app: &TestApp) -> Value {
    app.call("neighbours_list", json!({}))
}

#[test]
fn neighbours_are_searched_added_and_refreshed_only_as_the_user_says() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    fs::create_dir_all(&root).unwrap();
    let device = block_on(TestSshServer::start_device("core1"));
    device.set_answer("show lldp", "% LLDP is not enabled\n");
    device.set_answer("show cdp", CDP);
    fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    fs::write(
        root.join("core1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\nplatform: ios\ncredential_profile: lab\n",
            device.port()
        ),
    )
    .unwrap();
    let app = TestApp::start();
    KnownHosts::in_data_folder(app.data_folder())
        .remember("127.0.0.1", device.port(), device.host_key())
        .unwrap();
    app.open_workspace(&root);
    app.call(
        "profile_save",
        json!({ "previous": null, "draft": {
            "name": "lab",
            "username": USERNAME,
            "auth": { "kind": "password", "password": PASSWORD },
        } }),
    );
    let before = files(&root);

    // Nothing is asked by itself: the preference is off.
    assert_eq!(list(&app)["hosts"], json!([]));
    let mut preferences = app.call("preferences_get", json!({}));
    assert_eq!(preferences["neighbourRefreshHours"], json!(0));
    assert_eq!(app.refresh_neighbours(), Ok(false));

    let plan = app.call(
        "job_plan",
        json!({
            "target": { "kind": "folder", "path": "" },
            "step": { "kind": "neighbours" },
        }),
    );
    app.call(
        "job_start",
        json!({ "plan": plan["id"], "confirmedProduction": [], "label": "all" }),
    );
    let run = &until_ended(&app, 1)[0];
    assert_eq!(run["hosts"][0]["state"]["kind"], "done", "{run}");
    assert_eq!(run["hosts"][0]["neighbours"]["count"], 1, "{run}");
    assert_eq!(files(&root), before, "a search changes no file");
    let listed = list(&app);
    assert_eq!(listed["links"][0]["localPort"], "GigabitEthernet2");
    assert_eq!(listed["devices"][0]["standing"]["kind"], "missing");

    // Added only as the plan showed it.
    let devices = json!([{ "name": "leaf1", "address": "10.0.0.11", "platform": "ios" }]);
    let wanted = |shown: &Value| json!({ "folder": "", "devices": devices, "shown": shown });
    let plan = app.call("neighbours_add_plan", wanted(&Value::Null));
    assert_eq!(files(&root), before, "a plan changes no file");
    let refused = app.invoke("neighbours_add", wanted(&json!("another")));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(files(&root), before);
    let added = app.call("neighbours_add", wanted(&plan["digest"]));
    assert_eq!(added["result"]["hosts"][0]["id"], "leaf1.yaml", "{added}");
    let after = files(&root);
    assert_eq!(after.len(), before.len() + 1);
    assert!(before.iter().all(|(file, text)| after[file] == *text));
    assert_eq!(list(&app)["devices"][0]["standing"]["kind"], "known");

    // Turned on, it asks those searched before again once they are due, and
    // nothing else changes.
    preferences["neighbourRefreshHours"] = json!(1);
    app.call("preferences_save", json!({ "preferences": preferences }));
    assert_eq!(app.refresh_neighbours(), Ok(false), "asked just now");
    let kept = app.data_folder().join("neighbours");
    make_old(&kept);
    device.set_answer("show cdp", "Total cdp entries displayed : 0\n");
    let forgotten = app.hears_saying("job-forgotten");
    assert_eq!(app.refresh_neighbours(), Ok(true));
    let ended = until_ended(&app, 2);
    assert!(ended.iter().any(|run| run["schedule"].is_string()));
    // No tab closes on it, so its record goes by itself: only the search
    // started by hand is left, and every window is told.
    let id = forgotten.recv_timeout(Duration::from_secs(30)).unwrap();
    let live = app.call("jobs_live", json!({}));
    let live = live.as_array().unwrap();
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0]["label"], "all");
    assert_ne!(id, live[0]["id"].to_string());
    assert_eq!(list(&app)["links"], json!([]));
    assert_eq!(files(&root), after, "a refresh changes no file");

    // What is kept follows a host that is renamed.
    app.call("host_rename", json!({ "id": "core1.yaml", "name": "core" }));
    assert_eq!(list(&app)["hosts"][0]["id"], "core.yaml");
    app.call("neighbours_clear", json!({}));
    assert_eq!(list(&app)["hosts"], json!([]));
    app.workspace_answers();
}

/// Makes every search kept below `folder` one of years ago.
fn make_old(folder: &Path) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            make_old(&path);
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        // The lock beside it is empty.
        if text.is_empty() {
            continue;
        }
        let mut old = String::new();
        let mut parts = text.split("\"at\"");
        old.push_str(parts.next().unwrap());
        for part in parts {
            let (before, year) = part.split_once('"').unwrap();
            old.push_str(&format!("\"at\"{before}\"2020{}", &year[4..]));
        }
        assert_ne!(old, text, "{text}");
        fs::write(&path, old).unwrap();
    }
}
