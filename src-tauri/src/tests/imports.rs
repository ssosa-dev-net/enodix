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

/// From a file whose disk is slow (#494): the window goes on meanwhile, and
/// what is imported is what was chosen last.
#[cfg(unix)]
mod slow {
    use std::fs;
    use std::io::Write;
    use std::path::Path;
    use std::time::Duration;

    use serde_json::{json, Value};

    use super::super::app::answer_of;
    use super::super::in_order::{file_that_does_not_answer, is_used, once_read, opened};

    /// What the dialog asks for once the file is mapped: its columns as names
    /// and addresses, into the top folder.
    fn preview() -> Value {
        json!({
            "mapping": [
                { "kind": "field", "field": "name" },
                { "kind": "field", "field": "address" },
            ],
            "target": "",
            "splitPort": false,
            "profiles": [],
        })
    }

    #[test]
    fn a_file_that_is_slow_to_read_holds_nothing_up() {
        let (app, _, temp) = opened();
        let main = app.main_thread();
        let slow = temp.path().join("hosts.csv");
        file_that_does_not_answer(&slow);

        let read = main.send("csv_import_read", json!({ "path": slow }));
        let session = temp.path().join("core-sw9");
        fs::write(&session, "HostName=192.0.2.9\nProtocol=ssh\n").unwrap();
        let sessions = main.send(
            "session_import_read",
            json!({ "tool": "putty", "path": session }),
        );
        is_used(&main);
        // An edit is made meanwhile too: it does not wait for the file.
        main.call(
            "host_create",
            json!({ "folder": "", "name": "core-sw2", "address": "192.0.2.2" }),
        );
        let read_beside = answer_of("session_import_read", &sessions);
        assert_eq!(read_beside, Ok(json!(1)));
        assert!(
            read.recv_timeout(Duration::ZERO).is_err(),
            "the file is still read"
        );

        let mut disk = once_read(&slow);
        disk.write_all(b"name,address\ncore-sw3,192.0.2.3\n")
            .unwrap();
        drop(disk);
        let view = answer_of("csv_import_read", &read).expect("the file is read");
        assert_eq!(view["headers"], json!(["name", "address"]));
        let shown = main.call("csv_import_preview", preview());
        assert!(shown.to_string().contains("core-sw3"), "{shown}");
    }

    #[test]
    fn the_file_chosen_last_is_the_one_imported() {
        let (app, _, temp) = opened();
        let main = app.main_thread();
        let slow = temp.path().join("old.csv");
        file_that_does_not_answer(&slow);
        let fast = temp.path().join("new.csv");
        fs::write(&fast, "name,address\nnew-sw1,192.0.2.4\n").unwrap();

        // The dialog was closed while the first was read, and opened again.
        let first = main.send("csv_import_read", json!({ "path": slow }));
        let mut disk = once_read(&slow);
        main.call("csv_import_read", json!({ "path": fast }));
        disk.write_all(b"name,address\nold-sw1,192.0.2.5\n")
            .unwrap();
        drop(disk);
        let late = answer_of("csv_import_read", &first).expect_err("it is not kept");
        assert!(
            late.to_string().contains("another file was chosen"),
            "{late}"
        );

        let shown = main.call("csv_import_preview", preview());
        assert!(shown.to_string().contains("new-sw1"), "{shown}");
        assert!(!shown.to_string().contains("old-sw1"), "{shown}");
    }

    /// An SSH config is read by its preview, so an earlier preview that comes
    /// late must not be what is imported.
    #[test]
    fn the_ssh_config_shown_last_is_the_one_imported() {
        let (app, _, temp) = opened();
        let main = app.main_thread();
        let slow = temp.path().join("old_config");
        file_that_does_not_answer(&slow);
        let fast = temp.path().join("new_config");
        fs::write(&fast, "Host new-sw1\n  HostName 192.0.2.4\n").unwrap();
        let shown_for = |path: Option<&Path>| json!({ "path": path, "target": "", "profiles": [] });

        let first = main.send("ssh_config_import_preview", shown_for(Some(&slow)));
        let mut disk = once_read(&slow);
        main.call("ssh_config_import_preview", shown_for(Some(&fast)));
        disk.write_all(b"Host old-sw1\n  HostName 192.0.2.5\n")
            .unwrap();
        drop(disk);
        let late = answer_of("ssh_config_import_preview", &first).expect_err("it is not kept");
        assert!(
            late.to_string().contains("another file was chosen"),
            "{late}"
        );

        // Shown again without a file: the one read last.
        let shown = main.call("ssh_config_import_preview", shown_for(None));
        assert!(shown.to_string().contains("new-sw1"), "{shown}");
        assert!(!shown.to_string().contains("old-sw1"), "{shown}");
    }
}
