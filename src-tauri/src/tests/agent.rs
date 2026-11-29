//! The credential agent as the app runs it (#95): a program outside every
//! job is answered only for the open workspace, and only once the user has
//! said yes in the main window; every request is listed for the
//! Credentials view.

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::credentials::{AgentEndpoint, AgentStore, CredentialStore};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

fn workspace(temp: &TempDir) -> std::path::PathBuf {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: shell-agent-test\n").unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: lab\n",
    )
    .unwrap();
    root
}

fn save_lab(app: &TestApp) {
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "lab",
                "username": "admin",
                "auth": { "kind": "password", "password": "s3cret" },
            },
        }),
    );
}

/// The questions waiting, once there is one.
fn question(app: &TestApp) -> Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let questions = app.call("credential_agent_questions", json!({}));
        if let Some(first) = questions.as_array().and_then(|all| all.first()) {
            return first.clone();
        }
        assert!(Instant::now() < until, "no question came");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn outside_a_job_the_app_asks_before_it_gives_the_open_workspaces_login() {
    let temp = TempDir::new().unwrap();
    let root = workspace(&temp);
    let app = TestApp::start();
    let endpoint = AgentEndpoint::for_data_folder(app.data_folder());

    // Before any workspace is open, nothing is answered (and nobody asked).
    let agent = AgentStore::connect_with(&endpoint, None)
        .unwrap()
        .expect("the app's agent listens");
    assert!(agent.get("shell-agent-test", "lab").is_err());
    assert_eq!(app.call("credential_agent_questions", json!({})), json!([]));

    app.open_workspace(&root);
    save_lab(&app);
    let asking = {
        let endpoint = endpoint.clone();
        std::thread::spawn(move || {
            let agent = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
            let got = agent
                .get("shell-agent-test", "lab")
                .map(|profile| profile.map(|profile| profile.username.clone()));
            (got, agent.received_approval())
        })
    };
    // The question names this test program, as the system names it.
    let asked = question(&app);
    let this = std::env::current_exe().unwrap();
    let program = asked["program"].as_str().unwrap().to_owned();
    assert_eq!(
        std::path::Path::new(&program).file_name(),
        this.file_name(),
        "{program}"
    );
    assert_eq!(asked["scope"], "shell-agent-test");
    assert_eq!(asked["name"], "lab");
    assert_eq!(
        app.call(
            "credential_agent_answer",
            json!({ "id": asked["id"], "allow": true })
        ),
        json!(true)
    );
    let (got, approval) = asking.join().unwrap();
    assert_eq!(got.unwrap().as_deref(), Some("admin"));
    // The yes handed out an approval: whoever shows it is not asked again.
    let agent = AgentStore::connect_with(&endpoint, None)
        .unwrap()
        .unwrap()
        .with_approval(Some(approval.expect("the yes hands out an approval")));
    assert_eq!(
        agent
            .get("shell-agent-test", "lab")
            .unwrap()
            .map(|p| p.username.clone()),
        Some("admin".into())
    );
    // Another workspace is never answered.
    assert!(agent.get("another-workspace", "lab").is_err());

    let listed = app.call("credential_agent_requests", json!({}));
    let listed = listed.as_array().unwrap();
    assert_eq!(listed[0]["scope"], "another-workspace");
    assert!(listed[0]["refused"].is_string());
    assert!(listed
        .iter()
        .any(|request| request["name"] == "lab" && request["found"] == true));
}

#[test]
fn a_no_in_the_app_refuses_that_program() {
    let temp = TempDir::new().unwrap();
    let root = workspace(&temp);
    let app = TestApp::start();
    app.open_workspace(&root);
    save_lab(&app);
    let endpoint = AgentEndpoint::for_data_folder(app.data_folder());
    let asking = std::thread::spawn(move || {
        let agent = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
        agent.get("shell-agent-test", "lab").map(|p| p.is_some())
    });
    let asked = question(&app);
    app.call(
        "credential_agent_answer",
        json!({ "id": asked["id"], "allow": false }),
    );
    let error = asking.join().unwrap().unwrap_err();
    assert!(error.to_string().ends_with("refused"), "{error}");
}
