//! The app quits with sessions open (#154): their logs are finished, footer
//! and record included, where the process would else end with them half
//! written. A test file of its own: it ends every log of its process, so its
//! tests take turns.

mod support;

use std::fs;
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use enodix_core::logging::{check_logs, finish_with_the_app, LogFolder};
use enodix_core::session::{SessionEvent, SessionState, SessionTarget, TerminalSize};
use support::{next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn open_logs_are_finished_as_the_app_quits() {
    let _turn = TURN.lock().await;
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let manager = support::manager();
    let mut sessions = Vec::new();
    // The file of the last one's log is still being created as the app quits
    // (#492): it comes only once `create` is dropped.
    let (create, creation) = mpsc::channel::<()>();
    let creation = Mutex::new(creation);
    let slow = logs.quick_log("r3").with_sink(move |file| {
        let _ = creation.lock().unwrap().recv();
        Box::new(file)
    });
    for log in [logs.quick_log("r1"), logs.quick_log("r2"), slow] {
        let (id, mut events) = manager.open_logged(
            SessionTarget::Ssh(server.target()),
            TerminalSize { cols: 80, rows: 24 },
            Some(log),
        );
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        manager.write(id, b"lines 2\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        sessions.push((id, events));
    }

    let started = Instant::now();
    let slow = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(create);
    });
    assert!(finish_with_the_app(Duration::from_secs(20)));
    assert!(started.elapsed() < Duration::from_secs(20));
    slow.join().unwrap();

    let check = check_logs(temp.path(), None).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.unchanged, check.unfinished.len()), (3, 0));
    // What the sessions still show, and their own end, change nothing.
    for (id, mut events) in sessions {
        manager.write(id, b"lines 1\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    }
    let check = check_logs(temp.path(), None).unwrap();
    assert!(check.passed, "{check:?}");
    for host in ["r1", "r3"] {
        let folder = temp.path().join("quick connect").join(host);
        let log = fs::read_dir(folder).unwrap().next().unwrap().unwrap();
        let text = fs::read_to_string(log.path()).unwrap();
        assert!(text.starts_with("# Session log\n"), "{text}");
        assert_eq!(text.matches("# Ended: ").count(), 1, "{text}");
        assert!(text.contains("line 2\n"), "{text}");
    }
}

/// A session waited for its log as it closed, in vain: quitting does not wait
/// for that disk again (#618), only for the logs of the others.
#[tokio::test]
async fn quitting_waits_for_no_log_that_was_given_up_at_close() {
    let _turn = TURN.lock().await;
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let manager = support::manager();
    let (answer, hangs) = mpsc::channel::<()>();
    let hangs = Mutex::new(hangs);
    let hung = logs.quick_log("r1").with_sink(move |file| {
        let _ = hangs.lock().unwrap().recv();
        Box::new(file)
    });
    let mut sessions = Vec::new();
    for log in [hung, logs.quick_log("r2")] {
        let (id, mut events) = manager.open_logged(
            SessionTarget::Ssh(server.target()),
            TerminalSize { cols: 80, rows: 24 },
            Some(log),
        );
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        sessions.push((id, events));
    }
    let (id, events) = &mut sessions[0];
    manager.close(*id).unwrap();
    let mut failures = 0;
    loop {
        match events.next().await.expect("no state said closed") {
            SessionEvent::State(SessionState::Closed(_)) => break,
            SessionEvent::LogFailed(_) => failures += 1,
            _ => {}
        }
    }
    assert_eq!(failures, 1);

    let started = Instant::now();
    // Not all logs were finished.
    assert!(!finish_with_the_app(Duration::from_secs(20)));
    let took = started.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
    let folder = temp.path().join("quick connect").join("r2");
    let log = fs::read_dir(folder).unwrap().next().unwrap().unwrap();
    let text = fs::read_to_string(log.path()).unwrap();
    assert_eq!(text.matches("# Ended: ").count(), 1, "{text}");
    // The other test expects every log of the process to be finished.
    drop(answer);
    let answered = Instant::now();
    while !finish_with_the_app(Duration::from_secs(20)) {
        assert!(answered.elapsed() < support::WAIT);
        thread::sleep(Duration::from_millis(10));
    }
}
