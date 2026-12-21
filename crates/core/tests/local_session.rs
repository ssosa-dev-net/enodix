//! Local shell sessions (#22): a shell on this computer on a pseudo
//! terminal, observed as the bytes, states and close reasons a user would
//! see. Runs `/bin/sh`, so on Unix only; the Windows shells are covered by
//! the smoke test.

#![cfg(unix)]

mod support;

use std::time::Duration;

use enodix_core::session::{
    local_shell_for, local_shells, CloseReason, LocalTarget, OpenError, OutputOptions, OwnShell,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize, Transport,
};
use support::{known_hosts, next_state, unacknowledged_output};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn sh(folder: Option<&std::path::Path>, environment: &[(&str, &str)]) -> LocalTarget {
    LocalTarget {
        program: "/bin/sh".into(),
        args: Vec::new(),
        folder: folder.map(Into::into),
        environment: environment
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect(),
    }
}

/// Reads (and acknowledges) output until it contains `expected`: a shell
/// prints its prompt after each answer, so the answer is not the end.
async fn output_containing(events: &mut SessionEvents, expected: &[u8]) {
    let mut received = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while !received
            .windows(expected.len())
            .any(|part| part == expected)
        {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    received.extend_from_slice(&bytes);
                }
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await;
    assert!(
        found.is_ok(),
        "never saw {:?}; got {:?}",
        String::from_utf8_lossy(expected),
        String::from_utf8_lossy(&received)
    );
}

async fn open(manager: &SessionManager, target: LocalTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Local(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (id, events)
}

#[tokio::test]
async fn a_local_shell_runs_what_is_typed() {
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(&manager, sh(None, &[])).await;

    manager
        .write(id, b"echo hello-$((6*7))\n".to_vec())
        .unwrap();

    output_containing(&mut events, b"hello-42\r\n").await;
    assert_eq!(manager.transport(id), Ok(Transport::Local));
    assert_eq!(manager.encrypted(id), Ok(true));
}

#[tokio::test]
async fn a_local_shell_starts_in_the_folder_and_gets_the_environment() {
    let folder = TempDir::new().unwrap();
    let real = std::fs::canonicalize(folder.path()).unwrap();
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(
        &manager,
        sh(Some(&real), &[("ENODIX_WORKSPACE", "/some/workspace")]),
    )
    .await;

    manager
        .write(id, b"echo [$PWD] [$ENODIX_WORKSPACE]\n".to_vec())
        .unwrap();

    let expected = format!("[{}] [/some/workspace]\r\n", real.display());
    output_containing(&mut events, expected.as_bytes()).await;
}

#[tokio::test]
async fn a_local_shell_announces_the_terminal_and_follows_its_size() {
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(&manager, sh(None, &[])).await;

    manager
        .write(id, b"echo $TERM; stty size\n".to_vec())
        .unwrap();
    output_containing(&mut events, b"xterm-256color\r\n24 80\r\n").await;

    manager
        .resize(
            id,
            TerminalSize {
                cols: 100,
                rows: 30,
            },
        )
        .unwrap();
    manager.write(id, b"stty size\n".to_vec()).unwrap();
    output_containing(&mut events, b"30 100\r\n").await;
}

#[tokio::test]
async fn exiting_the_shell_closes_the_session_with_its_status() {
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(&manager, sh(None, &[])).await;

    manager.write(id, b"exit 3\n".to_vec()).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::LocalExited {
            exit_status: Some(3)
        })
    );
}

#[tokio::test]
async fn closing_the_session_ends_the_shell() {
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(&manager, sh(None, &[])).await;

    manager.close(id).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );
}

#[tokio::test]
async fn a_program_that_is_not_there_is_a_failure_that_names_it() {
    let manager = SessionManager::new(known_hosts());
    let (_, mut events) = manager.open(
        SessionTarget::Local(LocalTarget {
            program: "/no/such/shell".into(),
            args: Vec::new(),
            folder: None,
            environment: Vec::new(),
        }),
        SIZE,
    );

    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::LocalShell { program, .. })) => {
            assert_eq!(program, "/no/such/shell");
        }
        other => panic!("expected the shell to fail to start, got {other:?}"),
    }
}

#[tokio::test]
async fn a_shell_can_be_reconnected_after_it_ended() {
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = open(&manager, sh(None, &[])).await;
    manager.write(id, b"exit\n".to_vec()).unwrap();
    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::LocalExited { .. })
    ));

    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    manager.write(id, b"echo again\n".to_vec()).unwrap();
    output_containing(&mut events, b"again\r\n").await;
}

#[tokio::test]
async fn output_waits_for_acknowledgement_like_any_session() {
    let window = 4 * 1024;
    let manager = SessionManager::with_output_options(
        known_hosts(),
        OutputOptions {
            window,
            ..OutputOptions::default()
        },
    );
    let (id, mut events) = open(&manager, sh(None, &[])).await;

    manager
        .write(id, b"i=0; while [ $i -lt 4000 ]; do echo line-$i-xxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done\n".to_vec())
        .unwrap();

    let held = unacknowledged_output(&mut events, Duration::from_millis(500)).await;
    // The shell has far more to say than the window, and reading stopped.
    assert!(!held.is_empty());
    assert!(
        held.len() < 4 * window,
        "read {} bytes unacknowledged",
        held.len()
    );
}

#[test]
fn this_computer_has_a_shell_to_open() {
    assert!(!local_shells(&[]).is_empty());
}

// ---- A shell of the user's own (#210).

/// A script in `folder` that prints each argument it got in brackets, then
/// the folder it runs in.
fn script(folder: &std::path::Path, mode: u32) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join("my shell");
    std::fs::write(
        &path,
        "#!/bin/sh\nfor a in \"$@\"; do printf '[%s]' \"$a\"; done\necho \" in $PWD\"\nread x\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path.to_str().unwrap().into()
}

/// Opens the shell `own` as the app does, through its id, and returns why
/// it failed to start.
async fn failure(own: OwnShell, folder: Option<std::path::PathBuf>) -> String {
    let shell = local_shell_for(Some(&own.id()), std::slice::from_ref(&own)).unwrap();
    let manager = SessionManager::new(known_hosts());
    let target = SessionTarget::Local(shell.target(folder, Vec::new()));
    let (_, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::LocalShell { program, reason })) => {
            assert_eq!(program, own.program);
            // The preferences say the same before it is opened.
            assert_eq!(own.problem().as_deref(), Some(reason.as_str()));
            reason
        }
        other => panic!("expected the shell to fail to start, got {other:?}"),
    }
}

#[tokio::test]
async fn a_shell_of_the_users_own_gets_its_arguments_as_they_were_typed() {
    let temp = TempDir::new().unwrap();
    let real = std::fs::canonicalize(temp.path()).unwrap();
    let own = OwnShell::typed(
        "Mine",
        &script(&real, 0o755),
        r#"-l "two words" '$HOME "x"' * """#,
    )
    .unwrap();
    assert_eq!(own.problem(), None);
    let shell = local_shell_for(Some("own:mine"), &[own]).unwrap();
    let manager = SessionManager::new(known_hosts());
    let (_, mut events) = open(&manager, shell.target(Some(real.clone()), Vec::new())).await;

    let expected = format!(
        "[-l][two words][$HOME \"x\"][*][] in {}\r\n",
        real.display()
    );
    output_containing(&mut events, expected.as_bytes()).await;
}

#[tokio::test]
async fn a_shell_of_the_users_own_can_be_a_name_on_the_path() {
    let own = OwnShell::typed("", "sh", "-c 'echo from-$0; read x' me").unwrap();
    assert_eq!(own.name, "sh");
    let shell = local_shell_for(Some("own:sh"), &[own]).unwrap();
    let manager = SessionManager::new(known_hosts());
    let (_, mut events) = open(&manager, shell.target(None, Vec::new())).await;
    output_containing(&mut events, b"from-me\r\n").await;
}

#[tokio::test]
async fn a_shell_of_the_users_own_that_cannot_run_says_why() {
    let temp = TempDir::new().unwrap();
    let not_executable = script(temp.path(), 0o644);
    let folder = temp.path().to_str().unwrap().to_string();
    for (program, why) in [
        (
            not_executable.as_str(),
            "is not a program this user may run",
        ),
        (folder.as_str(), "is a folder"),
        ("/no/such/shell", "there is no file /no/such/shell"),
        ("no-such-shell-210", "in the folders of the PATH"),
        ("./my shell", "is not a full path"),
    ] {
        let own = OwnShell::typed("Mine", program, "").unwrap();
        let reason = failure(own, Some(temp.path().into())).await;
        assert!(reason.contains(why), "{program}: {reason}");
    }
}

#[tokio::test]
async fn a_program_in_the_folder_it_starts_in_is_not_found_by_its_name() {
    let temp = TempDir::new().unwrap();
    script(temp.path(), 0o755);
    let own = OwnShell::typed("Mine", "my shell", "").unwrap();
    let reason = failure(own, Some(temp.path().into())).await;
    assert!(reason.contains("in the folders of the PATH"), "{reason}");
}

#[test]
fn an_id_is_looked_up_and_never_run() {
    // What a saved tab holds: only the preferences can say what it runs.
    let temp = TempDir::new().unwrap();
    let path = script(temp.path(), 0o755);
    let first = local_shells(&[]).remove(0);
    assert_eq!(local_shell_for(Some(&path), &[]).unwrap(), first);
    let gone = local_shell_for(Some(&format!("own:{path}")), &[]).unwrap_err();
    assert!(gone.contains("no longer"), "{gone}");
}

#[test]
fn the_users_own_shells_come_after_the_computers() {
    let own = [
        OwnShell::typed("Mine", "sh", "-c 'echo hi'").unwrap(),
        OwnShell::typed("Gone", "/no/such/shell", "").unwrap(),
    ];
    let listed = local_shells(&own);
    let computers = local_shells(&[]);
    assert_eq!(listed[..computers.len()], computers);
    assert!(computers.iter().all(|shell| shell.own.is_none()));
    let [mine, gone] = &listed[computers.len()..] else {
        panic!("{listed:?}");
    };
    assert_eq!((mine.id.as_str(), mine.name.as_str()), ("own:Mine", "Mine"));
    assert_eq!(mine.own.as_ref().unwrap().arguments, "-c \"echo hi\"");
    // One that is not there is listed too, with its reason asked for apart.
    assert_eq!(gone.own.as_ref().unwrap().program, "/no/such/shell");
}
