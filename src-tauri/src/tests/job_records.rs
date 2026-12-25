//! What is sent to devices, in the record of the session logs (#495),
//! through the shell: the app hands each part of it the same record, and
//! keeps it at the log folder of now.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::logging::RECORD_FOLDER;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;
use super::syslog::{kinds, SyslogServer};

/// A workspace with a host that nobody answers at, an app that has a login
/// for it, and what the preferences then are.
pub(super) fn started(root: &Path) -> (TestApp, Value) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    fs::write(root.join("_snippets.yaml"), "Show: show version\n").unwrap();
    fs::write(root.join("_platforms.yaml"), "mine:\n  prompt: 'x>'\n").unwrap();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let host =
        format!("address: 127.0.0.1\nport: {port}\nplatform: frr\ncredential_profile: lab\n");
    fs::write(root.join("r1.yaml"), host).unwrap();
    let app = TestApp::start();
    app.open_workspace(root);
    app.call(
        "profile_save",
        json!({ "previous": null, "draft": {
            "name": "lab",
            "username": "admin",
            "auth": { "kind": "password", "password": "s3cret" },
        } }),
    );
    let preferences = app.call("preferences_get", json!({}));
    (app, preferences)
}

/// Runs the snippet on every host; the run's id.
pub(super) fn run(app: &TestApp) -> String {
    let plan = app.call(
        "job_plan",
        json!({
            "target": { "kind": "folder", "path": "" },
            "step": { "kind": "snippet", "name": "Show", "answers": {}, "carryOn": false },
        }),
    );
    let started = app.call(
        "job_start",
        json!({ "plan": plan["id"], "confirmedProduction": [], "label": "all" }),
    );
    started["run"].as_str().unwrap().to_owned()
}

/// What the record of `logs` says, once it has a line that `is_there`.
pub(super) fn lines_with(logs: &Path, is_there: impl Fn(&Value) -> bool) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let days = fs::read_dir(logs.join(RECORD_FOLDER));
        let days = days.into_iter().flatten().flatten().map(|day| day.path());
        let records = days.filter(|day| day.extension().is_some_and(|end| end == "jsonl"));
        let text: String = records.flat_map(fs::read_to_string).collect();
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if lines.iter().any(&is_there) {
            return lines;
        }
        assert!(Instant::now() < end, "{lines:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_job_is_recorded_sent_to_the_syslog_server_and_checked_with_the_logs() {
    let temp = TempDir::new().unwrap();
    let (app, mut preferences) = started(&temp.path().join("workspace"));
    let server = SyslogServer::start();
    preferences["logSyslog"] = json!(server.address());
    app.call("preferences_save", json!({ "preferences": preferences }));

    let id = run(&app);
    let lines = server.until_a_job_ended(&["s3cret"]);
    let expected = ["begin", "jobStarted", "jobHost", "jobEnded"];
    assert_eq!(kinds(&lines), expected);

    let check = app.call("logs_check", json!({}));
    assert_eq!(check["passed"], true, "{check}");
    assert_eq!(check["runs"]["unchanged"], 1, "{check}");
    let kept = app.data_folder().join("jobs").join("ws-1").join(&id);
    let output = kept.join("output").join("r1.txt");
    let was = fs::read(&output).unwrap();
    fs::write(&output, "never said\n").unwrap();
    let check = app.call("logs_check", json!({}));
    assert_eq!(check["passed"], false, "{check}");
    let named = format!("jobs/ws-1/{id}/output/r1.txt");
    assert_eq!(check["findings"][0]["file"], json!(named));
    fs::write(&output, was).unwrap();

    app.call("job_run_delete", json!({ "run": id }));
    assert!(!kept.exists());
    let check = app.call("logs_check", json!({}));
    assert_eq!(check["passed"], true, "{check}");
    assert_eq!(check["runs"]["deleted"][0]["why"], "user");
    app.workspace_answers();
}

/// The shell hands the config history the record too (#617): the check looks at
/// its versions, and one that moves with its host is told.
#[test]
fn a_hosts_config_history_is_recorded_and_checked_with_the_logs() {
    let temp = TempDir::new().unwrap();
    let (app, _) = started(&temp.path().join("workspace"));
    let folder = app.data_folder().join("configs").join("ws-1").join("r1");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("2026-12-22_10-00-00Z.txt"), "hostname r1\n").unwrap();

    app.call("host_rename", json!({ "id": "r1.yaml", "name": "core" }));

    let moved = |line: &Value| line["kind"] == "versionsMoved";
    let lines = lines_with(&app.data_folder().join("logs"), moved);
    let line = lines.iter().find(|line| moved(line)).unwrap();
    assert_eq!(line["host"], "r1", "{line}");
    assert_eq!(line["to"], "core", "{line}");
    assert_eq!(line["versions"], json!(["2026-12-22_10-00-00Z"]));
    let check = app.call("logs_check", json!({}));
    assert_eq!(check["passed"], true, "{check}");
    assert_eq!(check["configs"]["notRecorded"], 1, "{check}");
}

/// Where logs go is where this goes: the folder chosen in Preferences, the
/// one the open workspace suggests once that is approved, the app's own.
#[test]
fn it_is_recorded_in_the_log_folder_of_now() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    let (chosen, suggested) = (temp.path().join("chosen"), temp.path().join("suggested"));
    fs::create_dir(&chosen).unwrap();
    fs::create_dir(&suggested).unwrap();
    let (app, mut preferences) = started(&root);
    let own = app.data_folder().join("logs");
    let ended = |line: &Value| line["kind"] == "jobEnded";
    run(&app);
    lines_with(&own, ended);

    preferences["logFolder"] = json!(chosen);
    app.call("preferences_save", json!({ "preferences": preferences }));
    run(&app);
    lines_with(&chosen, ended);

    // The workspace is told of by what it says now, not as it was opened.
    preferences["logFolder"] = json!("");
    app.call("preferences_save", json!({ "preferences": preferences }));
    let text = format!("id: ws-1\nlog_folder: {}\n", json!(suggested));
    fs::write(root.join("_workspace.yaml"), text).unwrap();
    app.open_workspace(&root);
    app.call("log_folder_approve", json!({ "path": suggested }));
    run(&app);
    lines_with(&suggested, ended);
    // An approval is recorded too, where logs go once it holds.
    let approval =
        |given: bool| move |line: &Value| line["approval"] == "logFolder" && line["given"] == given;
    lines_with(&suggested, approval(true));
    app.call("approvals_take_back_all", json!({}));
    let lines = lines_with(&own, approval(false));
    let runs = lines.iter().filter(|line| line["kind"] == "jobStarted");
    assert_eq!(runs.count(), 1);
}
