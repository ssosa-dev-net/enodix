//! Schedules through the shell (#329): planned for review, set only with
//! the digest of the plan shown, listed with when each is next due,
//! removed with their saved job. A test run (`--smoke`) writes the tasks
//! to a folder; a copy that is not installed (these tests' program) cannot
//! set one. Nothing here registers a real task.

use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::app_state::resolved_path;
use serde_json::{json, Value};

use super::app::TestApp;

fn workspace(root: &Path) -> PathBuf {
    let root = root.join("ws");
    fs::create_dir_all(root.join("Site")).unwrap();
    fs::write(
        root.join("Site").join("r1.yaml"),
        "address: 192.0.2.1\nplatform: frr\ncredential_profile: lab\n",
    )
    .unwrap();
    fs::write(root.join("_snippets.yaml"), "Hello: echo hello\n").unwrap();
    fs::write(
        root.join("_jobs.yaml"),
        "Greet:\n  snippet: Hello\n  folder: Site\n",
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

/// The saved job `name` as the window lists it.
fn listed_job(app: &TestApp, name: &str) -> Value {
    let jobs = app.call("workspace_current", json!({}))["saved_jobs"].clone();
    let jobs = jobs.as_array().unwrap();
    jobs.iter().find(|job| job["name"] == name).unwrap().clone()
}

fn greet() -> Value {
    json!({ "kind": "savedJob", "name": "Greet" })
}

fn plan(app: &TestApp) -> Value {
    app.call(
        "schedule_plan",
        json!({
            "work": greet(),
            "limit": { "kind": "all" },
            "production": false,
            "guarded": false,
        }),
    )
}

fn new_schedule(digest: &str) -> Value {
    json!({
        "schedule": {
            "name": "Nightly",
            "work": greet(),
            "limit": { "kind": "all" },
            "when": { "kind": "daily", "at": "02:00" },
            "digest": digest,
        }
    })
}

#[test]
fn a_copy_that_is_not_installed_cannot_set_a_schedule() {
    let app = TestApp::start();
    let folder = tempfile::tempdir().unwrap();
    app.open_workspace(&workspace(folder.path()));
    let view = app.call("schedules_list", json!({}));
    assert!(view["refused"].as_str().unwrap().len() > 10, "{view}");
    assert_eq!(view["schedules"], json!([]));
    let refused = app
        .invoke("schedule_set", new_schedule(&"ab".repeat(32)))
        .unwrap_err();
    assert_eq!(refused, view["refused"]);
}

#[test]
fn a_schedule_is_set_with_the_plan_shown_listed_and_removed_with_its_job() {
    let app = TestApp::with_launch(|launch| launch.smoke = true);
    let folder = tempfile::tempdir().unwrap();
    let root = workspace(folder.path());
    app.open_workspace(&root);
    save_lab(&app);
    let view = app.call("schedules_list", json!({}));
    assert_eq!(view["refused"], Value::Null, "{view}");
    assert_eq!(view["vault"], false);

    let shown = plan(&app);
    let digest = shown["digest"].as_str().unwrap().to_string();
    assert_eq!(
        shown["plan"]["hosts"].as_array().unwrap().len(),
        1,
        "{shown}"
    );

    // A digest that is not the plan's is refused.
    let refused = app
        .invoke("schedule_set", new_schedule(&"ab".repeat(32)))
        .unwrap_err();
    assert!(
        refused.as_str().unwrap().contains("review it again"),
        "{refused}"
    );

    let set = app.call("schedule_set", new_schedule(&digest));
    let id = set["id"].as_str().unwrap().to_string();
    assert_eq!(set["name"], "Nightly");
    assert_eq!(set["whenText"], "every day at 02:00");
    assert!(set["nextDue"]["clock"].as_str().unwrap().ends_with("02:00"));
    // As the shell names it: resolved (a short 8.3 temporary folder, on CI,
    // becomes its long name).
    assert_eq!(set["workspace"], json!(resolved_path(&root)));
    // Written where a test run keeps its tasks, never registered.
    let tasks = app.data_folder().join("smoke-scheduled-tasks");
    assert!(fs::read_dir(&tasks).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(&id)));

    let view = app.call("schedules_list", json!({}));
    assert_eq!(view["schedules"].as_array().unwrap().len(), 1);
    assert_eq!(view["schedules"][0]["id"], id.as_str());

    // Renaming the job takes the schedule along; deleting it removes it.
    let renamed = app.call(
        "saved_job_save",
        json!({
            "shown": listed_job(&app, "Greet"),
            "job": {
                "name": "Hello all",
                "step": { "kind": "snippet", "name": "Hello" },
                "target": { "kind": "folder", "path": "Site" },
            },
        }),
    );
    assert!(
        renamed["result"].as_str().unwrap().contains("Nightly"),
        "{renamed}"
    );
    let view = app.call("schedules_list", json!({}));
    assert_eq!(view["schedules"][0]["work"]["name"], "Hello all");
    let deleted = app.call(
        "saved_job_delete",
        json!({ "shown": listed_job(&app, "Hello all") }),
    );
    assert!(
        deleted["result"].as_str().unwrap().contains("removed"),
        "{deleted}"
    );
    let view = app.call("schedules_list", json!({}));
    assert_eq!(view["schedules"], json!([]));
    assert_eq!(fs::read_dir(&tasks).unwrap().count(), 0);
}

#[test]
fn removing_a_schedule_removes_its_task() {
    let app = TestApp::with_launch(|launch| launch.smoke = true);
    let folder = tempfile::tempdir().unwrap();
    app.open_workspace(&workspace(folder.path()));
    save_lab(&app);
    let digest = plan(&app)["digest"].as_str().unwrap().to_string();
    let id = app.call("schedule_set", new_schedule(&digest))["id"]
        .as_str()
        .unwrap()
        .to_string();
    app.call("schedule_remove", json!({ "id": id }));
    assert_eq!(
        app.call("schedules_list", json!({}))["schedules"],
        json!([])
    );
    let tasks = app.data_folder().join("smoke-scheduled-tasks");
    assert_eq!(fs::read_dir(&tasks).unwrap().count(), 0);
    assert!(app.invoke("schedule_remove", json!({ "id": id })).is_err());
}

#[test]
fn opening_another_copy_of_the_workspace_leaves_its_schedules_where_they_were_set() {
    let app = TestApp::with_launch(|launch| launch.smoke = true);
    let folder = tempfile::tempdir().unwrap();
    let mine = workspace(&folder.path().join("mine"));
    app.open_workspace(&mine);
    save_lab(&app);
    let digest = plan(&app)["digest"].as_str().unwrap().to_string();
    let set = app.call("schedule_set", new_schedule(&digest));
    let id = set["id"].as_str().unwrap().to_string();
    assert_eq!(
        app.call("schedules_list", json!({}))["schedules"][0]["folder"],
        "here"
    );
    let tasks = app.data_folder().join("smoke-scheduled-tasks");
    let written = |tasks: &Path| {
        let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(tasks)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let before = written(&tasks);

    // A colleague's copy, or another clone: the same workspace id.
    let theirs = workspace(&folder.path().join("theirs"));
    fs::copy(mine.join("_workspace.yaml"), theirs.join("_workspace.yaml")).unwrap();
    app.open_workspace(&theirs);
    let view = app.call("schedules_list", json!({}));
    let listed = &view["schedules"][0];
    assert_eq!(listed["id"], id.as_str(), "{view}");
    assert_eq!(listed["folder"], "other");
    assert_eq!(listed["workspace"], json!(resolved_path(&mine)));
    assert_eq!(written(&tasks), before, "nothing registered again");
    // Nothing done in that copy moves or removes it.
    let refused = app
        .invoke("schedule_move_here", json!({ "id": id }))
        .unwrap_err();
    assert!(refused.as_str().unwrap().contains("copy"), "{refused}");
    let deleted = app.call(
        "saved_job_delete",
        json!({ "shown": listed_job(&app, "Greet") }),
    );
    assert_eq!(deleted["result"], Value::Null, "{deleted}");
    let view = app.call("schedules_list", json!({}));
    assert_eq!(
        view["schedules"][0]["workspace"],
        json!(resolved_path(&mine))
    );
    assert_eq!(written(&tasks), before);

    // Its folder is gone (the workspace was moved): the user moves it here,
    // once this copy has the job it runs (deleted here above).
    fs::remove_dir_all(&mine).unwrap();
    let view = app.call("schedules_list", json!({}));
    assert_eq!(view["schedules"][0]["folder"], "left", "{view}");
    let refused = app
        .invoke("schedule_move_here", json!({ "id": id }))
        .unwrap_err();
    let refused = refused.as_str().unwrap();
    assert!(refused.contains("Greet"), "{refused}");
    assert!(refused.contains("set it again"), "{refused}");
    assert_eq!(written(&tasks), before, "nothing registered again");
    app.call(
        "saved_job_save",
        json!({
            "shown": null,
            "job": {
                "name": "Greet",
                "step": { "kind": "snippet", "name": "Hello" },
                "target": { "kind": "folder", "path": "Site" },
            },
        }),
    );
    let moved = app.call("schedule_move_here", json!({ "id": id }));
    assert_eq!(moved["folder"], "here");
    assert_eq!(moved["workspace"], json!(resolved_path(&theirs)));
    assert_ne!(written(&tasks), before, "registered again");
}
