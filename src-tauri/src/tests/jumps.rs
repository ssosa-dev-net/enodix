//! The shared connections to jump hosts (#125) through the shell's commands:
//! what the windows are told, "Close shared connections", the preference,
//! another workspace, and "Log in now" of a job's pre-flight.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use enodix_core::known_hosts::KnownHosts;
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{TestApp, TestSession, SESSION_WAIT};
use super::support::{TestSshServer, PASSWORD, USERNAME};

/// The app on a workspace with `r1` behind `bastion`, which has no stored
/// login, their host keys trusted.
pub(super) struct Site {
    temp: TempDir,
    bastion: TestSshServer,
    _device: TestSshServer,
    pub(super) app: TestApp,
}

pub(super) fn site() -> Site {
    let bastion = block_on(TestSshServer::start());
    let device = block_on(TestSshServer::start_device("r1"));
    let temp = TempDir::new().unwrap();
    let app = TestApp::start();
    let known_hosts = KnownHosts::in_data_folder(app.data_folder());
    for server in [&bastion, &device] {
        known_hosts
            .remember("127.0.0.1", server.port(), server.host_key())
            .unwrap();
    }
    write(
        &temp.path().join("site"),
        &[
            (
                "bastion.yaml",
                format!("address: 127.0.0.1\nport: {}\n", bastion.port()),
            ),
            (
                "Site/r1.yaml",
                format!(
                    "address: 127.0.0.1\nport: {}\nplatform: ios\ncredential_profile: lab\njump_host: bastion.yaml\n",
                    device.port()
                ),
            ),
            ("_snippets.yaml", "Size: size\n".into()),
            (
                "_jobs.yaml",
                "Measure:\n  snippet: Size\n  folder: Site\n".into(),
            ),
        ],
    );
    let site = Site {
        temp,
        bastion,
        _device: device,
        app,
    };
    site.app.open_workspace(&site.root());
    site.app.call(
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
    site
}

fn write(root: &Path, files: &[(&str, String)]) {
    for (path, text) in files {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    }
}

impl Site {
    fn root(&self) -> PathBuf {
        self.temp.path().join("site")
    }

    fn open(&self) -> TestSession<'_> {
        self.app
            .open_session(json!({ "kind": "host", "id": "Site/r1.yaml" }))
    }

    /// A terminal on `r1` that logged in to the bastion.
    pub(super) fn logged_in(&self) -> TestSession<'_> {
        let session = self.open();
        let prompt = session.prompt();
        self.app.call(
            "session_answer",
            json!({
                "id": session.id,
                "question": prompt["id"],
                "answers": [USERNAME, PASSWORD],
            }),
        );
        session.connected();
        session
    }

    pub(super) fn shared(&self) -> Value {
        self.app.call("shared_jumps_list", json!({}))
    }

    fn plan(&self) -> Value {
        self.app.call(
            "job_plan",
            json!({
                "target": { "kind": "folder", "path": "Site" },
                "step": { "kind": "snippet", "name": "Size", "answers": {} },
            }),
        )
    }
}

pub(super) fn eventually(what: &str, check: impl Fn() -> bool) {
    let until = Instant::now() + SESSION_WAIT;
    while !check() {
        assert!(Instant::now() < until, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The next event, but for what the login says it waits for: one given up a
/// moment ago can still have its turn at the jump host, or at the same
/// password (#255).
fn next(events: &Receiver<InvokeResponseBody>) -> Value {
    loop {
        let body = events.recv_timeout(SESSION_WAIT).expect("an event");
        let InvokeResponseBody::Json(json) = body else {
            panic!("an event as bytes");
        };
        let event: Value = serde_json::from_str(&json).unwrap();
        let text = event["text"].as_str().unwrap_or_default();
        let waits = event["kind"] == "waiting"
            || text.starts_with("waiting for the login to the jump host");
        if !waits {
            return event;
        }
    }
}

#[test]
fn a_second_session_goes_over_the_first_ones_login_until_they_are_closed() {
    let site = site();
    let told = site.app.hears_saying("session-shared-jumps");
    let changed = site.app.hears("shared-jumps-changed");
    let first = site.logged_in();
    let second = site.open();
    second.connected();
    assert_eq!(site.bastion.logins(), 1);
    changed.recv_timeout(SESSION_WAIT).expect("they changed");
    for session in [&first, &second] {
        let said: Value = serde_json::from_str(&told.recv_timeout(SESSION_WAIT).unwrap()).unwrap();
        assert_eq!(said["id"], session.id, "{said}");
        assert_eq!(said["jumps"][0]["jumpHost"], "bastion.yaml", "{said}");
        assert_eq!(said["jumps"][0]["user"], USERNAME, "{said}");
    }
    let shared = site.shared();
    assert_eq!(shared.as_array().unwrap().len(), 1, "{shared}");
    assert_eq!(shared[0]["jumpHost"], "bastion.yaml");
    assert_eq!(shared[0]["sessions"], 2);
    let in_use = json!({ "connections": 1, "sessions": 2, "jobs": 0 });
    assert_eq!(site.app.call("shared_jumps_in_use", json!({})), in_use);

    assert_eq!(site.app.call("shared_jumps_close", json!({})), in_use);
    for session in [&first, &second] {
        let closed = session.closed();
        let reason = closed["reason"].as_str().unwrap();
        assert!(reason.contains("bastion.yaml"), "{closed}");
        // Closed on purpose: nothing brings it back by itself.
        assert_eq!(closed["retry"], Value::Null);
    }
    eventually("none is left", || site.shared() == json!([]));
    assert_eq!(site.bastion.logins(), 1);
}

#[test]
fn the_preference_says_whether_they_are_shared() {
    let site = site();
    let mut preferences = site.app.call("preferences_get", json!({}));
    assert_eq!(preferences["shareJumpHosts"], true);
    assert_eq!(preferences["jumpHostGraceMinutes"], 5);
    preferences["shareJumpHosts"] = json!(false);
    site.app
        .call("preferences_save", json!({ "preferences": preferences }));
    let _first = site.logged_in();
    let _second = site.logged_in();
    assert_eq!(site.bastion.logins(), 2);
    assert_eq!(site.shared(), json!([]));
}

#[test]
fn another_workspace_takes_nothing_over() {
    let site = site();
    let first = site.logged_in();
    assert_eq!(site.shared()[0]["closing"], false);
    // Opened again, it is the same one.
    site.app.open_workspace(&site.root());
    assert_eq!(site.shared()[0]["closing"], false);
    let other = site.temp.path().join("other");
    write(&other, &[("_workspace.yaml", "id: other\n".into())]);
    site.app.open_workspace(&other);
    assert_eq!(site.shared()[0]["closing"], true);
    first.close();
    eventually("it closes", || site.shared() == json!([]));
}

#[test]
fn logging_in_from_the_pre_flight_makes_the_host_runnable() {
    let site = site();
    let before = site.plan();
    assert_eq!(before["hosts"], json!([]));
    assert_eq!(before["routes"][0]["jumpHosts"], json!(["bastion.yaml"]));
    assert_eq!(before["routes"][0]["canLogIn"], true);
    assert_eq!(before["routes"][0]["open"], Value::Null);
    let log_in = |events: Value| {
        site.app.call(
            "job_jumps_log_in",
            json!({ "plan": before["id"], "route": 0, "onEvent": events }),
        )
    };

    // Given up at its question.
    let (on_event, events) = site.app.channel();
    let login = log_in(on_event);
    assert_eq!(next(&events)["kind"], "prompt");
    site.app.call("job_jumps_cancel", json!({ "login": login }));
    let ended = next(&events);
    assert_eq!(
        (&ended["kind"], &ended["cancelled"]),
        (&json!("failed"), &json!(true))
    );

    let (on_event, events) = site.app.channel();
    let login = log_in(on_event);
    let asked = next(&events);
    assert_eq!(asked["prompt"]["name"], "Jump host bastion.yaml", "{asked}");
    site.app.call(
        "job_jumps_answer",
        json!({
            "login": login,
            "question": asked["prompt"]["id"],
            "answers": [USERNAME, PASSWORD],
        }),
    );
    assert_eq!(next(&events)["kind"], "loggedIn");
    let after = site.plan();
    assert_eq!(after["hosts"].as_array().unwrap().len(), 1, "{after}");
    let open = &after["routes"][0]["open"];
    assert_eq!(open["user"], USERNAME, "{after}");
    assert_eq!(site.bastion.logins(), 1);

    // A schedule's run is another process's: it goes over none of these.
    let scheduled = site.app.call(
        "schedule_plan",
        json!({
            "work": { "kind": "savedJob", "name": "Measure" },
            "limit": { "kind": "all" },
            "production": false,
            "guarded": false,
        }),
    );
    assert_eq!(scheduled["plan"]["hosts"], json!([]), "{scheduled}");
    site.app.workspace_answers();
}
