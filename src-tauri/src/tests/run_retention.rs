//! Job runs deleted by age through the shell (#510): the count asked
//! before the preference is saved, the deletion once it is, and again as a
//! workspace opens.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::job::results::{RunStore, RUN_FILE};
use enodix_core::job::{JobStep, JobTarget};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

/// Keeps a run of the snippet `name` in the workspace `ws-1` that ended in
/// 2020; its id.
fn old_run(app: &TestApp, name: &str) -> String {
    let runs = RunStore::new(app.data_folder().join("jobs"));
    let step = JobStep::Snippet {
        name: name.into(),
        answers: Default::default(),
        carry_on: false,
    };
    let target = JobTarget::Folder { path: "".into() };
    let id = runs.keep_not_run("ws-1", &target, &step, "test").unwrap();
    let file = runs.root().join("ws-1").join(&id).join(RUN_FILE);
    let run = runs.run("ws-1", &id).unwrap();
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace(&run.started, "2020-01-02T03:04:05+00:00");
    fs::write(&file, text).unwrap();
    id
}

fn listed(app: &TestApp) -> Vec<String> {
    app.call("job_runs", json!({}))["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["id"].as_str().unwrap().to_string())
        .collect()
}

/// Waits until the runs listed are `expected`: they are deleted on a thread
/// of their own.
fn until_listed(app: &TestApp, expected: &[&String]) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let now = listed(app);
        if now.iter().collect::<Vec<_>>() == expected {
            return;
        }
        assert!(Instant::now() < end, "still listed: {now:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn workspace(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    fs::write(root.join("_snippets.yaml"), "Show: show version\n").unwrap();
    fs::write(
        root.join("_jobs.yaml"),
        "Mine:\n  snippet: Show\n  folder: ''\n",
    )
    .unwrap();
}

#[test]
fn runs_older_than_the_days_kept_go_once_the_preference_is_saved_and_at_each_opening() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    workspace(&root);
    let app = TestApp::start();
    app.open_workspace(&root);
    let of_the_job = old_run(&app, "Show");
    old_run(&app, "Other");

    let count = app.call("job_runs_older_than", json!({ "days": 30 }));
    assert_eq!(count, json!(1));
    assert_eq!(listed(&app).len(), 2, "counting deletes nothing");

    let mut preferences = app.call("preferences_get", json!({}));
    assert_eq!(preferences["runKeepDays"], json!(0));
    preferences["runKeepDays"] = json!(30);
    let saved: Value = app.call("preferences_save", json!({ "preferences": preferences }));
    assert_eq!(saved["runKeepDays"], json!(30));
    until_listed(&app, &[&of_the_job]);

    // Runs that grew old meanwhile go as a workspace opens.
    old_run(&app, "Other");
    app.open_workspace(&root);
    until_listed(&app, &[&of_the_job]);
    app.workspace_answers();
}
