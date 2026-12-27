//! Configuration checks through the shell (#710): the rules the window lists
//! and saves, what they find in the kept backups, and the CSV file.

use std::fs;

use enodix_core::workspace::HostId;
use serde_json::{json, Value};
use tauri::Manager;
use tempfile::TempDir;

use super::app::TestApp;

#[test]
fn rules_are_saved_checked_and_exported() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    for host in ["r1", "r2", "r3"] {
        let settings = "address: 127.0.0.1\nplatform: ios\n";
        fs::write(root.join(format!("{host}.yaml")), settings).unwrap();
    }
    let app = TestApp::start();
    let shown = app.open_workspace(&root);
    assert_eq!(shown["check_rules"], json!([]));

    keep(&app, "r1.yaml", "hostname r1\nntp server 10.0.0.1\n");
    keep(&app, "r2.yaml", "hostname r2\nntp server 10.0.0.9\n");

    let rule = json!({
        "name": "Clock",
        "why": "",
        "enabled": true,
        "scope": { "kind": "folder", "path": "" },
        "parts": [{
            "platforms": ["ios"], "each": null, "when": [], "unless": [],
            "mustHave": ["ntp server 10.0.0.1"], "mustNotHave": [],
            "nothingElse": ["ntp server *"],
        }],
        "exceptions": [],
    });
    // Tried in the editor: nothing is saved.
    let tried = app.call("checks_run", json!({ "rules": [rule] }));
    assert_eq!(outcomes(&tried), ["passed", "failed", "notChecked"]);
    assert!(!root.join("_checks.yaml").exists());

    let saved = app.call("check_rule_save", json!({ "shown": null, "rule": rule }));
    let listed = &saved["workspace"]["check_rules"];
    assert_eq!(listed, &json!([{ "rule": rule, "problem": null }]));
    let report = app.call("checks_run", json!({ "rules": null }));
    assert_eq!(outcomes(&report), ["passed", "failed", "notChecked"]);
    let findings = &report["rules"][0]["results"][1]["findings"];
    assert_eq!(findings[1]["line"], 2, "{findings}");
    assert_eq!(report["backups"].as_array().unwrap().len(), 2);

    let file = temp.path().join("checks.csv");
    app.call("checks_export", json!({ "path": file }));
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("Clock,r2.yaml,failed,"), "{text}");

    app.call("check_rule_delete", json!({ "shown": rule }));
    let report = app.call("checks_run", json!({ "rules": null }));
    assert_eq!(report["rules"], json!([]));
    // Each example can be saved as it is.
    for example in app.call("checks_examples", json!({})).as_array().unwrap() {
        app.call("check_rule_save", json!({ "shown": null, "rule": example }));
    }
}

fn outcomes(report: &Value) -> Vec<&str> {
    let results = report["rules"][0]["results"].as_array().unwrap();
    results
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect()
}

fn keep(app: &TestApp, host: &str, text: &str) {
    let handle = app.handle();
    let configs = handle.state::<crate::Configs>();
    configs
        .0
        .save("ws-1", &HostId::new(host), text, None)
        .unwrap();
}
