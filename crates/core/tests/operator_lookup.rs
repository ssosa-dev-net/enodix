//! Who is at this computer (#363): the operator a run, the day's activity
//! and a log's header name is the account the process runs as, asked of
//! the system, not what the environment variables say.

mod support;

use std::process::Command;

use enodix_core::job::results::Operator;
use enodix_core::logging::LogFolder;
use enodix_core::session::{SessionEvent, SessionState, SessionTarget, TerminalSize};
use support::{next_state, output_ending_with, TestSshServer, PROMPT};
use tempfile::TempDir;

/// The environment names whoever starts the app as someone else. Set
/// before anything looks the operator up (it is looked up once per
/// process), in every test of this file.
fn pretend_to_be_someone_else() {
    for name in ["USERNAME", "USER", "LOGNAME"] {
        std::env::set_var(name, "someone-else");
    }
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
    pretend_to_be_someone_else();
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

#[tokio::test]
async fn a_logs_header_names_the_account_the_process_runs_as() {
    pretend_to_be_someone_else();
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
