//! Session logs that rotate, are cleaned up and can be raw (#152): a new file
//! at midnight and at a size, "keep logs for N days", and the bytes as
//! received beside the text. Nothing waits for midnight: the log's clock is
//! moved by the test.

mod support;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, TimeZone};
use enodix_core::approvals::{Approvals, KeptApprovals, RetentionKey, RetentionKind};
use enodix_core::logging::{LogFolder, LogNameTemplate, SessionLog};
use enodix_core::session::{
    AgentApprovals, CloseReason, RemoteForwardApprovals, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize, X11Approvals,
};
use enodix_core::workspace::{Effective, HostId, Origin, Workspace};
use support::{log_begun, next_state, output_ending_with, TestSshServer, COLOR_OUTPUT, PROMPT};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
        .unwrap()
}

/// A clock a test moves.
#[derive(Clone)]
struct Clock {
    base: DateTime<Local>,
    seconds: Arc<AtomicI64>,
}

impl Clock {
    fn new(base: DateTime<Local>) -> Self {
        Self {
            base,
            seconds: Arc::new(AtomicI64::new(0)),
        }
    }

    fn advance(&self, by: chrono::Duration) {
        self.seconds.fetch_add(by.num_seconds(), Ordering::SeqCst);
    }

    fn now(&self) -> DateTime<Local> {
        self.base + chrono::Duration::seconds(self.seconds.load(Ordering::SeqCst))
    }

    fn tell(&self, log: SessionLog) -> SessionLog {
        let clock = self.clone();
        log.with_clock(move || clock.now())
    }
}

/// The file names in `folder`, in the order a file manager sorts them.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn read(folder: &Path, name: &str) -> String {
    fs::read_to_string(folder.join(name)).unwrap()
}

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
    Open {
        manager,
        id,
        events,
    }
}

impl Open {
    /// Types `command` and waits for the prompt; what came back.
    async fn run(&mut self, command: &str) -> Vec<u8> {
        self.manager
            .write(self.id, format!("{command}\r").into_bytes())
            .unwrap();
        output_ending_with(&mut self.events, PROMPT).await
    }

    async fn close(mut self) {
        self.manager.close(self.id).unwrap();
        match next_state(&mut self.events).await {
            SessionState::Closed(reason) => assert_eq!(reason, CloseReason::ClosedLocally),
            other => panic!("expected the session to close, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_new_file_starts_when_the_day_changes() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 23, 59));
    let log = clock.tell(
        LogFolder::new(logs.path())
            .quick_log("r1")
            .with_machine("tester", "lab-pc"),
    );
    let folder = log.folder();
    let mut session = open(&server, log).await;
    output_ending_with(&mut session.events, PROMPT).await;
    session.run("lines 2").await;

    clock.advance(chrono::Duration::minutes(2));
    session.run("lines 1").await;
    session.close().await;

    assert_eq!(
        names(&folder),
        ["2026-12-01_23-59-00.log", "2026-12-02_00-01-00_part002.log"]
    );
    let first = read(&folder, "2026-12-01_23-59-00.log");
    let second = read(&folder, "2026-12-02_00-01-00_part002.log");
    // The first file ends with why, and where the log goes on.
    assert!(first.contains("line 2\n"), "{first}");
    assert!(!first.contains("line 1\ntest-ssh$ lines 1"), "{first}");
    assert!(
        first.ends_with(
            "# Reason: a new day began; the log goes on in 2026-12-02_00-01-00_part002.log\n"
        ),
        "{first}"
    );
    assert!(second.starts_with("# Session log\n# Part: 2 (continues 2026-12-01_23-59-00.log)\n"));
    assert!(
        second.contains("# Started: 2026-12-02 00:01:00"),
        "{second}"
    );
    // Every line is in exactly one file, in order.
    let text = format!(
        "{}{}",
        support::log_body(&first.replace("# Part", "#")),
        support::log_body(&second)
    );
    assert!(text.contains("test-ssh$ lines 1\nline 1\n"), "{text}");
}

#[tokio::test]
async fn the_day_may_be_left_alone() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 23, 59));
    let log = clock.tell(
        LogFolder::new(logs.path())
            .quick_log("r1")
            .with_daily_rotation(false),
    );
    let folder = log.folder();
    let mut session = open(&server, log).await;
    session.run("lines 1").await;
    clock.advance(chrono::Duration::days(3));
    session.run("lines 1").await;
    session.close().await;

    assert_eq!(names(&folder), ["2026-12-01_23-59-00.log"]);
}

#[tokio::test]
async fn a_file_that_reaches_its_size_is_followed_by_one_that_sorts_after_it() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 10, 0));
    let log = clock.tell(LogFolder::new(logs.path()).quick_log("r1"));
    let folder = log.folder();
    let log = log
        .with_header(false)
        .with_daily_rotation(false)
        .with_max_size(Some(100));
    let mut session = open(&server, log).await;
    const ROUNDS: usize = 12;
    for _ in 0..ROUNDS {
        session.run("lines 3").await;
        clock.advance(chrono::Duration::seconds(1));
    }
    session.close().await;

    let names = names(&folder);
    assert!(names.len() >= 3, "{names:?}");
    assert_eq!(names[0], "2026-12-01_10-00-00.log");
    assert!(
        names[1].ends_with("_part002.log") && names[2].ends_with("_part003.log"),
        "{names:?}"
    );
    // No line was cut, and nothing is missing or repeated.
    let all: String = names.iter().map(|name| read(&folder, name)).collect();
    let mut expected = String::new();
    for _ in 0..ROUNDS {
        expected.push_str("test-ssh$ lines 3\nline 1\nline 2\nline 3\n");
    }
    expected.push_str("test-ssh$\n");
    assert_eq!(all, expected);
    // Each file but the last has what the size asks for, and not much more.
    for name in &names[..names.len() - 1] {
        let size = fs::metadata(folder.join(name)).unwrap().len();
        assert!((100..100 + 80).contains(&size), "{name} is {size} bytes");
    }
}

#[tokio::test]
async fn parts_past_the_ninth_still_sort_in_order() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 10, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_header(false)
        .with_daily_rotation(false)
        .with_max_size(Some(1));
    let folder = log.folder();
    let mut session = open(&server, log).await;
    for n in 1..=12 {
        session.run(&format!("lines {n}")).await;
    }
    session.close().await;

    let names = names(&folder);
    assert!(names.len() >= 11, "{names:?}");
    assert!(names[10].ends_with("_part011.log"), "{names:?}");
    // Read in name order, the text is as the session showed it.
    let all: String = names.iter().map(|name| read(&folder, name)).collect();
    assert!(all.starts_with("test-ssh$ lines 1\nline 1\ntest-ssh$ lines 2\n"));
    assert!(all.contains("test-ssh$ lines 12\nline 1\n"));
}

#[tokio::test]
async fn parts_are_named_by_the_template() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 23, 59));
    let template = LogNameTemplate::parse("{host}_{date}").unwrap();
    let log = clock.tell(
        LogFolder::new(logs.path())
            .with_name_template(template)
            .quick_log("r1"),
    );
    let folder = log.folder();
    let mut session = open(&server, log).await;
    session.run("lines 1").await;
    clock.advance(chrono::Duration::minutes(5));
    session.run("lines 1").await;
    session.close().await;

    assert_eq!(
        names(&folder),
        ["r1_2026-12-01.log", "r1_2026-12-02_part002.log"]
    );
}

#[tokio::test]
async fn the_raw_log_is_what_the_device_sent_beside_the_text() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 10, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_header(false)
        .with_raw(true);
    let folder = log.folder();
    let mut session = open(&server, log).await;
    let mut received = output_ending_with(&mut session.events, PROMPT).await;
    received.extend(session.run("colors").await);
    session.close().await;

    assert_eq!(
        names(&folder),
        ["2026-12-01_10-00-00.log", "2026-12-01_10-00-00.raw"]
    );
    let raw = fs::read(folder.join("2026-12-01_10-00-00.raw")).unwrap();
    assert_eq!(raw, received);
    assert!(raw
        .windows(COLOR_OUTPUT.len() - 2)
        .any(|w| w == &COLOR_OUTPUT[..COLOR_OUTPUT.len() - 2]));
    let text = read(&folder, "2026-12-01_10-00-00.log");
    assert!(text.contains("down up\n"), "{text}");
    assert!(!text.contains('\u{1b}'));
}

#[tokio::test]
async fn there_is_no_raw_log_unless_asked_for() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 10, 0));
    let log = clock.tell(LogFolder::new(logs.path()).quick_log("r1"));
    let folder = log.folder();
    let mut session = open(&server, log).await;
    session.run("lines 1").await;
    session.close().await;

    assert_eq!(names(&folder), ["2026-12-01_10-00-00.log"]);
}

#[tokio::test]
async fn the_raw_log_rotates_with_the_text_log() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 23, 59));
    let log = clock.tell(LogFolder::new(logs.path()).quick_log("r1").with_raw(true));
    let folder = log.folder();
    let mut session = open(&server, log).await;
    output_ending_with(&mut session.events, PROMPT).await;
    session.run("lines 1").await;
    clock.advance(chrono::Duration::minutes(2));
    session.run("lines 1").await;
    session.close().await;

    assert_eq!(
        names(&folder),
        [
            "2026-12-01_23-59-00.log",
            "2026-12-01_23-59-00.raw",
            "2026-12-02_00-01-00_part002.log",
            "2026-12-02_00-01-00_part002.raw",
        ]
    );
    let first = fs::read(folder.join("2026-12-01_23-59-00.raw")).unwrap();
    let second = fs::read(folder.join("2026-12-02_00-01-00_part002.raw")).unwrap();
    assert!(String::from_utf8_lossy(&first).contains("lines 1"));
    assert!(String::from_utf8_lossy(&second).contains("test-ssh$"));
    assert!(!String::from_utf8_lossy(&second).contains("# Session log"));
}

#[tokio::test]
async fn a_raw_log_that_cannot_be_written_stops_the_logging_and_not_the_session() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let files = Arc::new(AtomicUsize::new(0));
    let log = LogFolder::new(logs.path())
        .quick_log("r1")
        .with_raw(true)
        .with_sink({
            let files = files.clone();
            move |file| -> Box<dyn Write + Send> {
                // The text file first, then the raw one.
                if files.fetch_add(1, Ordering::SeqCst) == 0 {
                    Box::new(file)
                } else {
                    Box::new(Broken)
                }
            }
        });
    let mut session = open(&server, log).await;
    let failure = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match session.events.next().await {
                Some(SessionEvent::LogFailed(failure)) => return failure,
                Some(SessionEvent::Output(bytes)) => session.events.acknowledge(bytes.len()),
                other => panic!("expected the log failure, got {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for the log failure");
    assert!(
        failure.path.to_string_lossy().ends_with(".raw"),
        "{failure:?}"
    );
    // The session goes on. The first prompt may come only after the failure, so
    // it is the prompt after the answer that is waited for.
    session
        .manager
        .write(session.id, b"lines 1\r".to_vec())
        .unwrap();
    let answered = [b"line 1\r\n", PROMPT].concat();
    output_ending_with(&mut session.events, &answered).await;
    session.close().await;
}

struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Retention.

/// A file in `folder` last written `days` days before `now`.
fn file_from(folder: &Path, name: &str, now: DateTime<Local>, days: i64) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    fs::write(&path, "old\n").unwrap();
    set_age(&path, now, days);
    path
}

fn set_age(path: &Path, now: DateTime<Local>, days: i64) {
    let written = SystemTime::from(now - chrono::Duration::days(days));
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(written)
        .unwrap();
}

async fn start_and_close(server: &TestSshServer, log: SessionLog) {
    let session = open(server, log).await;
    session.close().await;
}

#[tokio::test]
async fn logs_are_kept_for_ever_unless_a_number_of_days_is_set() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = clock.tell(LogFolder::new(logs.path()).quick_log("r1"));
    assert_eq!(log.keep_days(), None);
    let old = file_from(&log.folder(), "2020-01-01_10-00-00.log", clock.now(), 2000);
    start_and_close(&server, log).await;

    assert!(old.exists());
}

#[tokio::test]
async fn old_logs_are_deleted_when_a_log_starts_and_recent_ones_stay() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(7));
    let folder = log.folder();
    let now = clock.now();
    let gone = [
        file_from(&folder, "2026-10-01_10-00-00.log", now, 40),
        // Its raw log, and later parts, go with it; also with a number.
        file_from(&folder, "2026-10-01_10-00-00.raw", now, 40),
        file_from(&folder, "2026-10-01_10-00-00_part002.log", now, 40),
        file_from(&folder, "2026-10-01_10-00-00_part002.raw", now, 40),
        file_from(&folder, "2026-10-01_10-00-00_2.log", now, 40),
        file_from(&folder, "2026-10-01_10-00-00_part010_3.raw", now, 40),
    ];
    let stay = [
        file_from(&folder, "2026-11-28_10-00-00.log", now, 3),
        file_from(&folder, "2026-11-30_10-00-00.raw", now, 1),
    ];
    start_and_close(&server, log).await;

    for path in &gone {
        assert!(!path.exists(), "{} should be deleted", path.display());
    }
    for path in &stay {
        assert!(path.exists(), "{} should stay", path.display());
    }
    // The log of this session is there.
    assert!(folder.join("2026-12-01_12-00-00.log").exists());
}

#[tokio::test]
async fn retention_never_deletes_a_file_the_log_naming_did_not_make() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(1));
    let folder = log.folder();
    let now = clock.now();
    let strangers = [
        "notes.txt",
        "README.md",
        "important.log",
        "router-config.cfg",
        "2026-10-01_10-00-00.log.bak",
        "2026-10-01_10-00-00.txt",
        "2026-10-01.log",
        "x2026-10-01_10-00-00.log",
        "2026-10-01_10-00-00_part2.log",
        "2026-10-01_10-00-00.rawx",
        ".2026-10-01_10-00-00.log",
        "2026-10-01_10-00-00",
    ];
    for name in strangers {
        file_from(&folder, name, now, 400);
    }
    // A folder with a log's name, and what is in it, stays.
    let directory = folder.join("2026-09-01_10-00-00.log");
    fs::create_dir_all(&directory).unwrap();
    let inside = file_from(&directory, "2026-09-01_10-00-00.log", now, 400);
    // A file outside the log folder stays, even named like a log.
    let outside = file_from(logs.path(), "2026-10-01_10-00-00.log", now, 400);
    let sibling = file_from(
        &folder.parent().unwrap().join("other"),
        "2026-10-01_10-00-00.log",
        now,
        400,
    );
    start_and_close(&server, log).await;

    for name in strangers {
        assert!(folder.join(name).exists(), "{name} was deleted");
    }
    assert!(directory.is_dir());
    assert!(inside.exists());
    assert!(outside.exists());
    assert!(sibling.exists());
}

#[tokio::test]
async fn retention_follows_the_name_template() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let template = LogNameTemplate::parse("{ticket}_{host}_{date}").unwrap();
    let log = clock
        .tell(
            LogFolder::new(logs.path())
                .with_name_template(template)
                .quick_log("r1"),
        )
        .with_ticket(Some("CHG1"))
        .with_keep_days(Some(7));
    let folder = log.folder();
    let now = clock.now();
    let made = file_from(&folder, "CHG0_r1_2026-10-01.log", now, 40);
    let made_without_ticket = file_from(&folder, "r1_2026-10-01.log", now, 40);
    // What the default naming made before the template was changed.
    let made_before = file_from(&folder, "2026-10-01_10-00-00.log", now, 40);
    let other = file_from(&folder, "notes_2026-10-01.txt", now, 40);
    let unlike = file_from(&folder, "CHG0_r1_.log", now, 40);
    start_and_close(&server, log).await;

    assert!(!made.exists());
    assert!(!made_without_ticket.exists());
    assert!(!made_before.exists());
    assert!(other.exists());
    assert!(unlike.exists());
}

#[tokio::test]
async fn retention_runs_again_when_a_new_file_starts() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 23, 59));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(3));
    let folder = log.folder();
    // Recent now, past three days a few days into the session.
    let aging = file_from(&folder, "2026-11-29_10-00-00.log", clock.now(), 2);
    let mut session = open(&server, log).await;
    output_ending_with(&mut session.events, PROMPT).await;
    session.run("lines 1").await;
    assert!(aging.exists());
    clock.advance(chrono::Duration::days(5));
    session.run("lines 1").await;
    session.close().await;

    assert!(!aging.exists());
    assert!(folder.join("2026-12-06_23-59-00_part002.log").exists());
}

#[tokio::test]
async fn the_file_being_written_is_never_deleted() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    // A keep of one day, and a clock that jumps 30 days: the files the
    // rotation starts are written now, so by the clock they are a month old
    // when the clean-up after it looks, and only the skip saves them.
    let clock = Clock::new(at(1, 12, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(1))
        .with_raw(true);
    let folder = log.folder();
    let mut session = open(&server, log).await;
    output_ending_with(&mut session.events, PROMPT).await;
    // From the clock's day to 30 days past the real today, whatever it is.
    clock.advance(Local::now() - clock.now() + chrono::Duration::days(30));
    session.run("lines 1").await;
    // Still written to after the clean-up.
    session.run("lines 2").await;
    session.close().await;

    let part = clock.now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let names = names(&folder);
    assert_eq!(
        names,
        [format!("{part}_part002.log"), format!("{part}_part002.raw")],
        "the old part goes, the open ones stay"
    );
    assert!(read(&folder, &names[0]).contains("line 2"));
}

#[tokio::test]
async fn a_clean_up_never_deletes_the_file_another_session_to_the_same_host_is_writing() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let folder = LogFolder::new(logs.path()).quick_log("r1").folder();
    // The first session is idle: its file is old by the clock of the second.
    let first_clock = Clock::new(at(1, 12, 0));
    let first = first_clock.tell(LogFolder::new(logs.path()).quick_log("r1").with_raw(true));
    let mut first = open(&server, first).await;
    output_ending_with(&mut first.events, PROMPT).await;
    log_begun(&folder).await;

    // A month past the real today, whatever it is: the first file's
    // real write time is a month old by this clock.
    let second_clock = Clock::new(Local::now() + chrono::Duration::days(30));
    let second = second_clock.tell(
        LogFolder::new(logs.path())
            .quick_log("r1")
            .with_keep_days(Some(1)),
    );
    start_and_close(&server, second).await;

    let names = names(&folder);
    assert!(
        names.contains(&"2026-12-01_12-00-00.log".to_owned())
            && names.contains(&"2026-12-01_12-00-00.raw".to_owned()),
        "{names:?}"
    );
    // It is still the file the first session writes to.
    first.run("lines 1").await;
    first.close().await;
    assert!(read(&folder, "2026-12-01_12-00-00.log").contains("line 1"));
}

#[tokio::test]
async fn retention_never_follows_or_deletes_a_link() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(1));
    let folder = log.folder();
    let now = clock.now();
    let target = file_from(logs.path(), "somewhere-else.txt", now, 400);
    fs::create_dir_all(&folder).unwrap();
    let link = folder.join("2026-10-01_10-00-00.log");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link);
    if made.is_err() {
        // No right to make links here (Windows without developer mode).
        eprintln!("skipped: cannot create a symbolic link");
        return;
    }
    start_and_close(&server, log).await;

    assert!(fs::symlink_metadata(&link).is_ok(), "the link was deleted");
    assert!(target.exists());
}

/// A directory junction needs no privilege on Windows, unlike a symbolic
/// link: one named like a log, to a folder with an old file in it.
#[cfg(windows)]
#[tokio::test]
async fn retention_never_follows_or_deletes_a_directory_junction() {
    let server = TestSshServer::start().await;
    let logs = TempDir::new().unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = clock
        .tell(LogFolder::new(logs.path()).quick_log("r1"))
        .with_keep_days(Some(1));
    let folder = log.folder();
    let now = clock.now();
    let target = logs.path().join("elsewhere");
    let inside = file_from(&target, "2026-10-01_10-00-00.log", now, 400);
    fs::create_dir_all(&folder).unwrap();
    let junction = folder.join("2026-10-01_10-00-00.log");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&made.stdout)
    );
    start_and_close(&server, log).await;

    assert!(
        fs::symlink_metadata(&junction).is_ok(),
        "the junction was deleted"
    );
    assert!(inside.exists(), "a file behind the junction was deleted");
}

#[tokio::test]
async fn the_raw_log_keeps_the_bytes_of_a_device_that_is_not_utf_8() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        "address: 127.0.0.1\nencoding: windows-1252\nlog_raw: true\nlog_header: false\n".into(),
    )]);
    let logs = TempDir::new().unwrap();
    let id = HostId::new("r1.yaml");
    let clock = Clock::new(at(1, 12, 0));
    let log = clock.tell(
        LogFolder::new(logs.path())
            .host_log(&workspace, &id)
            .unwrap(),
    );
    let folder = log.folder();
    let manager = support::manager();
    let (session, mut events) = manager.open_with(
        SessionTarget::Ssh(server.target()),
        SIZE,
        enodix_core::session::OpenOptions {
            log: Some(log),
            encoding: enodix_core::workspace::Encoding::Windows1252,
            ..Default::default()
        },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let mut session = Open {
        manager,
        id: session,
        events,
    };
    output_ending_with(&mut session.events, PROMPT).await;
    // "caf", 0xE9 (e acute in windows-1252), "!".
    let shown = session.run("raw 636166e921").await;
    session.close().await;

    // The terminal gets UTF-8, the text log too; the raw log the byte.
    assert!(String::from_utf8_lossy(&shown).contains("caf\u{e9}!"));
    let raw = fs::read(folder.join("2026-12-01_12-00-00.raw")).unwrap();
    assert!(raw.windows(5).any(|w| w == [0x63, 0x61, 0x66, 0xe9, 0x21]));
    assert!(!raw.windows(2).any(|w| w == [0xc3, 0xa9]), "decoded");
    assert!(read(&folder, "2026-12-01_12-00-00.log").contains("caf\u{e9}!"));
}

// The settings.

fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

#[test]
fn the_defaults_start_a_new_file_at_midnight_and_at_100_mib_and_keep_everything() {
    let (_temp, workspace) = workspace(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let logs = LogFolder::new("unused");
    let log = logs.host_log(&workspace, &HostId::new("r1.yaml")).unwrap();

    assert!(log.rotates_daily());
    assert_eq!(log.max_size(), Some(100 << 20));
    assert_eq!(log.keep_days(), None);
    assert!(!log.writes_raw());
}

#[test]
fn the_log_settings_are_inherited_like_the_other_log_settings() {
    let (_temp, mut workspace) = workspace(&[
        (
            "Audit/_folder.yaml",
            "log_rotate_daily: false\nlog_max_size: 5\nlog_keep_days: 30\nlog_raw: true\n".into(),
        ),
        ("Audit/a.yaml", "address: 10.0.0.1\n".into()),
        (
            "Audit/b.yaml",
            "address: 10.0.0.2\nlog_max_size: 0\nlog_keep_days: 0\nlog_raw: false\nlog_rotate_daily: true\n"
                .into(),
        ),
    ]);
    // A workspace's retention deletes only once approved here (#357).
    let approvals = Approvals::in_memory();
    let logs = LogFolder::new("unused").with_approvals(approvals.clone());
    workspace.ensure_id().unwrap();
    let unapproved = logs
        .host_log(&workspace, &HostId::new("Audit/a.yaml"))
        .unwrap();
    assert_eq!(unapproved.keep_days(), None);
    approvals
        .approve_retention(RetentionKey {
            workspace: workspace.id().unwrap().into(),
            host: "Audit/a.yaml".into(),
            kind: RetentionKind::LogDays,
            value: 30,
        })
        .unwrap();
    let a = logs
        .host_log(&workspace, &HostId::new("Audit/a.yaml"))
        .unwrap();
    let b = logs
        .host_log(&workspace, &HostId::new("Audit/b.yaml"))
        .unwrap();

    assert!(!a.rotates_daily());
    assert_eq!(a.max_size(), Some(5 << 20));
    assert_eq!(a.keep_days(), Some(30));
    assert!(a.writes_raw());
    assert!(b.rotates_daily());
    assert_eq!(b.max_size(), None);
    assert_eq!(b.keep_days(), None);
    assert!(!b.writes_raw());

    let settings = workspace
        .resolve_host(&HostId::new("Audit/a.yaml"))
        .unwrap()
        .settings;
    assert_eq!(
        settings.log_keep_days,
        Effective {
            value: 30,
            origin: Origin::Folder {
                path: "Audit".into()
            }
        }
    );
}

#[test]
fn a_size_or_a_number_of_days_out_of_range_is_a_problem() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.yaml"), "address: 10.0.0.1\nlog_max_size: -1\n").unwrap();
    fs::write(
        root.join("b.yaml"),
        "address: 10.0.0.2\nlog_keep_days: 99999\n",
    )
    .unwrap();
    fs::write(
        root.join("c.yaml"),
        "address: 10.0.0.3\nlog_raw: yes please\n",
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();

    assert_eq!(workspace.problems().len(), 3, "{:?}", workspace.problems());
}

/// A workspace's `log_keep_days` deletes nothing until approved on this
/// computer (#357), for that workspace and that value or a smaller one;
/// what it would delete is counted for the question.
#[test]
fn a_workspace_log_retention_deletes_nothing_until_approved() {
    let (_temp, mut workspace) =
        workspace(&[("r1.yaml", "address: 10.0.0.1\nlog_keep_days: 7\n".into())]);
    workspace.ensure_id().unwrap();
    let id = HostId::new("r1.yaml");
    let root = TempDir::new().unwrap();
    let approvals = Approvals::in_memory();
    // No approvals at all: never deletes.
    assert_eq!(
        LogFolder::new(root.path())
            .host_log(&workspace, &id)
            .unwrap()
            .keep_days(),
        None
    );
    let logs = LogFolder::new(root.path()).with_approvals(approvals.clone());
    assert_eq!(logs.host_log(&workspace, &id).unwrap().keep_days(), None);
    assert!(!logs.log_retention_approved(&workspace, &id, 7));
    assert!(logs.log_retention_approved(&workspace, &id, 0));

    let folder = logs.create_host_folder(&workspace, &id).unwrap();
    let now = Local::now();
    file_from(&folder, "2020-01-01_10-00-00.log", now, 2000);
    file_from(&folder, "2020-01-01_10-00-00.raw", now, 2000);
    file_from(&folder, "2026-01-01_10-00-00.log", now, 3);
    file_from(&folder, "notes.txt", now, 2000);
    assert_eq!(logs.logs_past(&workspace, &id, 7), 2);
    assert_eq!(logs.logs_past(&workspace, &id, 1), 3);
    assert_eq!(logs.logs_past(&workspace, &id, 0), 0);

    let key = |value| RetentionKey {
        workspace: workspace.id().unwrap().into(),
        host: "r1.yaml".into(),
        kind: RetentionKind::LogDays,
        value,
    };
    // Another workspace's approval, another host's, another kind's, or a
    // larger value do not cover it.
    approvals
        .approve_retention(RetentionKey {
            host: "r2.yaml".into(),
            ..key(1)
        })
        .unwrap();
    approvals
        .approve_retention(RetentionKey {
            workspace: "another".into(),
            ..key(1)
        })
        .unwrap();
    approvals
        .approve_retention(RetentionKey {
            kind: RetentionKind::BackupDays,
            ..key(1)
        })
        .unwrap();
    approvals.approve_retention(key(30)).unwrap();
    assert_eq!(logs.host_log(&workspace, &id).unwrap().keep_days(), None);
    // 7 or less does.
    approvals.approve_retention(key(5)).unwrap();
    assert_eq!(logs.host_log(&workspace, &id).unwrap().keep_days(), Some(7));
    assert!(logs.log_retention_approved(&workspace, &id, 30));
    assert!(!logs.log_retention_approved(&workspace, &id, 4));
}

/// Waits until the session is connected and shows its prompt.
async fn started(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

async fn closed(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.close(id).unwrap();
    while !matches!(next_state(events).await, SessionState::Closed(_)) {}
}

/// An approved retention taken back (#211) deletes nothing more, whatever
/// the session was opened with: not when an open session's log starts a new
/// file, nor when the tab reconnects as it was made, nor in a duplicate.
#[tokio::test]
async fn a_log_retention_taken_back_deletes_nothing_more_in_an_open_tab() {
    let server = TestSshServer::start().await;
    let (_temp, mut workspace) =
        workspace(&[("r1.yaml", "address: 10.0.0.1\nlog_keep_days: 7\n".into())]);
    workspace.ensure_id().unwrap();
    let root = TempDir::new().unwrap();
    let approvals = Approvals::in_memory();
    let key = RetentionKey {
        workspace: workspace.id().unwrap().into(),
        host: "r1.yaml".into(),
        kind: RetentionKind::LogDays,
        value: 7,
    };
    approvals.approve_retention(key.clone()).unwrap();
    let clock = Clock::new(at(1, 12, 0));
    let log = LogFolder::new(root.path())
        .with_approvals(approvals.clone())
        .host_log(&workspace, &HostId::new("r1.yaml"))
        .unwrap();
    let folder = log.folder();
    let old = || file_from(&folder, "2026-10-01_10-00-00.log", clock.now(), 60);

    let deleted = old();
    let mut session = open(&server, clock.tell(log)).await;
    output_ending_with(&mut session.events, PROMPT).await;
    session.run("lines 1").await;
    // The log deletes on a thread of its own: were it still at it, it could
    // take the file written again below.
    tokio::time::timeout(Duration::from_secs(20), async {
        while deleted.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the approved retention deleted nothing");
    let kept_approvals = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept_approvals.take_back_all().taken, 1);

    // The open session's next file.
    let kept = old();
    clock.advance(chrono::Duration::days(1));
    session.run("lines 1").await;
    closed(&session.manager, session.id, &mut session.events).await;
    assert_eq!(deleted, kept);
    assert!(folder.join("2026-12-02_12-00-00_part002.log").exists());
    assert!(kept.exists(), "a new file deleted it");

    // The same tab again, as it was made.
    session.events = session.manager.reconnect(session.id, SIZE).unwrap();
    started(&mut session.events).await;
    let (copy, mut copied) = session.manager.duplicate(session.id, SIZE).unwrap();
    started(&mut copied).await;
    closed(&session.manager, copy, &mut copied).await;
    closed(&session.manager, session.id, &mut session.events).await;
    assert!(kept.exists(), "a reconnect or a duplicate deleted it");

    // Allowed again, it counts again.
    approvals.approve_retention(key).unwrap();
    session.events = session.manager.reconnect(session.id, SIZE).unwrap();
    started(&mut session.events).await;
    session.close().await;
    assert!(!kept.exists());
}
