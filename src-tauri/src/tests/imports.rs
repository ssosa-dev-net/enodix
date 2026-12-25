//! Imports from other tools' files, through the shell: what a preview showed
//! is kept here until it is imported.

use std::fs;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

/// A tab for each tool stays open beside the others (#646).
#[test]
fn each_tools_import_writes_the_hosts_its_own_preview_showed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    let app = TestApp::start();
    // As the shell names it: Windows may call the folder something shorter.
    let workspace = app.open_workspace(&root)["root"].clone();
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/core/tests/fixtures")
        .canonicalize()
        .unwrap();
    let import = |command: &str, tool: &str| -> Value {
        let mut args = json!({
            "workspace": workspace, "tool": tool, "target": "", "profiles": [],
        });
        if command == "session_import_run" {
            args["replace"] = json!([]);
        }
        app.call(command, args)
    };
    let names = |preview: &Value| -> Vec<String> {
        preview["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|host| host["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let mut shown = Vec::new();
    for (tool, file) in [
        ("mobaxterm", "mobaxterm/sessions.mxtsessions"),
        ("putty", "putty/sessions.reg"),
    ] {
        app.call(
            "session_import_read",
            json!({ "tool": tool, "path": fixtures.join(file) }),
        );
        shown.push(names(&import("session_import_preview", tool)));
    }
    assert!(shown[0].contains(&"two-gateways".to_owned()), "{shown:?}");
    assert!(shown[1].contains(&"core router".to_owned()), "{shown:?}");

    // Back in the first tab.
    assert_eq!(
        names(&import("session_import_preview", "mobaxterm")),
        shown[0]
    );
    let report = &import("session_import_run", "mobaxterm")["result"];
    let created = report["created"].as_array().unwrap();
    assert_eq!(created.len(), 7, "{report}");
    assert!(root.join("Lab/Routers/core1.yaml").exists(), "{report}");
    assert!(!root.join("core router.yaml").exists(), "{report}");

    // A tool whose files were not read has nothing to import.
    let refused = app
        .invoke(
            "session_import_preview",
            json!({ "workspace": workspace, "tool": "securecrt", "target": "", "profiles": [] }),
        )
        .unwrap_err();
    assert_eq!(refused, json!("no session file has been read"));
}
