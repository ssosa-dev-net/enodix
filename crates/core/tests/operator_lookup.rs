//! Who is at this computer (#363): the operator a run, the day's activity
//! and a log's header name is the account the process runs as, asked of
//! the system, not what the environment variables say.

mod support;

use std::process::Command;
use std::time::Duration;

use enodix_core::job::results::Operator;
use enodix_core::logging::{wait_for_operator_lookup, LogFolder};
use enodix_core::session::{SessionEvent, SessionState, SessionTarget, TerminalSize};
use support::{next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

/// Marks the copy of this test binary that `in_a_process_named_someone_else`
/// starts.
const CHILD: &str = "ENODIX_TEST_OPERATOR_CHILD";

/// Runs the test `name` of this binary in a process of its own whose
/// environment names whoever started it as someone else. Set by the
/// parent, never with `set_var` in a running test process (other threads
/// may be reading the environment: undefined on Unix).
fn in_a_process_named_someone_else(name: &str) {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args([
        name,
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for variable in ["USERNAME", "USER", "LOGNAME"] {
        child.env(variable, "someone-else");
    }
    let output = child
        .env(CHILD, "1")
        .output()
        .expect("the test binary runs");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// In the child: the environment is someone else's, and the system has
/// answered.
fn as_someone_else() {
    assert_eq!(
        std::env::var(CHILD).as_deref(),
        Ok("1"),
        "run by its parent test"
    );
    assert_eq!(std::env::var("USERNAME").as_deref(), Ok("someone-else"));
    assert!(wait_for_operator_lookup(Duration::from_secs(30)));
}

/// The account this process runs as, as the system's own tool says:
/// `whoami` (`domain\user` on Windows, the user name on Unix).
fn whoami() -> String {
    let output = Command::new("whoami").output().expect("whoami runs");
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn the_operator_is_the_account_the_process_runs_as_whatever_the_environment_says() {
    in_a_process_named_someone_else("operator_as_someone_else");
}

#[test]
#[ignore = "run by the_operator_is_the_account_the_process_runs_as_whatever_the_environment_says"]
fn operator_as_someone_else() {
    as_someone_else();
    let operator = Operator::here("1.2.3");
    assert_ne!(operator.user, "someone-else");
    // Windows' whoami writes the name in lower case.
    assert_eq!(operator.user.to_lowercase(), whoami().to_lowercase());
    assert!(!operator.user_from_environment);
    assert!(!operator.computer.is_empty());
    // An operator from the system is written as before.
    let yaml = serde_norway::to_string(&operator).unwrap();
    assert!(!yaml.contains("user_from_environment"), "{yaml}");
}

#[test]
fn an_operator_kept_before_reads_as_asked_of_the_system_and_a_fallback_reads_back() {
    let old: Operator =
        serde_norway::from_str("user: ana\ncomputer: NOC-7\napp_version: 1.0.0\n").unwrap();
    assert!(!old.user_from_environment);
    let fallback: Operator = serde_norway::from_str(
        "user: ana\ncomputer: NOC-7\napp_version: 1.0.0\nuser_from_environment: true\n",
    )
    .unwrap();
    assert!(fallback.user_from_environment);
}

#[test]
fn a_logs_header_names_the_account_the_process_runs_as() {
    in_a_process_named_someone_else("header_as_someone_else");
}

#[tokio::test]
#[ignore = "run by a_logs_header_names_the_account_the_process_runs_as"]
async fn header_as_someone_else() {
    as_someone_else();
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let logs = LogFolder::new(temp.path());
    let manager = support::manager();
    let (id, mut events) = manager.open_logged(
        SessionTarget::Ssh(server.target()),
        TerminalSize { cols: 80, rows: 24 },
        Some(logs.quick_log("127.0.0.1")),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    while let Some(event) = events.next().await {
        if let SessionEvent::Output(bytes) = event {
            events.acknowledge(bytes.len());
        }
    }
    let folder = temp.path().join("quick connect").join("127.0.0.1");
    let file = std::fs::read_dir(&folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = std::fs::read_to_string(file).unwrap();
    let line = log
        .lines()
        .find(|line| line.starts_with("# Operating system user: "))
        .unwrap_or_else(|| panic!("{log}"));
    assert_eq!(
        line.to_lowercase(),
        format!("# operating system user: {}", whoami().to_lowercase())
    );
}
