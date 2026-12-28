//! A save over an entry that changed on disk since the window showed it, or
//! its delete, through the shell (#521, #596): the interface is told what the file holds,
//! and nothing is written until it saves over that.

use std::fs;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

/// Puts `text` in place whole, as git does: written there, the app could read
/// the file while it is empty.
fn pull(root: &std::path::Path, file: &str, text: &str) {
    let aside = TempDir::new_in(root.parent().unwrap()).unwrap();
    let new = aside.path().join(file);
    fs::write(&new, text).unwrap();
    fs::rename(new, root.join(file)).unwrap();
}

/// Opens `before` as `file`, has a pull put `after` there, and saves with
/// `command` the entry `listed` finds in the workspace, changed by `edit`.
fn save_after_a_pull(
    file: &str,
    [before, after]: [&str; 2],
    command: &str,
    listed: impl Fn(&Value) -> Value,
    save: impl Fn(&Value) -> Value,
) -> Value {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(file), before).unwrap();
    let app = TestApp::start();
    let shown = listed(&app.open_workspace(&root));
    pull(&root, file, after);

    let mut args = save(&shown);
    args["shown"] = shown;
    let refused = app
        .invoke(command, args.clone())
        .expect_err("the pull would be undone");
    let changed = &refused["changedOnDisk"];
    let why = changed["why"].as_str().unwrap();
    assert!(why.contains("nothing was written"), "{why}");
    assert_eq!(fs::read_to_string(root.join(file)).unwrap(), after);

    // Shown that, the user keeps their own.
    args["shown"] = changed["now"].clone();
    app.call(command, args);
    changed["now"].clone()
}

#[test]
fn a_snippet_changed_by_a_pull_is_shown_before_it_is_saved_over() {
    let now = save_after_a_pull(
        "_snippets.yaml",
        ["NTP: ntp server 1\n", "NTP: ntp server 2\n"],
        "snippet_save",
        |workspace| workspace["snippets"][0].clone(),
        |shown| {
            json!({ "snippet": {
                "name": shown["name"], "group": "Time", "text": shown["text"],
            } })
        },
    );
    assert_eq!(
        now,
        json!({ "name": "NTP", "group": null, "text": "ntp server 2" })
    );
}

#[test]
fn a_highlight_rule_changed_by_a_pull_is_shown_before_it_is_saved_over() {
    let now = save_after_a_pull(
        "_highlights.yaml",
        [
            "idle:\n  pattern: Idle\n  color: red\n",
            "idle:\n  pattern: Idle\n  color: green\n",
        ],
        "highlight_rule_save",
        |workspace| workspace["highlight_rules"][0]["rule"].clone(),
        |shown| {
            let mut rule = shown.clone();
            rule["enabled"] = json!(false);
            json!({ "rule": rule })
        },
    );
    assert_eq!(now["color"], "green");
}

#[test]
fn a_check_changed_by_a_pull_is_shown_before_it_is_saved_over() {
    let now = save_after_a_pull(
        "_checks.yaml",
        [
            "Clock:\n  ios:\n    must_have: ntp server 10.0.0.1\n",
            "Clock:\n  ios:\n    must_have: ntp server 10.0.0.2\n",
        ],
        "check_rule_save",
        |workspace| workspace["check_rules"][0]["rule"].clone(),
        |shown| {
            let mut rule = shown.clone();
            rule["enabled"] = json!(false);
            json!({ "rule": rule })
        },
    );
    assert_eq!(now["parts"][0]["mustHave"], json!(["ntp server 10.0.0.2"]));
}

#[test]
fn an_entry_a_pull_removed_is_said_to_be_gone() {
    let now = save_after_a_pull(
        "_snippets.yaml",
        ["NTP: ntp\nClock: clock\n", "Clock: clock\n"],
        "snippet_save",
        |workspace| workspace["snippets"][0].clone(),
        |_| json!({ "snippet": { "name": "NTP", "text": "ntp server 3" } }),
    );
    assert_eq!(now, Value::Null);
}

#[test]
fn a_saved_job_changed_by_a_pull_is_shown_before_it_is_saved_over() {
    let now = save_after_a_pull(
        "_jobs.yaml",
        [
            "Greet:\n  snippet: Hello\n  folder: ''\n",
            "Greet:\n  snippet: Bye\n  folder: ''\n",
        ],
        "saved_job_save",
        |workspace| workspace["saved_jobs"][0].clone(),
        |shown| {
            let mut job = shown.clone();
            job["name"] = json!("Welcome");
            json!({ "job": job })
        },
    );
    assert_eq!(now["step"]["name"], "Bye");
}

#[test]
fn a_filter_changed_by_a_pull_is_shown_before_it_is_replaced() {
    let now = save_after_a_pull(
        "_filters.yaml",
        ["Lab:\n  vendor: cisco\n", "Lab:\n  vendor: arista\n"],
        "filter_save",
        |workspace| workspace["filters"][0].clone(),
        |_| {
            let conditions = json!([{ "field": "site", "value": "Madrid" }]);
            json!({ "filter": { "name": "Lab", "conditions": conditions } })
        },
    );
    assert_eq!(now["conditions"][0]["value"], "arista");
}

#[test]
fn a_folder_description_changed_by_a_pull_is_shown_before_it_is_saved_over() {
    let now = save_after_a_pull(
        "_folder.yaml",
        ["description: Spain\n", "description: Madrid, Spain\n"],
        "folder_set_description",
        |workspace| workspace["tree"]["description"].clone(),
        |_| json!({ "path": "", "description": "Closed" }),
    );
    assert_eq!(now, "Madrid, Spain");
}

#[test]
fn an_entry_changed_by_a_pull_is_shown_before_it_is_deleted() {
    let now = save_after_a_pull(
        "_snippets.yaml",
        ["NTP: ntp server 1\n", "NTP: ntp server 2\n"],
        "snippet_delete",
        |workspace| workspace["snippets"][0].clone(),
        |_| json!({}),
    );
    assert_eq!(now["text"], "ntp server 2");
}

/// The core has read a pull, and the window has not heard of it yet: a whole
/// host made from what the window shows would put the old values back.
#[test]
fn a_host_made_from_another_than_the_one_loaded_is_not_saved() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("campus");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("r1.yaml");
    let settings = "port: 2222\nplatform: ios\nforwards:\n  web: 8443:10.0.0.9:443\n";
    fs::write(&file, format!("address: 10.0.0.1\nsite: Paris\n{settings}")).unwrap();
    let app = TestApp::start();
    let shown = app.open_workspace(&root)["tree"]["hosts"][0].clone();
    let after = format!("address: 10.0.0.1\nsite: Madrid\n{settings}");
    pull(&root, "r1.yaml", &after);
    app.reload_workspace();

    let edited = |host: &Value| {
        let mut host = host.clone();
        host["room"] = json!("12");
        host
    };
    let refused = app
        .invoke(
            "host_save",
            json!({ "shown": shown, "host": edited(&shown) }),
        )
        .expect_err("the site would be undone");
    assert!(refused.as_str().unwrap().contains("changed"), "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), after);

    let shown = app.call("workspace_current", json!({}))["tree"]["hosts"][0].clone();
    app.call(
        "host_save",
        json!({ "shown": shown, "host": edited(&shown) }),
    );
    let saved = fs::read_to_string(&file).unwrap();
    assert!(
        saved.contains("site: Madrid") && saved.contains("room:"),
        "{saved}"
    );
}

/// A forward that cannot be used (#126) is not told with the host, and does
/// not make the host another than the one shown.
#[test]
fn a_host_with_a_forward_that_cannot_be_used_is_saved_as_any_other() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join("r1.yaml");
    let forwards = "forwards:\n  odd: L 8443:a/b:443\n  proxy: D 1080\n";
    fs::write(&file, format!("address: 10.0.0.1\n{forwards}")).unwrap();
    let app = TestApp::start();
    let shown = app.open_workspace(temp.path())["tree"]["hosts"][0].clone();
    let mut host = shown.clone();
    host["site"] = json!("Madrid");
    app.call("host_save", json!({ "shown": shown, "host": host }));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!("address: 10.0.0.1\nsite: Madrid\n{forwards}")
    );
}

/// A copy of a workspace in a folder that is not approved for its identifier
/// (#93) leaves the hosts kept for that identifier as they are (#343), as it
/// is opened and as it changes on disk.
#[test]
fn a_copy_in_a_folder_that_is_not_approved_changes_no_kept_host() {
    let temp = TempDir::new().unwrap();
    let [first, copy] = ["first", "copy"].map(|name| {
        let root = temp.path().join(name);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
        root
    });
    fs::write(first.join("r1.yaml"), "address: 10.0.0.1\n").unwrap();
    let app = TestApp::start();
    let kept = || {
        let file = app.data_folder().join("login-places.json");
        let text = fs::read_to_string(file).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["hosts"].clone()
    };
    let access = || app.call("workspace_folder_access", json!({}))["kind"].clone();

    app.open_workspace(&first);
    assert_eq!(access(), "approved");
    let taken = kept();
    assert_eq!(taken[0]["host"], "r1.yaml", "{taken}");

    app.open_workspace(&copy);
    assert_eq!(access(), "unapproved");
    assert_eq!(kept(), taken);

    pull(&copy, "r2.yaml", "address: 10.0.0.2\n");
    let until = Instant::now() + Duration::from_secs(30);
    while app.call("workspace_current", json!({}))["tree"]["hosts"][0]["id"] != "r2.yaml" {
        assert!(Instant::now() < until, "the new host does not show");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(kept(), taken);
}
