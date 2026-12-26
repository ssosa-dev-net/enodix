//! The approvals kept on this computer through the shell (#211): listed
//! with the open workspace's name, taken back one by one or all, as the
//! interface calls them.

use std::fs;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

/// Another copy of the app hangs while it saves an approval: an approval
/// given here, which holds the workspace, fails soon and says why, and the
/// workspace answers after it.
#[test]
fn a_hung_save_in_another_copy_holds_the_workspace_up_only_shortly() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_platforms.yaml"), "mine:\n  prompt: 'x>'\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let workspace = enodix_core::workspace::Workspace::open(&root).unwrap();
    let digest = workspace.platform("mine").unwrap().digest();
    let approve = json!({ "name": "mine", "digest": digest });

    let hung = fs::File::create(app.data_folder().join("approvals.json.lock")).unwrap();
    hung.lock().unwrap();
    let started = Instant::now();
    let error = app.invoke("platform_approve", approve.clone()).unwrap_err();
    app.workspace_answers();
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(10), "waited {waited:?}");
    assert!(
        error.as_str().unwrap().contains("could not get the lock"),
        "{error}"
    );

    hung.unlock().unwrap();
    app.call("platform_approve", approve);
    assert_eq!(listed(&app).0, ["platform"]);
}

/// The kinds listed, and the answer.
fn listed(app: &TestApp) -> (Vec<String>, Value) {
    let list = app.call("approvals_list", json!({}));
    let kinds = list["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|approval| approval["kind"].as_str().unwrap().to_string())
        .collect();
    (kinds, list)
}

#[test]
fn an_approval_is_listed_with_its_workspaces_name_and_taken_back() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 127.0.0.1\nbackup_keep_versions: 1\nlog_keep_days: 7\n",
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    assert_eq!(listed(&app).0, Vec::<String>::new());

    for (kind, value) in [("backupVersions", 1), ("logDays", 7)] {
        app.call(
            "retention_approve",
            json!({ "host": "r1.yaml", "kind": kind, "value": value }),
        );
    }
    let agent = app.data_folder().join("agent_forwarding.json");
    fs::write(
        &agent,
        json!({ "always": [{
            "workspace": "w", "folder": "/x", "host": "r1.yaml", "address": "127.0.0.1", "port": 22,
        }] })
        .to_string(),
    )
    .unwrap();

    let (kinds, list) = listed(&app);
    assert_eq!(
        kinds,
        ["agentForwarding", "retention", "retention"],
        "{list}"
    );
    let first = &list["approvals"][1];
    let workspace = first["covers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|covered| covered["label"] == "Workspace")
        .unwrap();
    assert!(
        workspace["value"].as_str().unwrap().starts_with("campus ("),
        "{workspace}"
    );
    assert!(first["given"].is_string(), "{first}");
    assert!(list["approvals"][0]["given"].is_null(), "{list}");

    // One: the setting asks again, the other does not.
    let one = json!({ "kind": first["kind"], "id": first["id"] });
    app.call("approval_take_back", one.clone());
    let asks = app.call("retention_asks", json!({ "host": "r1.yaml" }));
    assert_eq!(asks.as_array().unwrap().len(), 1, "{asks}");
    let gone = app.invoke("approval_take_back", one).unwrap_err();
    assert_eq!(gone["gone"], true, "{gone}");

    // All of them, but the file that cannot be read, which is named.
    fs::write(&agent, "not json").unwrap();
    let list = listed(&app).1;
    assert_eq!(list["unreadable"][0]["file"], agent.display().to_string());
    let taken = app.call("approvals_take_back_all", json!({}));
    assert_eq!(taken["taken"], 1, "{taken}");
    assert_eq!(taken["failed"][0]["file"], agent.display().to_string());
    assert_eq!(fs::read_to_string(&agent).unwrap(), "not json");
    assert_eq!(listed(&app).0, Vec::<String>::new());
    app.workspace_answers();
}

/// The platform editor's save (#212) approves a new definition in the
/// shell's own approvals, and says so to the interface.
#[test]
fn a_new_definition_saved_in_the_editor_is_listed_as_approved() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let definition = json!({ "name": "mine", "otherNames": [], "prompt": "[>#]" });
    let saved = app.call(
        "platform_save",
        json!({ "opened": null, "shown": null, "definition": definition }),
    );
    assert_eq!(saved["result"], json!({ "approval": "approved" }));
    let (kinds, list) = listed(&app);
    assert_eq!(kinds, ["platform"], "{list}");

    // The form opened on it as the interface lists it: approved again.
    let mine = |saved: &Value| {
        let listed = saved["workspace"]["platforms"].as_array().unwrap();
        let mine = listed.iter().find(|p| p["definition"]["name"] == "mine");
        mine.unwrap()["definition"].clone()
    };
    let opened = mine(&saved);
    let mut edited = opened.clone();
    edited["showConfig"] = json!("show version");
    let saved = app.call(
        "platform_save",
        json!({ "opened": opened, "shown": opened, "definition": edited }),
    );
    assert_eq!(saved["result"], json!({ "approval": "approved" }));

    // Someone else's, edited here: saved, and not approved.
    let opened = mine(&saved);
    // Put in place whole: the app, still reading the save before, could
    // find the file empty in the middle of a write.
    fs::write(temp.path().join("theirs.yaml"), "mine:\n  prompt: x\n").unwrap();
    fs::rename(
        temp.path().join("theirs.yaml"),
        root.join("_platforms.yaml"),
    )
    .unwrap();
    edited["showConfig"] = json!("show clock");
    // It changed under the form, which is told what it is now (#521).
    let refused = app
        .invoke(
            "platform_save",
            json!({ "opened": opened, "shown": opened, "definition": edited }),
        )
        .expect_err("someone else's is not written over");
    let theirs = &refused["changedOnDisk"]["now"];
    assert_eq!(theirs["prompt"], "x", "{refused}");
    let saved = app.call(
        "platform_save",
        json!({ "opened": opened, "shown": theirs, "definition": edited }),
    );
    assert_eq!(saved["result"]["approval"], "notApproved", "{saved}");
    // The new one and the edit to it.
    assert_eq!(listed(&app).0, ["platform", "platform"]);
}

/// Another copy of the app hangs while it saves an approval: the platform
/// editor's save, which holds the workspace, stands, and says soon that the
/// approval could not be kept.
#[test]
fn an_editor_save_ends_soon_when_another_copy_hangs() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let hung = fs::File::create(app.data_folder().join("approvals.json.lock")).unwrap();
    hung.lock().unwrap();

    let started = Instant::now();
    let definition = json!({ "name": "mine", "otherNames": [], "prompt": "[>#]" });
    let saved = app.call(
        "platform_save",
        json!({ "opened": null, "shown": null, "definition": definition }),
    );
    app.workspace_answers();
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(10), "waited {waited:?}");
    assert_eq!(saved["result"]["approval"], "notApproved", "{saved}");
    let reason = saved["result"]["reason"].as_str().unwrap();
    assert!(reason.contains("could not get the lock"), "{reason}");
    let text = fs::read_to_string(root.join("_platforms.yaml")).unwrap();
    assert!(text.contains("mine"), "{text}");
    hung.unlock().unwrap();
}

/// A backup folder inside another git repository is shown with that
/// repository, and allowed only as it was shown.
#[test]
fn a_git_folder_inside_another_repository_is_asked_about_and_allowed() {
    let git = |folder: &std::path::Path| {
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(folder)
            .status()
    };
    let temp = TempDir::new().unwrap();
    let repo = temp.path().join("work");
    let folder = repo.join("configs");
    fs::create_dir_all(&folder).unwrap();
    if git(&repo).is_err() {
        eprintln!("skipped: git is not on the PATH");
        return;
    }
    let app = TestApp::start();
    let ask = |folder: &std::path::Path| app.call("config_git_outer", json!({ "folder": folder }));
    assert!(ask(&repo).is_null());
    let shown = ask(&folder);
    assert_eq!(shown["approved"], false, "{shown}");

    let mut yes = json!({ "folder": shown["folder"], "repository": "/another" });
    app.invoke("config_git_outer_approve", yes.clone())
        .unwrap_err();
    yes["repository"] = shown["repository"].clone();
    app.call("config_git_outer_approve", yes);
    assert_eq!(ask(&folder)["approved"], true);
    assert_eq!(listed(&app).0, ["gitFolder"]);
}
