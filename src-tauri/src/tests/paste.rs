//! The paste question enforced by the shell's commands (#116): a pasted
//! line reaches the device only with its plan's token, approved when the
//! plan asks; the plan takes the host's safety from the core, never from
//! the window; and several lines marked typed are not sent (#187).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tauri::ipc::InvokeResponse;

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
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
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
fn the_yes_to_a_paste_is_noted_in_the_days_list_by_the_core() {
    // #153: the window only says yes; the core writes who pasted what.
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "environment: production\n");
    let app = TestApp::start();
    let session = connect(&app, &root);
    let planned = plan(&app, session.id, "one\ntwo\n", Value::Null);
    assert_eq!(planned["confirm"], true, "{planned}");
    assert_eq!(app.call("activity_day", json!({})), json!([]));

    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        json!(true)
    );
    let day = app.call("activity_day", json!({}));
    let entries = day.as_array().unwrap();
    assert_eq!(entries.len(), 1, "{day}");
    assert_eq!(entries[0]["kind"], "paste");
    assert_eq!(entries[0]["what"], "paste of 2 lines");
    assert_eq!(entries[0]["hosts"], json!(["r1"]));
    assert!(entries[0]["operator"]["user"]
        .as_str()
        .is_some_and(|u| !u.is_empty()));
    assert!(!day.to_string().contains("one"), "{day}");
    session.close();
}

#[test]
fn a_paste_planned_for_the_sessions_shown_is_asked_on_production_and_sent_as_planned() {
    // The command window's third target (#119): several sessions that are
    // not the multi-send group, one plan, one token.
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "environment: production\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);

    let planned = app.call(
        "paste_plan_sessions",
        json!({ "members": [{ "session": session.id, "text": "shown-line\n" }] }),
    );
    // The core knows the host is production, whatever the window says.
    assert_eq!(planned["confirm"], true, "{planned}");
    assert_eq!(planned["members"][0]["lines"], json!(["shown-line\n"]));
    // A session named twice is planned once.
    let twice = app.call(
        "paste_plan_sessions",
        json!({ "members": [
            { "session": session.id, "text": "shown-line\n" },
            { "session": session.id, "text": "shown-line\n" },
        ] }),
    );
    assert_eq!(twice["members"].as_array().unwrap().len(), 1, "{twice}");
    let token = planned["token"].clone();
    session.send_with(b"shown-line\r", "pasted", token.clone());
    let shown = after_marker(&mut session, "marker-one");
    assert!(!shown.contains("shown-line"), "{shown}");

    assert_eq!(
        app.call("paste_approve", json!({ "token": token })),
        json!(true)
    );
    // As a paste of that session alone; not as a group paste.
    session.send_with(b"shown-line\r", "group-paste", token.clone());
    let shown = after_marker(&mut session, "marker-two");
    assert!(!shown.contains("shown-line"), "{shown}");
    session.send_with(b"shown-line\r", "pasted", token);
    session.output_showing("shown-line");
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

// --- The review's cases (#215) ---

fn host_file(server: &TestSshServer, environment: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n{environment}",
        server.port()
    )
}

/// A lab plan (approved at once) kept, then the host is marked production
/// and the workspace reloaded: the old token no longer sends.
#[test]
fn a_plan_made_before_the_host_became_production_is_not_sent() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let planned = plan(&app, session.id, "became-prod\n", Value::Null);
    assert_eq!(planned["confirm"], false);
    fs::write(
        root.join("r1.yaml"),
        host_file(&server, "environment: production\n"),
    )
    .unwrap();
    app.open_workspace(&root);
    assert_eq!(
        plan(&app, session.id, "fresh\n", Value::Null)["confirm"],
        true
    );
    session.send_with(b"became-prod\r", "pasted", planned["token"].clone());
    let shown = after_marker(&mut session, "marker-prod");
    assert!(!shown.contains("became-prod"), "{shown}");
    session.close();
}

/// A token planned before the session ended is not good after it
/// reconnects.
#[test]
fn a_plan_made_before_a_reconnect_is_not_sent_after_it() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let planned = plan(&app, session.id, "after-reconnect\n", Value::Null);
    session.type_text("exit\r");
    session.closed();
    session.reconnect().expect("reconnects");
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    session.send_with(b"after-reconnect\r", "pasted", planned["token"].clone());
    let shown = after_marker(&mut session, "marker-again");
    assert!(!shown.contains("after-reconnect"), "{shown}");
    session.close();
}

/// Another session's token, a never-answered one, a single paste's token
/// as a group paste, and lines as typed or mouse input: none sent.
#[test]
fn other_kinds_of_wrong_paste_send_nothing() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "environment: production\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let other = plan(&app, session.id + 1000, "other-session\n", Value::Null);
    session.send_with(b"other-session\r", "pasted", other["token"].clone());
    let unanswered = plan(&app, session.id, "unanswered\n", Value::Null);
    // Answered as refused, with why (#353): the window ends the paste
    // there and says so.
    let answer = app.call(
        "session_input",
        json!({
            "id": session.id,
            "data": b"unanswered\r",
            "origin": "pasted",
            "paste": null,
            "token": unanswered["token"],
        }),
    );
    assert_eq!(answer["kind"], "refused", "{answer}");
    assert!(
        answer["reason"].as_str().unwrap().contains("not said yes"),
        "{answer}"
    );
    let single = plan(&app, session.id, "wrong-kind\n", Value::Null);
    app.call("paste_approve", json!({ "token": single["token"] }));
    session.send_with(b"wrong-kind\r", "group-paste", single["token"].clone());
    session.send(b"typed-trailing\r", "typed");
    session.send(b"mouse-one\rmouse-two\r", "mouse");
    // Longer than typing, as one write: a paste, and it has no plan.
    let long = format!("echo {}", "y".repeat(8000));
    session.send(long.as_bytes(), "typed");
    let shown = after_marker(&mut session, "marker-wrong");
    for refused in [
        "other-session",
        "unanswered",
        "wrong-kind",
        "typed-trailing",
        "mouse-one",
        "yyyyyyyyyy",
    ] {
        assert!(!shown.contains(refused), "{refused}: {shown}");
    }
    session.close();
}

// --- The second review's cases (#215) ---

/// The reviewer's `s3`: the host is windows-1252 when the session opens,
/// then edited to utf-8 and the workspace reloaded with the session still
/// open. The session still writes windows-1252, where `›` is 0x9B (CSI):
/// the paste still asks, and nothing is sent before the yes.
#[test]
fn a_paste_after_the_hosts_encoding_is_edited_is_planned_in_the_sessions() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "encoding: windows-1252\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let before = plan(&app, session.id, "c1mark \u{203a}\n", Value::Null);
    assert_eq!(before["controls"], true, "{before}");
    assert_eq!(before["confirm"], true, "{before}");
    app.call("paste_forget", json!({ "token": before["token"] }));

    fs::write(
        root.join("r1.yaml"),
        host_file(&server, "encoding: utf-8\n"),
    )
    .unwrap();
    app.open_workspace(&root);
    let after = plan(&app, session.id, "c1mark \u{203a}\n", Value::Null);
    assert_eq!(after["controls"], true, "{after}");
    assert_eq!(after["confirm"], true, "{after}");
    session.send_with(
        "c1mark \u{203a}\r".as_bytes(),
        "pasted",
        after["token"].clone(),
    );
    let shown = after_marker(&mut session, "marker-s3");
    assert!(!shown.contains("c1mark"), "{shown}");
    session.close();
}

/// The reviewer's `b7`, through the shell: the host is edited to
/// ISO-8859-1 while its session writes UTF-8. A plan for `show ?` is not
/// good for `show 漢`, though both are `show ?` in ISO-8859-1.
#[test]
fn a_planned_line_is_checked_in_the_encoding_the_session_writes() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    fs::write(
        root.join("r1.yaml"),
        host_file(&server, "encoding: iso-8859-1\n"),
    )
    .unwrap();
    app.open_workspace(&root);
    let planned = plan(&app, session.id, "digest-mark ?\n", Value::Null);
    assert_eq!(planned["confirm"], false, "{planned}");
    session.send_with(
        "digest-mark \u{6f22}\r".as_bytes(),
        "pasted",
        planned["token"].clone(),
    );
    let shown = after_marker(&mut session, "marker-b7");
    assert!(!shown.contains("digest-mark"), "{shown}");
    session.close();
}

/// The system's ssh client to a windows-1252 host is a local session with
/// that host's record: it writes UTF-8, so `›` is no control there.
#[test]
fn a_local_session_to_a_host_pastes_in_utf_8() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "encoding: windows-1252\n");
    let app = TestApp::start();
    app.open_workspace(&root);
    let session = app.open_session(json!({ "kind": "systemSsh", "id": "r1.yaml" }));
    assert_eq!(session.opened["transport"], "local");
    let planned = plan(&app, session.id, "c1mark \u{203a}\n", Value::Null);
    assert_eq!(planned["controls"], false, "{planned}");
    assert_eq!(planned["unencodable"], "", "{planned}");
    app.workspace_answers();
    session.close();
}

/// The second review's note: an old-style (X10) mouse report at column
/// 162, row 101 holds the two bytes of NEL. It is mouse input, not a line:
/// sent, through either command.
#[test]
fn an_x10_mouse_report_that_reads_as_nel_is_sent() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let report: &[u8] = b"\x1b[M\x20\xc2\x85";
    session.send(report, "mouse");
    let written = app.invoke("session_write", json!({ "id": session.id, "data": report }));
    assert!(written.is_ok(), "{written:?}");
    let shown = after_marker(&mut session, "marker-mouse");
    assert_eq!(shown.matches('\u{85}').count(), 2, "{shown:?}");
    session.close();
}

/// A pasted line waits in the shell until it is handed on to the device
/// (#98, #353), so a device that takes input slowly holds the paste back.
/// A window closing the session tells the shell first
/// (`session_paste_stop`): the line waiting is answered at once (it is on
/// its way), and the next one is not sent, so the close queued behind them
/// goes, and the session closes.
#[test]
fn a_pasted_line_waits_for_room_and_closing_the_session_stops_the_paste() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let session = connect(&app, &root);

    let text = format!("{}\n", "x".repeat(999)).repeat(4000);
    let planned = plan(&app, session.id, &text, Value::Null);
    // Thousands of lines ask first: the yes, as the card gives it.
    assert_eq!(planned["confirm"], true);
    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        true
    );
    // From now on the device takes each piece of input a minute late.
    server.quirks().read_input_slowly(Duration::from_secs(60));

    let mut held = None;
    for (index, line) in planned["lines"].as_array().unwrap().iter().enumerate() {
        // As the terminal sends it: Enter as CR.
        let line = line.as_str().unwrap().replace('\n', "\r");
        let answered = app.invoke_later(
            "session_input",
            json!({
                "id": session.id,
                "data": line.as_bytes(),
                "origin": "pasted",
                "paste": null,
                "token": planned["token"],
            }),
        );
        if answered.recv_timeout(Duration::from_secs(2)).is_err() {
            held = Some((index, answered, index + 1));
            break;
        }
    }
    let Some((_, answered, next)) = held else {
        panic!("every pasted line was answered at once: none waited for room");
    };

    let sent = |answer: InvokeResponse| match answer {
        InvokeResponse::Ok(body) => body.deserialize::<Value>().unwrap(),
        InvokeResponse::Err(error) => panic!("session_input failed: {}", error.0),
    };
    let closing = Instant::now();
    app.call("session_paste_stop", json!({ "id": session.id }));
    let answer = answered
        .recv_timeout(Duration::from_secs(5))
        .expect("the held line was still waiting after the stop");
    assert_eq!(
        sent(answer),
        json!({ "kind": "sent" }),
        "the held line was in the session already"
    );
    // The next line, queued before the close: not sent, and not held.
    let line = planned["lines"][next].as_str().unwrap().replace('\n', "\r");
    let answer = app.call(
        "session_input",
        json!({
            "id": session.id,
            "data": line.as_bytes(),
            "origin": "pasted",
            "paste": null,
            "token": planned["token"],
        }),
    );
    assert_eq!(answer, json!({ "kind": "stopped" }));
    session.close();
    assert_eq!(session.closed()["state"], "closed");
    assert!(closing.elapsed() < Duration::from_secs(5));
}

/// A window closing a session sends `session_paste_stop` and then
/// `session_close`, two requests the webview can hand over out of order.
/// A stop that comes after the close is about the connection that ended:
/// once the session reconnects, its pasted lines go (#353 follow-up; the
/// smoke test's multi-send paste once found a reconnected member's part
/// "stopped" before its first line).
#[test]
fn a_stop_for_a_closed_connection_does_not_stop_pastes_after_a_reconnect() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    session.close();
    session.closed();
    // The close's stop, handled after the close itself.
    app.call("session_paste_stop", json!({ "id": session.id }));
    session.reconnect().expect("reconnects");
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));

    let planned = plan(&app, session.id, "after-the-stop\n", Value::Null);
    assert_eq!(planned["confirm"], false);
    let answer = app.call(
        "session_input",
        json!({
            "id": session.id,
            "data": b"after-the-stop\r",
            "origin": "pasted",
            "paste": null,
            "token": planned["token"],
        }),
    );
    assert_eq!(answer, json!({ "kind": "sent" }));
    session.output_showing("after-the-stop");
    session.close();
}

/// A paste stopped in flight (#353, the bar's Stop or a key typed): the
/// line waiting to be handed on is answered at once (it is on its way),
/// and no later line of it goes out, while the session stays open.
#[test]
fn a_stopped_paste_gives_up_the_line_waiting_and_sends_nothing_more() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let session = connect(&app, &root);

    let text = format!("{}\n", "x".repeat(999)).repeat(4000);
    let planned = plan(&app, session.id, &text, Value::Null);
    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        true
    );
    server.quirks().read_input_slowly(Duration::from_secs(60));

    let line_of = |index: usize| {
        planned["lines"][index]
            .as_str()
            .unwrap()
            .replace('\n', "\r")
    };
    let input = |index: usize| {
        json!({
            "id": session.id,
            "data": line_of(index).as_bytes(),
            "origin": "pasted",
            "paste": null,
            "token": planned["token"],
        })
    };
    let mut held = None;
    for index in 0..planned["lines"].as_array().unwrap().len() {
        let answered = app.invoke_later("session_input", input(index));
        if answered.recv_timeout(Duration::from_secs(2)).is_err() {
            held = Some((answered, index + 1));
            break;
        }
    }
    let Some((answered, next)) = held else {
        panic!("every pasted line was answered at once: none waited for room");
    };

    let stopping = Instant::now();
    app.call("paste_stop", json!({ "token": planned["token"] }));
    let answer = answered
        .recv_timeout(Duration::from_secs(5))
        .expect("the held line was still waiting after the stop");
    match answer {
        InvokeResponse::Ok(body) => {
            assert_eq!(
                body.deserialize::<Value>().unwrap(),
                json!({ "kind": "sent" }),
                "not sent"
            );
        }
        InvokeResponse::Err(error) => panic!("session_input failed: {}", error.0),
    }
    // Later lines of the paste: not sent, and not held.
    assert_eq!(
        app.call("session_input", input(next)),
        json!({ "kind": "stopped" })
    );
    assert_eq!(
        app.call("session_input", input(next + 1)),
        json!({ "kind": "stopped" })
    );
    assert!(stopping.elapsed() < Duration::from_secs(5));
    // The plan is forgotten: it cannot be approved again.
    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        false
    );
    session.close();
}

// --- A key typed while a group paste runs (#536) ---

/// Opens two sessions in the multi-send group (the second one in a window
/// of its own with `apart`) and hands both a two-line group paste. The
/// first gets it whole, the second its first line.
fn a_group_paste_half_way(
    app: &TestApp,
    root: &Path,
    apart: bool,
    check: impl FnOnce(&mut TestSession<'_>, &mut TestSession<'_>, Value),
) {
    let mut done = connect(app, root);
    let mut behind = app.open_session(json!({ "kind": "host", "id": "r1.yaml" }));
    let question = behind.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": behind.id, "question": question["id"], "decision": "trustOnce" }),
    );
    behind.connected();
    behind.output_showing(&String::from_utf8_lossy(PROMPT));
    let tabs = [app.tab_of(done.id), app.tab_of(behind.id)];
    for tab in &tabs {
        app.call(
            "layout_edit",
            json!({ "edit": { "kind": "joinGroup", "tab": tab, "confirmed": true } }),
        );
    }
    if apart {
        app.session_to_a_window(behind.id);
    }

    let members = app.call("group_members", json!({ "tab": tabs[0] }));
    assert_eq!(members["members"].as_array().unwrap().len(), 2, "{members}");
    let text = "first-line\nsecond-line\n";
    let planned = app.call(
        "paste_plan_group",
        json!({ "tab": tabs[0], "members": [
            { "session": done.id, "text": text },
            { "session": behind.id, "text": text },
        ] }),
    );
    let token = planned["token"].clone();
    app.call("paste_approve", json!({ "token": token }));
    let lines = json!(["first-line\n", "second-line\n"]);
    app.call(
        "group_paste_send",
        json!({ "tab": tabs[0], "revision": members["revision"], "token": token, "members": [
            { "session": done.id, "lines": lines, "lineDelayMs": 0 },
            { "session": behind.id, "lines": lines, "lineDelayMs": 0 },
        ] }),
    );
    for (session, line) in [
        (&done, "first-line\r"),
        (&done, "second-line\r"),
        (&behind, "first-line\r"),
    ] {
        assert_eq!(
            input(app, session.id, line, "group-paste", &token)["kind"],
            "sent"
        );
    }
    check(&mut done, &mut behind, token);
    done.close();
    behind.close();
}

/// Input as the window sends it, and how the shell says it went.
fn input(app: &TestApp, id: u64, data: &str, origin: &str, token: &Value) -> Value {
    app.call(
        "session_input",
        json!({ "id": id, "data": data.as_bytes(), "origin": origin, "paste": null, "token": token }),
    )
}

/// The member that has all its lines is the one the user looks at: a key
/// typed there stops the other's part, tells every window, and is sent to
/// neither. The key after it is typing again.
fn a_key_in_the_member_that_is_done_stops_the_other(apart: bool) {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    a_group_paste_half_way(&app, &root, apart, |done, behind, token| {
        let told = app.hears_saying("paste-stopped");
        assert_eq!(
            input(&app, done.id, "stopkey", "typed", &Value::Null),
            json!({ "kind": "stopped" })
        );
        let said = told.recv_timeout(Duration::from_secs(5)).expect("told");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap(),
            json!({ "token": token })
        );
        assert_eq!(
            input(&app, behind.id, "second-line\r", "group-paste", &token),
            json!({ "kind": "stopped" })
        );
        // Typed in the first, this one reaches both.
        done.type_text("marker\r");
        let shown = done.output_showing("marker");
        assert!(shown.contains("second-line"), "{shown}");
        assert!(!shown.contains("stopkey"), "{shown}");
        let shown = behind.output_showing("marker");
        assert!(shown.contains("first-line"), "{shown}");
        assert!(!shown.contains("second-line"), "{shown}");
        assert!(!shown.contains("stopkey"), "{shown}");
    });
}

#[test]
fn a_key_typed_in_a_member_that_is_done_stops_the_group_paste() {
    a_key_in_the_member_that_is_done_stops_the_other(false);
}

#[test]
fn a_key_typed_in_a_member_that_is_done_stops_the_group_paste_in_another_window() {
    a_key_in_the_member_that_is_done_stops_the_other(true);
}

/// A key in a terminal whose bar shows another paste stops that one, by its
/// token, and the group paste others are still being sent.
#[test]
fn a_key_that_stops_a_paste_by_its_token_stops_the_group_paste_too() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    a_group_paste_half_way(&app, &root, false, |done, behind, token| {
        let other = plan(&app, done.id, "x\ny\n", Value::Null)["token"].clone();
        app.call("paste_stop", json!({ "token": other, "typedIn": done.id }));
        assert_eq!(
            input(&app, behind.id, "second-line\r", "group-paste", &token),
            json!({ "kind": "stopped" })
        );
    });
}

/// A part the window could not finish (its terminal is gone, the device
/// takes no more) is over: a key is typing again, never lost to it.
#[test]
fn a_group_paste_whose_last_part_was_cut_short_takes_no_key() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    a_group_paste_half_way(&app, &root, false, |done, behind, token| {
        app.call(
            "paste_part_over",
            json!({ "token": token, "session": behind.id }),
        );
        assert_eq!(
            input(&app, done.id, "typed-on", "typed", &Value::Null),
            json!({ "kind": "sent" })
        );
        done.output_showing("typed-on");
        behind.output_showing("typed-on");
    });
}

// --- Waiting for the prompt between lines (#115) ---

/// A host that makes pastes wait for the prompt: the plan says so, a line
/// sent is waited on until the prompt is back, a host that does not wait
/// says so at the start, and ending the paste ends a wait.
#[test]
fn a_paste_waits_for_the_prompt_as_the_hosts_setting_says() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "paste_wait_prompt: 20\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    let planned = plan(&app, session.id, "one\ntwo\n", Value::Null);
    assert_eq!(planned["waitPromptSecs"], 20);
    assert_eq!(
        app.call("paste_approve", json!({ "token": planned["token"] })),
        true
    );
    assert_eq!(
        app.call("paste_wait_begin", json!({ "id": session.id })),
        true
    );
    session.send_with(b"one\r", "pasted", planned["token"].clone());
    let waiting = app.invoke_later(
        "paste_wait_line",
        json!({ "id": session.id, "line": 1, "text": "one
" }),
    );
    // The shell's output is taken here, as the window does.
    session.output_showing("one");
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    match waiting.recv_timeout(Duration::from_secs(20)).unwrap() {
        tauri::ipc::InvokeResponse::Ok(body) => {
            assert_eq!(body.deserialize::<Value>().unwrap()["kind"], "ready")
        }
        tauri::ipc::InvokeResponse::Err(error) => panic!("{:?}", error.0),
    }
    app.call("paste_wait_end", json!({ "id": session.id }));
    // With no paste begun, there is nothing to wait for.
    assert_eq!(
        app.call("paste_wait_line", json!({ "id": session.id, "line": 2 }))["kind"],
        "cancelled"
    );
    session.close();
}

#[test]
fn a_host_that_does_not_wait_for_the_prompt_begins_nothing() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let session = connect(&app, &root);
    assert_eq!(
        plan(&app, session.id, "one\ntwo\n", Value::Null)["waitPromptSecs"],
        0
    );
    assert_eq!(
        app.call("paste_wait_begin", json!({ "id": session.id })),
        false
    );
    session.close();
}

// --- A mapped key (#374, #375) ---

/// Saves the user's keymap: each chord to the text it sends, as written in
/// Preferences.
fn map_keys(app: &TestApp, keys: &[(&str, &str)]) {
    let mut preferences = app.call("preferences_get", json!({}));
    preferences["keymap"] = keys
        .iter()
        .map(|(chord, text)| (chord.to_string(), json!({ "kind": "send", "text": text })))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    app.call("preferences_save", json!({ "preferences": preferences }));
}

fn plan_key(app: &TestApp, id: u64, text: &str, key: &str) -> Value {
    app.call(
        "paste_plan",
        json!({ "id": id, "text": text, "safety": Value::Null, "key": key }),
    )
}

// The core plans a mapped key from the user's own keymap: the Ctrl-U the
// user wrote asks nothing on a lab host, and the line goes out without
// the bracketed-paste markers. The same text from the window with no key,
// with a key mapped to something else, or with a key not mapped, is any
// paste, and its control character asks.
#[test]
fn a_mapped_key_is_planned_from_the_users_keymap_never_from_the_windows_word() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    map_keys(&app, &[("F5", "^Umapped-line\\r"), ("F6", "other\\r")]);
    let text = "\u{15}mapped-line\n";

    let planned = plan_key(&app, session.id, text, "F5");
    assert_eq!(planned["confirm"], false, "{planned}");
    assert_eq!(planned["mappedKey"], true, "{planned}");
    assert_eq!(planned["controls"], true, "{planned}");
    session.send_with(b"\x15mapped-line\r", "pasted", planned["token"].clone());
    session.output_showing("mapped-line");

    for (key, why) in [
        (None, "no key"),
        (Some("F6"), "another text"),
        (Some("F7"), "no mapping"),
    ] {
        let planned = app.call(
            "paste_plan",
            json!({ "id": session.id, "text": text, "safety": Value::Null, "key": key }),
        );
        assert_eq!(planned["confirm"], true, "{why}: {planned}");
        assert_eq!(planned["mappedKey"], false, "{why}: {planned}");
        app.call("paste_forget", json!({ "token": planned["token"] }));
    }
    session.close();
}

// A mapped key on a production host still asks, and its guarded line is
// named as the device runs it (Ctrl-U then `reload`); nothing goes out
// before the yes.
#[test]
fn a_mapped_key_on_production_still_asks_and_the_guard_reads_past_ctrl_u() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&server, "environment: production\n");
    let app = TestApp::start();
    let mut session = connect(&app, &root);
    map_keys(&app, &[("F5", "^Ureload-ish\\r"), ("F6", "^Ureload\\r")]);

    let planned = plan_key(&app, session.id, "\u{15}reload-ish\n", "F5");
    assert_eq!(planned["confirm"], true, "{planned}");
    assert_eq!(planned["mappedKey"], true, "{planned}");
    session.send_with(b"\x15reload-ish\r", "pasted", planned["token"].clone());
    let shown = after_marker(&mut session, "marker-one");
    assert!(!shown.contains("reload-ish"), "{shown}");

    let guarded = plan_key(&app, session.id, "\u{15}reload\n", "F6");
    assert_eq!(guarded["guarded"][0]["line"], "reload", "{guarded}");
    app.call("paste_forget", json!({ "token": guarded["token"] }));
    session.close();
}
