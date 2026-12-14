//! A workspace's retention settings through the shell (#357): the host's
//! settings panel asks about each value not approved on this computer,
//! and approving one stops the question, as the interface calls them.

use std::fs;

use serde_json::json;
use tempfile::TempDir;

use super::app::TestApp;

#[test]
fn a_retention_not_approved_is_asked_about_until_it_is() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 127.0.0.1\nbackup_keep_versions: 1\nlog_keep_days: 7\n",
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);

    let asks = app.call("retention_asks", json!({ "host": "r1.yaml" }));
    let settings: Vec<_> = asks
        .as_array()
        .unwrap()
        .iter()
        .map(|ask| ask["setting"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        settings,
        ["backup_keep_versions", "log_keep_days"],
        "{asks}"
    );
    assert_eq!(asks[0]["kind"], "backupVersions");
    assert_eq!(asks[0]["wouldDelete"], 0);
    assert!(asks[0]["question"]
        .as_str()
        .unwrap()
        .contains("keep only 1 version"));

    app.call(
        "retention_approve",
        json!({ "host": "r1.yaml", "kind": "backupVersions", "value": 1 }),
    );
    let asks = app.call("retention_asks", json!({ "host": "r1.yaml" }));
    assert_eq!(asks.as_array().unwrap().len(), 1, "{asks}");
    assert_eq!(asks[0]["kind"], "logDays");
    // Kept in the approvals file of the data folder.
    let kept = fs::read_to_string(app.data_folder().join("approvals.json")).unwrap();
    assert!(kept.contains("backupVersions"), "{kept}");
    app.workspace_answers();
}
