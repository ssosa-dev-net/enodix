//! What a command asks of a disk that does not answer (#494): the window
//! goes on meanwhile. The disk is one file that says nothing until a test
//! lets it, in the place of the one the command reads.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use enodix_core::job::results::{RunStore, RUN_FILE};
use enodix_core::job::{JobStep, JobTarget};
use serde_json::{json, Value};
use tauri::ipc::InvokeResponse;
use tempfile::TempDir;

use super::app::{answer_of, TestApp, COMMAND_WAIT};
use super::in_order::{file_that_does_not_answer, is_used, once_read, opened};

const LAYOUTS: &str = "layouts.json";

/// Sends `command` while the disk does not answer for the file at `path`,
/// uses the window meanwhile, and returns the command's answer once the disk
/// gave what the file holds.
fn answer_from_a_slow_disk(app: &TestApp, path: &Path, command: &str, args: Value) -> Value {
    app.all_written();
    let kept = fs::read(path).unwrap();
    fs::remove_file(path).unwrap();
    file_that_does_not_answer(path);
    let main = app.main_thread();
    let answered = main.send(command, args);
    let mut disk = once_read(path);
    is_used(&main);
    assert_eq!(
        answered.try_recv().err(),
        Some(TryRecvError::Empty),
        "{command} waits for the disk"
    );
    // Whoever reads it after this finds the file as it was.
    fs::remove_file(path).unwrap();
    fs::write(path, &kept).unwrap();
    disk.write_all(&kept).unwrap();
    drop(disk);
    answer_of(command, &answered)
        .unwrap_or_else(|refused| panic!("{command} was refused: {refused}"))
}

#[test]
fn what_is_kept_on_this_computer_is_read_beside_the_window() {
    let (app, _, _temp) = opened();
    let data = app.data_folder();

    let listed =
        answer_from_a_slow_disk(&app, &data.join("state.yaml"), "workspaces_list", json!({}));
    assert_eq!(listed[0]["open"], true, "{listed}");
    let access = answer_from_a_slow_disk(
        &app,
        &data.join(enodix_core::credentials::LOGIN_PLACES_FILE),
        "workspace_folder_access",
        json!({}),
    );
    assert_eq!(access["kind"], "approved", "{access}");
    let host = json!({ "id": "core-sw1.yaml" });
    let now = app.call("own_forwards_list", host.clone())["now"].clone();
    let forward = json!({ "name": "mine", "forward": "D 0" });
    let kept = app.call(
        "own_forward_add",
        json!({ "id": host["id"], "forward": forward, "shown": now }),
    );
    let forwards = answer_from_a_slow_disk(
        &app,
        &data.join("own_forwards.json"),
        "own_forwards_list",
        host,
    );
    assert_eq!(forwards, kept);
}

/// Where the logs go is asked of the approvals once the workspace suggests a
/// folder for them.
#[test]
fn where_the_logs_go_is_read_beside_the_window() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("core-sw1.yaml"), "address: 192.0.2.1\n").unwrap();
    let logs = temp.path().join("logs");
    fs::write(
        root.join("_workspace.yaml"),
        format!("id: ws-1\nlog_folder: {}\n", logs.display()),
    )
    .unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let mut preferences = app.call("preferences_get", json!({}));
    preferences["logFileName"] = json!("{ticket}_{date}_{time}");
    app.call("preferences_save", json!({ "preferences": preferences }));
    app.call("log_folder_approve", json!({ "path": logs }));
    let approvals = app.data_folder().join("approvals.json");

    let settings = answer_from_a_slow_disk(&app, &approvals, "log_settings", json!({}));
    assert_eq!(settings["root"]["source"], "workspace", "{settings}");
    let asks = answer_from_a_slow_disk(
        &app,
        &approvals,
        "log_ticket_needed",
        json!({ "target": { "kind": "host", "id": "core-sw1.yaml" } }),
    );
    assert_eq!(asks, true);
}

/// A kept run of one host in the open workspace of an app: the run's id, and
/// the file of the host's output.
fn with_a_kept_run() -> (TestApp, String, PathBuf, TempDir) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    fs::write(root.join("core-sw1.yaml"), "address: 192.0.2.1\n").unwrap();
    let app = TestApp::start();
    app.open_workspace(&root);
    let runs = RunStore::new(app.data_folder().join("jobs"));
    let step = JobStep::ConfigBackup;
    let target = JobTarget::Folder { path: "".into() };
    let run = runs
        .keep_not_run("ws-1", &target, &step, None, "test")
        .unwrap();
    let folder = runs.root().join("ws-1").join(&run);
    let hosts = "hosts:\n- id: core-sw1.yaml\n  name: core-sw1\n  address: 192.0.2.1\n  \
                 state:\n    kind: done\n  file: output/core-sw1.txt\n";
    let text = fs::read_to_string(folder.join(RUN_FILE)).unwrap();
    assert!(text.contains("hosts: []\n"), "{text}");
    fs::write(folder.join(RUN_FILE), text.replace("hosts: []\n", hosts)).unwrap();
    let output = folder.join("output").join("core-sw1.txt");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    fs::write(&output, "hostname core-sw1\n").unwrap();
    (app, run, output, temp)
}

/// One host's output is of a size and on a disk nobody knows.
#[test]
fn a_kept_run_is_read_beside_the_window() {
    let (app, run, output, temp) = with_a_kept_run();
    let host = json!({ "run": run, "host": "core-sw1.yaml" });
    let shown = answer_from_a_slow_disk(&app, &output, "job_run_output", json!({ "output": host }));
    assert_eq!(shown, "hostname core-sw1\n");
    let hits = answer_from_a_slow_disk(
        &app,
        &output,
        "job_run_search",
        json!({ "run": run, "text": "HOSTNAME" }),
    );
    assert_eq!(hits[0]["name"], "core-sw1", "{hits}");
    let lines = answer_from_a_slow_disk(
        &app,
        &output,
        "job_compare",
        json!({ "old": host, "new": host }),
    );
    assert!(lines.to_string().contains("hostname core-sw1"), "{lines}");
    // As a table (#712): of a platform, and then of a device that answered.
    let table = json!({ "run": run, "command": null });
    let found = app.call("job_run_table", table.clone());
    assert_eq!(found["unread"][0]["name"], "core-sw1", "{found}");
    let root = temp.path().join("workspace");
    let host = "address: 192.0.2.1\nplatform: ios\n";
    fs::write(root.join("core-sw1.yaml"), host).unwrap();
    app.open_workspace(&root);
    let ports = "Interface  IP-Address  OK? Method Status  Protocol\n\
                 Gi0/1      10.0.0.1    YES NVRAM  up      up\n";
    fs::write(&output, format!("sw#sh ip int br\n{ports}sw#")).unwrap();
    let found = answer_from_a_slow_disk(&app, &output, "job_run_table", table);
    assert_eq!(found["commands"][0]["name"], "show ip interface brief");
    let row = &found["table"]["rows"][0];
    assert_eq!(row["cells"], json!(["Gi0/1", "10.0.0.1", "up", "up"]));
    let path = output.with_file_name("table.csv");
    app.call(
        "job_run_table_export",
        json!({ "run": run, "command": "show ip interface brief", "path": path }),
    );
    let saved = fs::read_to_string(&path).unwrap();
    assert!(
        saved.contains("core-sw1.yaml,Gi0/1,10.0.0.1,up,up"),
        "{saved}"
    );
}

/// The app, asked to quit while `answered`'s command writes a file, stays
/// until the disk takes it; `disk_answers` makes it do so.
fn quitting_waits_for(
    app: &TestApp,
    command: &str,
    answered: &Receiver<InvokeResponse>,
    disk_answers: impl FnOnce(),
) -> Result<Value, Value> {
    is_used(&app.main_thread());
    let ended = app.quit();
    // Longer than one that only started counts (`START_WAIT`).
    assert_eq!(
        ended.recv_timeout(Duration::from_millis(1500)),
        Err(RecvTimeoutError::Timeout),
        "the app quits while {command} writes"
    );
    assert_eq!(answered.try_recv().err(), Some(TryRecvError::Empty));
    disk_answers();
    ended.recv_timeout(COMMAND_WAIT).expect("the app quits");
    answer_of(command, answered)
}

/// Waits until the app writes the file at `path`, one of those, and returns
/// what reads it: the disk takes as much as is read.
fn once_written(path: &Path) -> fs::File {
    let (opened, writer) = channel();
    let path = path.to_owned();
    // The system opens it to read once somebody writes it.
    std::thread::spawn(move || opened.send(fs::File::open(path)));
    writer
        .recv_timeout(COMMAND_WAIT)
        .expect("the app writes the file")
        .expect("the file opens")
}

/// The file written beside `path` first, before it takes its place.
fn written_first(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.enodix-tmp", path.display()))
}

#[test]
fn the_exported_hosts_are_written_before_the_app_quits() {
    let (app, _, temp) = opened();
    let path = temp.path().join("hosts.csv");
    file_that_does_not_answer(&written_first(&path));
    let all = json!({ "name": "", "conditions": [] });
    let exported = app
        .main_thread()
        .send("hosts_export", json!({ "filter": all, "path": path }));
    let mut text = String::new();
    let answer = quitting_waits_for(&app, "hosts_export", &exported, || {
        text = fs::read_to_string(written_first(&path)).unwrap();
    });
    assert_eq!(answer.unwrap()["hosts"], 1);
    assert!(text.contains("core-sw1"), "{text}");
}

#[test]
fn a_saved_scrollback_is_written_before_the_app_quits() {
    let (app, _, temp) = opened();
    let path = temp.path().join("core-sw1.txt");
    file_that_does_not_answer(&written_first(&path));
    // More than the disk takes before it is slow.
    let text = "interface is up\n".repeat(50_000);
    let saved = app
        .main_thread()
        .send("scrollback_save", json!({ "path": path, "text": text }));
    let mut disk = once_written(&written_first(&path));
    let mut written = String::new();
    let answer = quitting_waits_for(&app, "scrollback_save", &saved, || {
        disk.read_to_string(&mut written).unwrap();
    });
    answer.unwrap();
    assert!(written == text, "{} bytes are written", written.len());
}

/// Here the copy fails in the end: what matters is that the app waits.
#[test]
fn a_run_being_copied_is_done_with_before_the_app_quits() {
    let (app, run, output, temp) = with_a_kept_run();
    fs::remove_file(&output).unwrap();
    file_that_does_not_answer(&output);
    let folder = temp.path().join("copies");
    fs::create_dir(&folder).unwrap();
    let copied = app
        .main_thread()
        .send("job_run_export", json!({ "run": run, "folder": folder }));
    let until = Instant::now() + COMMAND_WAIT;
    while !folder.join(&run).exists() {
        assert!(Instant::now() < until, "the copy does not begin");
        std::thread::sleep(Duration::from_millis(5));
    }
    let answer = quitting_waits_for(&app, "job_run_export", &copied, || {
        drop(once_read(&output));
    });
    answer.expect_err("that output is no file");
    assert!(!folder.join(&run).exists(), "half a copy is left");
}

/// A tab of the host in the main window.
fn tab(name: &str) -> Value {
    json!({ "edit": { "kind": "openTab", "saved": {
        "kind": "host", "host": "core-sw1.yaml", "protocol": "own", "name": name
    } } })
}

/// The names of the tabs that the layouts' file holds for the next start.
fn tabs_kept(file: &Path) -> String {
    let kept: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    kept["last"].to_string()
}

/// Every change to the tabs is kept, and the file can take its time.
#[test]
fn the_tabs_are_kept_beside_the_window_and_before_the_app_quits() {
    let (app, _, _temp) = opened();
    let file = app.data_folder().join(LAYOUTS);
    let main = app.main_thread();
    app.all_written();
    file_that_does_not_answer(&file);
    main.call("layout_edit", tab("first"));
    let mut disk = once_read(&file);
    is_used(&main);
    main.call("layout_edit", tab("second"));
    main.call("layout_edit", tab("third"));
    let ended = app.quit();
    assert_eq!(
        ended.recv_timeout(Duration::from_millis(500)),
        Err(RecvTimeoutError::Timeout),
        "the app quits with a change of the tabs unwritten"
    );
    fs::remove_file(&file).unwrap();
    disk.write_all(b"{}").unwrap();
    drop(disk);
    ended.recv_timeout(COMMAND_WAIT).expect("the app quits");
    let kept = tabs_kept(&file);
    for name in ["first", "second", "third"] {
        assert!(kept.contains(name), "{name}: {kept}");
    }
}

/// The tabs were closed while the ones before were still to be written: the
/// last ones there were are kept, as on a disk that is quick.
#[test]
fn closed_tabs_do_not_replace_the_ones_that_wait_to_be_kept() {
    let (app, _, _temp) = opened();
    let file = app.data_folder().join(LAYOUTS);
    let main = app.main_thread();
    app.all_written();
    file_that_does_not_answer(&file);
    let first = main.call("layout_edit", tab("first"))["created"].clone();
    let mut disk = once_read(&file);
    let second = main.call("layout_edit", tab("second"))["created"].clone();
    for opened in [first, second] {
        let close = json!({ "edit": { "kind": "closeTab", "tab": opened } });
        main.call("layout_edit", close);
    }
    fs::remove_file(&file).unwrap();
    disk.write_all(b"{}").unwrap();
    drop(disk);
    app.all_written();
    let kept = tabs_kept(&file);
    assert!(kept.contains("second"), "{kept}");
}

/// Another workspace opens once the tabs of the one left are kept, and each
/// is offered its own.
#[test]
fn a_workspace_opened_while_the_tabs_are_kept_is_offered_its_own() {
    let (app, root, temp) = opened();
    // A tab of the host in the workspace `of`, which another leaves out.
    let tab = |name: &str, of: &Path| {
        let mut edit = tab(name);
        edit["edit"]["workspace"] = json!(of);
        edit
    };
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("core-sw1.yaml"), "address: 192.0.2.9\n").unwrap();
    // Each by the folder the app says it opened: it is not the one named
    // here where the temporary folder is a link.
    let opened = |folder: &Path| {
        let shown = app.open_workspace(folder);
        PathBuf::from(shown["root"].as_str().expect("its folder"))
    };
    let other = opened(&other);
    app.call("layout_edit", tab("other before", &other));
    let root = opened(&root);
    app.all_written();
    let file = app.data_folder().join(LAYOUTS);
    let kept = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    file_that_does_not_answer(&file);

    let main = app.main_thread();
    main.call("layout_edit", tab("first", &root));
    let mut disk = once_read(&file);
    main.call("layout_edit", tab("second", &root));
    let opening = main.send("workspace_open", json!({ "path": other }));
    is_used(&main);
    assert_eq!(
        opening.recv_timeout(Duration::from_millis(500)).err(),
        Some(RecvTimeoutError::Timeout),
        "it opens before the tabs of the one left are kept"
    );
    fs::remove_file(&file).unwrap();
    fs::write(&file, &kept).unwrap();
    disk.write_all(&kept).unwrap();
    drop(disk);
    answer_of("workspace_open", &opening).expect("it opens");

    // Its own first change is not what it is offered.
    app.call("layout_edit", tab("other now", &other));
    app.all_written();
    let offered = |app: &TestApp| app.call("layout_offer", json!({}))["names"].clone();
    assert_eq!(offered(&app), json!(["other before"]));
    app.open_workspace(&root);
    assert_eq!(offered(&app), json!(["first", "second"]));
}

/// The last workspace takes its time as the app starts, and the user opens
/// another meanwhile: that one stays.
#[test]
fn a_workspace_reopened_late_does_not_replace_the_one_opened_meanwhile() {
    let (app, _, temp) = opened();
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("core-sw1.yaml"), "address: 192.0.2.9\n").unwrap();
    let state = app.data_folder().join("state.yaml");
    let kept = fs::read(&state).unwrap();
    fs::remove_file(&state).unwrap();
    file_that_does_not_answer(&state);

    let main = app.main_thread();
    let reopening = main.send("workspace_restore", json!({}));
    let mut disk = once_read(&state);
    fs::remove_file(&state).unwrap();
    fs::write(&state, &kept).unwrap();
    let shown = app.open_workspace(&other);
    disk.write_all(&kept).unwrap();
    drop(disk);

    let late = answer_of("workspace_restore", &reopening).expect("it answers");
    assert_eq!(late, Value::Null);
    assert_eq!(app.workspace_answers()["root"], shown["root"]);
}

#[test]
fn kept_layouts_are_read_beside_the_window() {
    let (app, _, _temp) = opened();
    let file = app.data_folder().join(LAYOUTS);
    app.call("layout_edit", tab("core"));
    app.call("layout_save_named", json!({ "name": "Core" }));

    let names = answer_from_a_slow_disk(&app, &file, "layout_names", json!({}));
    assert_eq!(names, json!(["Core"]));
    let source = json!({ "source": { "kind": "named", "name": "Core" } });
    answer_from_a_slow_disk(&app, &file, "layout_read", source.clone());
    // The next change of the tabs waits for the disk: what was read is there.
    app.all_written();
    fs::remove_file(&file).unwrap();
    file_that_does_not_answer(&file);
    let main = app.main_thread();
    main.call("layout_edit", tab("another"));
    let mut disk = once_read(&file);
    let restored = main.call("layout_restore", source);
    assert_eq!(restored["tabs"][0]["saved"]["name"], "core", "{restored}");
    fs::remove_file(&file).unwrap();
    disk.write_all(b"{}").unwrap();
    drop(disk);
    // The folder goes with the app: nothing is written there after that.
    app.all_written();
}

/// The preferences are read by whatever a window does, so nobody waits for
/// one that is being saved, and none of two changes is lost.
#[test]
fn the_preferences_are_there_while_a_change_of_them_is_saved() {
    let (app, _, _temp) = opened();
    let main = app.main_thread();
    let before = main.call("preferences_get", json!({}));
    let size = before["fontSize"].as_u64().unwrap();
    let mut wanted = before.clone();
    wanted["theme"] = json!("dark");

    let (saving, ended) = app.while_preferences_are_saved(|| {
        let saving = main.send("preferences_save", json!({ "preferences": wanted }));
        is_used(&main);
        assert_eq!(main.call("preferences_get", json!({})), before);
        assert_eq!(saving.try_recv().err(), Some(TryRecvError::Empty));
        // The app ends once it is saved.
        let ended = app.quit();
        assert_eq!(
            ended.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Timeout),
            "the app quits with a change unsaved"
        );
        (saving, ended)
    });
    let saved = answer_of("preferences_save", &saving).expect("they are saved");
    assert_eq!(saved["theme"], "dark");
    ended.recv_timeout(COMMAND_WAIT).expect("the app quits");

    let zoomed = main.call("preferences_zoom", json!({ "zoom": "in" }));
    assert_eq!(zoomed["theme"], "dark", "the change before it is kept");
    assert_eq!(zoomed["fontSize"], json!(size + 1));
    assert_eq!(main.call("preferences_get", json!({})), zoomed);
}
