//! The app quits with sessions open (#154): their logs are finished, footer
//! and record included, where the process would else end with them half
//! written. A test file of its own: it ends every log of its process.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::logging::{check_logs, finish_with_the_app, LogFolder};
use enodix_core::session::{SessionState, SessionTarget, TerminalSize};
use support::{next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

#[tokio::test]
async fn open_logs_are_finished_as_the_app_quits() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let manager = support::manager();
    let mut sessions = Vec::new();
    for host in ["r1", "r2"] {
        let (id, mut events) = manager.open_logged(
            SessionTarget::Ssh(server.target()),
            TerminalSize { cols: 80, rows: 24 },
            Some(logs.quick_log(host)),
        );
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        manager.write(id, b"lines 2\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        sessions.push((id, events));
    }

    let started = Instant::now();
    assert!(finish_with_the_app(Duration::from_secs(20)));
    assert!(started.elapsed() < Duration::from_secs(20));

    let check = check_logs(temp.path(), None).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.unchanged, check.unfinished.len()), (2, 0));
    // What the sessions still show, and their own end, change nothing.
    for (id, mut events) in sessions {
        manager.write(id, b"lines 1\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    }
    let check = check_logs(temp.path(), None).unwrap();
    assert!(check.passed, "{check:?}");
    let folder = temp.path().join("quick connect").join("r1");
    let log = fs::read_dir(folder).unwrap().next().unwrap().unwrap();
    let text = fs::read_to_string(log.path()).unwrap();
    assert_eq!(text.matches("# Ended: ").count(), 1, "{text}");
    assert!(text.contains("line 2\n"), "{text}");
}
