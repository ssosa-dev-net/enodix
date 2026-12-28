//! What reaches a device outside a job and a session's log is in the record of
//! the log folder (#616): the config backup made on login, what the Files tab
//! changes, and a yes for one session to forward the agent or open a port
//! forward. Never what the device said or held, nor what was typed.

#[path = "support/log_world.rs"]
mod log_world;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::Approvals;
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::Profiles;
use enodix_core::files::{
    BrowseSettings, BrowserEvent, BrowserId, EntryKind, FileBrowsers, Outcome, SaveOptions,
    SaveOutcome, Status, SyncMode, TransferError, TransferWatch,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    LoginBackup, LoginBackupDecision, LoginBackupGate, LoginBackupOutcome, SessionLogin,
};
use enodix_core::logging::{
    approve_suggestion, check_logs_and_kept, wait_until_recorded, ActionRecord, KeptHere, LogFolder,
};
use enodix_core::session::{
    AgentApprovals, AgentForwardingDecision, HostSession, HostWay, OpenOptions,
    RemoteForwardApprovals, RemoteForwardDecision, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshAgent, SshAuth, TerminalSize, X11Approvals,
    X11Decision,
};
use enodix_core::workspace::{HostId, HostMove, Workspace};
use log_world::{records, sha256};
use serde_json::{json, Value};
use support::agent::TestAgent;
use support::jobs::{host, Lab};
use support::x_server::XServer;
use support::{known_hosts, TestSshServer, PASSWORD, WAIT};
use tokio::sync::mpsc::UnboundedReceiver;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A computer whose workspace has the host `r1.yaml`, and its record.
struct Place {
    lab: Lab,
    record: ActionRecord,
    logs: PathBuf,
    data: PathBuf,
}

/// A place whose host is on `server`, with `more` in its file.
fn place(server: &TestSshServer, more: &str) -> Place {
    let lab = Lab::new(&[("r1.yaml", host(server, "eos", more))]);
    let (logs, data) = (lab.temp.path().join("logs"), lab.folder("data"));
    let record = ActionRecord::default();
    record.start(
        LogFolder::new(&logs),
        "1.2.3",
        Approvals::in_data_folder(&data),
    );
    Place {
        lab,
        record,
        logs,
        data,
    }
}

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

impl Place {
    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.lab.store, &self.lab.workspace)
    }

    fn session(&self) -> HostSession {
        let way = HostWay::Ssh { typed: None };
        self.profiles().host_session(&r1(), way).unwrap()
    }

    /// The Files tab's browsers, and one open on r1.
    async fn browse(&self) -> (FileBrowsers, BrowserId, UnboundedReceiver<BrowserEvent>) {
        let browsers = FileBrowsers::new().with_record(self.record.clone());
        let (id, events) = open(&browsers, self.session()).await;
        (browsers, id, events)
    }

    /// The lines of the record of `kind`, once all is in it, with the check
    /// having nothing to say against them.
    fn lines(&self, kind: &str) -> Vec<Value> {
        assert!(wait_until_recorded(&self.logs, Duration::from_secs(60)));
        let text = self.text();
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let runs = RunStore::new(self.data.join("jobs"));
        let here = KeptHere {
            runs: Some(&runs),
            ..KeptHere::default()
        };
        let check = check_logs_and_kept(&self.logs, None, false, here).unwrap();
        assert!(check.passed, "{check:?}");
        // All but the first line, that begins the day.
        assert_eq!(check.runs.actions, lines.len() - 1);
        lines
            .into_iter()
            .filter(|line| line["kind"] == kind)
            .collect()
    }

    fn text(&self) -> String {
        let files = records(&self.logs).into_iter();
        files
            .map(|file| fs::read_to_string(file).unwrap())
            .collect()
    }

    /// Every line says who did it and on which device.
    fn is_about_r1(&self, line: &Value, server: &TestSshServer) {
        assert_eq!(line["by"]["appVersion"], "1.2.3");
        assert!(line["by"]["user"].is_string());
        assert_eq!(
            line["device"],
            json!({
                "workspace": self.lab.id(),
                "host": "r1.yaml",
                "address": "127.0.0.1",
                "port": server.port(),
            })
        );
    }
}

async fn open(
    browsers: &FileBrowsers,
    session: HostSession,
) -> (BrowserId, UnboundedReceiver<BrowserEvent>) {
    let settings = BrowseSettings {
        start: Some("/".into()),
        ..BrowseSettings::default()
    };
    let (id, mut events) = browsers
        .open_session(session, known_hosts(), settings, browsers.locks(), None)
        .unwrap();
    match tokio::time::timeout(WAIT, events.recv()).await {
        Ok(Some(BrowserEvent::Connected { .. } | BrowserEvent::TransferOnly { .. })) => {}
        other => panic!("expected to be connected, got {other:?}"),
    }
    (id, events)
}

async fn outcome(watch: TransferWatch) -> Outcome {
    tokio::time::timeout(WAIT, watch.outcome()).await.unwrap()
}

async fn done(watch: TransferWatch) {
    let outcome = outcome(watch).await;
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
}

/// Of each line, what was changed, where, and what it came to.
fn told(lines: &[Value]) -> Vec<(&str, &str, &str)> {
    lines
        .iter()
        .map(|line| {
            (
                line["change"].as_str().unwrap(),
                line["path"].as_str().unwrap(),
                line["result"].as_str().unwrap(),
            )
        })
        .collect()
}

fn write(folder: &Path, name: &str, text: &str) -> PathBuf {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

/// The issue's second point: each change of a file or folder leaves its line.
#[tokio::test]
async fn what_the_files_tab_changes_on_a_device_is_recorded() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    write(&device, "startup-config", "hostname hunter2-old\n");
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;

    let image = write(
        &place.lab.folder("local"),
        "image.bin",
        "hunter2 image bytes",
    );
    let (_, sent) = browsers.send(id, image, "/image.bin").unwrap();
    done(sent).await;
    let opened = browsers.edit_open(id, "/startup-config").await.unwrap();
    let saved = browsers
        .edit_save(
            id,
            "/startup-config",
            "hunter2",
            &opened.format,
            &opened.version,
            SaveOptions::default(),
        )
        .await
        .unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
    browsers.make_folder(id, "/", "old").await.unwrap();
    browsers.rename(id, "/", "old", "older").await.unwrap();
    browsers
        .set_permissions(id, "/", "image.bin", 0o600)
        .await
        .unwrap();
    let (file, folder) = (EntryKind::File, EntryKind::Folder);
    browsers.delete(id, "/", "image.bin", file).await.unwrap();
    browsers.delete(id, "/", "older", folder).await.unwrap();

    let lines = place.lines("fileChange");
    assert_eq!(
        told(&lines),
        [
            ("upload", "/image.bin", "done"),
            ("edit", "/startup-config", "done"),
            ("newFolder", "/old", "done"),
            ("rename", "/old", "done"),
            ("permissions", "/image.bin", "done"),
            ("delete", "/image.bin", "done"),
            ("delete", "/older", "done"),
        ]
    );
    for line in &lines {
        place.is_about_r1(line, &server);
    }
    assert_eq!(lines[0]["size"], 19);
    assert_eq!(lines[0]["sha256"], sha256(b"hunter2 image bytes"));
    // Short enough to be guessed from its hash.
    assert_eq!(lines[1]["size"], 7);
    assert_eq!(lines[1]["sha256"], Value::Null);
    assert_eq!(lines[3]["to"], "/older");
    assert_eq!(lines[4]["mode"], "0600");
    assert!(!place.text().contains("hunter2"));
}

/// What a folder's upload and a synchronisation do, one by one.
#[tokio::test]
async fn a_folder_and_a_synchronisation_are_recorded_file_by_file() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let local = place.lab.folder("site");
    write(&local, "a.txt", "one");
    write(&local, "sub/b.txt", "two");

    let plan = browsers.plan_upload_folder(id, &local, "/").await.unwrap();
    let (_, sent) = browsers.start_folder(plan.id, false).await.unwrap();
    for watch in sent {
        done(watch).await;
    }
    let mut lines = place.lines("fileChange");
    lines.sort_by_key(|line| line["path"].as_str().unwrap().to_owned());
    let folder = [
        ("newFolder", "/site", "done"),
        ("upload", "/site/a.txt", "done"),
        ("newFolder", "/site/sub", "done"),
        ("upload", "/site/sub/b.txt", "done"),
    ];
    assert_eq!(told(&lines), folder);

    // A mirror up that deletes: nothing is made anew that is there.
    fs::remove_dir_all(local.join("sub")).unwrap();
    write(&local, "c/d.txt", "three");
    let mode = SyncMode::Up;
    let plan = browsers
        .plan_sync(id, &local, "/site", mode, true)
        .await
        .unwrap();
    let sync = browsers.start_sync(plan.id, false, true, true);
    let (started, sent) = sync.await.unwrap();
    for watch in sent {
        done(watch).await;
    }
    browsers.folder_summary(started.run).await.unwrap();
    assert!(!device.join("site/sub").exists());
    let lines = place.lines("fileChange");
    let mut mirror = told(&lines[folder.len()..]);
    mirror.sort_unstable();
    assert_eq!(
        mirror,
        [
            ("delete", "/site/sub", "done"),
            ("delete", "/site/sub/b.txt", "done"),
            ("newFolder", "/site/c", "done"),
            ("upload", "/site/c/d.txt", "done"),
        ]
    );
}

/// What left the device as it was is not there; what may not have is, as
/// failed or cancelled.
#[tokio::test]
async fn only_what_may_have_changed_the_device_is_recorded() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    write(&device, "there.txt", "old");
    fs::create_dir_all(device.join("full/x")).unwrap();
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let local = place.lab.folder("local");
    let big = write(&local, "big.bin", &"x".repeat(1 << 20));

    // The device refuses, there is no such file here, a download.
    let folder = EntryKind::Folder;
    assert!(browsers.make_folder(id, "/", "full").await.is_err());
    assert!(browsers.delete(id, "/", "full", folder).await.is_err());
    let rename = browsers.rename(id, "/", "gone", "other").await;
    assert!(rename.is_err());
    let none = browsers.send(id, local.join("none"), "/none");
    let failed = outcome(none.unwrap().1).await;
    assert!(matches!(failed, Outcome::Failed { .. }), "{failed:?}");
    let (_, fetched) = browsers.fetch(id, "/there.txt", &local, false).unwrap();
    done(fetched).await;
    assert!(!place.logs.exists());

    // Sent half way, then cancelled.
    server.sftp_quirks().hold_from(64 * 1024);
    let (added, sent) = browsers.send(id, big, "/big.bin").unwrap();
    half_way(&sent).await;
    assert!(browsers.cancel_transfer(added.id));
    server.sftp_quirks().release();
    let cancelled = outcome(sent).await;
    assert!(matches!(cancelled, Outcome::Cancelled { .. }));
    let lines = place.lines("fileChange");
    assert_eq!(told(&lines), [("upload", "/big.bin", "cancelled")]);
    // It has none that was sent whole.
    assert_eq!(
        (&lines[0]["size"], &lines[0]["sha256"]),
        (&json!(null), &json!(null))
    );
}

#[tokio::test]
async fn an_upload_that_was_cut_off_is_recorded_as_failed() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    server.serve_sftp(&place.lab.folder("device"));
    let (browsers, id, _events) = place.browse().await;
    let big = write(&place.lab.folder("local"), "a.bin", &"x".repeat(1 << 20));

    server.sftp_quirks().hold_from(64 * 1024);
    let (_, sent) = browsers.send(id, big, "/a.bin").unwrap();
    half_way(&sent).await;
    server.cut_connections().await;
    let failed = outcome(sent).await;
    assert!(matches!(failed, Outcome::Failed { .. }), "{failed:?}");

    let lines = place.lines("fileChange");
    assert_eq!(told(&lines), [("upload", "/a.bin", "failed")]);
}

/// The device did it, but its answer never comes: the file at the name is the
/// new one, or is empty, though no other is left of it.
#[tokio::test]
async fn a_change_the_device_does_not_answer_for_is_recorded_as_failed() {
    let server = TestSshServer::start().await;
    let place = place(&server, "connect_timeout: 1\n");
    let device = place.lab.folder("device");
    write(&device, "b.txt", "old");
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let local = write(&place.lab.folder("local"), "a.txt", "new");

    // The new file is renamed to its name.
    server.sftp_quirks().keep_quiet_about("a.txt");
    let (_, sent) = browsers.send(id, local.clone(), "/a.txt").unwrap();
    let failed = outcome(sent).await;
    assert!(matches!(failed, Outcome::Failed { .. }), "{failed:?}");
    assert_eq!(fs::read_to_string(device.join("a.txt")).unwrap(), "new");

    // Written in place, opening it empties it.
    server.sftp_quirks().refuse_rename();
    server.sftp_quirks().keep_quiet_about("b.txt");
    let (added, sent) = browsers.send_in_place(id, local, "/b.txt").unwrap();
    let emptied = async {
        while fs::metadata(device.join("b.txt")).unwrap().len() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, emptied).await.unwrap();
    assert!(browsers.cancel_transfer(added.id));
    let cancelled = outcome(sent).await;
    assert!(matches!(cancelled, Outcome::Cancelled { .. }));

    let lines = place.lines("fileChange");
    let expected = [
        ("upload", "/a.txt", "failed"),
        ("upload", "/b.txt", "cancelled"),
    ];
    assert_eq!(told(&lines), expected);
}

/// The rest of a folder is asked for though the connection is gone. Nothing of
/// that is sent, so only the one that was under way may have been made.
#[tokio::test]
async fn what_is_asked_for_after_the_connection_was_lost_is_not_recorded() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let local = place.lab.folder("wide");
    for n in 0..2000 {
        fs::create_dir(local.join(format!("{n:04}"))).unwrap();
    }
    let plan = browsers.plan_upload_folder(id, &local, "/").await.unwrap();
    let begun = async {
        while !device.join("wide/0020").exists() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        server.cut_connections().await;
    };
    let (started, ()) = tokio::join!(browsers.start_folder(plan.id, false), begun);
    drop(started);
    assert!(!device.join("wide/1999").exists(), "all were made");

    let lines = place.lines("fileChange");
    let told = told(&lines);
    let failed = told.iter().filter(|(_, _, result)| *result == "failed");
    assert!(failed.count() <= 1, "{told:?}");
}

/// SFTP can end with the connection still up. What it was asked for last may
/// have been done; what is asked for after it was never sent.
#[tokio::test]
async fn sftp_that_ends_leaves_one_line_for_what_it_was_asked_last() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    write(&device, "b.txt", "old");
    server.serve_sftp(&device);

    let (browsers, id, _events) = place.browse().await;
    let local = place.lab.folder("wide");
    for n in 0..50 {
        fs::create_dir(local.join(format!("{n:02}"))).unwrap();
    }
    server.sftp_quirks().quit_after("20");
    let plan = browsers.plan_upload_folder(id, &local, "/").await.unwrap();
    drop(browsers.start_folder(plan.id, false).await);
    assert!(device.join("wide/20").exists());
    assert!(!device.join("wide/21").exists());
    let lines = place.lines("fileChange");
    let failed = told(&lines);
    let failed = failed.iter().filter(|(_, _, result)| *result == "failed");
    let failed: Vec<_> = failed.collect();
    assert_eq!(failed, [&("newFolder", "/wide/20", "failed")]);

    // Written in place, opening it emptied it.
    let (browsers, id, _events) = place.browse().await;
    server.sftp_quirks().refuse_rename();
    server.sftp_quirks().quit_after("b.txt");
    let local = write(&place.lab.folder("local"), "a.txt", "new");
    let (_, sent) = browsers.send_in_place(id, local, "/b.txt").unwrap();
    let ended = outcome(sent).await;
    assert!(matches!(ended, Outcome::Failed { .. }), "{ended:?}");
    assert_eq!(fs::read_to_string(device.join("b.txt")).unwrap(), "");
    let lines = place.lines("fileChange");
    let last = told(&lines);
    assert_eq!(last.last(), Some(&("upload", "/b.txt", "failed")));
}

/// A device that says to one request that the connection is lost, and goes on:
/// what it does next is there.
#[tokio::test]
async fn one_wrong_answer_does_not_end_the_record() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    server.serve_sftp(&place.lab.folder("device"));
    server.sftp_quirks().claim_lost_at("a");
    let (browsers, id, _events) = place.browse().await;

    assert!(browsers.make_folder(id, "/", "a").await.is_err());
    browsers.make_folder(id, "/", "b").await.unwrap();
    browsers.make_folder(id, "/", "c").await.unwrap();
    let lines = place.lines("fileChange");
    let expected = [
        ("newFolder", "/a", "failed"),
        ("newFolder", "/b", "done"),
        ("newFolder", "/c", "done"),
    ];
    assert_eq!(told(&lines), expected);
}

/// Saved through a link, the file it leads to is what changed (#594).
#[cfg(unix)]
#[tokio::test]
async fn a_change_through_a_link_names_the_file_it_leads_to() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    write(&device, "etc/run.cfg", "a\n");
    std::os::unix::fs::symlink("etc/run.cfg", device.join("link.cfg")).unwrap();
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;

    let opened = browsers.edit_open(id, "/link.cfg").await.unwrap();
    let options = SaveOptions::default();
    let (format, version) = (&opened.format, &opened.version);
    let saved = browsers.edit_save(id, "/link.cfg", "b\n", format, version, options);
    let saved = saved.await.unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
    let image = write(&place.lab.folder("local"), "link.cfg", "c\n");
    let (_, sent) = browsers.send(id, image, "/link.cfg").unwrap();
    done(sent).await;
    let lines = place.lines("fileChange");
    let file = "/etc/run.cfg";
    assert_eq!(
        told(&lines),
        [("edit", file, "done"), ("upload", file, "done")]
    );
    assert_eq!(lines[0].get("sha256"), None);
}

/// What was cut off has its line; that it is not gone on with adds none.
#[cfg(unix)]
#[tokio::test]
async fn an_upload_that_does_not_go_on_as_its_link_was_turned_is_not_recorded_again() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    write(&device, "etc/run.cfg", "a\n");
    let link = device.join("link.cfg");
    std::os::unix::fs::symlink("etc/run.cfg", &link).unwrap();
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let big = write(&place.lab.folder("local"), "link.cfg", &"x".repeat(1 << 20));

    server.sftp_quirks().hold_from(64 * 1024);
    let (sending, sent) = browsers.send(id, big, "/link.cfg").unwrap();
    half_way(&sent).await;
    browsers.cancel_transfer(sending.id);
    server.sftp_quirks().release();
    let stopped = outcome(sent).await;
    assert!(matches!(stopped, Outcome::Cancelled { .. }), "{stopped:?}");
    fs::remove_file(&link).unwrap();
    write(&device, "link.cfg", "another\n");
    let (_, again) = browsers.resume(sending.id).unwrap();
    let failed = outcome(again).await;
    assert!(matches!(failed, Outcome::Failed { .. }), "{failed:?}");

    let lines = place.lines("fileChange");
    assert_eq!(told(&lines), [("upload", "/etc/run.cfg", "cancelled")]);
}

/// The same where the part was looked at first: a folder has the name since.
#[tokio::test]
async fn an_upload_that_has_nowhere_to_go_on_to_is_not_recorded_again() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    let device = place.lab.folder("device");
    server.serve_sftp(&device);
    let (browsers, id, _events) = place.browse().await;
    let big = write(&place.lab.folder("local"), "a.bin", &"x".repeat(1 << 20));

    server.sftp_quirks().hold_from(64 * 1024);
    let (sending, sent) = browsers.send(id, big, "/a.bin").unwrap();
    half_way(&sent).await;
    browsers.cancel_transfer(sending.id);
    server.sftp_quirks().release();
    let stopped = outcome(sent).await;
    assert!(matches!(stopped, Outcome::Cancelled { .. }), "{stopped:?}");
    let folder = device.join("a.bin");
    fs::create_dir(&folder).unwrap();
    let (again, refused) = browsers.resume(sending.id).unwrap();
    let refused = outcome(refused).await;
    let Outcome::Failed { error, .. } = &refused else {
        panic!("{refused:?}");
    };
    assert!(matches!(error, TransferError::FolderThere { .. }));
    assert_eq!(told(&place.lines("fileChange")).len(), 1);

    // Gone on with after all, it is.
    fs::remove_dir(&folder).unwrap();
    done(browsers.resume(again.id).unwrap().1).await;
    let lines = place.lines("fileChange");
    let expected = [
        ("upload", "/a.bin", "cancelled"),
        ("upload", "/a.bin", "done"),
    ];
    assert_eq!(told(&lines), expected);
}

async fn half_way(watch: &TransferWatch) {
    let sending = async {
        while !matches!(watch.status(), Status::Running { done, .. } if done > 0) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = tokio::time::timeout(WAIT, sending).await;
    assert!(waited.is_ok(), "{:?}", watch.status());
}

/// A line names the host as it is called when the change ends.
#[tokio::test]
async fn an_upload_of_a_host_renamed_meanwhile_is_under_its_new_name() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    server.serve_sftp(&place.lab.folder("device"));
    let (browsers, id, _events) = place.browse().await;
    let big = write(&place.lab.folder("local"), "a.bin", &"x".repeat(1 << 20));

    server.sftp_quirks().hold_from(64 * 1024);
    let (_, sent) = browsers.send(id, big, "/a.bin").unwrap();
    half_way(&sent).await;
    let moved = HostMove {
        from: r1(),
        to: HostId::new("r2.yaml"),
    };
    browsers.move_hosts(place.lab.root(), &[moved]);
    server.sftp_quirks().release();
    done(sent).await;
    browsers.make_folder(id, "/", "new").await.unwrap();

    let lines = place.lines("fileChange");
    assert_eq!(lines.len(), 2);
    for line in &lines {
        assert_eq!(line["device"]["host"], "r2.yaml", "{line}");
    }
}

/// A tab's transfers go on after another workspace was opened, and that one's
/// logs may go to another folder: the lines stay where their own workspace's
/// logs go.
#[tokio::test]
async fn a_change_is_told_where_the_logs_of_its_own_workspace_go() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    place.record.set_workspace(Some(&place.lab.workspace));
    server.serve_sftp(&place.lab.folder("device"));
    let (browsers, id, _events) = place.browse().await;
    let big = write(&place.lab.folder("local"), "a.bin", &"x".repeat(1 << 20));

    server.sftp_quirks().hold_from(64 * 1024);
    let (_, sent) = browsers.send(id, big, "/a.bin").unwrap();
    half_way(&sent).await;
    let suggested = place.lab.folder("suggested");
    let other = place.lab.folder("other");
    let settings = json!({ "log_folder": suggested }).to_string();
    write(&other, "_workspace.yaml", &settings);
    let mut other = Workspace::open(&other).unwrap();
    other.ensure_id().unwrap();
    let approvals = Approvals::in_data_folder(&place.data);
    approve_suggestion(&other, &suggested.to_string_lossy(), &approvals).unwrap();
    place.record.set_workspace(Some(&other));
    assert_eq!(place.record.folder().unwrap(), suggested);
    server.sftp_quirks().release();
    done(sent).await;
    browsers.make_folder(id, "/", "new").await.unwrap();

    let lines = place.lines("fileChange");
    let expected = [("upload", "/a.bin", "done"), ("newFolder", "/new", "done")];
    assert_eq!(told(&lines), expected);
    assert!(!suggested.join("integrity").exists());
}

/// A device with SCP only.
#[tokio::test]
async fn over_scp_an_upload_is_recorded_too() {
    let server = TestSshServer::start().await;
    let place = place(&server, "");
    server.serve_scp(&place.lab.folder("device"));
    let (browsers, id, _events) = place.browse().await;
    let local = write(&place.lab.folder("local"), "a.txt", "one");

    let (_, sent) = browsers.send(id, local, "/a.txt").unwrap();
    done(sent).await;

    let lines = place.lines("fileChange");
    assert_eq!(told(&lines), [("upload", "/a.txt", "done")]);
    place.is_about_r1(&lines[0], &server);
    assert_eq!(lines[0]["sha256"], sha256(b"one"));
}

impl Place {
    /// Opens a session to r1 that backs it up on login; how that ended.
    async fn back_up(
        &self,
        manager: &SessionManager,
        gate: &LoginBackupGate,
    ) -> LoginBackupOutcome {
        let backup = LoginBackup::plan(
            &self.lab.workspace,
            &self.profiles(),
            &r1(),
            SessionLogin::Profile,
            ConfigStore::new(self.data.join("configs")),
            gate,
        );
        let options = OpenOptions {
            when_connected: Some(Arc::new(backup.expect("a backup"))),
            ..OpenOptions::default()
        };
        let (id, mut events) = manager.open_host(self.session(), SIZE, options);
        let ended = async {
            loop {
                match next(&mut events).await {
                    SessionEvent::Backup(LoginBackupOutcome::Asking { question }) => {
                        gate.decide_question(id, question.id, LoginBackupDecision::Always)
                            .unwrap();
                    }
                    SessionEvent::Backup(
                        LoginBackupOutcome::Started | LoginBackupOutcome::NotKept { .. },
                    ) => {}
                    SessionEvent::Backup(ended) => return ended,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(WAIT * 3, ended).await.unwrap()
    }
}

/// The next event of a session, its output acknowledged.
async fn next(events: &mut SessionEvents) -> SessionEvent {
    let event = events.next().await.expect("the session goes on");
    if let SessionEvent::Output(bytes) = &event {
        events.acknowledge(bytes.len());
    }
    event
}

/// The issue's first point.
#[tokio::test]
async fn a_backup_made_on_login_is_recorded() {
    let server = TestSshServer::start_device("r1").await;
    server.configure("username admin secret hunter2");
    let place = place(&server, "backup_on_login: true\n");
    let approvals = Approvals::in_data_folder(&place.data).with_record(place.record.clone());
    let gate = LoginBackupGate::new(approvals).with_record(place.record.clone());
    let manager = support::manager();

    let first = place.back_up(&manager, &gate).await;
    assert!(
        matches!(first, LoginBackupOutcome::Saved { .. }),
        "{first:?}"
    );
    let again = place.back_up(&manager, &gate).await;
    assert!(matches!(again, LoginBackupOutcome::Unchanged { .. }));

    let lines = place.lines("loginBackup");
    assert_eq!(lines.len(), 2);
    for line in &lines {
        place.is_about_r1(line, &server);
        assert_eq!(line["result"], "done");
        assert!(line["started"].is_string());
        // The same lines were sent.
        assert_eq!(line["sentDigest"].as_str().unwrap().len(), 64);
        assert_eq!(line["sentDigest"], lines[0]["sentDigest"]);
    }
    // The answer was kept, so it was given once and not for once.
    let approvals = place.lines("approval");
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0]["once"], Value::Null);
    let text = place.text();
    assert!(!text.contains("hunter2") && !text.contains(PASSWORD));
}

/// One that never came to its first line was sent nothing. The answer that
/// could not be kept counted for this once.
#[tokio::test]
async fn a_backup_on_login_that_could_not_begin_is_recorded_as_failed() {
    let server = TestSshServer::start_device("r1").await;
    server.refuse_second_channel();
    let place = place(&server, "backup_on_login: true\n");
    let approvals = Approvals::in_data_folder(&place.data).with_record(place.record.clone());
    let gate = LoginBackupGate::new(approvals).with_record(place.record.clone());
    let file = place.data.join(enodix_core::approvals::FILE_NAME);
    fs::write(file, "not json").unwrap();
    let backup = LoginBackup::plan(
        &place.lab.workspace,
        &place.profiles(),
        &r1(),
        // It has no second connection.
        SessionLogin::Typed,
        ConfigStore::new(place.data.join("configs")),
        &gate,
    );
    let options = OpenOptions {
        when_connected: Some(Arc::new(backup.expect("a backup"))),
        ..OpenOptions::default()
    };
    let manager = support::manager();
    let (id, mut events) = manager.open_host(place.session(), SIZE, options);
    let ended = async {
        loop {
            match next(&mut events).await {
                SessionEvent::Backup(LoginBackupOutcome::Asking { question }) => {
                    gate.decide_question(id, question.id, LoginBackupDecision::Always)
                        .unwrap();
                }
                SessionEvent::Backup(LoginBackupOutcome::Failed { reason }) => return reason,
                _ => {}
            }
        }
    };
    let reason = tokio::time::timeout(WAIT * 3, ended).await.unwrap();

    let lines = place.lines("loginBackup");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["result"], "failed");
    assert_eq!(lines[0]["sentDigest"], Value::Null);
    // It can quote the device.
    assert!(!place.text().contains(&reason));
    let approvals = place.lines("approval");
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0]["approval"], "loginBackup");
    assert_eq!(approvals[0]["once"], true);
}

/// The issue's third point: a yes for the session is recorded, once, whatever
/// asked; a no lets nothing in.
#[tokio::test]
async fn a_yes_for_one_session_is_recorded() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let place = place(
        &server,
        "agent_forwarding: true\nforwards:\n  web: L 0:10.0.0.1:443\n",
    );
    let agents = AgentApprovals::in_data_folder(&place.data).with_record(place.record.clone());
    let forwards =
        RemoteForwardApprovals::in_data_folder(&place.data).with_record(place.record.clone());
    let manager = support::manager()
        .with_agent_approvals(agents)
        .with_remote_forward_approvals(forwards);
    let open = || {
        let mut session = place.session();
        let SessionTarget::Ssh(target) = &mut session.target else {
            panic!("an SSH session");
        };
        target.auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));
        let host = place.lab.workspace.resolve_host(&r1()).unwrap();
        let options = OpenOptions {
            forwards: host.port_forwards(),
            ..OpenOptions::default()
        };
        manager.open_host(session, SIZE, options)
    };

    let (no_agent, no_forward) = (
        AgentForwardingDecision::WithoutForwarding,
        RemoteForwardDecision::DoNotOpen,
    );
    let (id, mut events) = open();
    let asked = until_prompt(&manager, id, &mut events, no_agent, no_forward).await;
    assert_eq!(asked, 2);
    assert!(!place.logs.exists(), "a no was recorded");

    let (agent_once, forward_once) = (
        AgentForwardingDecision::ForwardThisSession,
        RemoteForwardDecision::OpenThisSession,
    );
    let (id, mut events) = open();
    let asked = until_prompt(&manager, id, &mut events, agent_once, forward_once).await;
    assert_eq!(asked, 2);
    // The tab goes on with its answers: it was not asked again.
    manager.close(id).unwrap();
    while !matches!(
        next(&mut events).await,
        SessionEvent::State(SessionState::Closed(_))
    ) {}
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let asked = until_prompt(&manager, id, &mut events, no_agent, no_forward).await;
    assert_eq!(asked, 0);

    let mut lines = place.lines("approval");
    lines.sort_by_key(|line| line["approval"].as_str().unwrap().to_owned());
    assert_eq!(lines.len(), 2, "{lines:?}");
    for line in &lines {
        assert_eq!(
            (&line["given"], &line["once"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(line["covers"]["workspace"], json!(place.lab.id()));
        assert_eq!(line["covers"]["host"], "r1.yaml");
        assert_eq!(line["covers"]["port"], server.port());
    }
    assert_eq!(lines[0]["approval"], "agentForwarding");
    assert_eq!(lines[1]["approval"], "portForward");
    let forward = lines[1]["covers"]["forward"].as_str().unwrap();
    assert!(forward.contains("10.0.0.1:443"), "{forward}");
}

/// The same for X11 (#687): how much was allowed is recorded too.
#[tokio::test]
async fn a_yes_to_x11_is_recorded_with_its_kind() {
    let server = TestSshServer::start().await;
    let display = XServer::start().await;
    for (kind, decision, once) in [
        ("limited", X11Decision::ForwardThisSession, true),
        ("full", X11Decision::ForwardThisSession, true),
        ("limited", X11Decision::AlwaysForward, false),
        ("limited", X11Decision::WithoutForwarding, false),
    ] {
        let place = place(&server, &format!("x11_forwarding: {kind}\n"));
        let approvals = X11Approvals::in_data_folder(&place.data).with_record(place.record.clone());
        let manager = support::manager().with_x11_approvals(approvals);
        let options = OpenOptions {
            x11_display: display.display(),
            ..OpenOptions::default()
        };
        let (id, mut events) = manager.open_host(place.session(), SIZE, options);
        while !matches!(next(&mut events).await, SessionEvent::X11Forwarding(_)) {}
        manager.decide_x11_forwarding(id, decision).unwrap();
        while !matches!(next(&mut events).await, SessionEvent::Output(_)) {}

        if decision == X11Decision::WithoutForwarding {
            assert!(!place.logs.exists(), "a no was recorded");
            continue;
        }
        let lines = place.lines("approval");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["approval"], "x11Forwarding");
        assert_eq!(lines[0]["covers"]["host"], "r1.yaml");
        if once {
            assert_eq!(lines[0]["once"], json!(true));
            assert_eq!(lines[0]["covers"]["kind"], kind);
        }
    }
}

/// Answers what a session asks until it is connected; how much that was.
async fn until_prompt(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    agent: AgentForwardingDecision,
    forward: RemoteForwardDecision,
) -> usize {
    let mut asked = 0;
    let connected = async {
        loop {
            match next(events).await {
                SessionEvent::AgentForwarding(_) => {
                    asked += 1;
                    manager.decide_agent_forwarding(id, agent).unwrap();
                }
                SessionEvent::RemoteForward(_) => {
                    asked += 1;
                    manager.decide_remote_forward(id, forward).unwrap();
                }
                SessionEvent::Output(_) => return,
                _ => {}
            }
        }
    };
    tokio::time::timeout(WAIT, connected).await.unwrap();
    asked
}
