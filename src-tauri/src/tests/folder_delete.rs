//! Deleting a folder through the shell (#516): what the interface is told
//! when there are files in it, and that the app deletes to the recycle bin.

use std::fs;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

#[test]
fn a_folder_with_files_is_only_deleted_once_confirmed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(root.join("Branch")).unwrap();
    fs::create_dir_all(root.join("Empty")).unwrap();
    fs::write(root.join("Branch/r1.yaml"), "<<<<<<< HEAD\n").unwrap();
    fs::write(root.join("Branch/notes.txt"), "").unwrap();
    // A smoke run, which deletes for good.
    let app = TestApp::with_launch(|launch| launch.smoke = true);
    let listed = |opened: Value, name: &str| {
        let folders = opened["tree"]["folders"].as_array().unwrap().clone();
        let found = folders.into_iter().find(|folder| folder["name"] == name);
        found.unwrap()
    };
    let opened = app.open_workspace(&root);
    let [branch, empty] = ["Branch", "Empty"].map(|name| listed(opened.clone(), name));

    let asked = app.call(
        "folder_delete",
        json!({ "shown": branch, "deletion": "ifEmpty" }),
    );
    let seen = &asked["contents"]["seen"];
    assert_eq!(
        asked,
        json!({
            "kind": "needsConfirmation",
            "contents": { "files": 2, "hosts": 0, "unreadHosts": 1, "seen": seen },
            "holds": "2 files, 1 of them a host that could not be read",
        })
    );
    assert!(root.join("Branch/r1.yaml").exists());

    // A file that came after the question is asked about too (#596).
    fs::write(root.join("Branch/pulled.txt"), "").unwrap();
    let confirmed = json!({ "shown": branch, "deletion": { "withContents": asked["contents"] } });
    let asked = app.call("folder_delete", confirmed);
    assert_eq!(asked["kind"], "needsConfirmation");
    assert_eq!(asked["contents"]["files"], 3);
    assert!(root.join("Branch/pulled.txt").exists());

    let deleted = app.call(
        "folder_delete",
        json!({ "shown": branch, "deletion": { "withContents": asked["contents"] } }),
    );
    assert_eq!(deleted["kind"], "deleted");
    assert!(!root.join("Branch").exists());

    let deleted = app.call(
        "folder_delete",
        json!({ "shown": empty, "deletion": "ifEmpty" }),
    );
    assert_eq!(deleted["kind"], "deleted");
    assert!(!root.join("Empty").exists());
}

/// Only what the app is set to is checked: a test leaves nothing in the
/// user's own bin (`crates/core/tests/recycle_bin.rs` tests the bin).
#[test]
fn the_app_deletes_to_the_recycle_bin_but_a_smoke_run_does_not() {
    for (smoke, recycles) in [(false, true), (true, false)] {
        let temp = TempDir::new().unwrap();
        let app = TestApp::with_launch(|launch| launch.smoke = smoke);
        app.open_workspace(temp.path());
        assert_eq!(app.uses_recycle_bin(), recycles);
    }
}
