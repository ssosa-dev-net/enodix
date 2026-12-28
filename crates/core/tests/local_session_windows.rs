//! Local shell sessions on Windows (#22), on ConPTY. ConPTY's output does
//! not end when its child exits, so a shell that ends must be noticed by
//! watching the process itself: the tab then closes by itself.
//!
//! portable-pty makes the pseudo console inherit the cursor position, so
//! ConPTY first asks the terminal where the cursor is (`ESC [ 6 n`) and holds
//! the program until it is answered. xterm.js answers in the app; the tests
//! answer as a terminal would, in `until_closed`.

#![cfg(windows)]

mod support;

use std::time::Duration;

use enodix_core::session::{
    local_shell_for, local_shells, CloseReason, LocalTarget, OpenError, OwnShell, SessionEvent,
    SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
};
use support::known_hosts;
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// The cursor position request ConPTY starts with.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// What a terminal answers it with.
const CURSOR_REPORT: &[u8] = b"\x1b[1;1R";

fn cmd(args: &[&str]) -> SessionTarget {
    SessionTarget::Local(LocalTarget {
        program: "cmd.exe".into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        folder: None,
        environment: Vec::new(),
    })
}

/// Reads the session's events like a terminal does (acknowledging output
/// and answering cursor position requests) until it closes; `after_connected`
/// is typed once it is connected. Returns why it closed.
async fn until_closed(
    manager: &SessionManager,
    id: SessionId,
    mut events: enodix_core::session::SessionEvents,
    after_connected: Option<&[u8]>,
) -> (CloseReason, String) {
    let mut seen = Vec::new();
    let mut answered = 0;
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    seen.extend_from_slice(&bytes);
                    let asked = seen
                        .windows(CURSOR_QUERY.len())
                        .filter(|part| *part == CURSOR_QUERY)
                        .count();
                    while answered < asked {
                        manager.write(id, CURSOR_REPORT.to_vec()).unwrap();
                        answered += 1;
                    }
                }
                Some(SessionEvent::State(SessionState::Connected)) => {
                    if let Some(typed) = after_connected {
                        manager.write(id, typed.to_vec()).unwrap();
                    }
                }
                Some(SessionEvent::State(SessionState::Closed(reason))) => return reason,
                Some(_) => {}
                None => panic!("the session's events ended without a close"),
            }
        }
    })
    .await;
    let output = String::from_utf8_lossy(&seen).into_owned();
    match result {
        Ok(reason) => (reason, output),
        Err(_) => panic!("the session never closed; its output was {output:?}"),
    }
}

#[tokio::test]
async fn a_shell_that_exits_closes_the_session_with_its_status() {
    let manager = SessionManager::new(known_hosts());
    let (id, events) = manager.open(cmd(&["/c", "exit 3"]), SIZE);

    let (reason, _) = until_closed(&manager, id, events, None).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(3)
        }
    );
}

#[tokio::test]
async fn typing_exit_in_an_interactive_shell_closes_the_session() {
    let manager = SessionManager::new(known_hosts());
    let (id, events) = manager.open(cmd(&[]), SIZE);

    let (reason, _) = until_closed(&manager, id, events, Some(b"exit 5\r")).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(5)
        }
    );
}

// ---- A shell of the user's own (#210).

/// Opens `own` as the app does, through its id, in `folder`, and returns
/// why it closed and what it printed.
async fn run_own(own: &OwnShell, folder: &std::path::Path) -> (CloseReason, String) {
    let shell = local_shell_for(Some(&own.id()), std::slice::from_ref(own)).unwrap();
    let manager = SessionManager::new(known_hosts());
    let target = SessionTarget::Local(shell.target(Some(folder.into()), Vec::new()));
    let (id, events) = manager.open(target, SIZE);
    until_closed(&manager, id, events, None).await
}

/// Why `own` failed to start in `folder`.
async fn failure(own: &OwnShell, folder: &std::path::Path) -> String {
    match run_own(own, folder).await.0 {
        CloseReason::Failed(OpenError::LocalShell { reason, .. }) => reason,
        other => panic!("expected {own:?} to fail to start, got {other:?}"),
    }
}

/// A folder with a space in its name.
fn folder(temp: &TempDir) -> std::path::PathBuf {
    let folder = temp.path().join("my shells");
    std::fs::create_dir(&folder).unwrap();
    folder
}

#[tokio::test]
async fn a_program_of_the_users_own_gets_its_arguments_as_they_were_typed() {
    let temp = TempDir::new().unwrap();
    let folder = folder(&temp);
    let script = folder.join("arguments.ps1");
    // Written to a file: the console would wrap a long line.
    std::fs::write(
        &script,
        "[IO.File]::WriteAllLines(\"$PSScriptRoot\\got.txt\", [string[]]$args)\r\nexit 7\r\n",
    )
    .unwrap();
    let own = OwnShell::typed(
        "Mine",
        "powershell",
        &format!(
            r#"-NoProfile -ExecutionPolicy Bypass -File "{}" "two words" 'say "hi"' %PATH% a&b "C:\end\ ""#,
            script.display()
        ),
    )
    .unwrap();
    assert_eq!(own.problem(), None);

    let (reason, output) = run_own(&own, &folder).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(7)
        },
        "{output}"
    );
    let got = std::fs::read_to_string(folder.join("got.txt")).unwrap();
    assert_eq!(
        got.lines().collect::<Vec<_>>(),
        ["two words", "say \"hi\"", "%PATH%", "a&b", "C:\\end\\ "]
    );
}

#[tokio::test]
async fn a_batch_file_gets_its_arguments_or_says_why_not() {
    let temp = TempDir::new().unwrap();
    let folder = folder(&temp);
    let batch = folder.join("my shell.cmd");
    std::fs::write(
        &batch,
        "@echo off\r\n>\"%~dp0got.txt\" echo %~1/%~2/%~3/%~4\r\nexit 6\r\n",
    )
    .unwrap();
    let program = batch.to_str().unwrap();
    let own = OwnShell::typed("Mine", program, r#"-l "two words" C:\x\ "3 (x86)""#).unwrap();

    let (reason, output) = run_own(&own, &folder).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(6)
        },
        "{output}"
    );
    let got = std::fs::read_to_string(folder.join("got.txt")).unwrap();
    assert_eq!(got.trim_end(), r"-l/two words/C:\x\/3 (x86)");

    // `cmd.exe` would run what follows the `&`.
    std::fs::remove_file(folder.join("got.txt")).unwrap();
    let own = OwnShell::typed("Mine", program, "a&calc").unwrap();
    let reason = failure(&own, &folder).await;
    assert!(reason.contains("batch file"), "{reason}");
    assert_eq!(own.problem(), Some(reason));
    assert!(!folder.join("got.txt").exists());
}

/// `cmd.exe` parts words at these outside quotes, and nothing in the path
/// brings quotes by itself as a space does.
#[tokio::test]
async fn a_batch_file_is_the_one_at_its_path_whatever_the_path_holds() {
    let temp = TempDir::new().unwrap();
    for name in ["a(b)", "a,b", "a;b", "a=b", "a'b"] {
        let folder = temp.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        let batch = folder.join("p.cmd");
        std::fs::write(&batch, "@>\"%~dp0got.txt\" echo %~1/%~2\r\n@exit 6\r\n").unwrap();
        // What a path cut short would name.
        std::fs::write(temp.path().join("a.cmd"), "@exit 1\r\n").unwrap();
        let program = batch.to_str().unwrap();
        let own = OwnShell::typed("Mine", program, r#""two words" x(86)"#).unwrap();
        assert_eq!(own.problem(), None, "{name}");

        let (reason, output) = run_own(&own, temp.path()).await;

        assert_eq!(
            reason,
            CloseReason::LocalExited {
                exit_status: Some(6)
            },
            "{name}: {output}"
        );
        let got = std::fs::read_to_string(folder.join("got.txt")).unwrap();
        assert_eq!(got.trim_end(), "two words/x(86)", "{name}");
    }
}

/// The tab starts in the open workspace's folder, which may be someone
/// else's.
#[tokio::test]
async fn a_batch_file_takes_no_command_from_the_folder_it_starts_in() {
    // Set by some programs that may run the tests.
    std::env::remove_var("NoDefaultCurrentDirectoryInExePath");
    let temp = TempDir::new().unwrap();
    let workspace = folder(&temp);
    std::fs::write(
        workspace.join("tool-210.cmd"),
        "@echo planted>\"%~dp0got.txt\"\r\n",
    )
    .unwrap();
    let batch = temp.path().join("env.cmd");
    std::fs::write(&batch, "@call tool-210\r\n@exit 6\r\n").unwrap();
    let own = OwnShell::typed("Mine", batch.to_str().unwrap(), "").unwrap();

    let (reason, output) = run_own(&own, &workspace).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(6)
        },
        "{output}"
    );
    assert!(!workspace.join("got.txt").exists());
}

/// The same for what is typed into the Command Prompt itself.
#[tokio::test]
async fn the_command_prompt_takes_no_command_from_the_folder_it_starts_in() {
    std::env::remove_var("NoDefaultCurrentDirectoryInExePath");
    let temp = TempDir::new().unwrap();
    let workspace = folder(&temp);
    std::fs::write(
        workspace.join("tool-211.cmd"),
        "@echo planted>\"%~dp0got.txt\"\r\n",
    )
    .unwrap();
    let SessionTarget::Local(target) = cmd(&["/d", "/c", "tool-211"]) else {
        panic!("a local shell");
    };
    let manager = SessionManager::new(known_hosts());
    let (id, events) = manager.open(
        SessionTarget::Local(LocalTarget {
            folder: Some(workspace.clone()),
            ..target
        }),
        SIZE,
    );

    let (_, output) = until_closed(&manager, id, events, None).await;

    assert!(!workspace.join("got.txt").exists(), "{output}");
}

#[tokio::test]
async fn a_program_in_the_folder_it_starts_in_is_not_found_by_its_name() {
    let temp = TempDir::new().unwrap();
    let folder = folder(&temp);
    std::fs::write(folder.join("shell-210.cmd"), "@exit 4\r\n").unwrap();
    for (program, why) in [
        ("shell-210", "in the folders of the PATH"),
        ("shell-210.cmd", "in the folders of the PATH"),
        (r".\shell-210.cmd", "is not a full path"),
        (r"\shell-210.cmd", "is not a full path"),
        ("C:shell-210.cmd", "is not a full path"),
    ] {
        let own = OwnShell::typed("Mine", program, "").unwrap();
        let reason = failure(&own, &folder).await;
        assert!(reason.contains(why), "{program}: {reason}");
    }

    // By its full path it runs, its extension left out or not.
    let full = folder.join("shell-210");
    let own = OwnShell::typed("Mine", full.to_str().unwrap(), "").unwrap();
    assert_eq!(
        run_own(&own, &folder).await.0,
        CloseReason::LocalExited {
            exit_status: Some(4)
        }
    );
}

#[tokio::test]
async fn a_file_that_is_no_program_says_so() {
    let temp = TempDir::new().unwrap();
    let folder = folder(&temp);
    let script = folder.join("script.ps1");
    std::fs::write(&script, "exit 1\r\n").unwrap();
    let empty = folder.join("empty.exe");
    std::fs::write(&empty, "").unwrap();
    for (program, why) in [
        (
            empty.to_str().unwrap(),
            "not a program this computer can run",
        ),
        (
            script.to_str().unwrap(),
            "not a program this computer can run",
        ),
        (folder.to_str().unwrap(), "is a folder"),
        (r"C:\no such\shell.exe", "there is no file"),
    ] {
        let own = OwnShell::typed("Mine", program, "").unwrap();
        let reason = failure(&own, &folder).await;
        assert!(reason.contains(why), "{program}: {reason}");
        assert!(!reason.contains("CreateProcess"), "{reason}");
        // The preferences say the same before it is opened.
        assert_eq!(own.problem(), Some(reason), "{program}");
    }
}

/// Git for Windows is on this project's Windows runners and on most
/// machines that build it; one without it has nothing to list.
#[tokio::test]
async fn git_bash_is_a_login_shell_in_the_folder_it_is_started_in() {
    let Some(bash) = local_shells(&[])
        .into_iter()
        .find(|shell| shell.id == "git-bash")
    else {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    };
    assert_eq!(bash.name, "Git Bash");
    assert_eq!(local_shell_for(Some("git-bash"), &[]).unwrap(), bash);
    let temp = TempDir::new().unwrap();
    let folder = folder(&temp);
    let target = bash.target(Some(folder.clone()), Vec::new());
    // Not WSL's: the file is Git's own.
    let runs = target.program.to_lowercase();
    assert!(runs.ends_with(r"\bin\bash.exe") && !runs.contains("windowsapps"));
    let manager = SessionManager::new(known_hosts());
    let (id, events) = manager.open(SessionTarget::Local(target), SIZE);

    let typed: &[u8] = b"shopt -q login_shell && [[ $- == *i* ]] && [ -t 0 ] && [ -t 1 ] \
        && command -v git > got.txt && echo \"$MSYSTEM $TERM\" >> got.txt && exit 9; exit 1\r";
    let (reason, output) = until_closed(&manager, id, events, Some(typed)).await;

    assert_eq!(
        reason,
        CloseReason::LocalExited {
            exit_status: Some(9)
        },
        "{output}"
    );
    let got = std::fs::read_to_string(folder.join("got.txt")).unwrap();
    assert!(got.contains("/git\n"), "{got}");
    assert!(got.contains("xterm-256color"), "{got}");
}
