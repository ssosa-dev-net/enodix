//! The paste question enforced by the shell's commands (#116): a pasted
//! line reaches the device only with its plan's token, approved when the
//! plan asks; the plan takes the host's safety from the core, never from
//! the window; and several lines marked typed are not sent (#187).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::{TestApp, TestSession};
use super::support::{TestSshServer, PASSWORD, PROMPT, USERNAME};

fn workspace(server: &TestSshServer, environment: &str) -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n{environment}",
            server.port()
        ),
    )
    .unwrap();
    (temp, root)
}

fn connect<'a>(app: &'a TestApp, root: &Path) -> TestSession<'a> {
    app.open_workspace(root);
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "lab",
                "username": USERNAME,
                "auth": { "kind": "password", "password": PASSWORD },
            },
        }),
    );
    let mut session = app.open_session(json!({ "kind": "host", "id": "r1.yaml" }));
    session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    session
}

/// Types `marker` and Enter, and returns all the output once it shows:
/// whatever was sent before it has had its echo.
fn after_marker(session: &mut TestSession<'_>, marker: &str) -> String {
    session.type_text(marker);
    session.type_text("\r");
    session.output_showing(marker)
}

fn plan(app: &TestApp, id: u64, text: &str, claimed: Value) -> Value {
    app.call(
        "paste_plan",
        json!({ "id": id, "text": text, "safety": claimed }),
    )
}

#[test]
fn a_pasted_line_without_its_plans_token_never_reaches_the_device() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);

    session.send(b"no-token-line\r", "pasted");
    session.send_with(b"made-up-token\r", "pasted", json!("not-a-token"));
    let shown = after_marker(&mut session, "marker-one");
    assert!(!shown.contains("no-token-line"), "{shown}");
    assert!(!shown.contains("made-up-token"), "{shown}");

    // With its plan's token, as the terminal pastes it: sent.
    let planned = plan(&app, session.id, "planned-line\n", Value::Null);
    assert_eq!(planned["confirm"], false);
    session.send_with(b"planned-line\r", "pasted", planned["token"].clone());
    session.output_showing("planned-line");
    // The same token again, or another line with it: not sent.
    session.send_with(b"planned-line\r", "pasted", planned["token"].clone());
    session.send_with(b"other-line\r", "pasted", planned["token"].clone());
    let shown = after_marker(&mut session, "marker-two");
    assert_eq!(shown.matches("planned-line").count(), 1, "{shown}");
    assert!(!shown.contains("other-line"), "{shown}");
    session.close();
}

#[test]
fn a_production_hosts_paste_asks_whatever_the_window_claims_and_waits_for_the_yes() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "environment: production\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);

    // The window says it is a lab host with no environment: the core
    // knows better.
    let claimed = json!({ "environment": null, "lineDelayMs": 0 });
    let planned = plan(&app, session.id, "prod-line\n", claimed);
    assert_eq!(planned["confirm"], true, "{planned}");
    let token = planned["token"].clone();
    session.send_with(b"prod-line\r", "pasted", token.clone());
    let shown = after_marker(&mut session, "marker-one");
    assert!(!shown.contains("prod-line"), "{shown}");

    assert_eq!(
        app.call("paste_approve", json!({ "token": token })),
        json!(true)
    );
    session.send_with(b"\x1b[200~prod-line\r\x1b[201~", "pasted", token);
    session.output_showing("prod-line");
    session.close();
}

#[test]
fn a_cancelled_paste_sends_nothing() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let planned = plan(&app, session.id, "first\nsecond\n", Value::Null);
    assert_eq!(planned["confirm"], true);
    app.call("paste_forget", json!({ "token": planned["token"] }));
    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        json!(false)
    );
    session.send_with(b"first\r", "pasted", planned["token"].clone());
    let shown = after_marker(&mut session, "marker-one");
    assert!(!shown.contains("first"), "{shown}");
    session.close();
}

#[test]
fn several_lines_marked_typed_or_sent_as_a_reply_are_not_sent() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    // As an input method's "insertText" reaches the terminal (#187).
    session.send(b"typed-one\ntyped-two\n", "typed");
    session.send(b"reply-one\r", "reply");
    let written = app.invoke(
        "session_write",
        json!({ "id": session.id, "data": b"written-one\rwritten-two\r" }),
    );
    assert!(written.is_err(), "{written:?}");
    let shown = after_marker(&mut session, "marker-one");
    for refused in ["typed-one", "typed-two", "reply-one", "written-one"] {
        assert!(!shown.contains(refused), "{refused}: {shown}");
    }
    session.close();
}
