//! Deleting a folder through the shell (#516): what the interface is told
//! when there are files in it, and that the app deletes to the recycle bin.

use std::fs;

use serde_json::json;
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
    app.open_workspace(&root);

    let asked = app.call(
        "folder_delete",
        json!({ "path": "Branch", "deletion": "ifEmpty" }),
    );
    assert_eq!(
        asked,
        json!({
            "kind": "needsConfirmation",
            "files": 2,
            "holds": "2 files, 1 of them a host that could not be read",
        })
    );
    assert!(root.join("Branch/r1.yaml").exists());

    let deleted = app.call(
        "folder_delete",
        json!({ "path": "Branch", "deletion": "withContents" }),
    );
    assert_eq!(deleted["kind"], "deleted");
    assert!(!root.join("Branch").exists());

    let deleted = app.call(
        "folder_delete",
        json!({ "path": "Empty", "deletion": "ifEmpty" }),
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
