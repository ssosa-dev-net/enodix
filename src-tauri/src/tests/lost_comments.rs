//! An edit that would remove comments from a workspace file, through the
//! shell (#533): the interface is told which, and the edit is made once the
//! user has let them go.

use std::fs;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

const SNIPPETS: &str = "\
vlan:
  # ask Kim before using this
  text: show vlan
version: show version  # quick
";

/// The delete of the snippet `name` as the window lists it.
fn listed(name: &str) -> Value {
    json!({ "shown": { "name": name, "text": format!("show {name}") } })
}

#[test]
fn a_comment_goes_only_once_the_user_lets_it_go() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join("_snippets.yaml");
    fs::write(&file, SNIPPETS).unwrap();
    let app = TestApp::start();
    app.open_workspace(temp.path());
    let delete = || app.invoke("snippet_delete", listed("vlan"));

    let refused = delete().expect_err("a comment would go");
    let lost = json!([{ "file": "_snippets.yaml", "comments": ["# ask Kim before using this"] }]);
    assert_eq!(refused["losesComments"], lost);
    assert_eq!(fs::read_to_string(&file).unwrap(), SNIPPETS);

    let_go(&app, &refused);
    delete().expect("the comment may go");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "version: show version  # quick\n"
    );
}

/// The user's yes to `refused`.
fn let_go(app: &TestApp, refused: &Value) {
    app.call("comments_let_go", answer(refused));
}

fn answer(refused: &Value) -> Value {
    json!({ "lost": refused["losesComments"], "askedAt": refused["askedAt"] })
}

/// The edit was worked out from what the window showed when it asked: made
/// after a git pull, it would undo what the pull brought.
#[test]
fn a_yes_does_not_count_once_the_workspace_changed() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join("r1.yaml");
    fs::write(&file, "address: 10.0.0.1\nroom: 12  # key at reception\n").unwrap();
    let app = TestApp::start();
    let opened = app.open_workspace(temp.path());
    let shown = opened["tree"]["hosts"][0].clone();
    let mut host = shown.clone();
    host["room"] = Value::Null;
    let save = || app.invoke("host_save", json!({ "shown": shown, "host": host }));

    let refused = save().expect_err("a comment would go");
    let pulled = "address: 10.0.0.9\nroom: 12  # key at reception\n";
    fs::write(&file, pulled).unwrap();
    app.reload_workspace();
    let_go(&app, &refused);
    let stale = save().expect_err("the address would be undone");
    assert!(stale.as_str().unwrap().contains("changed"), "{stale}");
    assert_eq!(fs::read_to_string(&file).unwrap(), pulled);

    // That answer is used up.
    let current = app.call("workspace_current", json!({}))["tree"]["hosts"][0].clone();
    let save = || app.invoke("host_save", json!({ "shown": current, "host": host }));
    let refused = save().expect_err("the comment is asked about again");
    assert!(refused["losesComments"].is_array(), "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), pulled);
}

/// The window can open another workspace while it asks. The yes and the edit
/// say which one they were made for (#518), and leave nothing to the edits of
/// the one opened.
#[test]
fn a_yes_does_not_count_in_another_workspace() {
    let first = "address: 10.0.0.1\nroom: 12  # key at reception\n";
    let second = "address: 192.168.7.7\nroom: 3  # key at reception\nvendor: Nokia\n";
    let folders = [first, second].map(|text| {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("r1.yaml"), text).unwrap();
        temp
    });
    let app = TestApp::start();
    let opened = app.open_workspace(folders[0].path());
    let shown = opened["tree"]["hosts"][0].clone();
    let mut host = shown.clone();
    host["room"] = Value::Null;
    let root = &opened["root"];
    let save = || {
        let args = json!({ "workspace": root, "shown": shown, "host": host });
        app.invoke("host_save", args)
    };

    let refused = save().expect_err("a comment would go");
    // A yes from just before the switch, and one from after it.
    let_go(&app, &refused);
    let opened = app.open_workspace(folders[1].path());
    save().expect_err("the host shown was another");
    let mut late = answer(&refused);
    late["workspace"] = root.clone();
    app.invoke("comments_let_go", late)
        .expect_err("the question was about another workspace");
    save().expect_err("the host shown was another");
    for (folder, text) in folders.iter().zip([first, second]) {
        let file = folder.path().join("r1.yaml");
        assert_eq!(fs::read_to_string(file).unwrap(), text);
    }

    let shown = &opened["tree"]["hosts"][0];
    let mut host = shown.clone();
    host["vendor"] = json!("Juniper");
    app.call("host_save", json!({ "shown": shown, "host": host }));
    assert_eq!(
        fs::read_to_string(folders[1].path().join("r1.yaml")).unwrap(),
        second.replace("Nokia", "Juniper")
    );
}

/// The answer was for one edit, whatever became of it.
#[test]
fn a_yes_counts_for_the_next_edit_alone() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join("_snippets.yaml");
    fs::write(&file, SNIPPETS).unwrap();
    let app = TestApp::start();
    app.open_workspace(temp.path());
    let delete = |name: &str| app.invoke("snippet_delete", listed(name));

    let refused = delete("vlan").expect_err("a comment would go");
    let_go(&app, &refused);
    delete("gone").expect_err("there is no such snippet");

    let refused = delete("vlan").expect_err("the comment is asked about again");
    assert!(refused["losesComments"].is_array(), "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), SNIPPETS);
}

/// What else refuses an edit is still said in words.
#[test]
fn any_other_refusal_is_text() {
    let temp = TempDir::new().unwrap();
    let app = TestApp::start();
    app.open_workspace(temp.path());

    let refused = app
        .invoke(
            "snippet_save",
            json!({ "shown": null, "snippet": { "name": " ", "text": "show vlan" } }),
        )
        .expect_err("a snippet needs a name");

    assert!(refused.is_string(), "{refused}");
}
