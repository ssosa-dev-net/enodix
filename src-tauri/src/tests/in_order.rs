//! The window's own thread waits for no change of the workspace (#494): the
//! commands that hold it run one after another on a thread of their own, and
//! what the window shows meanwhile is read as the last finished one left it.
//! The first two tests hold every command to it, the one somebody adds next
//! year included; the others call them.

use std::collections::BTreeSet;
use std::fs;
#[cfg(unix)]
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::test::{mock_builder, mock_context, noop_assets};
use tempfile::TempDir;

use super::app::{answer_of, sending, MainThread, TestApp, COMMAND_WAIT};
use super::workspace_lock::{shell_sources, Source, HOLD};
use crate::in_order::{InOrder, RUN, START};

#[test]
fn a_command_that_holds_the_workspace_never_runs_on_the_main_thread() {
    let source = Source::parse(&shell_sources());
    let holds = source.callers_of(HOLD);
    let on_the_main_thread: Vec<String> = source
        .commands()
        .into_iter()
        .filter(|(name, is_async)| {
            !is_async && holds.contains(name) && !RUN.contains(&name.as_str())
        })
        .map(|(name, _)| name)
        .collect();
    assert!(
        on_the_main_thread.is_empty(),
        "these hold the workspace on the main thread, so the window stands still while a change \
         of it is written; name them in `RUN` (`in_order.rs`), or read it with \
         `shell.workspace()`:\n{}",
        on_the_main_thread.join("\n")
    );
    // The check sees what it must.
    for command in ["host_save", "host_rename", "host_create", "folder_delete"] {
        assert!(holds.contains(command), "{command} holds the workspace");
    }
}

#[test]
fn every_command_run_in_order_is_named_as_what_it_is() {
    let commands = Source::parse(&shell_sources()).commands();
    let mut named = BTreeSet::new();
    for (names, is_async) in [(RUN, false), (START, true)] {
        for name in names {
            assert!(named.insert(name), "{name} is named twice");
            assert_eq!(
                commands.get(*name),
                Some(&is_async),
                "{name}: `RUN` names commands that are not `async`, `START` those that are"
            );
        }
    }
}

/// A workspace with one host, opened in the app.
pub fn opened() -> (TestApp, PathBuf, TempDir) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("core-sw1.yaml"), "address: 192.0.2.1\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    (app, root, temp)
}

/// What the window asks for while it is used: each answers at once, and shows
/// the workspace with only the host it had.
pub fn is_used(main: &MainThread<'_>) {
    let shown = main.call("workspace_current", json!({}));
    assert_eq!(hosts(&shown), ["core-sw1.yaml"]);
    let found = main.call("workspace_search", json!({ "query": "sw", "limit": 5 }));
    assert!(found.to_string().contains("core-sw1.yaml"), "{found}");
    let host = json!({ "kind": "host", "id": "core-sw1.yaml" });
    let settings = main.call("settings_resolve", json!({ "item": host }));
    assert!(settings.is_object(), "{settings}");
    main.call("snippet_find", json!({ "query": "" }));
    main.call("highlight_lines", json!({ "lines": ["interface is down"] }));
    main.call("paste_plan", json!({ "id": 1, "text": "show version" }));
    main.call("layout_edit", json!({ "edit": { "kind": "openTab" } }));
}

fn hosts(shown: &Value) -> Vec<&str> {
    let hosts = shown["tree"]["hosts"].as_array().expect("its hosts");
    hosts
        .iter()
        .map(|host| host["id"].as_str().expect("an id"))
        .collect()
}

fn new_host(name: &str) -> Value {
    json!({ "folder": "", "name": name, "address": "192.0.2.2" })
}

#[test]
fn the_main_thread_answers_while_an_edit_waits() {
    let (app, _, _temp) = opened();
    let main = app.main_thread();
    let creating = app.while_workspace_is_held(|| {
        let creating = main.send("host_create", new_host("core-sw2"));
        is_used(&main);
        assert_eq!(
            creating.try_recv().err(),
            Some(TryRecvError::Empty),
            "the edit still waits"
        );
        creating
    });
    let created = answer_of("host_create", &creating).expect("the host is created");
    assert_eq!(created["result"], "core-sw2.yaml");
    // Once an edit is answered, whatever is asked next finds it done.
    let shown = main.call("workspace_current", json!({}));
    assert_eq!(hosts(&shown), ["core-sw1.yaml", "core-sw2.yaml"]);
}

/// Puts at `path` what a file on a disk that does not answer looks like: a
/// named pipe, whose reader waits until something is written into it.
#[cfg(unix)]
pub fn file_that_does_not_answer(path: &std::path::Path) {
    let made = std::process::Command::new("mkfifo").arg(path).status();
    assert!(made.expect("mkfifo runs").success());
}

/// Waits until the app reads the file at `path`, one of those, and returns
/// what it is written with: the disk answers once this is dropped.
#[cfg(unix)]
pub fn once_read(path: &std::path::Path) -> fs::File {
    let (opened, reader) = std::sync::mpsc::channel();
    let path = path.to_owned();
    // The system opens it to write once somebody reads it.
    std::thread::spawn(move || opened.send(fs::OpenOptions::new().write(true).open(path)));
    reader
        .recv_timeout(COMMAND_WAIT)
        .expect("the app reads the file")
        .expect("the file opens")
}

/// A disk that does not answer in the middle of an edit: the file it reads
/// next says nothing until something is written into it.
#[cfg(unix)]
#[test]
fn the_main_thread_answers_while_the_disk_does_not() {
    let (app, root, _temp) = opened();
    let main = app.main_thread();
    let places = app
        .data_folder()
        .join(enodix_core::credentials::LOGIN_PLACES_FILE);
    let kept = fs::read_to_string(&places).unwrap();
    fs::remove_file(&places).unwrap();
    file_that_does_not_answer(&places);

    let creating = main.send("host_create", new_host("core-sw2"));
    let mut disk = once_read(&places);
    assert!(root.join("core-sw2.yaml").exists(), "the edit is under way");
    is_used(&main);
    assert_eq!(
        creating.try_recv().err(),
        Some(TryRecvError::Empty),
        "the edit still waits"
    );

    disk.write_all(kept.as_bytes()).unwrap();
    drop(disk);
    answer_of("host_create", &creating).expect("the host is created");
    let shown = main.call("workspace_current", json!({}));
    assert_eq!(hosts(&shown), ["core-sw1.yaml", "core-sw2.yaml"]);
}

#[test]
fn what_is_sent_after_an_edit_finds_it_done() {
    let (app, root, _temp) = opened();
    let main = app.main_thread();
    let sent = app.while_workspace_is_held(|| {
        // Each only works once the one before it is done.
        [
            ("host_create", new_host("core-sw2")),
            (
                "host_rename",
                json!({ "id": "core-sw2.yaml", "name": "edge-sw2" }),
            ),
            (
                "hosts_connect_plan",
                json!({ "selection": { "kind": "hosts", "ids": ["edge-sw2.yaml"] } }),
            ),
            ("host_login", json!({ "id": "edge-sw2.yaml" })),
        ]
        .map(|(command, args)| (command, main.send(command, args)))
    });
    let answers = sent.map(|(command, answered)| {
        answer_of(command, &answered)
            .unwrap_or_else(|refused| panic!("{command} was refused: {refused}"))
    });
    assert_eq!(answers[2]["hosts"], json!(["edge-sw2.yaml"]));
    assert!(root.join("edge-sw2.yaml").exists());
    assert!(!root.join("core-sw2.yaml").exists());
}

#[test]
fn quitting_waits_for_the_edits_sent() {
    let (app, root, _temp) = opened();
    let main = app.main_thread();
    let ended = app.while_workspace_is_held(|| {
        main.send("host_create", new_host("core-sw2"));
        main.send("host_create", new_host("core-sw3"));
        // One that goes on by itself once it started.
        let step = json!({ "kind": "snippet", "name": "Show version" });
        let target = json!({ "kind": "folder", "path": "" });
        let job = json!({ "name": "Versions", "step": step, "target": target });
        main.send("saved_job_save", json!({ "shown": null, "job": job }));
        // The main thread is through with both once it answers this one.
        main.call("app_name", json!({}));
        let ended = app.quit();
        assert_eq!(
            ended.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Timeout),
            "the app quits with edits unwritten"
        );
        ended
    });
    ended.recv_timeout(COMMAND_WAIT).expect("the app quits");
    for host in ["core-sw2.yaml", "core-sw3.yaml"] {
        assert!(root.join(host).exists(), "{host} was not written");
    }
    let jobs = &app.workspace_answers()["saved_jobs"];
    assert_eq!(jobs[0]["name"], "Versions", "{jobs}");
}

/// A login is read and used in one go, so that a rename or a new password
/// comes before it or after, whichever thread makes that change.
#[test]
fn what_logs_in_waits_for_the_change_under_way() {
    let (app, _, _temp) = opened();
    let main = app.main_thread();
    let tab = app.open_tab();
    let (mut open, _channels) = app.session_channels();
    // It has no login, so it is reached the way that needs none.
    open["target"] = json!({ "kind": "telnet", "id": "core-sw1.yaml" });
    open["tab"] = json!(tab);
    open["name"] = json!("core-sw1");
    open["title"] = json!("core-sw1");
    let sent = app.while_workspace_is_held(|| {
        let sent = [
            ("host_login", json!({ "id": "core-sw1.yaml" })),
            ("host_forwards_planned", json!({ "host": "core-sw1.yaml" })),
            // Which of the closed tabs may connect.
            (
                "layout_connect_restored",
                json!({ "restored": [], "named": null }),
            ),
            ("session_open", open),
        ]
        .map(|(command, args)| (command, main.send(command, args)));
        std::thread::sleep(Duration::from_millis(300));
        for (command, answered) in &sent {
            assert_eq!(
                answered.try_recv().err(),
                Some(TryRecvError::Empty),
                "{command} waits"
            );
        }
        sent
    });
    for (command, answered) in sent {
        answer_of(command, &answered)
            .unwrap_or_else(|refused| panic!("{command} was refused: {refused}"));
    }
}

#[test]
fn a_change_broken_off_by_a_fault_is_not_shown() {
    let (app, _, _temp) = opened();
    let broken = catch_unwind(AssertUnwindSafe(|| {
        app.change_workspace(|workspace| {
            *workspace = None;
            panic!("a fault, on purpose");
        })
    }));
    assert!(broken.is_err());
    // Nor does the next change start from it.
    let created = app.call("host_create", new_host("core-sw2"));
    assert_eq!(created["result"], "core-sw2.yaml");
    let shown = app.workspace_answers();
    assert_eq!(hosts(&shown), ["core-sw1.yaml", "core-sw2.yaml"]);
}

#[test]
fn one_that_fails_holds_up_none_of_the_next() {
    let handler = InOrder::default().handler(|invoke| {
        match invoke.message.command() {
            "host_create" => panic!("a fault, on purpose"),
            command => {
                let command = command.to_owned();
                invoke.resolver.resolve(command);
            }
        }
        true
    });
    let app = mock_builder()
        .invoke_handler(handler)
        .build(mock_context(noop_assets()))
        .expect("the app builds");
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("the window builds");
    let send = |command| {
        let (send, answered) = sending(window.as_ref().clone(), command, json!({}));
        send();
        answered
    };
    let refused = send("host_create");
    let next = send("host_save");
    let refused = answer_of("host_create", &refused).expect_err("it failed");
    assert!(refused.to_string().contains("host_create failed"));
    assert_eq!(answer_of("host_save", &next), Ok(json!("host_save")));
}
