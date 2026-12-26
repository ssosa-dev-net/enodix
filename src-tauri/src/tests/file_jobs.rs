//! The file jobs through the shell's commands (#686): what is asked before a
//! saved one runs on this computer, and "Check the free space of every device
//! first" of the pre-flight. The rules are the core's (`saved_file_jobs.rs`,
//! `job_free_space.rs`).

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use enodix_core::known_hosts::KnownHosts;
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::InvokeResponseBody;
use tempfile::TempDir;

use super::app::{TestApp, SESSION_WAIT};
use super::support::{TestSshServer, PASSWORD, USERNAME};

/// The app on a workspace with the device `r1`, which has 10 bytes free, and
/// a saved job that sends it a file of 2000.
struct Site {
    temp: TempDir,
    server: TestSshServer,
    app: TestApp,
}

fn site() -> Site {
    let server = block_on(TestSshServer::start());
    let temp = TempDir::new().unwrap();
    let remote = temp.path().join("flash");
    fs::create_dir_all(&remote).unwrap();
    server.serve_sftp(&remote);
    server.sftp_quirks().report_space(10, 99_999_999);
    fs::write(temp.path().join("image.bin"), vec![b'x'; 2000]).unwrap();
    let app = TestApp::start();
    KnownHosts::in_data_folder(app.data_folder())
        .remember("127.0.0.1", server.port(), server.host_key())
        .unwrap();
    let site = Site { temp, server, app };
    fs::create_dir_all(site.root()).unwrap();
    fs::write(
        site.root().join("r1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\nplatform: ios\ncredential_profile: lab\n",
            site.server.port()
        ),
    )
    .unwrap();
    // Written as somebody else's workspace would have it.
    fs::write(
        site.root().join("_jobs.yaml"),
        serde_json::to_string(&json!({ "Stage": {
            "send_file": site.image(),
            "folder": "",
        } }))
        .unwrap(),
    )
    .unwrap();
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

impl Site {
    fn root(&self) -> PathBuf {
        self.temp.path().join("site")
    }

    fn image(&self) -> PathBuf {
        self.temp.path().join("image.bin")
    }

    fn question(&self) -> Value {
        self.app
            .call("saved_job_question", json!({ "name": "Stage" }))
    }

    fn approve(&self) {
        let digest = self.question()["digest"].clone();
        let approve = json!({ "name": "Stage", "digest": digest });
        self.app.call("saved_job_approve", approve);
    }

    /// Checks the free space of the job, which is approved.
    fn check(&self) -> (Value, Receiver<InvokeResponseBody>) {
        let planned = self.app.call("saved_job_plan", json!({ "name": "Stage" }));
        let (on_event, events) = self.app.channel();
        let check = self.app.call(
            "job_space_check",
            json!({
                "plan": planned["plan"]["id"],
                "confirmedProduction": [],
                "onEvent": on_event,
            }),
        );
        (check, events)
    }
}

/// Everything the check says, to its end.
fn told(events: &Receiver<InvokeResponseBody>) -> Vec<Value> {
    let mut all = Vec::new();
    loop {
        let body = events.recv_timeout(SESSION_WAIT).expect("an event");
        let InvokeResponseBody::Json(json) = body else {
            panic!("an event as bytes");
        };
        let event: Value = serde_json::from_str(&json).unwrap();
        let ended = event["kind"] == "finished";
        all.push(event);
        if ended {
            return all;
        }
    }
}

#[test]
fn a_saved_job_of_somebody_else_is_asked_about_until_it_is_approved_as_shown() {
    let site = site();
    let question = site.question();
    assert_eq!(question["action"], "send", "{question}");
    assert_eq!(question["local"], json!(site.image()), "{question}");

    let refused = site.app.invoke(
        "saved_job_approve",
        json!({ "name": "Stage", "digest": "another" }),
    );
    assert!(refused.is_err(), "{refused:?}");
    assert!(site.question().is_object());

    // Nor is it planned, whatever the window asks.
    let refused = site
        .app
        .invoke("saved_job_plan", json!({ "name": "Stage" }));
    assert!(refused.is_err(), "{refused:?}");

    site.approve();
    assert_eq!(site.question(), Value::Null);
    let list = site.app.call("approvals_list", json!({}));
    let kept = &list["approvals"][0];
    assert_eq!(kept["kind"], "fileJob", "{list}");

    // Taken back, it is asked about again.
    site.app.call(
        "approval_take_back",
        json!({ "kind": kept["kind"], "id": kept["id"] }),
    );
    assert!(site.question().is_object());
    site.app.workspace_answers();
}

#[test]
fn the_window_is_told_the_room_of_every_device_and_nothing_is_sent() {
    let site = site();
    site.approve();
    let (_, events) = site.check();
    let told = told(&events);
    let last = told
        .iter()
        .rev()
        .find(|event| event["kind"] == "host")
        .expect("the host's answer");
    assert_eq!(last["host"], "r1.yaml", "{told:?}");
    assert_eq!(last["space"]["kind"], "short", "{told:?}");
    let sent = fs::read_dir(site.temp.path().join("flash"))
        .unwrap()
        .count();
    assert_eq!(sent, 0);
}

#[test]
fn a_check_that_is_stopped_ends_and_the_plan_can_be_checked_again() {
    let site = site();
    site.approve();
    let (check, events) = site.check();
    site.app.call("job_space_cancel", json!({ "check": check }));
    told(&events);
    // A check that has ended is nothing to stop.
    site.app.call("job_space_cancel", json!({ "check": check }));
    let (_, again) = site.check();
    told(&again);
    site.app.workspace_answers();
}
