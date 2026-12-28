//! The record of the session logs (#154): a chain of hashes per day beside
//! the logs, and the check of a log folder against it. The sessions are real
//! ones to the test SSH server; the changes are made to the files, as
//! someone with the folder would.

#[path = "support/log_world.rs"]
mod log_world;
mod support;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeZone};
use enodix_core::activity::{ActivityKind, ActivityLog};
use enodix_core::approvals::{Approvals, RetentionKey, RetentionKind};
use enodix_core::configs::ConfigStore;
use enodix_core::history;
use enodix_core::job::results::RunStore;
use enodix_core::logging::{
    check_logs, wait_until_recorded, LogCheck, LogFindingKind, LogFolder, LogNameTemplate,
    SessionLog, RECORD_FOLDER,
};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionRecords, SessionState,
    SessionTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use log_world::{case_counts, FullWhen, World};
use rand::RngExt;
use serde_json::{json, Value};
use support::{log_begun, next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const LONG: Duration = Duration::from_secs(30);

struct Open {
    manager: SessionManager,
    id: SessionId,
    events: SessionEvents,
}

async fn open(server: &TestSshServer, log: SessionLog) -> Open {
    let manager = support::manager();
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    Open {
        manager,
        id,
        events,
    }
}

impl Open {
    async fn run(&mut self, command: &str) {
        self.manager
            .write(self.id, format!("{command}\r").into_bytes())
            .unwrap();
        output_ending_with(&mut self.events, PROMPT).await;
    }

    async fn close(mut self) {
        self.manager.close(self.id).unwrap();
        while !matches!(next_state(&mut self.events).await, SessionState::Closed(_)) {}
    }
}

/// One session logged to `log`, start to end; its record written.
async fn logged(server: &TestSshServer, logs: &LogFolder, log: SessionLog) {
    let mut session = open(server, log).await;
    session.run("lines 2").await;
    session.close().await;
    assert!(wait_until_recorded(logs.root(), LONG));
}

fn check(root: &Path) -> LogCheck {
    check_logs(root, None).unwrap()
}

/// What the check finds once `ends` logs of the record have their end, one of
/// a session whose log gave up among them. Closing that session does not wait
/// for its last line if the device sent more after the failed write.
async fn check_once_ended(root: &Path, ends: usize) -> LogCheck {
    let until = Instant::now() + LONG;
    loop {
        assert!(wait_until_recorded(root, LONG));
        let whole = check(root);
        if whole.unchanged >= ends || !whole.passed || Instant::now() > until {
            return whole;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What was found, as `(kind, file)`.
fn found(check: &LogCheck) -> Vec<(LogFindingKind, String)> {
    check
        .findings
        .iter()
        .map(|finding| (finding.kind, finding.file.clone()))
        .collect()
}

/// The logs the record says the app deleted, as `(file, hash)`.
fn deleted(check: &LogCheck) -> Vec<(String, Option<String>)> {
    check
        .deleted
        .iter()
        .map(|log| (log.file.clone(), log.sha256.clone()))
        .collect()
}

/// The logs of `host` (a quick connection), sorted.
fn logs_of(root: &Path, host: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(root.join("quick connect").join(host))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
}

/// The record's files, sorted.
fn records(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(root.join(RECORD_FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect();
    files.sort();
    files
}

fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
        .unwrap()
}

/// A clock a test moves.
#[derive(Clone)]
struct Clock(DateTime<Local>, Arc<AtomicI64>);

impl Clock {
    fn new(base: DateTime<Local>) -> Self {
        Self(base, Arc::default())
    }

    fn advance(&self, by: chrono::Duration) {
        self.1.fetch_add(by.num_seconds(), Ordering::SeqCst);
    }

    fn tell(&self, log: SessionLog) -> SessionLog {
        let clock = self.clone();
        log.with_clock(move || clock.0 + chrono::Duration::seconds(clock.1.load(Ordering::SeqCst)))
    }
}

#[tokio::test]
async fn logs_that_nobody_touched_pass_the_check() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;
    logged(&server, &logs, logs.quick_log("r2").with_raw(true)).await;

    let check = check(temp.path());
    assert!(check.passed, "{check:?}");
    // r1's text, r2's text and raw log; each started and finished, and the
    // line the day begins with.
    assert_eq!((check.days, check.unchanged, check.entries), (1, 3, 7));
    assert!(check.unfinished.is_empty() && check.earlier.is_empty());
    let last = check.last.unwrap();
    assert_eq!(last.hash.len(), 64);
}

#[tokio::test]
async fn what_is_missing_changed_or_added_is_named() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    for host in ["changed", "longer", "missing", "same"] {
        logged(&server, &logs, logs.quick_log(host)).await;
    }
    // One letter, the size and the date as they were.
    let changed = &logs_of(temp.path(), "changed")[0];
    let modified = fs::metadata(changed).unwrap().modified().unwrap();
    let text = fs::read_to_string(changed).unwrap();
    fs::write(changed, text.replace("line 2", "line 3")).unwrap();
    File::options()
        .write(true)
        .open(changed)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    File::options()
        .append(true)
        .open(&logs_of(temp.path(), "longer")[0])
        .unwrap()
        .write_all(b"one more line\n")
        .unwrap();
    let missing = logs_of(temp.path(), "missing")[0].clone();
    fs::remove_file(&missing).unwrap();
    let same = logs_of(temp.path(), "same")[0].clone();
    fs::copy(&same, same.with_file_name("2026-12-01_10-00-00.log")).unwrap();

    let check = check(temp.path());
    assert!(!check.passed);
    assert_eq!(check.unchanged, 1);
    let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
    assert_eq!(
        found(&check),
        [
            (
                LogFindingKind::Changed,
                format!("quick connect/changed/{}", name(changed))
            ),
            (
                LogFindingKind::Changed,
                format!(
                    "quick connect/longer/{}",
                    name(&logs_of(temp.path(), "longer")[0])
                )
            ),
            (
                LogFindingKind::Missing,
                format!("quick connect/missing/{}", name(&missing))
            ),
            (
                LogFindingKind::Added,
                "quick connect/same/2026-12-01_10-00-00.log".into()
            ),
        ]
    );
}

#[tokio::test]
async fn a_file_from_before_the_record_is_told_apart_from_an_added_one() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("quick connect").join("r1");
    fs::create_dir_all(&folder).unwrap();
    let old = folder.join("2026-01-01_10-00-00.log");
    fs::write(&old, "a log of an older version\n").unwrap();
    File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(86_400))
        .unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;

    let check = check(temp.path());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.earlier, ["quick connect/r1/2026-01-01_10-00-00.log"]);
    assert_eq!(check.unchanged, 1);

    // One put there later, with an older date still.
    let added = folder.join("2025-01-01_10-00-00.log");
    fs::write(&added, "something else\n").unwrap();
    File::options()
        .write(true)
        .open(&added)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(400 * 86_400))
        .unwrap();
    let name = "quick connect/r1/2025-01-01_10-00-00.log";
    let with = self::check(temp.path());
    assert_eq!(found(&with), [(LogFindingKind::Added, name.into())]);

    // Named by a line added to the record: only its beginning does that.
    let record = &records(temp.path())[0];
    let whole = fs::read_to_string(record).unwrap();
    forge(
        record,
        &format!("\"kind\":\"earlier\",\"files\":[\"{name}\"]"),
    );
    let kinds: Vec<_> = found(&self::check(temp.path()))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(kinds, [LogFindingKind::Record]);
    fs::write(record, whole).unwrap();
    fs::remove_file(&added).unwrap();

    // The old one is missed once it is gone.
    fs::remove_file(&old).unwrap();
    let without = self::check(temp.path());
    assert_eq!(
        found(&without),
        [(
            LogFindingKind::Missing,
            "quick connect/r1/2026-01-01_10-00-00.log".into()
        )]
    );
}

/// The logs of an older version, moved with their host and deleted by age.
#[tokio::test]
async fn logs_from_before_the_record_are_followed_too() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = workspace(&temp.path().join("lab"), &server);
    let logs = LogFolder::new(temp.path().join("logs"));
    let id = HostId::new("Lab/r1.yaml");
    let log = logs.host_log(&workspace, &id).unwrap();
    // More than one line of the record names.
    fs::create_dir_all(log.folder()).unwrap();
    for n in 0..250 {
        let old = log
            .folder()
            .join(format!("2026-01-01_10-{:02}-{:02}.log", n / 60, n % 60));
        fs::write(old, "old\n").unwrap();
    }
    logged(&server, &logs, log).await;
    let whole = check(logs.root());
    assert_eq!((whole.passed, whole.earlier.len()), (true, 250));

    let moved = workspace.rename_host(&id, "core-1").unwrap();
    let configs = ConfigStore::new(temp.path().join("configs"));
    let left = history::carry(&workspace, &moved.hosts, &logs, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(logs.root(), LONG));
    let whole = check(logs.root());
    assert_eq!((whole.passed, whole.earlier.len()), (true, 250));

    let clock = Clock::new(Local::now() + chrono::Duration::days(40));
    let log = logs
        .host_log(&workspace, &HostId::new("Lab/core-1.yaml"))
        .unwrap()
        .with_keep_days(Some(30));
    logged(&server, &logs, clock.tell(log)).await;
    let whole = check(logs.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.earlier.len(), whole.unchanged), (0, 1));
    assert_eq!(whole.deleted.len(), 251);
}

#[tokio::test]
async fn a_record_that_was_edited_does_not_hold_together() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    for host in ["r1", "r2"] {
        logged(&server, &logs, logs.quick_log(host)).await;
    }
    let record = &records(temp.path())[0];
    let whole = fs::read_to_string(record).unwrap();
    let lines: Vec<&str> = whole.lines().collect();
    assert_eq!(lines.len(), 5);
    let kept = check(temp.path()).last.unwrap().hash;

    // The log changed, and its line in the record made to fit.
    // (Two sessions of one second can be the same text, hence the first only.)
    let log = &logs_of(temp.path(), "r1")[0];
    let before = sha256(&fs::read(log).unwrap());
    let text = fs::read_to_string(log).unwrap().replace("line 2", "line 3");
    fs::write(log, &text).unwrap();
    let after = sha256(text.as_bytes());
    fs::write(record, whole.replacen(&before, &after, 1)).unwrap();
    let edited = check(temp.path());
    assert_eq!(edited.unchanged, 2, "{edited:?}");
    assert_eq!(edited.findings.len(), 1, "{edited:?}");
    assert_eq!(edited.findings[0].kind, LogFindingKind::Record);
    assert!(edited.findings[0].detail.contains("line 4"), "{edited:?}");

    // A line taken out.
    fs::write(
        record,
        format!("{}\n", [&lines[..2], &lines[3..]].concat().join("\n")),
    )
    .unwrap();
    let cut = check(temp.path());
    assert!(found(&cut)
        .iter()
        .any(|(kind, _)| *kind == LogFindingKind::Record));

    // The end taken off, with the log it was about: nothing in the folder
    // shows it, only the hash kept elsewhere does.
    fs::write(record, format!("{}\n", lines[..3].join("\n"))).unwrap();
    fs::remove_file(&logs_of(temp.path(), "r2")[0]).unwrap();
    fs::write(log, text.replace("line 3", "line 2")).unwrap();
    assert!(check(temp.path()).passed);
    let short = check_logs(temp.path(), Some(&kept)).unwrap();
    assert_eq!(short.kept_found, Some(false));
    assert!(!short.passed);
    fs::write(record, &whole).unwrap();
    let whole = check_logs(temp.path(), Some(&format!(" {}\n", kept.to_uppercase()))).unwrap();
    assert_eq!(whole.kept_found, Some(true));
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Adds a line that fits to the end of the record, as someone who knows
/// how would. It says a time after all that the app does.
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
async fn lines_added_after_a_kept_hash_cannot_hide_a_change() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    for host in ["r1", "r2"] {
        logged(
            &server,
            &logs,
            logs.quick_log(host).with_machine(host, "pc"),
        )
        .await;
    }
    let kept = check(temp.path()).last.unwrap().hash;
    let record = &records(temp.path())[0];
    let whole = fs::read_to_string(record).unwrap();
    let log = &logs_of(temp.path(), "r1")[0];
    let text = fs::read_to_string(log).unwrap();
    let name = |host: &str| {
        let path = &logs_of(temp.path(), host)[0];
        format!(
            "quick connect/{host}/{}",
            path.file_name().unwrap().to_str().unwrap()
        )
    };
    let (r1, r2) = (name("r1"), name("r2"));

    // Finished again with another text, or started again and never finished.
    let other = text.replace("line 2", "line 3");
    fs::write(log, &other).unwrap();
    forge(
        record,
        &format!(
            "\"kind\":\"finished\",\"file\":\"{r1}\",\"size\":{},\"sha256\":\"{}\"",
            other.len(),
            sha256(other.as_bytes())
        ),
    );
    let again = check_logs(temp.path(), Some(&kept)).unwrap();
    assert_eq!(again.kept_found, Some(true));
    assert_eq!(found(&again), [(LogFindingKind::Missing, r1.clone())]);
    fs::write(record, &whole).unwrap();
    forge(record, &format!("\"kind\":\"started\",\"file\":\"{r1}\""));
    assert_eq!(
        found(&check(temp.path())),
        [(LogFindingKind::Missing, r1.clone())]
    );

    // Taken away, as if it had moved onto another log.
    fs::write(record, &whole).unwrap();
    fs::remove_file(log).unwrap();
    forge(
        record,
        &format!("\"kind\":\"moved\",\"from\":\"{r1}\",\"file\":\"{r2}\""),
    );
    assert_eq!(
        found(&check(temp.path())),
        [(LogFindingKind::Missing, r1.clone())]
    );

    // As if the app had deleted it: that is what the record says, so it is
    // listed, not found.
    fs::write(record, &whole).unwrap();
    forge(
        record,
        &format!("\"kind\":\"deleted\",\"file\":\"{r1}\",\"why\":\"kept for 30 days\""),
    );
    let after = check(temp.path());
    assert!(after.passed, "{after:?}");
    let gone = [(r1.clone(), Some(sha256(text.as_bytes())))];
    assert_eq!(deleted(&after), gone);
    assert_eq!(after.deleted[0].at, "2099-12-22T10:00:00Z");
    let deleted_line = fs::read_to_string(record).unwrap();

    // And whatever the name is used for after that: another log finished
    // there, one started, another moved there.
    fs::write(log, &other).unwrap();
    forge(
        record,
        &format!(
            "\"kind\":\"finished\",\"file\":\"{r1}\",\"size\":{},\"sha256\":\"{}\"",
            other.len(),
            sha256(other.as_bytes())
        ),
    );
    let after = check_logs(temp.path(), Some(&kept)).unwrap();
    assert_eq!(after.kept_found, Some(true));
    assert_eq!(deleted(&after), gone, "{after:?}");

    fs::write(record, &deleted_line).unwrap();
    forge(record, &format!("\"kind\":\"started\",\"file\":\"{r1}\""));
    let after = check(temp.path());
    assert_eq!(after.unfinished, [r1.as_str()]);
    assert_eq!(deleted(&after), gone, "{after:?}");

    fs::write(record, &deleted_line).unwrap();
    fs::rename(&logs_of(temp.path(), "r2")[0], log).unwrap();
    forge(
        record,
        &format!("\"kind\":\"moved\",\"from\":\"{r2}\",\"file\":\"{r1}\""),
    );
    let after = check(temp.path());
    assert_eq!((after.passed, after.unchanged), (true, 1), "{after:?}");
    assert_eq!(deleted(&after), gone, "{after:?}");
}

/// A file name without a date is used again once the old log is deleted.
#[tokio::test]
async fn every_log_deleted_under_one_name_is_listed() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path().join("logs"))
        .with_name_template(LogNameTemplate::parse("{host}").unwrap());
    let mut texts = Vec::new();
    for round in 0..3 {
        // Each a year after the last, by its clock and the files' own dates.
        let clock = Clock::new(Local::now() + chrono::Duration::days(365 * round));
        let log = clock.tell(
            logs.quick_log("r1")
                .with_machine("ann", &format!("pc{round}")),
        );
        let log = log.with_keep_days(Some(30));
        logged(&server, &logs, log).await;
        let files = logs_of(logs.root(), "r1");
        assert_eq!(files.len(), 1, "{files:?}");
        texts.push(sha256(&fs::read(&files[0]).unwrap()));
        File::options()
            .write(true)
            .open(&files[0])
            .unwrap()
            .set_modified(clock.0.into())
            .unwrap();
    }
    let check = check(logs.root());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 1);
    let hashes: Vec<_> = deleted(&check).into_iter().map(|(_, hash)| hash).collect();
    assert_eq!(hashes, [Some(texts[0].clone()), Some(texts[1].clone())]);
}

#[tokio::test]
async fn each_day_goes_on_from_the_day_before() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let clock = Clock::new(at(1, 23, 59));
    let mut session = open(&server, clock.tell(logs.quick_log("r1"))).await;
    session.run("lines 1").await;
    log_begun(&logs.quick_log("r1").folder()).await;
    // Past midnight: the log goes on in a new file, and so does the record.
    clock.advance(chrono::Duration::minutes(2));
    session.run("lines 1").await;
    session.close().await;
    clock.advance(chrono::Duration::days(1));
    logged(&server, &logs, clock.tell(logs.quick_log("r1"))).await;

    let days = records(temp.path());
    let names: Vec<_> = days
        .iter()
        .map(|day| day.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["2026-12-01.jsonl", "2026-12-02.jsonl", "2026-12-03.jsonl"]
    );
    let whole = check(temp.path());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.days, whole.unchanged), (3, 3));

    // A finished day's end cannot be taken off, nor a day.
    let first = fs::read_to_string(&days[0]).unwrap();
    let shorter: Vec<&str> = first.lines().collect();
    fs::write(
        &days[0],
        format!("{}\n", shorter[..shorter.len() - 1].join("\n")),
    )
    .unwrap();
    let cut = check(temp.path());
    assert!(
        cut.findings[0].kind == LogFindingKind::Record
            && cut.findings[0].file == "2026-12-02.jsonl"
            && cut.findings[0].detail.contains("2026-12-01"),
        "{cut:?}"
    );
    fs::write(&days[0], &first).unwrap();
    fs::remove_file(&days[1]).unwrap();
    let gone = check(temp.path());
    assert!(
        gone.findings[0].kind == LogFindingKind::Record
            && gone.findings[0].detail.contains("2026-12-02"),
        "{gone:?}"
    );
}

#[tokio::test]
async fn a_clock_set_back_does_not_reopen_a_finished_day() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    for day in [1, 3, 2] {
        let clock = Clock::new(at(day, 12, 0));
        logged(&server, &logs, clock.tell(logs.quick_log("r1"))).await;
    }
    assert_eq!(records(temp.path()).len(), 2);
    let check = check(temp.path());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 3);
}

#[tokio::test]
async fn a_line_a_crash_cut_short_is_removed_and_said() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;
    let record = &records(temp.path())[0];
    File::options()
        .append(true)
        .open(record)
        .unwrap()
        .write_all(b"{\"prev\":\"12")
        .unwrap();
    // Not taken for a change, before the next entry and after it.
    assert!(check(temp.path()).passed);
    logged(&server, &logs, logs.quick_log("r1")).await;
    let after = check(temp.path());
    assert!(after.passed, "{after:?}");
    assert_eq!(after.unchanged, 2);
    let text = fs::read_to_string(record).unwrap();
    assert!(text.contains("\"kind\":\"repaired\""), "{text}");
    assert!(text.contains("\"bytes\":11"), "{text}");

    // The very first line of a day, too.
    let clock = Clock::new(Local::now() + chrono::Duration::days(1));
    fs::write(
        temp.path()
            .join(RECORD_FOLDER)
            .join(format!("{}.jsonl", clock.0.format("%Y-%m-%d"))),
        "{\"pr",
    )
    .unwrap();
    logged(&server, &logs, clock.tell(logs.quick_log("r1"))).await;
    let after = check(temp.path());
    assert!(after.passed, "{after:?}");
    assert_eq!((after.days, after.unchanged), (2, 3));
}

#[tokio::test]
async fn a_log_the_app_did_not_finish_is_listed_as_not_checked() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;
    let mut session = open(&server, logs.quick_log("r2")).await;
    session.run("lines 1").await;
    log_begun(&logs.quick_log("r2").folder()).await;
    assert!(wait_until_recorded(temp.path(), LONG));

    // Still being written: as after a crash, there is no end of it.
    let check = check(temp.path());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 1);
    assert_eq!(check.unfinished.len(), 1);
    assert!(check.unfinished[0].starts_with("quick connect/r2/"));
    session.close().await;
}

#[tokio::test]
async fn several_copies_of_the_app_write_one_record() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("logs");
    fs::create_dir_all(&root).unwrap();
    // The same folder by other names: each has a writer of its own, which
    // only the lock on the file keeps from the others', as between two
    // processes.
    let names = [
        root.clone(),
        root.join("..").join("logs"),
        temp.path()
            .join("..")
            .join(temp.path().file_name().unwrap())
            .join("logs"),
    ];
    let folders: Vec<LogFolder> = names.iter().map(LogFolder::new).collect();
    let mut sessions = Vec::new();
    for round in 0..4 {
        for (n, logs) in folders.iter().enumerate() {
            sessions.push(open(&server, logs.quick_log(&format!("r{round}-{n}"))).await);
        }
    }
    futures::future::join_all(sessions.into_iter().map(Open::close)).await;
    for name in &names {
        assert!(wait_until_recorded(name, LONG));
    }
    let check = check(&root);
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 12);
    // Each log started and finished once, and the line the day begins with.
    // One copy may also have found the others' files there as it began.
    let record = fs::read_to_string(&records(&root)[0]).unwrap();
    let lines = record
        .lines()
        .filter(|line| !line.contains("\"kind\":\"earlier\""));
    assert_eq!(lines.count(), 25, "{record}");
}

#[tokio::test]
async fn a_record_that_cannot_be_written_holds_nothing_up() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("logs");
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs")));
    let logs = LogFolder::new(&root).with_activity(activity.clone());
    fs::create_dir_all(&root).unwrap();
    // A file where the record's folder goes.
    fs::write(root.join(RECORD_FOLDER), "").unwrap();

    let mut session = open(&server, logs.quick_log("r1")).await;
    session.run("lines 2").await;
    let closing = Instant::now();
    session.close().await;
    assert!(closing.elapsed() < Duration::from_secs(3));
    assert!(!wait_until_recorded(&root, Duration::from_millis(100)));
    let text = fs::read_to_string(&logs_of(&root, "r1")[0]).unwrap();
    assert!(text.contains("# Ended: "), "{text}");

    // Said once, however often it is tried.
    let told = || {
        let mut told = activity.day(&ActivityLog::today()).unwrap();
        told.retain(|entry| entry.kind == ActivityKind::Log);
        told
    };
    let deadline = Instant::now() + LONG;
    while told().is_empty() {
        assert!(Instant::now() < deadline, "nothing was said");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(told().len(), 1, "{:?}", told());
    assert!(told()[0].what.contains("record of the session logs"));

    // And written once it can be.
    fs::remove_file(root.join(RECORD_FOLDER)).unwrap();
    assert!(wait_until_recorded(&root, LONG));
    let check = check(&root);
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 1);
}

/// While a batch of entries is written that spans midnight, the new day's
/// file cannot be made: the lines of the day before are there already.
#[tokio::test]
async fn an_entry_is_written_once_however_often_it_is_tried() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let clock = Clock::new(at(1, 23, 59));
    logged(&server, &logs, clock.tell(logs.quick_log("r0"))).await;

    // Held up by another writer, so that everything below waits.
    let folder = temp.path().join(RECORD_FOLDER);
    let other = File::options()
        .write(true)
        .open(folder.join(".lock"))
        .unwrap();
    other.lock().unwrap();
    let mut sessions = Vec::new();
    for host in ["r1", "r2"] {
        let log = clock.tell(logs.quick_log(host).with_daily_rotation(false));
        sessions.push(open(&server, log).await);
    }
    for session in sessions {
        session.close().await;
    }
    clock.advance(chrono::Duration::minutes(2));
    open(&server, clock.tell(logs.quick_log("r3")))
        .await
        .close()
        .await;
    let way = NoNewFiles::in_folder(&folder, "2026-12-02");
    let first = folder.join("2026-12-01.jsonl");
    let lines = fs::read_to_string(&first).unwrap().lines().count();
    other.unlock().unwrap();
    // Tried several times.
    assert!(!wait_until_recorded(temp.path(), Duration::from_secs(5)));
    drop(way);
    assert!(wait_until_recorded(temp.path(), LONG));

    let whole = fs::read_to_string(&first).unwrap();
    assert_eq!(whole.lines().count(), lines + 4, "{whole}");
    let check = check(temp.path());
    assert!(check.passed, "{check:?}");
    assert_eq!((check.days, check.unchanged), (2, 4));
}

/// While it lives, the record cannot begin `day`; what is there can be
/// written to.
struct NoNewFiles(PathBuf);

impl NoNewFiles {
    #[cfg(windows)]
    fn in_folder(folder: &Path, day: &str) -> Self {
        // Not one of the record's files by its name, and in the way of one.
        let way = folder.join(format!("{day}.JSONL"));
        fs::create_dir(&way).unwrap();
        Self(way)
    }

    #[cfg(unix)]
    fn in_folder(folder: &Path, _day: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o500)).unwrap();
        Self(folder.to_path_buf())
    }
}

impl Drop for NoNewFiles {
    fn drop(&mut self) {
        #[cfg(windows)]
        fs::remove_dir(&self.0).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
}

/// A disk whose third write fails partway.
struct Failing(File, usize);

impl Write for Failing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.1 += 1;
        if self.1 == 3 {
            self.0.write_all(&bytes[..1])?;
            return Err(io::Error::other("the disk is full"));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[tokio::test]
async fn a_log_that_gave_up_is_recorded_as_it_was_left() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let log = logs
        .quick_log("r1")
        .with_sink(|file| Box::new(Failing(file, 0)));
    let manager = support::manager();
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"lines 3\r".to_vec()).unwrap();
    while !matches!(events.next().await.unwrap(), SessionEvent::LogFailed(_)) {}
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}

    let whole = check_once_ended(temp.path(), 1).await;
    assert!(whole.passed, "{whole:?}");
    assert_eq!(whole.unchanged, 1);
    let record = fs::read_to_string(&records(temp.path())[0]).unwrap();
    assert!(record.contains("\"readBack\":true"), "{record}");
}

/// A disk that says only as a log is closed that it could not write it.
struct FlushFails(File, bool);

impl Write for FlushFails {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        if std::mem::replace(&mut self.1, true) {
            return Ok(());
        }
        Err(io::Error::other("the disk is full"))
    }
}

/// A log that reached its size cannot be closed: it goes on in the same file
/// up to the line that says it gave up, and only then is its end recorded.
#[tokio::test]
async fn a_log_that_cannot_be_closed_as_the_next_begins_keeps_what_it_holds() {
    const SIZE: u64 = 4 << 20;
    const LINES: usize = 500_000;
    let server = TestSshServer::start().await;
    let mut expected = format!("test-ssh$ lines {LINES}\n");
    for n in 1..=LINES {
        expected.push_str(&format!("line {n}\n"));
    }
    // The text file fails, or the raw one beside it.
    for (raw, fails) in [(false, 0), (true, 0), (true, 1)] {
        let temp = TempDir::new().unwrap();
        let files = AtomicI64::new(0);
        let log = LogFolder::new(temp.path())
            .quick_log("r1")
            .with_header(false)
            .with_max_size(Some(SIZE))
            .with_raw(raw)
            .with_sink(move |file| -> Box<dyn Write + Send> {
                if files.fetch_add(1, Ordering::SeqCst) == fails {
                    Box::new(FlushFails(file, false))
                } else {
                    Box::new(file)
                }
            });
        let mut session = open(&server, log).await;
        let command = format!("lines {LINES}\r").into_bytes();
        session.manager.write(session.id, command).unwrap();
        loop {
            match session.events.next().await.unwrap() {
                SessionEvent::LogFailed(_) => break,
                SessionEvent::Output(bytes) => session.events.acknowledge(bytes.len()),
                other => panic!("expected the log to fail, got {other:?}"),
            }
        }
        session.close().await;
        // The files of the next part were begun, and nothing came of them.
        let each = 1 + usize::from(raw);
        let whole = check_once_ended(temp.path(), each).await;

        let what = format!("raw {raw}, file {fails}");
        let logs = logs_of(temp.path(), "r1");
        let first = logs
            .iter()
            .find(|path| path.extension().is_some_and(|end| end == "log"));
        let text = fs::read_to_string(first.unwrap()).unwrap();
        let gave_up = text.find("§ --- the log gave up").expect("it says so");
        let after = text[gave_up..].lines().count();
        assert_eq!(after, 1, "{what}: it says so in the middle of the log");
        let output = text[..gave_up].trim_end_matches('\n');
        // The raw file is larger, and reaches the size first.
        assert!(output.len() as u64 > SIZE / 2, "{what}: {}", output.len());
        assert!(expected.starts_with(output), "{what}");
        assert!(whole.passed, "{what}: {whole:?}");
        assert_eq!(
            (whole.unchanged, whole.unfinished.len()),
            (each, each),
            "{what}: {whole:?}"
        );
    }
}

/// A log moves with its host while it is written, another host gets that
/// name and logs to a file of the same name, and then the first log cannot be
/// written any more: what is recorded of it is what it holds, not the other.
#[tokio::test]
async fn a_log_that_gave_up_after_its_host_was_renamed_is_not_taken_for_another() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let lab = temp.path().join("lab");
    let mut workspace = workspace(&lab, &server);
    let logs = LogFolder::new(temp.path().join("logs"))
        .with_name_template(LogNameTemplate::parse("{address}").unwrap());
    let id = HostId::new("Lab/r1.yaml");
    let full = Arc::new(AtomicBool::new(false));
    let disk = full.clone();
    let log = logs.host_log(&workspace, &id).unwrap();
    let log = log.with_sink(move |file| Box::new(FullWhen(file, disk.clone())));
    let mut first = open(&server, log).await;
    first.run("lines 1").await;
    log_begun(&logs.host_folder(&workspace, &id).unwrap()).await;

    let host = fs::read_to_string(lab.join("Lab/r1.yaml")).unwrap();
    let moved = workspace.rename_host(&id, "core-1").unwrap();
    let records = SessionRecords::new();
    let left = history::carry(
        &workspace,
        &moved.hosts,
        &logs,
        &ConfigStore::new(temp.path().join("configs")),
        Some(history::Sessions {
            manager: &first.manager,
            records: &records,
        }),
    )
    .left;
    assert_eq!(left, []);
    fs::write(lab.join("Lab/r1.yaml"), host).unwrap();
    let workspace = Workspace::open(&lab).unwrap();
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;

    full.store(true, Ordering::SeqCst);
    first
        .manager
        .write(first.id, b"lines 3\r".to_vec())
        .unwrap();
    while !matches!(
        first.events.next().await.unwrap(),
        SessionEvent::LogFailed(_)
    ) {}
    first.close().await;

    let whole = check_once_ended(logs.root(), 2).await;
    assert!(whole.passed, "{whole:#?}");
    assert_eq!((whole.unchanged, whole.unfinished.len()), (2, 0));
}

/// The clock was two hours ahead as the record began. Right after it is put
/// right, a session deletes an old log and a host is renamed.
#[tokio::test]
async fn what_the_app_does_after_its_clock_was_put_right_passes() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = workspace(&temp.path().join("lab"), &server);
    let logs = LogFolder::new(temp.path().join("logs"));
    let hosts = logs.root().join("quick connect");
    fs::create_dir_all(hosts.join("r1")).unwrap();
    let old = hosts.join("r1").join("2026-01-01_10-00-00.log");
    fs::write(&old, "a log of an older version\n").unwrap();
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(100 * 86_400);
    let file = File::options().write(true).open(&old).unwrap();
    file.set_modified(long_ago).unwrap();
    drop(file);
    // The first lines are of now, and now was two hours ago.
    logged(&server, &logs, logs.quick_log("r2")).await;
    let id = HostId::new("Lab/r1.yaml");
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    let first = check(logs.root());
    assert_eq!((first.passed, first.earlier.len()), (true, 1), "{first:#?}");

    let clock = Clock::new(Local::now() - chrono::Duration::hours(2));
    let log = clock.tell(logs.quick_log("r1")).with_keep_days(Some(30));
    logged(&server, &logs, log).await;
    assert!(!old.exists());
    let after = check(logs.root());
    assert!(after.passed, "{after:#?}");
    assert_eq!((after.unchanged, after.deleted.len()), (3, 1));

    // The app takes the time of a move from the computer.
    let moved = workspace.rename_host(&id, "core-1").unwrap();
    let configs = ConfigStore::new(temp.path().join("configs"));
    let left = history::carry(&workspace, &moved.hosts, &logs, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(logs.root(), LONG));
    let after = check(logs.root());
    assert!(after.passed, "{after:#?}");
}

#[tokio::test]
async fn logs_the_app_deleted_by_age_are_not_missing() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path().join("logs"));
    logged(&server, &logs, logs.quick_log("r1")).await;
    let old = logs_of(logs.root(), "r1")[0].clone();
    let text = fs::read(&old).unwrap();
    let clock = Clock::new(Local::now() + chrono::Duration::days(40));
    logged(
        &server,
        &logs,
        clock.tell(logs.quick_log("r1")).with_keep_days(Some(30)),
    )
    .await;
    assert!(!old.exists());
    let after = check(logs.root());
    assert!(after.passed, "{after:?}");
    assert_eq!(after.unchanged, 1);

    // Put back as it was (from a backup) it is as good as before; another
    // text in its place is not.
    fs::write(&old, &text).unwrap();
    assert!(check(logs.root()).passed);
    fs::write(&old, "something else\n").unwrap();
    assert_eq!(found(&check(logs.root()))[0].0, LogFindingKind::Changed);
}

fn workspace(root: &Path, server: &TestSshServer) -> Workspace {
    fs::create_dir_all(root.join("Lab")).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    let port = server.target().port;
    fs::write(
        root.join("Lab").join("r1.yaml"),
        format!("{{address: 127.0.0.1, port: {port}}}\n"),
    )
    .unwrap();
    Workspace::open(root).unwrap()
}

#[tokio::test]
async fn the_logs_of_a_renamed_host_are_found_where_they_went() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = workspace(&temp.path().join("lab"), &server);
    let logs = LogFolder::new(temp.path().join("logs"));
    let id = HostId::new("Lab/r1.yaml");
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    // One more, open while the host is renamed.
    let mut session = open(&server, logs.host_log(&workspace, &id).unwrap()).await;
    session.run("lines 1").await;

    let moved = workspace.rename_host(&id, "core-1").unwrap();
    let records = SessionRecords::new();
    let left = history::carry(
        &workspace,
        &moved.hosts,
        &logs,
        &ConfigStore::new(temp.path().join("configs")),
        Some(history::Sessions {
            manager: &session.manager,
            records: &records,
        }),
    )
    .left;
    assert_eq!(left, []);
    session.run("lines 1").await;
    session.close().await;
    assert!(wait_until_recorded(logs.root(), LONG));

    let check = check(logs.root());
    assert!(check.passed, "{check:?}");
    assert_eq!((check.unchanged, check.unfinished.len()), (2, 0));
}

/// Another copy of the app renames a host whose session this one logs: the
/// file moves, and this one goes on calling it by the name it knows.
#[tokio::test]
async fn a_log_another_copy_of_the_app_moved_while_open_is_found() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = workspace(&temp.path().join("lab"), &server);
    let ours = LogFolder::new(temp.path().join("logs"));
    // The same folder, of a copy with a writer of its own.
    let theirs = LogFolder::new(temp.path().join("logs").join("..").join("logs"));
    let id = HostId::new("Lab/r1.yaml");
    let mut session = open(&server, theirs.host_log(&workspace, &id).unwrap()).await;
    session.run("lines 1").await;
    log_begun(&theirs.host_folder(&workspace, &id).unwrap()).await;
    assert!(wait_until_recorded(theirs.root(), LONG));

    let configs = ConfigStore::new(temp.path().join("configs"));
    for (from, to) in [("Lab/r1.yaml", "core-1"), ("Lab/core-1.yaml", "core-2")] {
        let moved = workspace.rename_host(&HostId::new(from), to).unwrap();
        let left = history::carry(&workspace, &moved.hosts, &ours, &configs, None).left;
        assert_eq!(left, []);
    }
    assert!(wait_until_recorded(ours.root(), LONG));
    let open = check(ours.root());
    assert!(open.passed, "{open:?}");
    assert_eq!(open.unfinished.len(), 1);
    session.run("lines 1").await;
    session.close().await;
    assert!(wait_until_recorded(theirs.root(), LONG));

    let whole = check(ours.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.unfinished.len()), (1, 0));
}

/// Where the system ignores the case of letters, `sw1` and `SW1` are one
/// folder, which keeps the spelling it was made with. A log in it is one log.
#[tokio::test]
async fn a_host_typed_in_another_case_has_no_log_twice() {
    let server = TestSshServer::start().await;
    for (first, then) in [("sw1", "SW1"), ("SW1", "sw1")] {
        let temp = TempDir::new().unwrap();
        let hosts = temp.path().join("quick connect");
        // From before the record.
        fs::create_dir_all(hosts.join(first)).unwrap();
        let old = hosts.join(first).join("2026-01-01_10-00-00.log");
        fs::write(old, "a log of an older version\n").unwrap();
        let logs = LogFolder::new(temp.path());
        logged(&server, &logs, logs.quick_log(then)).await;
        let whole = check(temp.path());
        assert!(whole.passed, "{whole:?}");
        assert_eq!((whole.unchanged, whole.earlier.len()), (1, 1), "{whole:?}");

        let clock = Clock::new(Local::now() + chrono::Duration::days(40));
        let log = clock.tell(logs.quick_log(first)).with_keep_days(Some(30));
        logged(&server, &logs, log).await;
        let whole = check(temp.path());
        assert!(whole.passed, "{whole:?}");
        let one_folder = fs::read_dir(&hosts).unwrap().count() == 1;
        let (unchanged, deleted) = if one_folder { (1, 2) } else { (2, 1) };
        assert_eq!(whole.unchanged, unchanged, "{whole:?}");
        assert_eq!(whole.deleted.len(), deleted, "{whole:?}");
    }
}

/// The workspace is opened as `lab`, and was as `Lab` before: its host's
/// logs move and are deleted in the folder they are in.
#[cfg(windows)]
#[tokio::test]
async fn a_workspace_opened_in_another_case_moves_and_deletes_its_logs() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let first = workspace(&temp.path().join("Net"), &server);
    let logs = LogFolder::new(temp.path().join("logs"));
    let id = HostId::new("Lab/r1.yaml");
    logged(&server, &logs, logs.host_log(&first, &id).unwrap()).await;
    // One more, open while the host is renamed.
    let mut session = open(&server, logs.host_log(&first, &id).unwrap()).await;
    support::logs_begun(&logs.host_folder(&first, &id).unwrap(), 2).await;

    let mut now = Workspace::open(temp.path().join("net")).unwrap();
    let configs = ConfigStore::new(temp.path().join("configs"));
    // Once in case only.
    for (from, to) in [("Lab/r1.yaml", "R1"), ("Lab/R1.yaml", "core-1")] {
        let moved = now.rename_host(&HostId::new(from), to).unwrap();
        let records = SessionRecords::new();
        let sessions = history::Sessions {
            manager: &session.manager,
            records: &records,
        };
        let left = history::carry(&now, &moved.hosts, &logs, &configs, Some(sessions)).left;
        assert_eq!(left, []);
        assert!(wait_until_recorded(logs.root(), LONG));
        let whole = check(logs.root());
        assert!(whole.passed, "{whole:?}");
        assert_eq!((whole.unchanged, whole.unfinished.len()), (1, 1), "{to}");
    }
    session.run("lines 1").await;
    session.close().await;
    assert!(wait_until_recorded(logs.root(), LONG));
    let whole = check(logs.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.unfinished.len()), (2, 0));

    let clock = Clock::new(Local::now() + chrono::Duration::days(40));
    let log = logs
        .host_log(&now, &HostId::new("Lab/core-1.yaml"))
        .unwrap();
    logged(&server, &logs, clock.tell(log).with_keep_days(Some(30))).await;
    let whole = check(logs.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!(whole.unchanged, 1);
    assert!(
        whole.deleted.len() == 2 && whole.deleted.iter().all(|log| log.sha256.is_some()),
        "{whole:?}"
    );
}

/// Someone gives a host's log folder another case by hand: the logs are
/// there, and the app deletes them under that name.
#[cfg(windows)]
#[tokio::test]
async fn a_log_folder_whose_case_was_changed_by_hand_is_the_same_folder() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("SW1")).await;
    let hosts = temp.path().join("quick connect");
    fs::rename(hosts.join("SW1"), hosts.join("sw1")).unwrap();
    assert!(check(temp.path()).passed);
    let clock = Clock::new(Local::now() + chrono::Duration::days(40));
    let log = clock.tell(logs.quick_log("sw1")).with_keep_days(Some(30));
    logged(&server, &logs, log).await;
    let whole = check(temp.path());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.deleted.len()), (1, 1), "{whole:?}");
    assert!(whole.deleted[0].sha256.is_some(), "{whole:?}");
}

/// Where the case counts, `SW1` and `sw1` are two folders and their logs of
/// one name two logs: one deleted by age says nothing of the other.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn hosts_whose_names_differ_in_case_stay_apart() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let clock = Clock::new(at(1, 10, 0));
    for host in ["SW1", "sw1"] {
        logged(&server, &logs, clock.tell(logs.quick_log(host))).await;
    }
    let later = Clock::new(Local::now() + chrono::Duration::days(40));
    let log = later.tell(logs.quick_log("sw1")).with_keep_days(Some(30));
    logged(&server, &logs, log).await;
    let whole = check(temp.path());
    assert!(whole.passed, "{whole:?}");
    assert_eq!(whole.unchanged, 2);
    let names: Vec<_> = deleted(&whole).into_iter().map(|(file, _)| file).collect();
    assert_eq!(names, ["quick connect/sw1/2026-12-01_10-00-00.log"]);

    fs::remove_file(logs_of(temp.path(), "SW1")[0].clone()).unwrap();
    let kinds: Vec<_> = found(&check(temp.path()))
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(kinds, [LogFindingKind::Missing]);
}

#[test]
fn a_record_cannot_point_the_check_outside_the_folder() {
    let temp = TempDir::new().unwrap();
    let logs = temp.path().join("logs");
    fs::create_dir_all(logs.join("quick connect")).unwrap();
    fs::create_dir_all(logs.join(RECORD_FOLDER)).unwrap();
    fs::write(temp.path().join("secret"), "x").unwrap();
    let hash = sha256(b"x");
    fs::write(
        logs.join(RECORD_FOLDER).join("2026-12-01.jsonl"),
        format!(
            "{{\"prev\":null,\"at\":\"2026-12-01T10:00:00Z\",\"kind\":\"finished\",\"file\":\"quick connect/../../secret\",\"size\":1,\"sha256\":\"{hash}\"}}\n"
        ),
    )
    .unwrap();
    let check = check(&logs);
    assert_eq!(check.unchanged, 0);
    assert_eq!(
        found(&check),
        [
            (LogFindingKind::Record, "2026-12-01.jsonl".into()),
            (LogFindingKind::Missing, "quick connect/../../secret".into())
        ]
    );
}

#[test]
fn a_folder_with_no_record_does_not_pass() {
    let temp = TempDir::new().unwrap();
    let check = check(temp.path());
    assert_eq!((check.days, check.passed), (0, false));
    assert!(check_logs(&temp.path().join("nothing"), None).is_err());
}

/// A link planted in a log folder others can write: never written through.
#[cfg(unix)]
#[tokio::test]
async fn the_record_is_never_written_through_a_link() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("logs");
    let theirs = temp.path().join("profile");
    fs::write(&theirs, "mine\n").unwrap();
    fs::create_dir_all(root.join(RECORD_FOLDER)).unwrap();
    std::os::unix::fs::symlink(
        &theirs,
        root.join(RECORD_FOLDER)
            .join(format!("{}.jsonl", Local::now().format("%Y-%m-%d"))),
    )
    .unwrap();
    let logs = LogFolder::new(&root);
    open(&server, logs.quick_log("r1")).await.close().await;
    assert!(!wait_until_recorded(&root, Duration::from_millis(500)));
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "mine\n");
}

/// Nor through a link in the place of its folder.
#[cfg(unix)]
#[tokio::test]
async fn the_record_is_never_written_into_a_linked_folder() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("logs");
    let theirs = temp.path().join("theirs");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(&theirs).unwrap();
    std::os::unix::fs::symlink(&theirs, root.join(RECORD_FOLDER)).unwrap();
    let logs = LogFolder::new(&root);
    open(&server, logs.quick_log("r1")).await.close().await;
    assert!(!wait_until_recorded(&root, Duration::from_millis(500)));
    assert_eq!(fs::read_dir(&theirs).unwrap().count(), 0);
}

#[tokio::test]
async fn an_approved_retention_of_a_workspace_is_recorded_too() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    workspace(&root, &server);
    fs::write(root.join("_folder.yaml"), "log_keep_days: 5\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let approvals = Approvals::in_memory();
    approvals
        .approve_retention(RetentionKey {
            workspace: "lab-1".into(),
            host: "Lab/r1.yaml".into(),
            kind: RetentionKind::LogDays,
            value: 5,
        })
        .unwrap();
    let logs = LogFolder::new(temp.path().join("logs")).with_approvals(approvals);
    let id = HostId::new("Lab/r1.yaml");
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    let clock = Clock::new(Local::now() + chrono::Duration::days(10));
    logged(
        &server,
        &logs,
        clock.tell(logs.host_log(&workspace, &id).unwrap()),
    )
    .await;
    let check = check(logs.root());
    assert!(check.passed, "{check:?}");
    assert_eq!(check.unchanged, 1);
}

/// Two hosts of a workspace whose folder is `lab`, and where they log.
fn two_hosts(temp: &TempDir, server: &TestSshServer, names: [&str; 2]) -> Workspace {
    let lab = temp.path().join("lab");
    fs::create_dir_all(&lab).unwrap();
    fs::write(lab.join("_workspace.yaml"), "id: lab-1\n").unwrap();
    let port = server.target().port;
    for name in names {
        let host = format!("{{address: 127.0.0.1, port: {port}}}\n");
        fs::write(lab.join(format!("{name}.yaml")), host).unwrap();
    }
    Workspace::open(&lab).unwrap()
}

/// Renames a host and moves its logs, as the app of `logs` does; the record
/// written.
fn rename(temp: &TempDir, workspace: &mut Workspace, logs: &LogFolder, from: &str, to: &str) {
    let moved = workspace.rename_host(&HostId::new(from), to).unwrap();
    let configs = ConfigStore::new(temp.path().join("configs"));
    let left = history::carry(workspace, &moved.hosts, logs, &configs, None).left;
    assert_eq!(left, []);
    assert!(wait_until_recorded(logs.root(), LONG));
}

/// Where the case counts, renaming `SW1` moves its logs and not those of
/// `sw1`, also when both have a log of one name.
#[tokio::test]
async fn renaming_a_host_leaves_the_one_that_differs_in_case_alone() {
    let server = TestSshServer::start().await;
    for (gone, stays) in [("SW1", "sw1"), ("sw1", "SW1")] {
        for template in ["", "{date}_{host}"] {
            let temp = TempDir::new().unwrap();
            if !case_counts(temp.path()) {
                return;
            }
            let mut workspace = two_hosts(&temp, &server, ["SW1", "sw1"]);
            let logs = LogFolder::new(temp.path().join("logs"))
                .with_name_template(LogNameTemplate::parse(template).unwrap());
            let clock = Clock::new(Local::now() - chrono::Duration::hours(1));
            for host in ["SW1.yaml", "sw1.yaml"] {
                let log = logs.host_log(&workspace, &HostId::new(host)).unwrap();
                logged(&server, &logs, clock.tell(log)).await;
            }
            let host = format!("{gone}.yaml");
            rename(&temp, &mut workspace, &logs, &host, "r9");
            let whole = check(logs.root());
            assert!(whole.passed, "{whole:?}");
            assert_eq!(whole.unchanged, 2);
            // The move is in today's record: in the first hour of a day, the
            // logs of an hour ago are in the one before.
            let record = fs::read_to_string(records(logs.root()).last().unwrap()).unwrap();
            let moved = record.lines().last().unwrap();
            assert!(!moved.contains(&format!("/{stays}/")), "{moved}");
        }
    }
}

/// The same for the one whose log is deleted by age, whichever it is.
#[tokio::test]
async fn a_log_deleted_by_age_says_nothing_of_a_host_that_differs_in_case() {
    let server = TestSshServer::start().await;
    for old in ["SW1", "sw1"] {
        let temp = TempDir::new().unwrap();
        if !case_counts(temp.path()) {
            return;
        }
        let logs = LogFolder::new(temp.path().join("logs"));
        let clock = Clock::new(Local::now() - chrono::Duration::hours(1));
        for host in ["SW1", "sw1"] {
            logged(&server, &logs, clock.tell(logs.quick_log(host))).await;
        }
        let later = Clock::new(Local::now() + chrono::Duration::days(40));
        let log = later.tell(logs.quick_log(old)).with_keep_days(Some(30));
        logged(&server, &logs, log).await;
        let whole = check(logs.root());
        assert!(whole.passed, "{whole:?}");
        assert_eq!((whole.unchanged, whole.deleted.len()), (2, 1));
    }
}

/// A name without a time is free again once its log is deleted, and then
/// only the case of the host's name changes.
#[tokio::test]
async fn a_name_used_again_after_the_case_of_its_host_changed_is_one_log() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = two_hosts(&temp, &server, ["SW1", "r2"]);
    let logs = LogFolder::new(temp.path().join("logs"))
        .with_name_template(LogNameTemplate::parse("{address}").unwrap());
    let on_day = |days: i64, log: SessionLog| {
        Clock::new(Local::now() + chrono::Duration::days(days)).tell(log)
    };
    let id = HostId::new("SW1.yaml");
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    let log = logs.host_log(&workspace, &id).unwrap();
    let log = on_day(40, log).with_keep_days(Some(30));
    logged(&server, &logs, log).await;
    rename(&temp, &mut workspace, &logs, "SW1.yaml", "sw1");
    let id = HostId::new("sw1.yaml");
    let log = logs.host_log(&workspace, &id).unwrap();
    logged(&server, &logs, on_day(41, log)).await;
    let whole = check(logs.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.deleted.len()), (2, 1), "{whole:?}");
}

/// A log the record knows only by name, from before it or never finished, is
/// taken away, and a line says that it moved onto another.
#[tokio::test]
async fn a_log_that_cannot_be_checked_does_not_vanish_unsaid() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let hosts = temp.path().join("quick connect");
    fs::create_dir_all(hosts.join("r0")).unwrap();
    fs::write(hosts.join("r0").join("old.log"), "old\n").unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;
    let session = open(&server, logs.quick_log("r2")).await;
    log_begun(&logs.quick_log("r2").folder()).await;
    assert!(wait_until_recorded(logs.root(), LONG));
    let kept = check(temp.path()).last.unwrap().hash;
    let record = &records(temp.path())[0];
    let whole = fs::read_to_string(record).unwrap();
    let name = |host: &str| {
        let path = &logs_of(temp.path(), host)[0];
        let file = path.file_name().unwrap().to_str().unwrap();
        format!("quick connect/{host}/{file}")
    };
    let to = name("r1");
    for host in ["r0", "r2"] {
        let gone = name(host);
        let path = temp.path().join(&gone);
        let text = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        forge(
            record,
            &format!("\"kind\":\"moved\",\"from\":\"{gone}\",\"file\":\"{to}\""),
        );
        let after = check_logs(temp.path(), Some(&kept)).unwrap();
        assert_eq!(after.kept_found, Some(true));
        assert_eq!(found(&after), [(LogFindingKind::Missing, gone)]);
        fs::write(path, text).unwrap();
        fs::write(record, &whole).unwrap();
    }
    session.close().await;
}

/// Another copy of the app renames a host while a session here logs to it,
/// and a new host has the old name, and its log the old file name, before
/// that session ends.
#[tokio::test]
async fn a_name_used_again_while_its_log_is_still_written_elsewhere() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = two_hosts(&temp, &server, ["r1", "r2"]);
    let template = LogNameTemplate::parse("{address}").unwrap();
    let ours = LogFolder::new(temp.path().join("logs")).with_name_template(template.clone());
    let theirs = LogFolder::new(temp.path().join("logs").join("..").join("logs"))
        .with_name_template(template);
    let id = HostId::new("r1.yaml");
    let mut session = open(&server, theirs.host_log(&workspace, &id).unwrap()).await;
    session.run("lines 3").await;
    log_begun(&theirs.host_folder(&workspace, &id).unwrap()).await;
    assert!(wait_until_recorded(theirs.root(), LONG));
    rename(&temp, &mut workspace, &ours, "r1.yaml", "r9");
    rename(&temp, &mut workspace, &ours, "r2.yaml", "r1");
    let mut other = open(&server, ours.host_log(&workspace, &id).unwrap()).await;
    other.run("lines 2").await;
    assert!(wait_until_recorded(ours.root(), LONG));
    session.close().await;
    assert!(wait_until_recorded(theirs.root(), LONG));
    other.close().await;
    assert!(wait_until_recorded(ours.root(), LONG));
    let whole = check(ours.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.unfinished.len()), (2, 0));
}

/// And one deletes by age a log a session here has been idle in for long.
#[tokio::test]
async fn an_open_log_another_copy_of_the_app_deleted_is_deleted() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let ours = LogFolder::new(temp.path().join("logs"));
    let theirs = LogFolder::new(temp.path().join("logs").join("..").join("logs"));
    let session = open(&server, theirs.quick_log("r1")).await;
    log_begun(&theirs.quick_log("r1").folder()).await;
    assert!(wait_until_recorded(theirs.root(), LONG));
    let later = Clock::new(Local::now() + chrono::Duration::days(40));
    let log = later.tell(ours.quick_log("r1")).with_keep_days(Some(30));
    logged(&server, &ours, log).await;
    assert_eq!(logs_of(ours.root(), "r1").len(), 1);
    session.close().await;
    assert!(wait_until_recorded(theirs.root(), LONG));
    let whole = check(ours.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.unfinished.len()), (1, 0));
    // What it held is known all the same.
    assert_eq!(whole.deleted.len(), 1);
    assert!(whole.deleted[0].sha256.is_some(), "{whole:?}");
}

/// Two copies of the app write one record, each its own lines in order. One
/// that waited for the folder writes after the other what happened before.
#[tokio::test]
async fn lines_that_come_late_are_about_the_log_that_was_there_then() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = two_hosts(&temp, &server, ["r1", "r2"]);
    let logs = LogFolder::new(temp.path().join("logs"))
        .with_name_template(LogNameTemplate::parse("{address}").unwrap());
    let id = HostId::new("r1.yaml");
    let between = Duration::from_millis(5);
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    tokio::time::sleep(between).await;
    rename(&temp, &mut workspace, &logs, "r1.yaml", "r9");
    tokio::time::sleep(between).await;
    rename(&temp, &mut workspace, &logs, "r9.yaml", "r8");
    tokio::time::sleep(between).await;
    rename(&temp, &mut workspace, &logs, "r2.yaml", "r1");
    logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
    let record = &records(logs.root())[0];
    let text = fs::read_to_string(record).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    // Begin; the first log: started, finished, moved twice; the second.
    assert_eq!(lines.len(), 7, "{text}");
    // Every order in which a log is started before it is finished, by the
    // process it is of.
    let mut orders = vec![Vec::new()];
    for line in 1..7 {
        let put_in = |order: Vec<usize>| {
            (0..=order.len()).map(move |at| [&order[..at], &[line], &order[at..]].concat())
        };
        orders = orders.into_iter().flat_map(put_in).collect();
    }
    let place = |order: &[usize], line| order.iter().position(|other| *other == line);
    orders.retain(|order| place(order, 1) < place(order, 2) && place(order, 5) < place(order, 6));
    assert_eq!(orders.len(), 180);
    // The record may also begin while the first session is open, or later: its
    // log is then named as one that was there, by the name it has just then.
    let first: Value = serde_json::from_str(lines[1]).unwrap();
    let first = first["file"].as_str().unwrap();
    let mut beginnings = vec![format!("{}\n", lines[0])];
    for (host, after) in [("r1", 1), ("r9", 3), ("r8", 4)] {
        let file = first.replace("/r1/", &format!("/{host}/"));
        let last: Value = serde_json::from_str(lines[after]).unwrap();
        let last = DateTime::parse_from_rfc3339(last["at"].as_str().unwrap()).unwrap();
        let looked = (last + chrono::Duration::milliseconds(1)).to_rfc3339();
        let begin = json!({ "prev": null, "at": looked, "kind": "begin", "after": null });
        let earlier = json!({
            "prev": sha256(begin.to_string().as_bytes()), "at": looked,
            "kind": "earlier", "files": [file],
        });
        beginnings.push(format!("{begin}\n{earlier}\n"));
    }
    let all = beginnings
        .iter()
        .flat_map(|begin| orders.iter().map(move |order| (begin, order)));
    for (beginning, order) in all {
        fs::write(record, beginning).unwrap();
        for line in order {
            // As it is, but for the hash of the line before it.
            let text = fs::read_to_string(record).unwrap();
            let prev = sha256(text.lines().last().unwrap().as_bytes());
            let (_, rest) = lines[*line].split_once(',').unwrap();
            fs::write(record, format!("{text}{{\"prev\":\"{prev}\",{rest}\n")).unwrap();
        }
        let whole = check(logs.root());
        assert!(whole.passed, "{beginning}{order:?}: {whole:?}");
        assert_eq!((whole.unchanged, whole.unfinished.len()), (2, 0));
    }
}

/// The same for logs from before the record, whose names others have by then.
#[tokio::test]
async fn lines_that_come_late_are_about_the_older_log_that_was_there_then() {
    let server = TestSshServer::start().await;
    for by_age in [false, true] {
        let temp = TempDir::new().unwrap();
        let mut workspace = two_hosts(&temp, &server, ["r1", "r2"]);
        let logs = LogFolder::new(temp.path().join("logs"))
            .with_name_template(LogNameTemplate::parse("{address}").unwrap());
        let id = HostId::new("r1.yaml");
        let days = chrono::Duration::days(if by_age { 40 } else { 0 });
        let of = |workspace: &Workspace, host: &HostId| {
            let log = logs.host_log(workspace, host).unwrap();
            log.with_clock(move || Local::now() + days)
        };
        let log = of(&workspace, &id);
        fs::create_dir_all(log.folder()).unwrap();
        fs::write(log.folder().join("127.0.0.1.log"), "from before\n").unwrap();
        // The record begins with another host.
        logged(&server, &logs, of(&workspace, &HostId::new("r2.yaml"))).await;
        let between = Duration::from_millis(5);
        tokio::time::sleep(between).await;
        if by_age {
            logged(&server, &logs, log.with_keep_days(Some(30))).await;
        } else {
            rename(&temp, &mut workspace, &logs, "r1.yaml", "r9");
            tokio::time::sleep(between).await;
            rename(&temp, &mut workspace, &logs, "r2.yaml", "r1");
        }
        tokio::time::sleep(between).await;
        logged(&server, &logs, of(&workspace, &id)).await;
        let whole = check(logs.root());
        assert!(whole.passed, "{whole:?}");

        let record = &records(logs.root())[0];
        let text = fs::read_to_string(record).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        let left = ["\"moved\"", "\"deleted\""];
        let late = lines
            .iter()
            .position(|line| left.iter().any(|kind| line.contains(kind)));
        assert!(late.is_some(), "{text}");
        let late = lines.remove(late.unwrap());
        let last = lines.len();
        for at in 2..=last {
            let mut lines = lines.clone();
            lines.insert(at, late);
            let mut new = format!("{}\n", lines[0]);
            for line in &lines[1..] {
                let prev = sha256(new.lines().last().unwrap().as_bytes());
                let (_, rest) = line.split_once(',').unwrap();
                new.push_str(&format!("{{\"prev\":\"{prev}\",{rest}\n"));
            }
            fs::write(record, &new).unwrap();
            let checked = check(logs.root());
            let what = |check: &LogCheck| {
                let deleted = check.deleted.iter().map(|log| log.file.clone());
                let deleted: Vec<_> = deleted.collect();
                (check.unchanged, check.earlier.clone(), deleted)
            };
            assert!(checked.passed, "{new}{checked:?}");
            assert_eq!(what(&checked), what(&whole), "{new}");
        }
    }
}

/// One copy of the app renames a host, gives its name to another and logs to
/// that; its lines wait for the folder. The other copy renames or cleans up
/// what has the name by then, and writes that down first.
#[tokio::test]
async fn two_that_left_one_name_are_told_apart_in_whatever_order_that_is_written() {
    let server = TestSshServer::start().await;
    for by_age in [false, true] {
        let temp = TempDir::new().unwrap();
        let mut workspace = two_hosts(&temp, &server, ["r1", "r2"]);
        let logs = LogFolder::new(temp.path().join("logs"))
            .with_name_template(LogNameTemplate::parse("{address}").unwrap());
        let id = HostId::new("r1.yaml");
        let between = Duration::from_millis(5);
        logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
        tokio::time::sleep(between).await;
        rename(&temp, &mut workspace, &logs, "r1.yaml", "r9");
        tokio::time::sleep(between).await;
        rename(&temp, &mut workspace, &logs, "r2.yaml", "r1");
        logged(&server, &logs, logs.host_log(&workspace, &id).unwrap()).await;
        tokio::time::sleep(between).await;
        if by_age {
            let log = logs.host_log(&workspace, &id).unwrap();
            File::options()
                .write(true)
                .open(log.folder().join("127.0.0.1.log"))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 86_400))
                .unwrap();
            logged(&server, &logs, log.with_keep_days(Some(30))).await;
        } else {
            rename(&temp, &mut workspace, &logs, "r1.yaml", "r5");
        }
        let whole = check(logs.root());
        assert!(whole.passed, "{whole:?}");
        let record = &records(logs.root())[0];
        let text = fs::read_to_string(record).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // Begin; the first log; its move; the second log; what the other copy
        // did: the lines from there on.
        let theirs = if by_age { 3 } else { 1 };
        let (ours, theirs) = lines[1..].split_at(lines.len() - 1 - theirs);
        assert_eq!(ours.len(), 5, "{text}");
        for at in 2..=ours.len() {
            let mut new = format!("{}\n", lines[0]);
            for line in ours[..at].iter().chain(theirs).chain(&ours[at..]) {
                // As it is, but for the hash of the line before it.
                let prev = sha256(new.lines().last().unwrap().as_bytes());
                let (_, rest) = line.split_once(',').unwrap();
                new.push_str(&format!("{{\"prev\":\"{prev}\",{rest}\n"));
            }
            fs::write(record, &new).unwrap();
            let checked = check(logs.root());
            assert!(checked.passed, "{new}{checked:?}");
            assert_eq!(checked.unchanged, whole.unchanged, "{new}{checked:?}");
            assert_eq!(deleted(&checked), deleted(&whole), "{new}");
        }
    }
}

/// The first lines of a record take a while: the folder is slow, or another
/// program holds its lock. Meanwhile a host with a log from before it is
/// renamed, and its name used again.
#[tokio::test]
async fn what_happens_while_the_first_lines_wait_is_not_told_twice() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = two_hosts(&temp, &server, ["r1", "r2"]);
    let logs = LogFolder::new(temp.path().join("logs"))
        .with_name_template(LogNameTemplate::parse("{address}").unwrap());
    let id = HostId::new("r1.yaml");
    let folder = logs.host_log(&workspace, &id).unwrap().folder();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("127.0.0.1.log"), "from before\n").unwrap();
    let held = log_world::hold(logs.root());

    let session = open(&server, logs.quick_log("core")).await;
    // The first try to write has begun.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let configs = ConfigStore::new(temp.path().join("configs"));
    for (from, to) in [("r1.yaml", "r9"), ("r2.yaml", "r1")] {
        let moved = workspace.rename_host(&HostId::new(from), to).unwrap();
        let left = history::carry(&workspace, &moved.hosts, &logs, &configs, None).left;
        assert_eq!(left, []);
    }
    open(&server, logs.host_log(&workspace, &id).unwrap())
        .await
        .close()
        .await;
    session.close().await;
    drop(held);
    assert!(wait_until_recorded(logs.root(), LONG));
    let whole = check(logs.root());
    assert!(whole.passed, "{whole:?}");
    assert_eq!((whole.unchanged, whole.earlier.len()), (2, 1), "{whole:?}");
    assert!(whole.earlier[0].contains("/r9/"), "{whole:?}");
}

/// The app is killed while it writes the first lines of a record, which name
/// the logs from before it.
#[tokio::test]
async fn a_record_cut_short_in_its_first_lines_names_the_older_logs_later() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("quick connect").join("r1");
    fs::create_dir_all(&folder).unwrap();
    for n in 100..350 {
        fs::write(folder.join(format!("old{n}.log")), "old\n").unwrap();
    }
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r1")).await;
    assert!(check(temp.path()).passed);
    let record = &records(temp.path())[0];
    let whole = fs::read_to_string(record).unwrap();
    let ends: Vec<usize> = whole.match_indices('\n').map(|(at, _)| at + 1).collect();
    let log = logs_of(temp.path(), "r1").remove(0);
    fs::remove_file(log).unwrap();
    // After the first line, in the second, after the third.
    for cut in [ends[0], ends[0] + 20, ends[2]] {
        fs::write(record, &whole[..cut]).unwrap();
        logged(&server, &logs, logs.quick_log("r2")).await;
        let after = check(temp.path());
        assert!(after.passed, "{after:?}");
        assert_eq!((after.unchanged, after.earlier.len()), (1, 250));
        fs::remove_dir_all(temp.path().join("quick connect").join("r2")).unwrap();
    }
}

/// Lines after a kept hash, which anyone can add, that give an open log an
/// end, or one from before the record, or another name: the check names each.
#[tokio::test]
async fn what_lines_after_a_kept_hash_say_of_older_logs_is_named() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("quick connect").join("r1");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("old.log"), "old\n").unwrap();
    let logs = LogFolder::new(temp.path());
    logged(&server, &logs, logs.quick_log("r2")).await;
    fs::write(folder.join("open.log"), "open\n").unwrap();
    let line = |kind: &str, name: &str| {
        let sha256 = sha256(b"forged\n");
        let file = format!("quick connect/r1/{name}");
        json!({ "kind": kind, "file": file, "id": name, "size": 7, "sha256": sha256 })
    };
    log_world::forge(temp.path(), &[line("started", "open.log")]);
    let kept = check(temp.path()).last.unwrap().hash;
    let nothing = check_logs(temp.path(), Some(&kept)).unwrap();
    assert!(nothing.passed, "{nothing:?}");
    assert_eq!(nothing.since_kept, Some(Default::default()));

    for name in ["old.log", "open.log", "new.log"] {
        fs::write(folder.join(name), "forged\n").unwrap();
    }
    let known = logs_of(temp.path(), "r2").remove(0);
    let known = known.file_name().unwrap().to_str().unwrap();
    fs::rename(
        temp.path().join("quick connect").join("r2").join(known),
        folder.join(known),
    )
    .unwrap();
    let (from, to) = ("quick connect/r2", "quick connect/r1");
    log_world::forge(
        temp.path(),
        &[
            line("finished", "old.log"),
            line("finished", "open.log"),
            line("started", "new.log"),
            line("finished", "new.log"),
            json!({ "kind": "moved", "from": from, "file": to }),
        ],
    );
    let told = check_logs(temp.path(), Some(&kept)).unwrap();
    assert!(told.passed, "{told:?}");
    let since = told.since_kept.unwrap();
    assert_eq!(
        since.finished,
        ["quick connect/r1/old.log", "quick connect/r1/open.log"]
    );
    // The one from before the record goes on as a log of its own.
    assert_eq!(
        since.started,
        ["quick connect/r1/old.log", "quick connect/r1/new.log"]
    );
    let moved: Vec<_> = since
        .moved
        .iter()
        .map(|log| (&*log.from, &*log.file))
        .collect();
    let (from, to) = (format!("{from}/{known}"), format!("{to}/{known}"));
    assert_eq!(moved, [(&*from, &*to)]);
    // Without the hash there is nothing to go by.
    assert_eq!(check(temp.path()).since_kept, None);
}

/// Whatever the app does in whatever order leaves the check nothing to say,
/// and what somebody else does to the folder after that, with or without
/// lines in the record that explain it, is found or named.
#[tokio::test(flavor = "multi_thread")]
async fn whatever_the_app_does_passes_and_what_others_do_is_told() {
    let limit = Arc::new(tokio::sync::Semaphore::new(16));
    let mut seeds = tokio::task::JoinSet::new();
    for seed in log_world::seeds(60) {
        let limit = limit.clone();
        seeds.spawn(async move {
            let _one = limit.acquire_owned().await.unwrap();
            a_life_of_a_log_folder(seed).await;
        });
    }
    while let Some(done) = seeds.join_next().await {
        done.unwrap();
    }
}

async fn a_life_of_a_log_folder(seed: u64) {
    let mut world = World::new(seed, 2, |logs| logs).await;
    let mut kept: Option<String> = None;
    for steps in [12, 8] {
        world.live(steps).await;
        world.settle();
        // A session that just started may be deleting old logs.
        let (checked, files) = loop {
            let files = log_world::log_files(&world.root);
            let checked = check_logs(&world.root, kept.as_deref()).unwrap();
            if log_world::log_files(&world.root) == files {
                break (checked, files.len());
            }
        };
        // Nothing was logged yet.
        if checked.days == 0 {
            continue;
        }
        assert!(
            checked.passed,
            "seed {seed}: {:#?}\n{checked:#?}",
            world.did
        );
        let there = checked.unchanged + checked.unfinished.len() + checked.earlier.len();
        assert_eq!(there, files, "seed {seed}: {:#?}\n{checked:#?}", world.did);
        if kept.is_none() || world.rng().random_bool(0.5) {
            kept = Some(checked.last.unwrap().hash);
        }
    }
    world.finish_all().await;
    let Some(kept) = kept else {
        return;
    };
    let before = check_logs(&world.root, Some(&kept)).unwrap();
    assert!(before.passed, "seed {seed}: {:#?}\n{before:#?}", world.did);
    // The end of every other one is known, also if it could not be written
    // any more.
    let mut open = before.unfinished.iter();
    assert!(
        open.all(|log| log.contains("/crashed-")),
        "seed {seed}: {:#?}\n{before:#?}",
        world.did
    );
    let root = world.root.clone();
    if let Some(tampered) = log_world::tamper(world.rng(), &root, &kept, &before) {
        let after = check_logs(&root, Some(&kept)).unwrap();
        assert!(
            tampered.is_told(&after),
            "seed {seed}: {:#?}\n{tampered:#?}\n{after:#?}",
            world.did
        );
    }
}
