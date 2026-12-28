//! Copies of the session logs (#154): each finished log to a folder, each
//! line to a syslog server. The sessions are real ones to the test SSH
//! server, the syslog servers sockets of the test; what is checked is what
//! arrives, and that a session never waits for it.

#[path = "support/log_lives.rs"]
mod log_lives;
#[path = "support/log_world.rs"]
mod log_world;
mod support;

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use enodix_core::activity::{ActivityKind, ActivityLog};
use enodix_core::configs::ConfigStore;
use enodix_core::history;
use enodix_core::job::results::RunStore;
use enodix_core::logging::{
    check_copy, check_logs, read_copy_settings, wait_until_recorded, LogCopies, LogFindingKind,
    LogFolder, LogNameTemplate, SessionLog, SyslogAddress, SyslogTransport, RECORD_FOLDER,
};
use enodix_core::session::{
    SessionEvent, SessionState, SessionTarget, TelnetTarget, TerminalSize, TerminalType,
    DEFAULT_CONNECT_TIMEOUT,
};
use enodix_core::workspace::{HostId, Workspace};
use log_lives::{begin, deleted, finished, moved, started, write_record, Entry, Log};
use log_world::World;
use rand::RngExt;
use sha2::{Digest, Sha256};
use support::tls::{Authority, DEVICE_NAMES};
use support::{log_begun, next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const LONG: Duration = Duration::from_secs(60);

/// One session logged to `log`, start to end; its record written.
async fn logged(server: &TestSshServer, logs: &LogFolder, log: SessionLog) {
    let manager = support::manager();
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"lines 2\r".to_vec()).unwrap();
    output_ending_with(&mut events, PROMPT).await;
    let closing = Instant::now();
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    assert!(closing.elapsed() < Duration::from_secs(3));
    assert!(wait_until_recorded(logs.root(), LONG));
}

struct Setup {
    _temp: TempDir,
    root: PathBuf,
    base: PathBuf,
    copies: LogCopies,
    activity: ActivityLog,
    logs: LogFolder,
}

/// A log folder and a folder for copies, not set yet.
fn setup() -> Setup {
    setup_with(LogCopies::default())
}

/// The same, for what is said once it does not work for a while.
fn impatient_setup() -> Setup {
    setup_with(LogCopies::with_patience(Duration::from_secs(3)))
}

fn setup_with(copies: LogCopies) -> Setup {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("logs");
    let base = temp.path().join("copies");
    fs::create_dir_all(&base).unwrap();
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs")));
    copies.tell(activity.clone());
    Setup {
        logs: LogFolder::new(&root)
            .with_app("terminal", "1.2.3")
            .with_copies(copies.clone()),
        root,
        base,
        copies,
        activity,
        _temp: temp,
    }
}

impl Setup {
    /// The folders with copies, sorted.
    fn copied_to(&self) -> Vec<PathBuf> {
        let mut folders: Vec<_> = fs::read_dir(&self.base)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        folders.sort_by_key(|path| path.as_os_str().len());
        folders
    }

    /// What the day's list says of the copies, once it says `count` things.
    async fn told(&self, count: usize) -> Vec<String> {
        let deadline = Instant::now() + LONG;
        loop {
            let mut told = self.activity.day(&ActivityLog::today()).unwrap();
            told.retain(|entry| entry.kind == ActivityKind::Log);
            if told.len() >= count {
                return told.into_iter().map(|entry| entry.what).collect();
            }
            assert!(Instant::now() < deadline, "{told:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn record(&self) -> PathBuf {
        let mut days: Vec<_> = fs::read_dir(self.root.join(RECORD_FOLDER))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "jsonl")
            })
            .collect();
        days.sort();
        days.pop().unwrap()
    }

    fn log_of(&self, root: &Path, host: &str) -> PathBuf {
        fs::read_dir(root.join("quick connect").join(host))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Adds a line that fits to the record, as someone who knows how would. It
/// says a time after all that the app does.
fn forge(record: &Path, entry: &str) {
    let text = fs::read_to_string(record).unwrap();
    let prev = sha256(text.lines().last().unwrap().as_bytes());
    fs::write(
        record,
        format!("{text}{{\"prev\":\"{prev}\",\"at\":\"2099-12-22T10:00:00Z\",{entry}}}\n"),
    )
    .unwrap();
}

#[tokio::test]
async fn a_folder_gets_every_finished_log_and_the_record() {
    let server = TestSshServer::start().await;
    let setup = setup();
    // One from before the copies were set, and one after.
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    setup.copies.set(Some(setup.base.clone()), None);
    logged(
        &server,
        &setup.logs,
        setup.logs.quick_log("r2").with_raw(true),
    )
    .await;
    assert!(setup.copies.wait(LONG));

    let folders = setup.copied_to();
    assert_eq!(folders.len(), 1, "{folders:?}");
    let copy = check_copy(&folders[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 3);
    let here = check_logs(&setup.root, None).unwrap();
    assert_eq!(copy.last, here.last);
    assert_eq!(
        fs::read(setup.log_of(&setup.root, "r1")).unwrap(),
        fs::read(setup.log_of(&folders[0], "r1")).unwrap()
    );

    // Turned off, nothing more goes there, from sessions opened before too.
    let log = setup.logs.quick_log("r3");
    setup.copies.set(None, None);
    logged(&server, &setup.logs, log).await;
    assert!(setup.copies.wait(LONG));
    assert_eq!(check_copy(&folders[0], None).unwrap().unchanged, 3);
    assert_eq!(setup.copies.status().folder, None);
}

#[tokio::test]
async fn a_folder_that_was_away_is_caught_up_with() {
    let server = TestSshServer::start().await;
    let setup = setup();
    fs::remove_dir(&setup.base).unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    for host in ["r1", "r2"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    assert!(!setup.copies.wait(Duration::from_millis(1500)));
    // Said once, and never made: a share that is not mounted is not there.
    assert_eq!(setup.told(1).await.len(), 1);
    let status = setup.copies.status().folder.unwrap();
    assert!(status.problem.is_some(), "{status:?}");
    assert!(!setup.base.exists());

    fs::create_dir(&setup.base).unwrap();
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().folder.unwrap().problem, None);
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
}

#[tokio::test]
async fn a_copy_is_never_overwritten_by_a_rewritten_record() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let first = setup.copied_to()[0].clone();
    let good = fs::read(setup.log_of(&first, "r1")).unwrap();

    // The log changed, and the record made to fit it.
    let log = setup.log_of(&setup.root, "r1");
    let text = fs::read_to_string(&log).unwrap();
    let changed = text.replace("line 2", "line 3");
    fs::write(&log, &changed).unwrap();
    let record = setup.record();
    let rewritten = fs::read_to_string(&record)
        .unwrap()
        .replace(&sha256(text.as_bytes()), &sha256(changed.as_bytes()));
    fs::write(&record, rewritten).unwrap();
    assert!(check_logs(&setup.root, None).unwrap().passed);
    logged(&server, &setup.logs, setup.logs.quick_log("r2")).await;
    assert!(setup.copies.wait(LONG));

    let told = setup.told(1).await;
    assert!(told[0].contains("does not go on from the copy"), "{told:?}");
    let folders = setup.copied_to();
    assert_eq!(folders.len(), 2, "{folders:?}");
    assert_eq!(fs::read(setup.log_of(&first, "r1")).unwrap(), good);
    assert!(check_copy(&first, None).unwrap().passed);
    // The logs since go to the new one.
    assert_eq!(check_copy(&folders[1], None).unwrap().unchanged, 2);
}

#[tokio::test]
async fn a_log_changed_before_it_was_copied_is_said() {
    let server = TestSshServer::start().await;
    let setup = setup();
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let log = setup.log_of(&setup.root, "r1");
    let text = fs::read_to_string(&log).unwrap();
    fs::write(&log, text.replace("line 2", "line 3")).unwrap();

    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let told = setup.told(1).await;
    assert!(told[0].contains("changed after it was written"), "{told:?}");
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert_eq!(copy.findings.len(), 1);
    assert_eq!(copy.findings[0].kind, LogFindingKind::Changed);
}

/// Only finished logs are copied, so the copy's record tells of some it has
/// not: that is no fault of the copy.
#[tokio::test]
async fn a_copy_passes_while_a_session_is_open_and_after_a_crash() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    let manager = support::manager();
    let (id, mut events) = manager.open_logged(
        SessionTarget::Ssh(server.target()),
        SIZE,
        Some(setup.logs.quick_log("open")),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    log_begun(&setup.logs.quick_log("open").folder()).await;
    assert!(wait_until_recorded(&setup.root, LONG));
    // One an app that crashed left behind.
    let crashed = setup.root.join("quick connect").join("crashed.log");
    fs::write(&crashed, "half a li").unwrap();
    forge(
        &setup.record(),
        "\"kind\":\"started\",\"file\":\"quick connect/crashed.log\"",
    );
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));

    let folder = setup.copied_to()[0].clone();
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert!(copy.copy);
    assert_eq!((copy.unchanged, copy.not_copied.len()), (1, 2), "{copy:?}");

    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    assert!(wait_until_recorded(&setup.root, LONG));
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.not_copied, ["quick connect/crashed.log"]);

    // A finished log that is gone is still missing, and so is an unfinished
    // one in the log folder itself.
    fs::remove_file(setup.log_of(&folder, "r1")).unwrap();
    let copy = check_copy(&folder, None).unwrap();
    assert_eq!(copy.findings.len(), 1, "{copy:?}");
    assert_eq!(copy.findings[0].kind, LogFindingKind::Missing);
    fs::remove_file(&crashed).unwrap();
    let here = check_logs(&setup.root, None).unwrap();
    assert!(!here.copy);
    assert_eq!(here.findings.len(), 1, "{here:?}");
    assert_eq!(here.findings[0].file, "quick connect/crashed.log");
}

#[tokio::test]
async fn a_changed_log_is_copied_once_however_often_the_rest_is_tried() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r0")).await;
    assert!(setup.copies.wait(LONG));
    setup.copies.set(None, None);
    for host in ["r1", "r2"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    let log = setup.log_of(&setup.root, "r1");
    let text = fs::read_to_string(&log).unwrap();
    fs::write(&log, text.replace("line 2", "line 3")).unwrap();
    // Something where the second host's folder goes.
    let folder = setup.copied_to()[0].clone();
    let way = folder.join("quick connect").join("r2");
    fs::write(&way, "").unwrap();

    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(!setup.copies.wait(Duration::from_secs(5)));
    let copied = || {
        let files = fs::read_dir(folder.join("quick connect").join("r1")).unwrap();
        files.count()
    };
    assert_eq!(copied(), 1);
    // Said, although the copying is not through.
    let told = setup.told(2).await;
    let changed = |told: &[String]| {
        let changed = told.iter().filter(|what| what.contains("changed after"));
        changed.count()
    };
    assert_eq!(changed(&told), 1, "{told:?}");

    fs::remove_file(&way).unwrap();
    assert!(setup.copies.wait(LONG));
    assert_eq!(copied(), 1);
    let copy = check_copy(&folder, None).unwrap();
    assert_eq!((copy.unchanged, copy.findings.len()), (2, 1), "{copy:?}");
    assert_eq!(changed(&setup.told(2).await), 1);
}

/// A log finished by the name it had before another copy of the app moved
/// its host.
#[tokio::test]
async fn a_log_another_copy_of_the_app_moved_while_open_is_copied() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let lab = setup._temp.path().join("lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    fs::write(lab.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let mut workspace = Workspace::open(&lab).unwrap();
    let log = setup
        .logs
        .host_log(&workspace, &HostId::new("r1.yaml"))
        .unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    let manager = support::manager();
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    log_begun(&setup.logs.workspace_folder(&workspace).join("r1")).await;
    assert!(wait_until_recorded(&setup.root, LONG));

    // It does not know of the session.
    let other = LogFolder::new(setup.root.join("..").join("logs"));
    let moved = workspace
        .rename_host(&HostId::new("r1.yaml"), "r2")
        .unwrap();
    let configs = ConfigStore::new(setup._temp.path().join("configs"));
    let left = history::carry(&workspace, &moved.hosts, &other, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(other.root(), LONG));
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    assert!(wait_until_recorded(&setup.root, LONG));
    assert!(setup.copies.wait(LONG));

    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.not_copied.len()), (1, 0));
}

/// The same, and by the time it is copied another log that holds the same has
/// the name it was started with: each is copied to its own.
#[tokio::test]
async fn a_moved_log_is_not_taken_for_another_that_holds_the_same() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let lab = setup._temp.path().join("lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    for host in ["r1.yaml", "r2.yaml"] {
        fs::write(lab.join(host), "address: 127.0.0.1\n").unwrap();
    }
    let mut workspace = Workspace::open(&lab).unwrap();
    let address = LogNameTemplate::parse("{address}").unwrap();
    let logs = setup.logs.clone().with_name_template(address);
    let manager = support::manager();
    let mut open = Vec::new();
    for host in ["r1.yaml", "r2.yaml"] {
        let log = logs.host_log(&workspace, &HostId::new(host)).unwrap();
        let log = log.with_header(false).with_actions(false);
        let target = SessionTarget::Ssh(server.target());
        let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        // A whole line, so that the file (without a header) holds something.
        manager.write(id, b"lines 1\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        log_begun(&logs.host_folder(&workspace, &HostId::new(host)).unwrap()).await;
        open.push((id, events));
    }
    assert!(wait_until_recorded(&setup.root, LONG));
    let other = LogFolder::new(setup.root.join("..").join("logs"));
    let configs = ConfigStore::new(setup._temp.path().join("configs"));
    for (from, to) in [("r1.yaml", "r3"), ("r2.yaml", "r1")] {
        let moved = workspace.rename_host(&HostId::new(from), to).unwrap();
        let left = history::carry(&workspace, &moved.hosts, &other, &configs, None).left;
        assert_eq!(left, []);
        assert!(wait_until_recorded(other.root(), LONG));
    }
    for (id, mut events) in open {
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    }
    assert!(wait_until_recorded(&setup.root, LONG));
    let here = check_logs(&setup.root, None).unwrap();
    assert!(here.passed && here.unchanged == 2, "{here:?}");
    let files = log_world::log_files(&setup.root);
    let holds = |file: &String| fs::read(setup.root.join(file)).unwrap();
    assert_eq!(holds(&files[0]), holds(&files[1]));

    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let copy = &setup.copied_to()[0];
    let checked = check_copy(copy, None).unwrap();
    assert!(checked.passed, "{checked:?}");
    assert_eq!(log_world::log_files(copy), files);
}

/// A log deleted by age whose name another has by now, before the record
/// could say so.
#[tokio::test]
async fn a_log_whose_name_another_has_already_is_not_taken_for_a_changed_one() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let name = LogNameTemplate::parse("{host}").unwrap();
    let logs = setup.logs.clone().with_name_template(name);
    logged(&server, &logs, logs.quick_log("r1")).await;
    let held = fs::File::open(setup.root.join(RECORD_FOLDER).join(".lock")).unwrap();
    held.lock().unwrap();
    let later = logs
        .quick_log("r1")
        .with_clock(|| Local::now() + chrono::Duration::days(40))
        .with_keep_days(Some(30));
    let manager = support::manager();
    let old = log_world::log_files(&setup.root);
    let mut open = Vec::new();
    for log in [later, logs.quick_log("r1")] {
        let target = SessionTarget::Ssh(server.target());
        let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        open.push((id, events));
        // Each has its file, and the first of them deletes the old one, whose
        // name the second gets.
        let deadline = Instant::now() + LONG;
        let ready = || {
            let files = log_world::log_files(&setup.root);
            files.len() == open.len() && files != old
        };
        while !ready() {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert_eq!(log_world::log_files(&setup.root).len(), 2);

    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(!setup.copies.wait(Duration::from_secs(3)));
    held.unlock().unwrap();
    for (id, mut events) in open {
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    }
    assert!(wait_until_recorded(&setup.root, LONG));
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.told(0).await, [] as [String; 0]);
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.deleted.len()), (2, 1), "{copy:?}");
}

/// A line far longer than any the app writes, put into the record.
#[tokio::test]
async fn a_line_too_long_for_the_record_does_not_stop_the_copies() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let mut record = fs::read(setup.record()).unwrap();
    record.extend(vec![b'x'; 3 << 20]);
    record.push(b'\n');
    fs::write(setup.record(), record).unwrap();

    for host in ["r2", "r3"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
        assert!(setup.copies.wait(LONG));
    }
    let told = setup.told(1).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("a line the app did not write"), "{told:?}");
    let folders = setup.copied_to();
    assert_eq!(folders.len(), 1, "{folders:?}");
    for check in [check_logs(&setup.root, None), check_copy(&folders[0], None)] {
        let check = check.unwrap();
        assert_eq!(check.unchanged, 3, "{check:?}");
        assert_eq!(check.findings.len(), 1, "{check:?}");
        assert_eq!(check.findings[0].kind, LogFindingKind::Record);
    }
}

/// A file name without a date is used again once the old log is deleted
/// here; the copy keeps both.
#[tokio::test]
async fn a_copy_with_logs_of_one_name_passes() {
    let server = TestSshServer::start().await;
    let mut setup = setup();
    setup.logs = setup
        .logs
        .clone()
        .with_name_template(LogNameTemplate::parse("log").unwrap());
    let lab = setup._temp.path().join("lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    fs::write(lab.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let mut workspace = Workspace::open(&lab).unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    let mut round = 0;
    let mut log = |workspace: &Workspace, host: &str| {
        // Each a year after the last.
        let now = Local::now() + chrono::Duration::days(365 * round);
        round += 1;
        let log = setup.logs.host_log(workspace, &HostId::new(host)).unwrap();
        let folder = log.folder();
        let log = log.with_clock(move || now).with_keep_days(Some(30));
        (log, folder, now)
    };
    let written = |folder: &Path, now: chrono::DateTime<Local>| {
        let files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let file = fs::File::options().write(true).open(&files[0]).unwrap();
        file.set_modified(now.into()).unwrap();
    };
    // log.log, log_2.log, log.log, log_2.log.
    for _ in 0..4 {
        let (log, folder, now) = log(&workspace, "r1.yaml");
        logged(&server, &setup.logs, log).await;
        written(&folder, now);
        assert!(setup.copies.wait(LONG));
    }
    let copied = setup.copied_to()[0].clone();
    let copy = check_copy(&copied, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.deleted.len()), (4, 0), "{copy:?}");

    // The host is renamed: its log moves, and those deleted here stay.
    let moved = workspace
        .rename_host(&HostId::new("r1.yaml"), "r2")
        .unwrap();
    let configs = ConfigStore::new(setup._temp.path().join("configs"));
    let left = history::carry(&workspace, &moved.hosts, &setup.logs, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(&setup.root, LONG));
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&copied, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.deleted.len()), (4, 0), "{copy:?}");

    // A copy made only now has what is left, and nothing to complain of.
    let later = setup._temp.path().join("later");
    fs::create_dir(&later).unwrap();
    setup.copies.set(Some(later.clone()), None);
    assert!(setup.copies.wait(LONG));
    let folder = fs::read_dir(&later)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.deleted.len()), (1, 3), "{copy:?}");
    let told = setup.told(0).await;
    assert!(told.is_empty(), "{told:?}");
}

/// While it lives, the file cannot be read.
struct Unreadable {
    #[cfg(windows)]
    _held: fs::File,
    #[cfg(unix)]
    file: PathBuf,
}

impl Unreadable {
    #[cfg(windows)]
    fn new(file: &Path) -> Self {
        use std::os::windows::fs::OpenOptionsExt;
        // As a program that shares it with nobody.
        let mut options = fs::File::options();
        let held = options.read(true).share_mode(0).open(file).unwrap();
        Self { _held: held }
    }

    #[cfg(unix)]
    fn new(file: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap();
        Self { file: file.into() }
    }
}

#[cfg(unix)]
impl Drop for Unreadable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&self.file, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[tokio::test]
async fn a_log_that_cannot_be_read_is_tried_again_and_then_said() {
    let server = TestSshServer::start().await;
    let setup = impatient_setup();
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let log = setup.log_of(&setup.root, "r1");
    let held = Unreadable::new(&log);
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(!setup.copies.wait(Duration::from_secs(2)));
    drop(held);
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 1);
    let told = setup.told(0).await;
    assert!(told.is_empty(), "{told:?}");

    // One that stays so does not keep the others from being copied.
    setup.copies.set(None, None);
    for host in ["r2", "r3"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    let held = Unreadable::new(&setup.log_of(&setup.root, "r2"));
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let told = setup.told(1).await;
    assert!(
        told.len() == 1 && told[0].contains("/r2/") && told[0].contains("not copied"),
        "{told:?}"
    );
    let folder = setup.copied_to()[0].clone();
    let copy = check_copy(&folder, None).unwrap();
    assert_eq!((copy.unchanged, copy.findings.len()), (2, 1), "{copy:?}");
    let status = setup.copies.status().folder.unwrap();
    assert_eq!(status.problem, None);
    let left_out = status.left_out.unwrap();
    assert!(left_out.contains("/r2/"), "{left_out}");

    // The next start of the app looks for it again, and says nothing twice.
    drop(held);
    let next = LogCopies::with_patience(Duration::from_secs(3));
    next.tell(setup.activity.clone());
    next.set(Some(setup.base.clone()), None);
    let logs = setup.logs.clone().with_copies(next.clone());
    logs.catch_up_copies();
    assert!(next.wait(LONG));
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 3);
    assert_eq!(next.status().folder.unwrap().left_out, None);
    assert_eq!(setup.told(1).await.len(), 1);
}

/// Several logs that cannot be read: the others do not wait for them.
#[tokio::test]
async fn logs_that_cannot_be_read_hold_no_other_up() {
    let server = TestSshServer::start().await;
    let setup = setup();
    for host in ["r1", "r2", "r3", "good"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    let held: Vec<_> = ["r1", "r2", "r3"]
        .iter()
        .map(|host| Unreadable::new(&setup.log_of(&setup.root, host)))
        .collect();
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    let copied = |host: &str| {
        let started = Instant::now();
        while !setup.copied_to().first().is_some_and(|folder| {
            let files = fs::read_dir(folder.join("quick connect").join(host));
            files.is_ok_and(|mut files| files.next().is_some())
        }) {
            assert!(started.elapsed() < Duration::from_secs(20), "{host}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    copied("good");
    // Nor does what is logged meanwhile.
    tokio::time::sleep(Duration::from_secs(4)).await;
    logged(&server, &setup.logs, setup.logs.quick_log("new")).await;
    let started = Instant::now();
    copied("new");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(!setup.copies.wait(Duration::ZERO));

    drop(held);
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 5);
    assert!(setup.told(0).await.is_empty());
}

/// Logs that are away while everything is copied, on a disk that is back
/// later, and one that is never.
#[tokio::test]
async fn a_log_that_is_not_there_is_gone_only_if_the_record_says_so() {
    let server = TestSshServer::start().await;
    let setup = impatient_setup();
    // The first is deleted by age, so the record has to say what became of
    // it.
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let later = setup
        .logs
        .quick_log("r1")
        .with_clock(|| Local::now() + chrono::Duration::days(40))
        .with_keep_days(Some(30));
    logged(&server, &setup.logs, later).await;
    for host in ["r2", "r3"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    let (here, away) = (setup.root.join("quick connect"), setup.root.join("away"));
    let lost = setup.log_of(&setup.root, "r3");
    fs::rename(&here, &away).unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(!setup.copies.wait(Duration::from_millis(1500)));
    fs::rename(&away, &here).unwrap();
    fs::remove_file(&lost).unwrap();
    assert!(setup.copies.wait(LONG));

    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert_eq!((copy.unchanged, copy.deleted.len()), (2, 1), "{copy:?}");
    assert_eq!(copy.findings.len(), 1, "{copy:?}");
    assert!(copy.findings[0].file.contains("/r3/"), "{copy:?}");
    let told = setup.told(1).await;
    assert!(
        told.len() == 1
            && told[0].contains("/r3/")
            && told[0].contains("does not say that it was deleted")
            && !told[0].contains("more"),
        "{told:?}"
    );
    let left_out = setup.copies.status().folder.unwrap().left_out.unwrap();
    assert!(left_out.contains("/r3/"), "{left_out}");
}

/// A host is renamed: its logs move first, and the record says so after
/// that. The copying is in between.
#[tokio::test]
async fn logs_that_moved_before_the_record_says_so_are_copied() {
    let server = TestSshServer::start().await;
    let setup = setup();
    for _ in 0..2 {
        logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    }
    let hosts = setup.root.join("quick connect");
    fs::rename(hosts.join("r1"), hosts.join("r2")).unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(!setup.copies.wait(Duration::from_millis(500)));
    let folder = setup.copied_to()[0].clone();
    // The copy's record has the logs already, so others are not held up.
    let day = folder
        .join(RECORD_FOLDER)
        .join(setup.record().file_name().unwrap());
    let deadline = Instant::now() + LONG;
    while !fs::read_to_string(&day).is_ok_and(|day| day.matches("\"finished\"").count() == 2) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    forge(
        &setup.record(),
        "\"kind\":\"moved\",\"from\":\"quick connect/r1\",\"file\":\"quick connect/r2\"",
    );
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
    assert!(setup.told(0).await.is_empty());
}

/// Anyone who can read the copy can hold its lock.
#[tokio::test]
async fn a_copying_that_does_not_go_on_is_said() {
    let server = TestSshServer::start().await;
    let setup = impatient_setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let folder = setup.copied_to()[0].clone();
    let held = fs::File::open(folder.join(RECORD_FOLDER).join(".lock")).unwrap();
    held.lock_shared().unwrap();
    logged(&server, &setup.logs, setup.logs.quick_log("r2")).await;
    let told = setup.told(1).await;
    assert!(
        told.len() == 1 && told[0].contains("nothing could be copied for 3 seconds"),
        "{told:?}"
    );
    let problem = || setup.copies.status().folder.unwrap().problem;
    assert_eq!(
        problem().map(|problem| told[0].ends_with(&problem)),
        Some(true)
    );

    // Another folder does not wait for this one.
    let other = setup._temp.path().join("other");
    fs::create_dir(&other).unwrap();
    setup.copies.set(Some(other.clone()), None);
    assert!(setup.copies.wait(Duration::from_secs(5)));
    assert_eq!(problem(), None);
    let there = fs::read_dir(&other)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(check_copy(&there, None).unwrap().unchanged, 2);

    // Said once, and all is well once it is let go.
    setup.copies.set(Some(setup.base.clone()), None);
    held.unlock().unwrap();
    assert!(setup.copies.wait(LONG));
    assert_eq!(problem(), None);
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
}

/// The record of the log folder is away, or was taken away.
#[tokio::test]
async fn copies_of_a_record_that_is_gone_are_said() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let away = setup._temp.path().join("away");
    fs::rename(&setup.root, &away).unwrap();
    setup.logs.catch_up_copies();
    let told = setup.told(1).await;
    assert!(told[0].contains("is not there"), "{told:?}");
    fs::rename(&away, &setup.root).unwrap();
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().folder.unwrap().problem, None);
}

/// Someone gives a copy another number than the app did, to hide that one
/// is gone or to have it taken for a later one: it is named.
#[tokio::test]
async fn a_number_the_app_did_not_give_is_named() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let folder = setup.copied_to()[0].clone();
    let log = setup.log_of(&folder, "r1");
    let name = log.file_name().unwrap().to_str().unwrap().to_owned();
    let copy = check_copy(&folder, None).unwrap();
    assert_eq!((copy.passed, copy.numbered), (true, vec![]));
    let mut was = log.clone();
    for number in ["77", "2", "1", "0", "03", "99999999999999999999999"] {
        let other = log.with_file_name(format!("{name} ({number})"));
        fs::rename(&was, &other).unwrap();
        was = other;
        let copy = check_copy(&folder, None).unwrap();
        assert_eq!((copy.passed, copy.unchanged), (true, 1), "{copy:?}");
        let named = format!("quick connect/r1/{name} ({number})");
        assert_eq!(copy.numbered, [named]);
    }
}

/// The folder for copies leads into the log folder by another way.
#[tokio::test]
async fn a_folder_for_copies_that_leads_to_the_logs_is_refused() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let inside = setup.root.join("quick connect");
    fs::create_dir_all(&inside).unwrap();
    let link = setup._temp.path().join("elsewhere");
    link_folder(&link, &inside);
    setup.copies.set(Some(link), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let told = setup.told(1).await;
    assert!(told[0].contains("cannot be the log folder"), "{told:?}");
    assert_eq!(fs::read_dir(&inside).unwrap().count(), 1);
}

/// A link to the folder `to`: a junction on Windows, which needs no
/// privilege.
fn link_folder(link: &Path, to: &Path) {
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).unwrap();
}

/// Someone else who can write the folder for copies puts a link in the way.
#[tokio::test]
async fn nothing_is_copied_through_a_link() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let folder = setup.copied_to()[0].clone();
    let outside = setup._temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let aside = setup._temp.path().join("aside");
    let mut said = 0;
    for link in [
        folder.clone(),
        folder.join(RECORD_FOLDER),
        folder.join("quick connect"),
    ] {
        fs::rename(&link, &aside).unwrap();
        link_folder(&link, &outside);
        logged(&server, &setup.logs, setup.logs.quick_log("r2")).await;
        said += 1;
        let told = setup.told(said).await;
        assert!(told[0].contains("is a link"), "{told:?}");
        assert!(setup.copies.status().folder.unwrap().problem.is_some());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{link:?}");
        // The link itself, not what is behind it.
        #[cfg(windows)]
        fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        fs::remove_file(&link).unwrap();
        fs::rename(&aside, &link).unwrap();
        assert!(setup.copies.wait(LONG));
    }
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 4);
}

/// Someone else, or the user, puts a link in the log folder where a host's
/// logs were (moved to another disk): nothing behind it is copied, the other
/// logs are, and it is said until the logs are back.
#[tokio::test]
async fn a_log_behind_a_link_is_left_out_and_said_until_it_is_back() {
    let server = TestSshServer::start().await;
    let setup = impatient_setup();
    for host in ["r1", "r2"] {
        logged(&server, &setup.logs, setup.logs.quick_log(host)).await;
    }
    let host = setup.root.join("quick connect").join("r1");
    let aside = setup._temp.path().join("aside");
    fs::rename(&host, &aside).unwrap();
    link_folder(&host, &aside);
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let told = setup.told(1).await;
    assert!(
        told.len() == 1 && told[0].contains("/r1/") && told[0].contains("is a link"),
        "{told:?}"
    );
    let status = setup.copies.status().folder.unwrap();
    assert_eq!(status.problem, None);
    let left_out = status.left_out.unwrap();
    assert!(
        left_out.contains("/r1/") && left_out.contains("is a link"),
        "{left_out}"
    );
    let folder = setup.copied_to()[0].clone();
    let copy = check_copy(&folder, None).unwrap();
    assert_eq!((copy.unchanged, copy.findings.len()), (1, 1), "{copy:?}");
    assert!(!folder.join("quick connect").join("r1").exists());

    // The link itself, not what is behind it.
    #[cfg(windows)]
    fs::remove_dir(&host).unwrap();
    #[cfg(unix)]
    fs::remove_file(&host).unwrap();
    fs::rename(&aside, &host).unwrap();
    let next = LogCopies::with_patience(Duration::from_secs(3));
    next.set(Some(setup.base.clone()), None);
    setup
        .logs
        .clone()
        .with_copies(next.clone())
        .catch_up_copies();
    assert!(next.wait(LONG));
    assert_eq!(next.status().folder.unwrap().left_out, None);
    let copy = check_copy(&folder, None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
}

/// What an app that was ended in the middle of copying a log left.
#[tokio::test]
async fn half_a_log_is_never_taken_for_one_and_is_removed() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let folder = setup.copied_to()[0].clone();
    let half = folder.join(RECORD_FOLDER).join("log.copying");
    fs::write(&half, "half a li").unwrap();
    assert!(check_copy(&folder, None).unwrap().passed);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    assert!(!half.exists());
}

/// Nothing in a folder makes its check milder: not what it says it is, not
/// a file's date, not the right contents under another name.
#[tokio::test]
async fn a_file_the_record_does_not_know_is_always_found() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let copy = setup.copied_to()[0].clone();
    let kept = check_logs(&setup.root, None).unwrap().last.unwrap().hash;
    for folder in [&setup.root, &copy] {
        let log = setup.log_of(folder, "r1");
        let text = fs::read_to_string(&log).unwrap();
        let mut beside = log.clone().into_os_string();
        beside.push(" (2)");
        fs::rename(&log, &beside).unwrap();
        fs::write(&log, text.replace("line 2", "line 3")).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(400 * 86_400);
        let file = fs::File::options().write(true).open(&log).unwrap();
        file.set_modified(old).unwrap();
        fs::write(folder.join(RECORD_FOLDER).join("copy.txt"), "").unwrap();
        for check in [check_logs, check_copy] {
            let check = check(folder, Some(&kept)).unwrap();
            assert!(!check.passed, "{check:?}");
            let name = log.file_name().unwrap().to_str().unwrap();
            assert!(
                check.findings.iter().any(
                    |found| found.kind == LogFindingKind::Changed && found.file.ends_with(name)
                ),
                "{check:?}"
            );
        }
        // Where a copy keeps the log of another time, only that one may be.
        fs::remove_file(&log).unwrap();
        assert!(check_copy(folder, Some(&kept)).unwrap().passed);
        fs::write(&beside, "something else\n").unwrap();
        let check = check_copy(folder, Some(&kept)).unwrap();
        assert_eq!(check.findings.len(), 1, "{check:?}");
        assert_eq!(check.findings[0].kind, LogFindingKind::Changed);
    }
}

#[tokio::test]
async fn the_copies_follow_a_renamed_host() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let lab = setup._temp.path().join("lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    fs::write(lab.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let mut workspace = Workspace::open(&lab).unwrap();
    let configs = ConfigStore::new(setup._temp.path().join("configs"));
    let mut rename = |from: &str, to: &str| {
        let moved = workspace.rename_host(&HostId::new(from), to).unwrap();
        let left = history::carry(&workspace, &moved.hosts, &setup.logs, &configs, None).left;
        assert_eq!(left, []);
        assert!(wait_until_recorded(&setup.root, LONG));
        workspace.clone()
    };
    let before = Workspace::open(&lab).unwrap();
    let log = setup
        .logs
        .host_log(&before, &HostId::new("r1.yaml"))
        .unwrap();
    // Copied, then renamed.
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, log).await;
    assert!(setup.copies.wait(LONG));
    let now = rename("r1.yaml", "r2");
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 1);

    // Logged and renamed while the folder is not copied to.
    setup.copies.set(None, None);
    let log = setup.logs.host_log(&now, &HostId::new("r2.yaml")).unwrap();
    logged(&server, &setup.logs, log).await;
    rename("r2.yaml", "r3");
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
}

/// A workspace folder's name, or a log folder's, is written in another case
/// than before, which Windows ignores: its logs are still found.
#[cfg(windows)]
#[tokio::test]
async fn the_copies_follow_logs_whose_folder_is_written_in_another_case() {
    let server = TestSshServer::start().await;
    let setup = impatient_setup();
    let lab = setup._temp.path().join("Lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    fs::write(lab.join("r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let id = HostId::new("r1.yaml");
    let first = Workspace::open(&lab).unwrap();
    let log = || setup.logs.host_log(&first, &id).unwrap();
    // One copied before its host is renamed, one after.
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, log()).await;
    assert!(setup.copies.wait(LONG));
    setup.copies.set(None, None);
    logged(&server, &setup.logs, log()).await;
    // And one deleted by age, its folder's case changed by hand before.
    logged(&server, &setup.logs, setup.logs.quick_log("SW1")).await;
    let hosts = setup.root.join("quick connect");
    fs::rename(hosts.join("SW1"), hosts.join("sw1")).unwrap();
    let later = setup
        .logs
        .quick_log("sw1")
        .with_clock(|| Local::now() + chrono::Duration::days(40))
        .with_keep_days(Some(30));
    logged(&server, &setup.logs, later).await;

    let mut now = Workspace::open(setup._temp.path().join("lab")).unwrap();
    let moved = now.rename_host(&id, "r2").unwrap();
    let configs = ConfigStore::new(setup._temp.path().join("configs"));
    let left = history::carry(&now, &moved.hosts, &setup.logs, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(&setup.root, LONG));
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().folder.unwrap().left_out, None);
    let told = setup.told(0).await;
    assert!(told.is_empty(), "{told:?}");
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!((copy.unchanged, copy.deleted.len()), (3, 1), "{copy:?}");
}

/// Whatever the app does in whatever order, with the copies turned on and
/// off meanwhile, the copy has every finished log and passes; what somebody
/// else does to the copy after that is found or named.
#[tokio::test(flavor = "multi_thread")]
async fn the_copy_of_whatever_the_app_does_passes_and_what_others_do_is_told() {
    let limit = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
    let mut seeds = tokio::task::JoinSet::new();
    for seed in log_world::seeds(40) {
        let limit = limit.clone();
        seeds.spawn(async move {
            let _one = limit.acquire_owned().await.unwrap();
            a_life_of_a_copy(seed).await;
        });
    }
    while let Some(done) = seeds.join_next().await {
        done.unwrap();
    }
}

async fn a_life_of_a_copy(seed: u64) {
    // Each copy of the app copies for itself.
    let copies = [LogCopies::default(), LogCopies::default()];
    let mut each = copies.clone().into_iter();
    // A copy is of a folder by its name: two names make two copies.
    let names = 1 + seed as usize % 2;
    let copied = |logs: LogFolder| logs.with_copies(each.next().unwrap());
    let mut world = World::new(seed, names, copied).await;
    let base = world.path().join("copies");
    fs::create_dir_all(&base).unwrap();
    for _ in 0..5 {
        let app = world.rng().random_range(0..2);
        let on = world.rng().random_bool(0.6);
        let to = if on { "on" } else { "off" };
        world.did.push(format!("app {app} turns copies {to}"));
        copies[app].set(on.then(|| base.clone()), None);
        world.live(4).await;
    }
    world.finish_all().await;
    if log_world::log_files(&world.root).is_empty() {
        return;
    }
    for copies in &copies {
        copies.set(Some(base.clone()), None);
    }
    for logs in world.logs() {
        logs.catch_up_copies();
    }
    for copies in &copies {
        assert!(copies.wait(LONG), "seed {seed}: {:#?}", world.did);
        let status = copies.status().folder.unwrap();
        let problems = (status.problem, status.left_out);
        assert_eq!(problems, (None, None), "seed {seed}: {:#?}", world.did);
    }
    let folders: Vec<_> = fs::read_dir(&base).unwrap().collect();
    assert_eq!(
        folders.len(),
        names,
        "seed {seed}: {:#?} {folders:?}",
        world.did
    );
    let here = check_logs(&world.root, None).unwrap();
    let mut last = None;
    for folder in folders {
        let copy = folder.unwrap().path();
        let there = check_copy(&copy, None).unwrap();
        // A log deleted before it was copied is all the copy may not have.
        let whole = there.last == here.last && there.unchanged >= here.unchanged;
        assert!(
            there.passed && whole,
            "seed {seed}: {:#?}\n{here:#?}\n{there:#?}",
            world.did
        );
        last = Some((copy, there));
    }
    let (copy, there) = last.unwrap();

    if log_world::log_files(&copy).is_empty() {
        return;
    }
    let kept = there.last.unwrap().hash;
    let before = check_copy(&copy, Some(&kept)).unwrap();
    let Some(tampered) = log_world::tamper(world.rng(), &copy, &kept, &before) else {
        return;
    };
    let after = check_copy(&copy, Some(&kept)).unwrap();
    assert!(
        tampered.is_told_in_copy(&after, &before),
        "seed {seed}: {:#?}\n{tampered:#?}\n{after:#?}",
        world.did
    );
}

/// Puts `disk` and the first lines of a record, `lines`, in the log folder
/// and has them copied; whether everything was as the record says.
fn copied(setup: &Setup, lines: &[Entry], disk: &[Log]) -> bool {
    // Not while the files are put there.
    setup.copies.set(None, None);
    assert!(setup.copies.wait(LONG));
    let copies = setup.copied_to().into_iter();
    let quiet: Vec<_> = copies.map(|copy| log_world::hold(&copy)).collect();
    for folder in ["quick connect", RECORD_FOLDER] {
        let _ = fs::remove_dir_all(setup.root.join(folder));
    }
    for log in disk {
        log_lives::put(&setup.root, &log.file(), &log.text);
    }
    write_record(&setup.root, lines);
    drop(quiet);
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    let deadline = Instant::now() + LONG;
    let ours = fs::read(setup.record()).unwrap();
    // Every line is there; a log can be put off until later lines come.
    while !setup.copied_to().iter().any(|copy| {
        let record = copy
            .join(RECORD_FOLDER)
            .join(setup.record().file_name().unwrap());
        fs::read(record).is_ok_and(|theirs| theirs == ours)
    }) {
        let status = setup.copies.status().folder;
        assert!(Instant::now() < deadline, "{lines:#?} {status:?}");
        thread::sleep(Duration::from_millis(5));
    }
    !says_changed(setup)
}

/// Whether Today has a log that was copied as a changed one.
fn says_changed(setup: &Setup) -> bool {
    let said = setup.activity.day(&ActivityLog::today()).unwrap();
    said.iter()
        .any(|entry| entry.what.contains("changed after"))
}

/// Another copy of the app writes down what it did before this one, which did
/// something to a log of that name earlier: the copy of the log goes where
/// the log was moved to, once the record says so, and not where the other
/// one went.
#[test]
fn a_copy_that_went_the_way_of_another_log_is_put_right() {
    let file = |host: &str| format!("quick connect/{host}/a.log");
    let log = |host: &str, text: &str| Log {
        folder: host.into(),
        name: "a.log".into(),
        known: None,
        text: text.into(),
        open: None,
        ahead: false,
    };
    let whole = |host: &str| format!("quick connect/{host}");
    let cases = [
        // The first log went another way, or was deleted, before that.
        (false, vec![(10, moved(&file("r1"), &file("r9")))]),
        (false, vec![(10, moved(&whole("r1"), &whole("r9")))]),
        (true, vec![(10, deleted(&file("r1")))]),
    ];
    // The second can hold the same as the first.
    let cases = cases
        .iter()
        .flat_map(|case| [(case, "second"), (case, "first")]);
    for ((by_age, late), second) in cases {
        let setup = setup();
        let mut lines = vec![
            (0, begin()),
            (1, started(&file("r1"), "one")),
            (2, finished(&file("r1"), "one", "first")),
        ];
        assert!(copied(&setup, &lines, &[log("r1", "first")]));
        // What the other did to the second log, twice.
        lines.push((40, moved(&file("r1"), &file("r5"))));
        lines.push((41, moved(&whole("r5"), &whole("r6"))));
        let mut disk = vec![log("r6", second)];
        if !*by_age {
            disk.push(log("r9", "first"));
        }
        assert!(copied(&setup, &lines, &disk));
        lines.extend(late.iter().cloned());
        assert!(copied(&setup, &lines, &disk));
        lines.push((30, started(&file("r1"), "two")));
        lines.push((31, finished(&file("r1"), "two", second)));
        assert!(copied(&setup, &lines, &disk));
        assert!(setup.copies.wait(LONG));

        let here = check_logs(&setup.root, None).unwrap();
        assert!(here.passed, "{here:#?}");
        let copy = check_copy(&setup.copied_to()[0], None).unwrap();
        assert!(copy.passed, "{lines:#?} {copy:#?}");
        assert_eq!(copy.unchanged, 2, "{copy:#?}");
    }
}

/// The copying was cut short right after a log that was put off was copied:
/// the list still has it, but once its host is renamed there is one copy of
/// it all the same, where it belongs.
#[test]
fn a_log_that_is_copied_but_still_listed_as_put_off_moves_with_its_host() {
    let setup = setup();
    let file = |host: &str| format!("quick connect/{host}/a.log");
    let disk = |host: &str| {
        [Log {
            folder: host.into(),
            name: "a.log".into(),
            known: None,
            text: "one".into(),
            open: None,
            ahead: false,
        }]
    };
    let mut lines = vec![
        (0, begin()),
        (1, started(&file("r1"), "one")),
        (2, finished(&file("r1"), "one", "one")),
    ];
    assert!(copied(&setup, &lines, &disk("r1")));
    assert!(setup.copies.wait(LONG));

    let record = fs::read_to_string(setup.record()).unwrap();
    let at: usize = record.lines().take(2).map(|line| line.len() + 1).sum();
    let list = serde_json::json!({
        "record": setup.record().file_name().unwrap().to_str().unwrap(),
        "at": at, "since": chrono::Utc::now().timestamp(), "said": false,
    });
    let folder = setup.copied_to()[0].join(RECORD_FOLDER);
    fs::write(folder.join("to-copy.jsonl"), format!("{list}\n")).unwrap();
    lines.push((3, moved(&file("r1"), &file("r2"))));
    assert!(copied(&setup, &lines, &disk("r2")));
    assert!(setup.copies.wait(LONG));

    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:#?}");
    assert_eq!(copy.unchanged, 1, "{copy:#?}");
    assert!(!folder.join("to-copy.jsonl").exists());
}

/// Whatever several copies of the app do and write down late, one that copies
/// what the record says by then ends with a copy that passes.
#[test]
fn whatever_is_written_down_late_the_copy_passes_in_the_end() {
    log_lives::each_seed(100, |seed| {
        let setup = setup();
        fs::create_dir_all(&setup.root).unwrap();
        let mut lives = log_lives::lived(seed, &setup.root, false);
        let Some(last) = lives.lines.len().checked_sub(1) else {
            return;
        };
        for (lines, disk) in std::mem::take(&mut lives.moments) {
            // A log that is no more what the record says for more than a
            // second is copied as a changed one, as the guide says.
            if (lives.rng.random_bool(0.4) || lines == last + 1)
                && !copied(&setup, &lives.lines[..lines], &disk)
            {
                return;
            }
        }
        if !copied(&setup, &lives.lines, &lives.disk) {
            return;
        }
        assert!(setup.copies.wait(LONG), "seed {seed}");
        let here = check_logs(&setup.root, None).unwrap();
        for copy in setup.copied_to() {
            let copy = check_copy(&copy, None).unwrap();
            let what = || format!("seed {seed}: {}{here:#?}{copy:#?}", lives.told(0));
            let as_it_is = copy.passed && copy.unchanged >= here.unchanged;
            // Today has it only after the lines are in the copy, on a busy
            // computer a good while.
            let until = Instant::now() + Duration::from_secs(5);
            while !as_it_is && Instant::now() < until {
                if says_changed(&setup) {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            assert!(as_it_is && here.passed, "{}", what());
        }
    });
}

#[tokio::test]
async fn logs_deleted_by_age_stay_in_the_copy() {
    let server = TestSshServer::start().await;
    let setup = setup();
    setup.copies.set(Some(setup.base.clone()), None);
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    assert!(setup.copies.wait(LONG));
    let later = setup
        .logs
        .quick_log("r1")
        .with_clock(|| Local::now() + chrono::Duration::days(40))
        .with_keep_days(Some(30));
    logged(&server, &setup.logs, later).await;
    assert!(setup.copies.wait(LONG));
    assert_eq!(check_logs(&setup.root, None).unwrap().unchanged, 1);
    let copy = check_copy(&setup.copied_to()[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 2);
}

#[tokio::test]
async fn a_record_cannot_have_other_files_copied() {
    let server = TestSshServer::start().await;
    let setup = setup();
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let secret = setup._temp.path().join("secret");
    fs::write(&secret, "mine").unwrap();
    for file in [
        "quick connect/../../secret",
        "../secret",
        "secret",
        "quick connect/r1/x\\\\..\\\\..\\\\..\\\\secret",
        &secret.to_string_lossy().replace('\\', "/"),
    ] {
        forge(
            &setup.record(),
            &format!(
                "\"kind\":\"finished\",\"file\":\"{file}\",\"size\":4,\"sha256\":\"{}\"",
                sha256(b"mine")
            ),
        );
        forge(
            &setup.record(),
            &format!("\"kind\":\"moved\",\"from\":\"quick connect/r1\",\"file\":\"{file}\""),
        );
    }
    setup.copies.set(Some(setup.base.clone()), None);
    setup.logs.catch_up_copies();
    assert!(setup.copies.wait(LONG));
    let told = setup.told(1).await;
    assert!(told[0].contains("names a file that is no log"), "{told:?}");
    fn below(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                below(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    below(&setup.base, &mut files);
    // The log, the record's day and its lock.
    assert_eq!(files.len(), 3, "{files:?}");
    assert_eq!(fs::read_to_string(&secret).unwrap(), "mine");
}

#[tokio::test]
async fn two_copies_of_the_app_copy_one_log_folder() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let others = LogCopies::default();
    let other = setup.logs.clone().with_copies(others.clone());
    setup.copies.set(Some(setup.base.clone()), None);
    others.set(Some(setup.base.clone()), None);
    for round in 0..3 {
        logged(
            &server,
            &setup.logs,
            setup.logs.quick_log(&format!("a{round}")),
        )
        .await;
        logged(&server, &other, other.quick_log(&format!("b{round}"))).await;
    }
    assert!(setup.copies.wait(LONG) && others.wait(LONG));
    let folders = setup.copied_to();
    assert_eq!(folders.len(), 1, "{folders:?}");
    let copy = check_copy(&folders[0], None).unwrap();
    assert!(copy.passed, "{copy:?}");
    assert_eq!(copy.unchanged, 6);
}

#[test]
fn only_places_that_make_sense_are_taken() {
    let temp = TempDir::new().unwrap();
    let logs = temp.path().join("logs");
    let read =
        |folder: &Path, syslog: &str| read_copy_settings(&logs, folder.to_str().unwrap(), syslog);
    let nowhere = Path::new("");
    assert_eq!(read(nowhere, "  ").unwrap(), (None, None));
    for (folder, why) in [
        (PathBuf::from("copies"), "not a full path"),
        (logs.clone(), "cannot be the log folder"),
        (logs.join("copies"), "cannot be the log folder"),
        (temp.path().to_path_buf(), "cannot be the log folder"),
    ] {
        let refused = read(&folder, "").unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    // Windows takes them for the same.
    #[cfg(windows)]
    for folder in ["LOGS", "Logs/copies", "LOGS/COPIES"] {
        let refused = read(&temp.path().join(folder), "").unwrap_err();
        assert!(refused.contains("cannot be the log folder"), "{refused}");
    }
    for (text, transport, host, port, shown) in [
        (
            "tls://logs.example.com",
            SyslogTransport::Tls,
            "logs.example.com",
            6514,
            "tls://logs.example.com:6514",
        ),
        (
            " tcp://10.0.0.9:601 ",
            SyslogTransport::Tcp,
            "10.0.0.9",
            601,
            "tcp://10.0.0.9:601",
        ),
        (
            "udp://[2001:db8::1]",
            SyslogTransport::Udp,
            "2001:db8::1",
            514,
            "udp://[2001:db8::1]:514",
        ),
    ] {
        let address = read(nowhere, text).unwrap().1.unwrap();
        let wanted = SyslogAddress {
            transport,
            host: host.into(),
            port,
        };
        assert_eq!(address, wanted);
        assert_eq!(address.to_string(), shown);
        assert_eq!(
            address.warning().is_none(),
            transport == SyslogTransport::Tls
        );
    }
    for text in [
        "logs.example.com",
        "logs.example.com:514",
        "http://logs.example.com",
        "tls://",
        "tcp://user:secret@logs.example.com",
        "tcp://logs.example.com/path",
        "tcp://logs.example.com:0",
        "tcp://logs.example.com:99999",
    ] {
        assert!(read(nowhere, text).is_err(), "{text}");
    }
}

/// The next message of `stream`, framed by its length (RFC 6587); `None` at
/// the end.
fn framed(stream: &mut impl Read) -> Option<String> {
    let mut length = 0;
    loop {
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(0) => return None,
            Ok(_) if byte[0] == b' ' => break,
            Ok(_) => {
                assert!(byte[0].is_ascii_digit(), "{byte:?}");
                length = length * 10 + usize::from(byte[0] - b'0');
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let mut message = vec![0; length];
    stream.read_exact(&mut message).ok()?;
    Some(String::from_utf8(message).unwrap())
}

/// Takes connections to `listener` and hands on every message.
fn take(listener: TcpListener) -> mpsc::Receiver<String> {
    let (send, messages) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, send) = (stream.unwrap(), send.clone());
            thread::spawn(move || {
                while let Some(message) = framed(&mut stream) {
                    let _ = send.send(message);
                }
            });
        }
    });
    messages
}

/// The parts of a message: its MSGID and its text; the rest checked.
fn read_message(message: &str) -> (String, String) {
    let parts: Vec<&str> = message.splitn(8, ' ').collect();
    let [head, at, host, app, process, id, data, text] = parts[..] else {
        panic!("{message}");
    };
    assert_eq!((head, app, data), ("<134>1", "terminal", "-"), "{message}");
    chrono::DateTime::parse_from_rfc3339(at).unwrap();
    assert!(!host.is_empty() && host.is_ascii(), "{message}");
    assert_eq!(process, std::process::id().to_string());
    (id.to_owned(), text.to_owned())
}

/// Messages up to the one that says the log was finished.
fn until_finished(mut messages: impl FnMut() -> String) -> Vec<(String, String)> {
    let mut read = Vec::new();
    loop {
        let message = read_message(&messages());
        let end = message.0 == "RECORD" && message.1.contains("\"kind\":\"finished\"");
        read.push(message);
        if end {
            return read;
        }
    }
}

/// What a server got of the one session of `setup` is its log, line by
/// line, and the record's hashes.
fn is_the_log(setup: &Setup, got: &[(String, String)]) {
    let log = setup.log_of(&setup.root, "r1");
    let file = format!(
        "quick connect/r1/{}",
        log.file_name().unwrap().to_str().unwrap()
    );
    let lines: Vec<String> = got
        .iter()
        .filter(|(id, _)| id == "LOG")
        .map(|(_, text)| text.strip_prefix(&format!("{file}: ")).unwrap().to_owned())
        .collect();
    let text = fs::read_to_string(&log).unwrap();
    assert_eq!(lines, text.lines().collect::<Vec<_>>());
    // The last hash it got is one the check can be given.
    let (_, last) = got.last().unwrap();
    let hash = last.split(' ').nth(1).unwrap();
    let check = check_logs(&setup.root, Some(hash)).unwrap();
    assert_eq!((check.passed, check.kept_found), (true, Some(true)));
}

#[tokio::test]
async fn a_syslog_server_gets_every_line_over_tcp() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let messages = take(listener);
    setup.copies.set(None, Some(address.parse().unwrap()));
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let got = until_finished(|| messages.recv_timeout(LONG).unwrap());
    is_the_log(&setup, &got);
    assert!(setup.copies.wait(LONG));
    let status = setup.copies.status().syslog.unwrap();
    assert_eq!((status.problem, status.lost), (None, 0));
    assert!(status.warning.unwrap().contains("not encrypted"));
}

#[tokio::test]
async fn a_syslog_server_gets_every_line_over_udp() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(Some(LONG)).unwrap();
    let address = format!("udp://{}", socket.local_addr().unwrap());
    setup.copies.set(None, Some(address.parse().unwrap()));
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let got = until_finished(|| {
        let mut datagram = [0; 4096];
        let length = socket.recv(&mut datagram).unwrap();
        String::from_utf8(datagram[..length].to_vec()).unwrap()
    });
    is_the_log(&setup, &got);
}

/// Has this computer trust the authorities in `store`, for this process only
/// and until what this returns is dropped: the tests of one binary can share
/// a process.
async fn trust(store: &Path) -> tokio::sync::MutexGuard<'static, ()> {
    static TRUSTED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = TRUSTED.lock().await;
    std::env::set_var("SSL_CERT_FILE", store);
    guard
}

#[tokio::test]
async fn a_syslog_server_over_tls_must_have_a_trusted_certificate() {
    let server = TestSshServer::start().await;
    let trusted = Authority::new("the company's authority");
    let temp = TempDir::new().unwrap();
    let store = temp.path().join("authorities.pem");
    fs::write(&store, trusted.pem()).unwrap();
    let _trust = trust(&store).await;

    for (authority, takes) in [(trusted, true), (Authority::new("somebody"), false)] {
        let acceptor = authority.device(&DEVICE_NAMES, &[]).acceptor();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("tls://{}", listener.local_addr().unwrap());
        let (send, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let serving = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    continue;
                };
                let mut bytes = Vec::new();
                while let Ok(read) = stream.read_buf(&mut bytes).await {
                    if read == 0 {
                        break;
                    }
                    let _ = send.send(bytes.clone());
                }
            }
        });
        let setup = setup();
        setup.copies.set(None, Some(address.parse().unwrap()));
        logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
        if takes {
            let mut all = Vec::new();
            while !String::from_utf8_lossy(&all).contains("\"kind\":\"finished\"") {
                all = tokio::time::timeout(LONG, messages.recv())
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert!(setup.copies.wait(LONG));
            let mut rest = &all[..];
            let mut got = Vec::new();
            while let Some(message) = framed(&mut rest) {
                got.push(read_message(&message));
            }
            is_the_log(&setup, &got);
            assert_eq!(setup.copies.status().syslog.unwrap().warning, None);
        } else {
            let told = setup.told(1).await;
            assert!(told[0].contains("certificate"), "{told:?}");
            assert!(!setup.copies.wait(Duration::from_millis(100)));
            assert!(messages.try_recv().is_err());
        }
        serving.abort();
    }
}

/// A device that sends `lines` lines of `length` characters and hangs up.
async fn flood(lines: usize, length: usize) -> SessionTarget {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        for n in 0..lines {
            let line = format!("{n:06} {}\r\n", "x".repeat(length - 7));
            stream.write_all(line.as_bytes()).await.unwrap();
        }
        stream.shutdown().await.unwrap();
    });
    SessionTarget::Raw(TelnetTarget {
        line: Default::default(),
        tls: None,
        anti_idle: None,
        host: "127.0.0.1".into(),
        port,
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        jump_hosts: Vec::new(),
        terminal_type: TerminalType::default(),
        proxy: None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_that_does_not_answer_costs_bounded_memory_and_is_said() {
    let setup = setup();
    // A port nobody listens on, taken again below.
    let listener = TcpListener::bind((support::own_loopback(), 0)).unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let target = format!("tcp://{address}").parse().unwrap();
    setup.copies.set(None, Some(target));

    // 12 MB, where 8 MiB may wait.
    let manager = support::manager();
    let (_, mut events) = manager.open_logged(
        flood(4000, 3000).await,
        SIZE,
        Some(setup.logs.quick_log("r1").with_header(false)),
    );
    loop {
        match events.next().await.unwrap() {
            SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
            SessionEvent::State(SessionState::Closed(_)) => break,
            SessionEvent::LogFailed(failure) => panic!("{failure}"),
            _ => {}
        }
    }
    assert!(wait_until_recorded(&setup.root, LONG));
    let log = fs::read_to_string(setup.log_of(&setup.root, "r1")).unwrap();
    assert_eq!(log.lines().count(), 4000);
    // Windows takes a while to find that nobody listens.
    assert_eq!(setup.told(1).await.len(), 1);
    let status = setup.copies.status().syslog.unwrap();
    assert!(status.problem.is_some(), "{status:?}");
    assert!(status.lost > 500 && status.lost < 2000, "{status:?}");

    // It answers: what waited arrives, then how much is missing.
    let listener = TcpListener::bind(address).unwrap();
    let messages = take(listener);
    let mut lines = 0;
    let missing = loop {
        let (id, text) = read_message(&messages.recv_timeout(LONG).unwrap());
        match id.as_str() {
            "LOG" => lines += 1,
            "LOST" => break text,
            _ => {}
        }
    };
    assert!(
        missing.starts_with(&format!("{} lines", status.lost)),
        "{missing}"
    );
    assert!(lines + status.lost >= 4000, "{lines}");
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().syslog.unwrap().problem, None);
}

/// A syslog server that took the connection and reads nothing: everything
/// here goes on as if it were not there, until it is given up and after.
async fn nothing_waits_for(setup: &Setup) {
    let server = TestSshServer::start().await;
    // More than the connection holds.
    let manager = support::manager();
    let (_, mut events) = manager.open_logged(
        flood(2500, 3000).await,
        SIZE,
        Some(setup.logs.quick_log("flood").with_header(false)),
    );
    loop {
        match events.next().await.unwrap() {
            SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
            SessionEvent::State(SessionState::Closed(_)) => break,
            SessionEvent::LogFailed(failure) => panic!("{failure}"),
            _ => {}
        }
    }
    let deadline = Instant::now() + LONG;
    let mut sessions = 0;
    let mut after = None;
    while after.is_none_or(|after| sessions < after) {
        assert!(Instant::now() < deadline, "the server was never given up");
        let asked = Instant::now();
        let status = setup.copies.status().syslog.unwrap();
        assert!(asked.elapsed() < Duration::from_secs(1), "{status:?}");
        if status.problem.is_some() && after.is_none() {
            after = Some(sessions + 3);
        }
        logged(
            &server,
            &setup.logs,
            setup.logs.quick_log(&format!("r{sessions}")),
        )
        .await;
        sessions += 1;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let check = check_logs(&setup.root, None).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, sessions + 1);
    for n in 0..sessions {
        let log = setup.log_of(&setup.root, &format!("r{n}"));
        let text = fs::read_to_string(log).unwrap();
        assert!(
            text.contains("line 2") && text.contains("# Ended: "),
            "{text}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_that_stops_reading_holds_nothing_up_over_tcp() {
    let setup = setup();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let held: Vec<_> = listener.incoming().collect();
        drop(held);
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    nothing_waits_for(&setup).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_that_stops_reading_holds_nothing_up_over_tls() {
    let setup = setup();
    let trusted = Authority::new("the company's authority");
    let store = setup._temp.path().join("authorities.pem");
    fs::write(&store, trusted.pem()).unwrap();
    let _trust = trust(&store).await;
    let acceptor = trusted.device(&DEVICE_NAMES, &[]).acceptor();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tls://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(stream) = acceptor.accept(stream).await {
                held.push(stream);
            }
        }
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    nothing_waits_for(&setup).await;
    serving.abort();
}

/// Sessions log one after the other for a while, and the syslog server is
/// one that does not take what it is sent: it is said once, and goes on being
/// said, and nothing counts as sent.
async fn is_said_once_and_stays(setup: &Setup) {
    let server = TestSshServer::start().await;
    let until = Instant::now() + LONG;
    let problem = || setup.copies.status().syslog.unwrap().problem;
    let mut sessions = 0;
    let mut since = None;
    while since.is_none_or(|since: Instant| since.elapsed() < Duration::from_secs(8)) {
        assert!(Instant::now() < until, "nothing was said");
        logged(
            &server,
            &setup.logs,
            setup.logs.quick_log(&format!("r{sessions}")),
        )
        .await;
        sessions += 1;
        for _ in 0..20 {
            match (problem(), since) {
                (None, Some(_)) => panic!("it reads as if it worked"),
                (Some(_), None) => since = Some(Instant::now()),
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    assert!(!setup.copies.wait(Duration::from_millis(100)));
    let told = setup.told(1).await;
    assert_eq!(told.len(), 1, "{told:?}");
}

/// Something in front of the server takes the connection and closes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_that_hangs_up_right_away_is_said_once_and_loses_nothing() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let hangs_up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (send, messages) = mpsc::channel();
    let theirs = hangs_up.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            while !theirs.load(std::sync::atomic::Ordering::SeqCst) {
                match framed(&mut stream) {
                    Some(message) => drop(send.send(message)),
                    None => break,
                }
            }
        }
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    logged(&server, &setup.logs, setup.logs.quick_log("first")).await;
    is_said_once_and_stays(&setup).await;

    // It takes them now: what waited arrives, from the first line on.
    hangs_up.store(false, std::sync::atomic::Ordering::SeqCst);
    let got = until_finished(|| messages.recv_timeout(LONG).unwrap());
    let log = setup.log_of(&setup.root, "first");
    let text = fs::read_to_string(log).unwrap();
    let lines = got.iter().filter(|(id, _)| id == "LOG");
    let lines: Vec<&str> = lines
        .map(|(_, line)| line.split_once(".log: ").unwrap().1)
        .collect();
    assert_eq!(lines, text.lines().collect::<Vec<_>>());
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().syslog.unwrap().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_nobody_answers_for_over_udp_is_said_once() {
    let setup = setup();
    let socket = UdpSocket::bind((support::own_loopback(), 0)).unwrap();
    let address = format!("udp://{}", socket.local_addr().unwrap());
    drop(socket);
    setup.copies.set(None, Some(address.parse().unwrap()));
    is_said_once_and_stays(&setup).await;
}

/// With TLS 1.3 the client is done before the server has looked at its
/// certificate, or at that it has none.
#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_that_wants_a_certificate_of_the_client_is_said_once() {
    let setup = setup();
    let trusted = Authority::new("the company's authority");
    let store = setup._temp.path().join("authorities.pem");
    fs::write(&store, trusted.pem()).unwrap();
    let _trust = trust(&store).await;
    let device = trusted.device(&DEVICE_NAMES, &[]);
    let acceptor = device.acceptor_for_clients_of(&trusted);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tls://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            assert!(acceptor.accept(stream).await.is_err());
        }
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    is_said_once_and_stays(&setup).await;
    serving.abort();
}

/// An administrator adds the authority of the syslog server to the computer's
/// list while the app runs.
#[tokio::test(flavor = "multi_thread")]
async fn an_authority_added_to_the_computers_list_is_taken_without_a_restart() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let known = Authority::new("somebody");
    let added = Authority::new("the company's authority");
    let store = setup._temp.path().join("authorities.pem");
    fs::write(&store, known.pem()).unwrap();
    let _trust = trust(&store).await;
    let acceptor = added.device(&DEVICE_NAMES, &[]).acceptor();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("tls://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(mut stream) = acceptor.accept(stream).await {
                held.push(tokio::spawn(async move {
                    let mut nowhere = tokio::io::sink();
                    let _ = tokio::io::copy(&mut stream, &mut nowhere).await;
                }));
            }
        }
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let told = setup.told(1).await;
    assert!(told[0].contains("certificate"), "{told:?}");

    fs::write(&store, known.pem() + &added.pem()).unwrap();
    assert!(setup.copies.wait(LONG));
    assert_eq!(setup.copies.status().syslog.unwrap().problem, None);
    serving.abort();
}

#[tokio::test]
async fn a_syslog_connection_the_server_closed_is_made_again() {
    let server = TestSshServer::start().await;
    let setup = setup();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    let (send, streams) = mpsc::channel::<TcpStream>();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = send.send(stream.unwrap());
        }
    });
    setup.copies.set(None, Some(address.parse().unwrap()));
    logged(&server, &setup.logs, setup.logs.quick_log("r0")).await;
    let mut first = streams.recv_timeout(LONG).unwrap();
    until_finished(|| framed(&mut first).unwrap());
    let _ = first.flush();
    drop(first);
    thread::sleep(Duration::from_millis(100));

    logged(&server, &setup.logs, setup.logs.quick_log("r1")).await;
    let mut second = streams.recv_timeout(LONG).unwrap();
    is_the_log(&setup, &until_finished(|| framed(&mut second).unwrap()));
}

/// A record that a link in the log folder leads to is not this folder's.
#[cfg(unix)]
#[tokio::test]
async fn a_record_behind_a_link_is_not_copied() {
    let setup = setup();
    let private = setup.root.parent().unwrap().join("private");
    fs::create_dir_all(&private).unwrap();
    fs::create_dir_all(&setup.root).unwrap();
    fs::write(private.join("2026-01-01.jsonl"), "private\n").unwrap();
    std::os::unix::fs::symlink(&private, setup.root.join(RECORD_FOLDER)).unwrap();
    setup.copies.set(Some(setup.base.clone()), None);
    setup.copies.catch_up(&setup.root);
    setup.copies.wait(Duration::from_secs(3));
    let mut left = setup.copied_to();
    while let Some(path) = left.pop() {
        if path.is_dir() {
            left.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else {
            let copied = fs::read(&path).unwrap();
            assert!(!copied.starts_with(b"private"), "{}", path.display());
        }
    }
}
