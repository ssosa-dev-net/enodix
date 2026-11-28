//! The credential agent as the app runs it (#95): a program outside a job
//! is answered for the open workspace only, and every request is listed
//! for the Credentials view.

use std::fs;

use enodix_core::credentials::{AgentEndpoint, AgentStore, CredentialStore};
use serde_json::json;
use tempfile::TempDir;

use super::app::TestApp;

#[test]
fn outside_a_job_the_agent_answers_for_the_open_workspace_only_and_lists_it() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: shell-agent-test\n").unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: lab\n",
    )
    .unwrap();
    let app = TestApp::start();
    let endpoint = AgentEndpoint::for_data_folder(app.data_folder());

    // Before any workspace is open, nothing is answered.
    let agent = AgentStore::connect_with(&endpoint, None)
        .unwrap()
        .expect("the app's agent listens");
    assert!(agent.get("shell-agent-test", "lab").is_err());

    app.open_workspace(&root);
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
    let profile = agent
        .get("shell-agent-test", "lab")
        .unwrap()
        .expect("the open workspace's profile");
    assert_eq!(profile.username, "admin");
    let error = agent.get("another-workspace", "lab").unwrap_err();
    assert!(
        error.to_string().contains("only the workspace open"),
        "{error}"
    );

    let asked = app.call("credential_agent_requests", json!({}));
    let asked = asked.as_array().unwrap();
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert_eq!(asked[0]["scope"], "another-workspace");
    assert!(asked[0]["refused"].is_string());
    assert_eq!(asked[1]["name"], "lab");
    assert!(asked[1]["refused"].is_null());
    assert!(asked[1]["job"].is_null());
    assert_eq!(asked[1]["kind"], "profile");
}
