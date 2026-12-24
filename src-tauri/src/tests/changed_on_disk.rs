//! A form's save over an entry that changed on disk since the window showed
//! it, through the shell (#521): the interface is told what the file holds,
//! and nothing is written until it saves over that.

use std::fs;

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
    assert!(why.contains("nothing was saved over it"), "{why}");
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
