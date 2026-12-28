//! Each kind of session opened through `session_open`, as a tab opens it:
//! SSH, telnet and serial against the test servers, a shell on this
//! computer and the system ssh tab (#70). Every command must answer within
//! [`COMMAND_WAIT`], and the workspace must still answer after each open:
//! 0.8.0's system ssh tab locked the workspace twice and never did.
//!
//! [`COMMAND_WAIT`]: super::app::COMMAND_WAIT

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::logging::check_copy;
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::{TestApp, TestSession, COLS, ROWS};
use super::support::raw::RawDevice;
use super::support::serial::VirtualSerialPorts;
use super::support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use super::support::{closed_port, TestSshServer, PASSWORD, PROMPT, USERNAME};

/// A workspace folder made of `files` (path, text).
fn workspace(files: &[(&str, String)]) -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        fs::write(root.join(path), text).unwrap();
    }
    (temp, root)
}

/// Opens the workspace at `root` and returns its root as the app has it.
fn open(app: &TestApp, root: &Path) -> String {
    let view = app.open_workspace(root);
    let problems = &view["problems"];
    assert!(problems.as_array().is_none_or(Vec::is_empty), "{problems}");
    view["root"].as_str().expect("a root").to_owned()
}

fn host(id: &str) -> Value {
    Value::String(id.into())
}

#[test]
fn an_ssh_host_opens_asks_for_its_key_and_logs_in_with_its_profile() {
    let server = block_on(TestSshServer::start());
    let (temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    // Its log is copied too (#154), to a folder that can be one.
    let copies = temp.path().join("copies");
    fs::create_dir(&copies).unwrap();
    let mut preferences = app.call("preferences_get", json!({}));
    preferences["logCopyFolder"] = json!("copies");
    let refused = app
        .invoke("preferences_save", json!({ "preferences": preferences }))
        .unwrap_err();
    assert!(
        refused.as_str().unwrap().contains("not a full path"),
        "{refused}"
    );
    preferences["logCopyFolder"] = json!(copies);
    app.call("preferences_save", json!({ "preferences": preferences }));

    let mut session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    assert_eq!(session.opened["transport"], "ssh");
    assert_eq!(session.opened["encrypted"], true);
    assert_eq!(session.opened["record"]["host"], "r1.yaml");
    app.workspace_answers();

    let question = session.host_key_question();
    assert_eq!(question["port"], server.port());
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    // The size the tab opened at reached the device.
    session.type_text("size\r");
    session.output_showing(&format!("{COLS}x{ROWS}"));
    app.workspace_answers();
    session.close();
    session.closed();

    // Its log is in the record beside the logs, as it was written (#154).
    let check = app.call("logs_check", json!({}));
    assert_eq!(check["passed"], true, "{check}");
    assert_eq!(check["unchanged"], 1, "{check}");
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let copy = fs::read_dir(&copies).unwrap().next();
        let copy = copy.and_then(|copy| check_copy(&copy.unwrap().path(), None).ok());
        // Before that it says that the log is not finished.
        if copy
            .as_ref()
            .is_some_and(|copy| copy.passed && copy.unchanged == 1)
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{copy:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let settings = app.call("log_settings", json!({}));
    assert_eq!(settings["copies"]["folder"]["target"], json!(copies));
    assert_eq!(settings["copies"]["folder"]["problem"], Value::Null);
    assert_eq!(settings["copiesProblem"], Value::Null);
    let status = app.call("log_copy_status", json!({}));
    assert_eq!(status, settings["copies"]);
    app.workspace_answers();
}

/// Send break over SSH (#136): the first call answers the question and
/// sends nothing, one with the yes to the text shown types it, and from
/// then on the call alone does.
#[test]
fn a_break_over_ssh_asks_about_the_host_s_sequence_and_then_types_it() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nbreak_sequence: '~B'\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    let mut session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    assert_eq!(session.opened["record"]["breakSequence"], "~B");
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));

    let ask = json!({ "id": session.id, "approval": null });
    let question = app.call("session_break", ask.clone());
    assert_eq!(question["shown"], "~B", "{question}");
    let other = json!({ "digest": "0".repeat(64), "always": true });
    assert!(app
        .invoke(
            "session_break",
            json!({ "id": session.id, "approval": other })
        )
        .is_err());
    session.type_text("one\r");
    let shown = session.output_showing("one");
    assert!(!shown.contains("~B"), "{shown}");

    let yes = json!({ "digest": question["digest"], "always": false });
    let sent = app.call(
        "session_break",
        json!({ "id": session.id, "approval": yes }),
    );
    assert_eq!(sent, Value::Null);
    assert_eq!(app.call("session_break", ask), Value::Null);
    session.type_text("two\r");
    session.output_showing("~B~Btwo");
    session.close();
}

/// A reconnect takes the break sequence the host sets now (#136): the
/// window is told, so that its menu offers Send break, or no longer does.
#[test]
fn a_reconnect_tells_the_window_the_break_sequence_the_host_sets_now() {
    let device = block_on(RawDevice::sending(vec![(Duration::ZERO, b"> ".to_vec())]));
    let written = |more: &str| {
        let port = device.telnet_target().port;
        format!("address: 127.0.0.1\nport: {port}\nprotocol: raw\n{more}")
    };
    let (_temp, root) = workspace(&[("con1.yaml", written(""))]);
    let app = TestApp::start();
    open(&app, &root);
    let mut session = app.open_session(json!({ "kind": "raw", "id": host("con1.yaml") }));
    session.connected();
    let ask = json!({ "id": session.id, "approval": null });
    assert_eq!(session.opened["record"]["breakSequence"], Value::Null);
    assert!(app.invoke("session_break", ask.clone()).is_err());

    for (settings, shown) in [
        ("break_sequence: '~B'\n", json!("~B")),
        ("break_sequence: \"\\r~C\"\n", json!("\\r~C")),
        ("", Value::Null),
    ] {
        session.close();
        session.closed();
        fs::write(root.join("con1.yaml"), written(settings)).unwrap();
        open(&app, &root);
        let reconnected = session.reconnect().expect("the host reconnects");
        app.workspace_answers();
        session.connected();
        assert_eq!(reconnected["record"]["breakSequence"], shown);
        assert_eq!(reconnected["record"]["host"], "con1.yaml");
        // Another window that shows the session reads it from the app.
        let kept = app.call("session_record", json!({ "id": session.id }));
        assert_eq!(kept["breakSequence"], shown);
        match app.invoke("session_break", ask.clone()) {
            Ok(question) => assert_eq!(question["shown"], shown),
            Err(refused) => assert_eq!(shown, Value::Null, "{refused}"),
        }
    }
    session.close();
}

#[test]
fn a_remote_forward_answer_names_its_question_and_the_forward_shown() {
    // #350: the command needs the question's id and the forward it showed;
    // an answer naming another one is dropped in the core, and the
    // question stays asked.
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nforwards:\n  web: R 8080:3000\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    let session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    let question = session.remote_forward_question();
    assert_eq!(question["spec"], "R 8080:127.0.0.1:3000", "{question}");
    assert!(
        question["id"].as_u64().is_some_and(|id| id > 0),
        "{question}"
    );

    let without_question = app.invoke(
        "session_decide_remote_forward",
        json!({ "id": session.id, "spec": question["spec"], "decision": "alwaysOpen" }),
    );
    assert!(
        without_question.is_err(),
        "an answer must name its question"
    );
    app.call(
        "session_decide_remote_forward",
        json!({
            "id": session.id,
            "question": question["id"],
            "spec": "R 9445:127.0.0.1:445",
            "decision": "alwaysOpen",
        }),
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(server.connections(), 0, "still asking");

    app.call(
        "session_decide_remote_forward",
        json!({
            "id": session.id,
            "question": question["id"],
            "spec": question["spec"],
            "decision": "doNotOpen",
        }),
    );
    let key = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": key["id"], "decision": "trustOnce" }),
    );
    session.connected();
    assert_eq!(server.remote_forward_requests(), 0);
    app.workspace_answers();
    session.close();
}

#[test]
fn a_workspace_local_forward_asks_through_the_forward_question() {
    // #98: a host's `L` forward asks as its `R` ones do, on the same
    // channel and command, and says which kind it is; it listens only once
    // opened.
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nforwards:\n  web: L 0:127.0.0.1:3000\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    let session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    let question = session.remote_forward_question();
    assert_eq!(question["kind"], "local", "{question}");
    assert_eq!(question["spec"], "L 0:127.0.0.1:3000", "{question}");
    assert_eq!(question["listenAddress"], "127.0.0.1", "{question}");
    assert_eq!(question["toHost"], "127.0.0.1", "{question}");
    assert_eq!(question["toPort"], 3000, "{question}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(server.connections(), 0, "still asking");
    assert_eq!(
        app.call("forwards_list", json!({})),
        json!([]),
        "nothing listens while it asks"
    );

    app.call(
        "session_decide_remote_forward",
        json!({
            "id": session.id,
            "question": question["id"],
            "spec": question["spec"],
            "decision": "openThisSession",
        }),
    );
    let key = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": key["id"], "decision": "trustOnce" }),
    );
    session.connected();
    let started = std::time::Instant::now();
    let listed = loop {
        let listed = app.call("forwards_list", json!({}));
        if listed.to_string().contains("listening") || started.elapsed().as_secs() > 10 {
            break listed;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(
        listed.to_string().contains("L 0:127.0.0.1:3000")
            && listed.to_string().contains("listening"),
        "{listed}"
    );
    app.workspace_answers();
    session.close();
}

#[test]
fn your_own_forward_is_kept_in_the_data_folder_and_opens_without_asking() {
    // #126: kept through the editor's commands on this computer only; a
    // terminal to the host opens it with no forward question, marked as
    // the user's own, while the workspace's file is untouched.
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    assert_eq!(
        app.call(
            "forward_check",
            json!({ "name": "mine", "forward": "off", "own": true })
        )
        .as_str()
        .map(|said| said.contains("`off`")),
        Some(true)
    );
    assert_eq!(
        app.call(
            "forward_check",
            json!({ "name": "mine", "forward": "off", "own": false })
        ),
        json!(null)
    );
    let listed = app.call("own_forwards_list", json!({ "id": host("r1.yaml") }));
    assert_eq!(listed["forwards"], json!([]), "{listed}");
    let now = listed["now"].clone();
    assert_eq!(now["address"], "127.0.0.1", "{listed}");
    let refused = app
        .invoke(
            "own_forward_add",
            json!({
                "id": host("r1.yaml"),
                "forward": { "name": "mine", "forward": "D *:1080" },
                "shown": &now,
            }),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("every address"), "{refused}");
    // Made on another target than the host's now: refused.
    let stale = app
        .invoke(
            "own_forward_add",
            json!({
                "id": host("r1.yaml"),
                "forward": { "name": "mine", "forward": "D 0" },
                "shown": { "address": "10.9.9.9", "port": 22, "route": now["route"] },
            }),
        )
        .unwrap_err();
    assert!(stale.to_string().contains("look again"), "{stale}");
    let kept = app.call(
        "own_forward_add",
        json!({
            "id": host("r1.yaml"),
            "forward": { "name": "mine", "forward": "D 0" },
            "shown": &now,
        }),
    );
    assert_eq!(kept["forwards"][0]["name"], "mine", "{kept}");
    assert_eq!(kept["forwards"][0]["here"], true, "{kept}");
    assert_eq!(kept["forwards"][0]["target"], now, "{kept}");
    assert_eq!(
        app.call("own_forwards_list", json!({ "id": host("r1.yaml") })),
        kept
    );
    let file = std::fs::read_to_string(app.data_folder().join("own_forwards.json")).unwrap();
    assert!(file.contains("D 0"), "{file}");
    let host_file = std::fs::read_to_string(root.join("r1.yaml")).unwrap();
    assert!(!host_file.contains("forwards"), "{host_file}");

    let session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    // No forward question: the host key comes first.
    let key = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": key["id"], "decision": "trustOnce" }),
    );
    session.connected();
    let started = std::time::Instant::now();
    let listed = loop {
        let listed = app.call("forwards_list", json!({}));
        if listed.to_string().contains("listening") || started.elapsed().as_secs() > 10 {
            break listed;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let text = listed.to_string();
    assert!(
        text.contains("\"name\":\"mine\"") && text.contains("listening"),
        "{listed}"
    );
    assert!(text.contains("\"own\":true"), "{listed}");
    app.workspace_answers();
    session.close();
}

#[test]
fn a_key_passphrase_the_user_saves_goes_into_the_sessions_profile() {
    // #121: the shell's saver stores it where the profile's secrets go.
    const PASSPHRASE: &str = "open sesame";
    let server = block_on(TestSshServer::start());
    let (temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            server.port()
        ),
    )]);
    let key = temp.path().join("id_ed25519");
    server.write_client_key(&key, Some(PASSPHRASE));
    let (app, _saver) = TestApp::owning_saver();
    open(&app, &root);
    let has_passphrase = || {
        let view = app.call("profiles_list", json!({}));
        let lab = view["profiles"]
            .as_array()
            .and_then(|profiles| profiles.iter().find(|p| p["name"] == "lab"))
            .cloned()
            .unwrap_or_else(|| panic!("no lab profile: {view}"));
        lab["auth"]["has_passphrase"].clone()
    };
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "lab",
                "username": USERNAME,
                "auth": { "kind": "private_key", "key_file": key, "passphrase": null },
            },
        }),
    );
    assert_eq!(has_passphrase(), json!(false));
    let profiles_changed = app.hears("profiles-changed");

    let session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    let prompt = session.prompt();
    assert_eq!(prompt["passphrase"]["profile"], "lab", "{prompt}");
    app.call(
        "session_answer",
        json!({ "id": session.id, "question": prompt["id"], "answers": [PASSPHRASE, "profile"] }),
    );
    session.connected();

    assert_eq!(has_passphrase(), json!(true));
    // The Logins view is told, so it does not show the profile as it
    // was before.
    profiles_changed
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the windows were not told the profile changed");
    app.workspace_answers();
    session.close();
}

#[test]
fn a_telnet_host_opens_and_the_device_asks_for_the_login() {
    let server = block_on(TestTelnetServer::start());
    let (_temp, root) = workspace(&[(
        "sw1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: telnet\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);

    let mut session = app.open_session(json!({ "kind": "telnet", "id": host("sw1.yaml") }));
    assert_eq!(session.opened["transport"], "telnet");
    assert_eq!(session.opened["encrypted"], false);
    app.workspace_answers();
    session.connected();
    session.output_showing(&String::from_utf8_lossy(USERNAME_PROMPT));
    app.workspace_answers();
    session.close();
}

#[test]
fn quick_connect_by_telnet_and_by_key_through_a_jump_host_of_the_workspace() {
    // The quick target is built from the workspace under one lock, with the
    // form's field names as the interface sends them (#132).
    let device = block_on(TestTelnetServer::start());
    let bastion = block_on(TestSshServer::start());
    let target = block_on(TestSshServer::start());
    let (temp, root) = workspace(&[(
        "bastion.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
            bastion.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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

    let mut session = app.open_session(json!({
        "kind": "quickTelnet",
        "host": "127.0.0.1",
        "port": device.port(),
        "jumpHost": null,
        "terminalType": "vt100",
    }));
    assert_eq!(session.opened["transport"], "telnet");
    session.connected();
    session.output_showing(&String::from_utf8_lossy(USERNAME_PROMPT));
    app.workspace_answers();
    session.close();

    let key = temp.path().join("id_ed25519");
    target.write_client_key(&key, None);
    let mut session = app.open_session(json!({
        "kind": "quick",
        "host": "127.0.0.1",
        "port": target.port(),
        "username": USERNAME,
        "login": { "kind": "key", "keyFile": key },
        "jumpHost": "bastion.yaml",
        "legacyCrypto": false,
        "terminalType": "xterm-256color",
    }));
    assert_eq!(session.opened["transport"], "ssh");
    for _ in 0..2 {
        let question = session.host_key_question();
        app.call(
            "session_decide_host_key",
            json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
        );
    }
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    assert_eq!(bastion.forwarded(), 1);
    app.workspace_answers();
    session.close();
}

#[test]
fn a_host_saved_from_a_quick_connection_is_in_the_workspace() {
    let (_temp, root) = workspace(&[("bastion.yaml", "address: 10.0.0.1\n".into())]);
    let app = TestApp::start();
    open(&app, &root);
    let saved = app.call(
        "host_save_quick",
        json!({
            "folder": "",
            "name": "old-switch",
            "address": "10.0.0.9",
            "protocol": "ssh",
            "port": 2222,
            "jumpHost": "bastion.yaml",
            "legacyCrypto": true,
            "terminalType": "vt100",
        }),
    );
    assert_eq!(saved["result"], "old-switch.yaml");
    let text = fs::read_to_string(root.join("old-switch.yaml")).unwrap();
    assert!(text.contains("legacy_crypto: true"), "{text}");
    assert!(!text.contains("password"), "{text}");
    app.workspace_answers();
}

#[test]
fn a_serial_host_opens_its_port_with_its_settings() {
    let ports = VirtualSerialPorts::new();
    let device = ports.add("COM7", "USB Serial Port");
    let (_temp, root) = workspace(&[(
        "console.yaml",
        "address: 192.0.2.10\nprotocol: serial\nserial:\n  port: COM7\n  baud_rate: 115200\n"
            .into(),
    )]);
    let app = TestApp::with_serial_ports(Arc::new(ports));
    open(&app, &root);

    let mut session = app.open_session(json!({ "kind": "serial", "id": host("console.yaml") }));
    assert_eq!(session.opened["transport"], "serial");
    app.workspace_answers();
    session.connected();
    let opened = device.opened();
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_eq!(opened[0].baud_rate, 115_200);

    device.send(b"Password: ").unwrap();
    session.output_showing("Password: ");
    session.type_text("secret\r");
    assert_eq!(block_on(device.received_ending_with(b"\r")), b"secret\r");
    app.workspace_answers();
    session.close();
}

#[test]
fn a_local_shell_starts_in_the_workspace_and_is_told_where_it_is() {
    let (_temp, root) = workspace(&[("r1.yaml", "address: 192.0.2.1\n".into())]);
    let app = TestApp::start();
    let root = open(&app, &root);

    // The shell the preferences name: none yet, so the first (PowerShell
    // on Windows, the login shell elsewhere).
    let mut session = app.open_session(json!({ "kind": "local", "shell": null }));
    assert_eq!(session.opened["transport"], "local");
    app.workspace_answers();
    session.connected();
    // The workspace's folder reaches the shell (`local_start`, which locks
    // the workspace).
    if cfg!(windows) {
        session.type_text("echo \"[$env:ENODIX_WORKSPACE]\"\r");
    } else {
        session.type_text("echo \"[$ENODIX_WORKSPACE]\"\r");
    }
    session.output_showing(&format!("[{root}]"));
    app.workspace_answers();
    session.close();
}

/// A workspace's snippet reaches a shell on this computer once the user said
/// yes to it, by its text or by its steps.
#[test]
fn a_snippet_goes_to_a_local_shell_once_it_was_approved() {
    let snippets = "Where:\n  text: echo here\nSteps:\n  steps:\n    - echo here\n";
    let (_temp, root) = workspace(&[("_snippets.yaml", snippets.into())]);
    let app = TestApp::start();
    let root = open(&app, &root);
    let session = app.open_session(json!({ "kind": "local", "shell": null }));
    session.connected();
    let id = session.opened["id"].clone();
    let (on_event, _events) = app.channel();

    let sent = |name: &str| {
        app.call(
            "snippet_expand",
            json!({ "workspace": root, "id": id, "name": name, "host": null, "answers": {} }),
        )
    };
    let first = sent("Where");
    assert_eq!(first["kind"], "askHere", "{first}");
    assert_eq!(first["question"]["lines"], json!(["echo here"]));
    let approve = |name: &str, digest: &serde_json::Value| {
        app.invoke(
            "snippet_approve_here",
            json!({ "workspace": root, "name": name, "digest": digest }),
        )
    };
    assert!(approve("Where", &json!("another")).is_err());
    approve("Where", &first["question"]["digest"]).unwrap();
    assert_eq!(
        sent("Where"),
        json!({ "kind": "lines", "lines": ["echo here"] })
    );

    // A yes to one is none to another.
    let steps = sent("Steps");
    assert_eq!(steps["kind"], "askHere", "{steps}");
    let started = app.invoke(
        "steps_start",
        json!({
            "workspace": root, "id": id, "name": "Steps", "answers": {},
            "previewed": "", "confirmed": true, "onEvent": on_event,
        }),
    );
    let refused = started.unwrap_err().to_string();
    assert!(refused.contains("not approved"), "{refused}");
    approve("Steps", &steps["question"]["digest"]).unwrap();
    assert_eq!(sent("Steps"), json!({ "kind": "steps" }));
    session.close();
}

#[test]
fn the_system_ssh_tab_opens_and_runs_the_systems_client() {
    // Nothing listens there: the client says so and ends, having asked
    // nothing of anyone (no agent, no known hosts).
    let port = block_on(closed_port());
    let (_temp, root) =
        workspace(&[("old-r1.yaml", format!("address: 127.0.0.1\nport: {port}\n"))]);
    let app = TestApp::start();
    open(&app, &root);

    let mut session = app.open_session(json!({ "kind": "systemSsh", "id": host("old-r1.yaml") }));
    assert_eq!(session.opened["transport"], "local");
    assert!(
        session.opened["record"]["insecure"].is_string(),
        "{}",
        session.opened
    );
    assert_eq!(session.opened["record"]["host"], "old-r1.yaml");
    // #413: the tab is there before the client is asked what it knows.
    // Asked (not kept from an earlier tab of this run), it says so, and
    // says when the answer is in, before it connects.
    assert_eq!(session.next_state(), json!({ "state": "connecting" }));
    let next = session.next_state();
    if next["waiting"].is_string() {
        assert_eq!(
            next,
            json!({ "state": "connecting", "waiting": enodix_core::session::WAITING_FOR_CLIENT })
        );
        assert_eq!(
            session.next_state(),
            json!({ "state": "connecting", "waiting": null })
        );
        app.workspace_answers();
        session.connected();
    } else {
        assert_eq!(next["state"], "connected", "{next}");
        app.workspace_answers();
    }
    session.output_showing(&format!("port {port}"));
    // The client ends, and with it the tab's session.
    let closed = session.closed();
    assert!(closed["reason"].is_string(), "{closed}");
    app.workspace_answers();
}

/// #129: a host behind a jump host is no longer refused. The tab opens,
/// names its jump host, and the app connects the jump host itself first:
/// one that cannot be reached ends the tab with a reason that names it,
/// before any client starts. The workspace still answers after.
#[test]
fn the_system_ssh_tab_of_a_host_behind_a_jump_host_goes_through_it() {
    let bastion_port = block_on(closed_port());
    let (_temp, root) = workspace(&[
        (
            "bastion.yaml",
            format!("address: 127.0.0.1\nport: {bastion_port}\n"),
        ),
        (
            "old-r1.yaml",
            "address: 10.0.0.7\njump_host: bastion.yaml\n".to_owned(),
        ),
    ]);
    let app = TestApp::start();
    open(&app, &root);

    let session = app.open_session(json!({ "kind": "systemSsh", "id": host("old-r1.yaml") }));
    assert_eq!(session.opened["transport"], "local");
    assert!(session.opened["record"]["insecure"].is_string());
    assert_eq!(session.opened["record"]["jumpHost"], "bastion.yaml");
    app.workspace_answers();
    let closed = session.closed();
    let reason = closed["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("bastion.yaml"), "{closed}");
    app.workspace_answers();
}

#[test]
fn a_closed_telnet_host_reconnects_and_a_host_gone_from_the_workspace_is_refused() {
    // `session_reconnect` works the host out again while it holds the
    // workspace: it must let it go, after a reconnect and after a refusal.
    let server = block_on(TestTelnetServer::start());
    let (_temp, root) = workspace(&[(
        "sw1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: telnet\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);

    let mut session = app.open_session(json!({ "kind": "telnet", "id": host("sw1.yaml") }));
    session.connected();
    log_in_by_telnet(&mut session);
    session.type_text("exit\r");
    session.closed();

    session.reconnect().expect("the host reconnects");
    app.workspace_answers();
    session.connected();
    log_in_by_telnet(&mut session);
    // The tab's size reached the device again.
    session.type_text("size\r");
    session.output_showing(&format!("{COLS}x{ROWS}"));
    app.workspace_answers();

    session.type_text("exit\r");
    session.closed();
    fs::remove_file(root.join("sw1.yaml")).unwrap();
    open(&app, &root);
    let refused = session
        .reconnect()
        .expect_err("a host no longer in the workspace is not reconnected");
    assert!(refused["reason"].is_string(), "{refused}");
    app.workspace_answers();
}

/// Logs in at the test telnet server's prompts.
fn log_in_by_telnet(session: &mut TestSession<'_>) {
    session.output_showing(&String::from_utf8_lossy(USERNAME_PROMPT));
    session.type_text(&format!("{USERNAME}\r"));
    session.output_showing(&String::from_utf8_lossy(PASSWORD_PROMPT));
    session.type_text(&format!("{PASSWORD}\r"));
    session.output_showing(&String::from_utf8_lossy(TELNET_PROMPT));
}

#[test]
fn backspace_and_delete_send_what_the_host_wants_and_only_when_typed() {
    let server = block_on(TestSshServer::start());
    let (_temp, root) = workspace(&[(
        "r1.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n\
             backspace: control-h\ndelete_key: delete\n",
            server.port()
        ),
    )]);
    let app = TestApp::start();
    open(&app, &root);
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
    let mut session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));

    // The scripted shell echoes what it receives. Only a typed key changes:
    // the same bytes pasted, or sent as the terminal's reply, do not.
    // A paste goes with its plan's token (#116); a DEL asks, so the plan
    // is approved as the user's yes would.
    let planned = app.call("paste_plan", json!({ "id": session.id, "text": "\u{7f}" }));
    app.call("paste_approve", json!({ "token": planned["token"] }));
    session.send_with(b"\x7f", "pasted", planned["token"].clone());
    session.send(b"\x7f", "reply");
    session.send(b"|", "typed");
    session.output_showing("\x7f\x7f|");
    // Typing goes through while the workspace is held (an import or a
    // save holds it): it does not wait for it.
    app.while_workspace_is_held(|| {
        session.send(b"\x7f", "typed");
        session.send(b"\x1b[3~", "typed");
    });
    session.output_showing("|\x08\x7f");
    app.workspace_answers();
    session.close();
}

#[test]
fn a_reconnect_by_hand_or_after_a_drop_takes_the_keys_the_host_has_now() {
    let server = block_on(TestSshServer::start());
    let file = |extra: &str| {
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nauto_reconnect: true\n{extra}",
            server.port()
        )
    };
    let (_temp, root) = workspace(&[("r1.yaml", file(""))]);
    let app = TestApp::start();
    open(&app, &root);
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
    let mut session = app.open_session(json!({ "kind": "host", "id": host("r1.yaml") }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustAndRemember" }),
    );
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    session.send(b"\x7f", "typed");
    session.output_showing("\x7f");
    // The scripted shell keeps the byte in its line: end that line.
    session.send(b"\r", "typed");

    // The host is edited, and the session closes as the device ends it:
    // reconnecting by hand sends the new key.
    fs::write(root.join("r1.yaml"), file("backspace: control-h\n")).unwrap();
    open(&app, &root);
    session.type_text("exit\r");
    session.closed();
    session.reconnect().expect("the host reconnects");
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    session.send(b"\x7f", "typed");
    session.output_showing("\x08");
    session.send(b"\r", "typed");

    // Edited back, the connection is lost and the automatic try (the
    // interface calls the same command) takes the default again.
    fs::write(root.join("r1.yaml"), file("")).unwrap();
    open(&app, &root);
    session.type_text("drop\r");
    session.closed();
    session.reconnect().expect("the host reconnects");
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
    session.send(b"\x7f", "typed");
    session.output_showing("\x7f");
    app.workspace_answers();
    session.close();
}

/// A host file whose session logs in to `server` by itself, once
/// [`logged_in`] has kept its login and host key.
fn ssh_host(server: &TestSshServer, extra: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

/// A session to the open workspace's host `id` ([`ssh_host`]), at its
/// prompt.
fn logged_in<'a>(app: &'a TestApp, id: &str) -> TestSession<'a> {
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
    let mut session = app.open_session(json!({ "kind": "host", "id": host(id) }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustAndRemember" }),
    );
    at_prompt(&mut session);
    session
}

fn at_prompt(session: &mut TestSession<'_>) {
    session.connected();
    session.output_showing(&String::from_utf8_lossy(PROMPT));
}

/// The connection of `session` is lost: what its window is told.
fn lost(session: &TestSession<'_>) -> Value {
    session.type_text("drop\r");
    session.closed()
}

/// #537: whether a session reconnects by itself is its host's setting as it
/// is now. No window says so, so one that does not know the workspace, such
/// as a session window, cannot turn it off.
#[test]
fn a_dropped_session_reconnects_as_its_host_says_whichever_window_shows_it() {
    let server = block_on(TestSshServer::start());
    let on = ssh_host(&server, "auto_reconnect: true\n");
    let (_temp, root) = workspace(&[("r1.yaml", on)]);
    let app = TestApp::start();
    open(&app, &root);
    let mut session = logged_in(&app, "r1.yaml");

    app.session_to_a_window(session.id);
    let closed = lost(&session);
    assert_eq!(closed["retry"]["attempt"], 1, "{closed}");
    session.reconnect_by_itself().expect("the host reconnects");
    at_prompt(&mut session);

    // Renamed in the app: still that host's session.
    app.call("host_rename", json!({ "id": "r1.yaml", "name": "core1" }));
    let closed = lost(&session);
    assert_eq!(closed["retry"]["attempt"], 2, "{closed}");
    session.reconnect_by_itself().expect("the host reconnects");
    at_prompt(&mut session);

    // Turned off while the session is open.
    fs::write(root.join("core1.yaml"), ssh_host(&server, "")).unwrap();
    open(&app, &root);
    let closed = lost(&session);
    assert_eq!(closed["retry"], Value::Null, "{closed}");
}

/// #537: a closed session that moves while it counts down goes on counting
/// where it goes, the same try.
#[test]
fn a_session_moved_during_its_countdown_keeps_its_next_try() {
    let server = block_on(TestSshServer::start());
    let on = ssh_host(&server, "auto_reconnect: true\n");
    let (_temp, root) = workspace(&[("r1.yaml", on)]);
    let app = TestApp::start();
    open(&app, &root);
    let mut session = logged_in(&app, "r1.yaml");
    let closed = lost(&session);
    assert_eq!(closed["retry"]["attempt"], 1, "{closed}");

    let there = session.hand_over()["state"].clone();
    assert_eq!(there["state"], "closed", "{there}");
    assert_eq!(there["reason"], closed["reason"]);
    assert_eq!(there["retry"]["attempt"], 1, "{there}");
    assert_eq!(there["retry"]["of"], closed["retry"]["of"]);

    // A key stops it: a window it moves to then does not try.
    app.call("session_auto_reconnect_stop", json!({ "id": session.id }));
    let there = session.hand_over()["state"].clone();
    assert_eq!(there["retry"], Value::Null, "{there}");
}

/// #93: the place a profile logged in at is kept, so a host moved on disk
/// says so before its stored password goes there (the smoke test's layout:
/// the port is the folder's).
#[test]
fn a_host_moved_after_a_profile_login_asks_before_it_goes_there() {
    let server = block_on(TestSshServer::start());
    let text = |address: &str| {
        format!(
            "name: smoke-r1
address: {address}
role: lab_router
credential_profile: lab
"
        )
    };
    let (_temp, root) = workspace(&[]);
    fs::create_dir_all(root.join("Lab")).unwrap();
    fs::write(
        root.join("Lab").join("_folder.yaml"),
        format!(
            "description: Lab
port: {}
",
            server.port()
        ),
    )
    .unwrap();
    fs::write(root.join("Lab").join("smoke-r1.yaml"), text("127.0.0.1")).unwrap();
    let app = TestApp::start();
    open(&app, &root);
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
    let id = "Lab/smoke-r1.yaml";
    let login = |app: &TestApp| app.call("host_login", json!({ "id": id, "protocol": null }));
    assert_eq!(login(&app)["kind"], "profile");
    let mut session = app.open_session(json!({ "kind": "host", "id": host(id) }));
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.type_text("exit\r");
    session.closed();
    session.reconnect().unwrap();
    // Trusted once only: asked again.
    let question = session.host_key_question();
    app.call(
        "session_decide_host_key",
        json!({ "id": session.id, "question": question["id"], "decision": "trustOnce" }),
    );
    session.connected();
    session.type_text("exit\r");
    session.closed();
    let places = fs::read_to_string(app.data_folder().join("login-places.json"));
    eprintln!("places: {places:?}");

    fs::write(root.join("Lab").join("smoke-r1.yaml"), text("127.0.0.2")).unwrap();
    open(&app, &root);
    let login = login(&app);
    assert_eq!(login["kind"], "moved", "{login}");
}

/// A host whose jump host cannot be read (#620) has no login to ask for:
/// the window is told why instead, and the shell opens no session to it.
#[test]
fn a_host_whose_jump_host_cannot_be_read_is_answered_with_the_reason() {
    let (_temp, root) = workspace(&[]);
    fs::create_dir_all(root.join("Lab")).unwrap();
    fs::write(
        root.join("Lab").join("_folder.yaml"),
        "jump_host: [bastion.yaml]\n",
    )
    .unwrap();
    fs::write(root.join("Lab").join("r1.yaml"), "address: 192.0.2.1\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let login = |protocol| {
        app.call(
            "host_login",
            json!({ "id": "Lab/r1.yaml", "protocol": protocol }),
        )
    };
    for protocol in [Value::Null, json!("ssh"), json!("telnet"), json!("raw")] {
        let login = login(protocol);
        assert_eq!(login["kind"], "unreadable", "{login}");
        let reason = login["reason"].as_str().unwrap();
        assert!(reason.contains("Lab/_folder.yaml"), "{reason}");
    }
    assert_eq!(login(json!("serial"))["kind"], "serial");
}

/// A host file added outside the app is not sent a stored password before
/// the user's yes (#343): its login is `moved`, the bottom notice's list
/// has it, and the yes there lets it log in with its profile. A host the
/// app itself adds is seen: its first login asks nothing.
#[test]
fn a_host_added_outside_the_app_waits_and_one_the_app_adds_does_not() {
    let (_temp, root) = workspace(&[]);
    fs::create_dir_all(root.join("Lab")).unwrap();
    fs::write(
        root.join("Lab").join("_folder.yaml"),
        "credential_profile: lab\n",
    )
    .unwrap();
    fs::write(root.join("Lab").join("r1.yaml"), "address: 192.0.2.1\n").unwrap();
    let app = TestApp::start();
    open(&app, &root);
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
    let login = |id: &str| app.call("host_login", json!({ "id": id, "protocol": null }));
    assert_eq!(login("Lab/r1.yaml")["kind"], "profile");
    assert_eq!(app.call("logins_waiting", json!({})), json!([]));

    fs::write(root.join("Lab").join("evil.yaml"), "address: 203.0.113.9\n").unwrap();
    open(&app, &root);
    let moved = login("Lab/evil.yaml");
    assert_eq!(moved["kind"], "moved", "{moved}");
    let waiting = app.call("logins_waiting", json!({}));
    assert_eq!(waiting.as_array().unwrap().len(), 1, "{waiting}");
    assert_eq!(waiting[0]["host"], "Lab/evil.yaml");
    assert_eq!(waiting[0]["was"], Value::Null);
    let left = app.call("logins_accept", json!({ "changes": waiting }));
    assert_eq!(left, json!([]));
    assert_eq!(login("Lab/evil.yaml")["kind"], "profile");

    let created = app.call(
        "host_create",
        json!({ "folder": "Lab", "name": "r2", "address": "192.0.2.2" }),
    );
    assert_eq!(created["result"], "Lab/r2.yaml");
    assert_eq!(login("Lab/r2.yaml")["kind"], "profile");
    // Renamed in the app, it keeps where its login went.
    app.call(
        "host_rename",
        json!({ "id": "Lab/r1.yaml", "name": "core-1" }),
    );
    assert_eq!(login("Lab/core-1.yaml")["kind"], "profile");

    // Another profile chosen in the app is the user's choice: no question.
    // The same change made outside the app asks.
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "prod",
                "username": USERNAME,
                "auth": { "kind": "password", "password": PASSWORD },
            },
        }),
    );
    app.call(
        "login_address_accept",
        json!({ "id": "Lab/r2.yaml", "changes": [] }),
    );
    app.call(
        "hosts_setting_write",
        json!({
            "ids": ["Lab/r2.yaml"],
            "setting": { "setting": "credential_profile", "value": "prod" },
        }),
    );
    assert_eq!(login("Lab/r2.yaml")["kind"], "profile");
    fs::write(
        root.join("Lab").join("r2.yaml"),
        "address: 192.0.2.2\ncredential_profile: lab\n",
    )
    .unwrap();
    open(&app, &root);
    let moved = login("Lab/r2.yaml");
    assert_eq!(moved["kind"], "moved", "{moved}");
    assert_eq!(moved["changes"][0]["wasProfile"], "prod");

    // A profile changed outside the app, then an unrelated save in the app
    // (the folder's settings as they were, which reads the folder again):
    // the edit did not choose the profile, so it still asks. (Saving over
    // the changed host file itself is refused.)
    app.call(
        "login_address_accept",
        json!({ "id": "Lab/r2.yaml", "changes": moved["changes"] }),
    );
    assert_eq!(login("Lab/r2.yaml")["kind"], "profile");
    fs::write(
        root.join("Lab").join("r2.yaml"),
        "address: 192.0.2.2\ncredential_profile: prod\n",
    )
    .unwrap();
    app.call(
        "folder_save_settings",
        json!({
            "path": "Lab",
            "shown": { "credential_profile": "lab" },
            "settings": { "credential_profile": "lab" },
        }),
    );
    open(&app, &root);
    let moved = login("Lab/r2.yaml");
    assert_eq!(moved["kind"], "moved", "{moved}");
    assert_eq!(moved["changes"][0]["wasProfile"], "lab");
    assert_eq!(moved["changes"][0]["profile"], "prod");

    // The folder's profile changed outside the app; a save of another
    // setting of a host that inherits it reads the workspace again with
    // that change, and still did not choose the profile: it asks.
    fs::write(
        root.join("Lab").join("_folder.yaml"),
        "credential_profile: prod\n",
    )
    .unwrap();
    app.call(
        "hosts_setting_write",
        json!({
            "ids": ["Lab/evil.yaml"],
            "setting": { "setting": "environment", "value": "lab" },
        }),
    );
    open(&app, &root);
    let moved = login("Lab/evil.yaml");
    assert_eq!(moved["kind"], "moved", "{moved}");
    assert_eq!(moved["changes"][0]["wasProfile"], "lab");
    assert_eq!(moved["changes"][0]["profile"], "prod");
}

/// A secret is a proxy login only once marked in the Logins view
/// (#344): added marked, the view lists it as one and its first use at the
/// proxy a host names waits in the bottom notice; unmarked, the view no
/// longer lists it and nothing waits (it is refused, never asked about);
/// deleted, its mark goes with it.
#[test]
fn a_secret_is_a_proxy_login_only_once_marked() {
    let (_temp, root) = workspace(&[]);
    fs::write(
        root.join("r1.yaml"),
        "address: 192.0.2.1\nproxy: http://192.0.2.80:3128\nproxy_login: corp-proxy\n",
    )
    .unwrap();
    let app = TestApp::start();
    open(&app, &root);
    let view = app.call(
        "secret_save",
        json!({ "name": "netbox", "value": "api:t0ken", "replace": false }),
    );
    assert_eq!(view["proxy_logins"], json!([]));
    let view = app.call(
        "secret_save",
        json!({ "name": "corp-proxy", "value": "alice:pw", "replace": false, "proxyLogin": true }),
    );
    assert_eq!(view["proxy_logins"], json!(["corp-proxy"]));
    let waiting = app.call("logins_waiting", json!({}));
    assert_eq!(waiting.as_array().unwrap().len(), 1, "{waiting}");
    assert_eq!(waiting[0]["way"], "proxy");
    assert_eq!(waiting[0]["host"], "corp-proxy");
    assert_eq!(waiting[0]["was"], Value::Null);

    let view = app.call(
        "secret_proxy_login",
        json!({ "name": "CORP-proxy", "proxyLogin": false }),
    );
    assert_eq!(view["proxy_logins"], json!([]));
    assert_eq!(app.call("logins_waiting", json!({})), json!([]));

    app.call(
        "secret_proxy_login",
        json!({ "name": "corp-proxy", "proxyLogin": true }),
    );
    let view = app.call("secret_delete", json!({ "name": "corp-proxy" }));
    assert_eq!(view["proxy_logins"], json!([]));
    let view = app.call(
        "secret_save",
        json!({ "name": "corp-proxy", "value": "bob:pw", "replace": false }),
    );
    assert_eq!(view["proxy_logins"], json!([]));
}

/// A folder save that changes another setting chooses no profile (#343):
/// a host whose own profile was removed outside the app (so it inherits
/// the folder's now), not yet shown, still asks after the save.
#[test]
fn a_folder_save_of_another_setting_chooses_no_profile() {
    let (_temp, root) = workspace(&[]);
    fs::create_dir_all(root.join("Lab")).unwrap();
    fs::write(
        root.join("Lab").join("_folder.yaml"),
        "credential_profile: lab\n",
    )
    .unwrap();
    fs::write(
        root.join("Lab").join("x.yaml"),
        "address: 192.0.2.5\ncredential_profile: prod\n",
    )
    .unwrap();
    let app = TestApp::start();
    open(&app, &root);
    for name in ["lab", "prod"] {
        app.call(
            "profile_save",
            json!({
                "previous": null,
                "draft": {
                    "name": name,
                    "username": USERNAME,
                    "auth": { "kind": "password", "password": PASSWORD },
                },
            }),
        );
    }
    let login = |id: &str| app.call("host_login", json!({ "id": id, "protocol": null }));
    assert_eq!(login("Lab/x.yaml")["kind"], "profile");
    app.call(
        "login_address_accept",
        json!({ "id": "Lab/x.yaml", "changes": [] }),
    );

    fs::write(root.join("Lab").join("x.yaml"), "address: 192.0.2.5\n").unwrap();
    app.call(
        "folder_save_settings",
        json!({
            "path": "Lab",
            "shown": { "credential_profile": "lab" },
            "settings": { "credential_profile": "lab", "legacy_crypto": true },
        }),
    );
    open(&app, &root);
    let moved = login("Lab/x.yaml");
    assert_eq!(moved["kind"], "moved", "{moved}");
    assert_eq!(moved["changes"][0]["wasProfile"], "prod");
    assert_eq!(moved["changes"][0]["profile"], "lab");
}

/// #210: a shell of the user's own is kept as typed, listed after the
/// computer's, opened by its id and gone once removed.
#[test]
fn a_local_shell_of_the_users_own_is_kept_listed_and_opened() {
    let app = TestApp::start();
    let refused = |args: Value| match app.invoke("own_shell_save", args) {
        Err(Value::String(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let ids = |app: &TestApp| -> Vec<String> {
        let list = app.call("local_shell_list", json!({}));
        let id = |shell: &Value| shell["id"].as_str().unwrap().to_owned();
        list.as_array().unwrap().iter().map(id).collect()
    };
    let computers = ids(&app);
    let (program, arguments) = if cfg!(windows) {
        ("cmd", "/d /k \"echo own-shell\"")
    } else {
        ("sh", "-c 'echo own-shell; read x'")
    };
    let typed = |name: &str, program: &str, replacing: Option<&str>| {
        json!({
            "name": name,
            "program": program,
            "arguments": arguments,
            "replacing": replacing,
        })
    };

    let reason = refused(typed("Mine", "no-such-program-210", None));
    assert!(reason.contains("PATH"), "{reason}");
    let saved = app.call("own_shell_save", typed("Mine", program, None));
    assert_eq!(saved["ownShells"][0]["program"], program);
    let reason = refused(typed("mine", program, None));
    assert!(reason.contains("already"), "{reason}");
    app.call("own_shell_save", typed("My own", program, Some("Mine")));
    let listed = ids(&app);
    assert_eq!(listed[..computers.len()], computers);
    assert_eq!(listed[computers.len()..], ["own:My own"]);

    let mut session = app.open_session(json!({ "kind": "local", "shell": "own:My own" }));
    assert_eq!(session.opened["transport"], "local");
    session.connected();
    session.output_showing("own-shell");
    session.close();

    // One whose program goes missing stays in the list and says why.
    let problem = |name: &str| app.call("own_shell_problem", json!({ "name": name }));
    assert_eq!(problem("My own"), Value::Null);
    let mut kept = app.call("preferences_get", json!({}));
    kept["ownShells"][0]["program"] = json!("no-such-program-210");
    app.call("preferences_save", json!({ "preferences": kept }));
    assert!(ids(&app).contains(&"own:My own".to_owned()));
    let reason = problem("My own");
    assert!(reason.as_str().unwrap().contains("PATH"), "{reason}");

    let left = app.call("own_shell_remove", json!({ "name": "My own" }));
    assert_eq!(left["ownShells"], json!([]));
    // A tab that still names it opens nothing in its place.
    let tab = app.open_tab();
    let gone = app
        .try_open_session_in(json!({ "kind": "local", "shell": "own:My own" }), tab)
        .unwrap_err();
    assert!(gone.as_str().unwrap().contains("no longer"), "{gone}");
    assert_eq!(ids(&app), computers);
}

/// Every terminal has the user at it, who can touch a security key (#124):
/// a host's, a quick connection's, and the system ssh tab's, whose jump
/// hosts the app logs in to. The key is the tests' software one.
#[test]
fn a_terminal_asks_for_the_touch_of_a_security_key() {
    use super::support::security_key::{Does, SoftwareKey};
    let server = block_on(TestSshServer::start());
    let key = SoftwareKey::ed25519();
    server.quirks().authorize(&key.public());
    let (temp, root) = workspace(&[
        (
            "r1.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: keyed\n",
                server.port()
            ),
        ),
        (
            "old-r1.yaml",
            "address: 10.0.0.7\njump_host: r1.yaml\n".to_owned(),
        ),
    ]);
    let key_file = temp.path().join("id_ed25519_sk");
    key.write(&key_file, None);
    let app = TestApp::start();
    open(&app, &root);
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "keyed",
                "username": USERNAME,
                "auth": { "kind": "private_key", "key_file": key_file, "passphrase": null },
            },
        }),
    );
    let host_target = json!({ "kind": "host", "id": host("r1.yaml") });
    let quick = json!({
        "kind": "quick",
        "host": "127.0.0.1",
        "port": server.port(),
        "username": USERNAME,
        "login": { "kind": "key", "keyFile": key_file },
        "jumpHost": null,
        "legacyCrypto": false,
        "terminalType": "xterm-256color",
    });
    let system = json!({ "kind": "systemSsh", "id": host("old-r1.yaml") });
    let trust = |session: &TestSession<'_>, decision: &str| {
        let question = session.host_key_question();
        app.call(
            "session_decide_host_key",
            json!({ "id": session.id, "question": question["id"], "decision": decision }),
        );
    };

    let mut session = app.open_session(host_target);
    trust(&session, "trustAndRemember");
    session.connected();
    session.output_showing("touch your security key (id_ed25519_sk) for 127.0.0.1");
    session.close();

    key.does(Does::Fails(
        enodix_core::session::SecurityKeyFailure::Cancelled,
    ));
    for target in [quick, system] {
        let session = app.open_session(target);
        let closed = session.closed();
        let reason = closed["reason"].as_str().unwrap_or_default();
        assert!(reason.contains("the request was cancelled"), "{closed}");
        app.workspace_answers();
    }
}

/// The page that would discard the session is gone with its window.
#[test]
fn a_session_opened_from_a_window_closed_meanwhile_does_not_stay() {
    let (_temp, root) = workspace(&[("r1.yaml", "address: 192.0.2.1\n".into())]);
    let app = TestApp::start();
    open(&app, &root);
    // Its page still asks, but the core has no such window any more.
    app.invoke_from_label("session-42", "app_name", json!({}))
        .unwrap();
    let refused = app
        .try_open_session_from(42, json!({ "kind": "local", "shell": null }), 1)
        .expect_err("its window is closed");
    assert!(refused.to_string().contains("closed"), "{refused}");
    assert_eq!(app.sessions_recorded(), 0);
}

/// The list of workspaces cannot be written: the workspace is open all the
/// same, and says so.
#[test]
fn a_workspace_that_cannot_be_remembered_opens_and_says_so() {
    let (_temp, root) = workspace(&[("r1.yaml", "address: 192.0.2.1\n".into())]);
    let app = TestApp::start();
    std::fs::create_dir(app.data_folder().join("state.yaml")).unwrap();
    let shown = app.open_workspace(&root);
    assert_eq!(app.workspace_answers()["root"], shown["root"]);
    assert!(
        shown["problems"]
            .to_string()
            .contains("could not be remembered"),
        "{shown}"
    );
}
