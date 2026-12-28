//! Session logging: every session to a workspace host is written to a plain
//! text file under the per-user log folder (here, always a temp folder),
//! organised by workspace, tree path, host and start time, unless the
//! host's resolved `logging` setting is off. A log that cannot be written
//! is reported and the session goes on.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use enodix_core::activity::{ActivityKind, ActivityLog};
use enodix_core::job::results::RunStore;
use enodix_core::logging::{LogFolder, PlainText, SessionLog, APP_MARK};
use enodix_core::session::{
    CloseReason, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{
    next_state, numbered_lines, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME, WAIT,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A workspace folder called `lab` made of `files` (relative path, text).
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

/// A host file for the test server.
fn host(server: &TestSshServer, extra: &str) -> String {
    format!("address: 127.0.0.1\nport: {}\n{extra}", server.port())
}

/// A session to the workspace host `id` with the password login, logged as
/// its settings say.
fn open(
    manager: &SessionManager,
    logs: &LogFolder,
    workspace: &Workspace,
    id: &str,
) -> (SessionId, SessionEvents) {
    let id = HostId::new(id);
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    manager.open_logged(
        SessionTarget::Ssh(target),
        SIZE,
        logs.host_log(workspace, &id),
    )
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

/// Types `line` and Enter, and waits for the next prompt.
async fn run(manager: &SessionManager, id: SessionId, events: &mut SessionEvents, line: &str) {
    manager.write(id, format!("{line}\r").into_bytes()).unwrap();
    output_ending_with(events, PROMPT).await;
}

/// Every file below `folder`, as paths relative to it with `/`.
fn files_below(folder: &Path) -> Vec<String> {
    fn walk(base: &Path, folder: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                // The record of the logs, not one of them (#154).
                continue;
            }
            if path.is_dir() {
                walk(base, &path, found);
            } else {
                let relative = path.strip_prefix(base).unwrap();
                let parts: Vec<_> = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                found.push(parts.join("/"));
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, folder, &mut found);
    found.sort();
    found
}

/// The log files in `folder`, by name; none while it is not there (it is
/// created with its first log).
fn logs_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
}

/// Whether `name` is a start time as log files are named:
/// `YYYY-MM-DD_HH-MM-SS.log`, maybe with `_<n>` before `.log`.
fn is_start_time_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".log") else {
        return false;
    };
    let time = stem.get(..19).unwrap_or("");
    let shape = time.chars().enumerate().all(|(i, c)| match i {
        4 | 7 | 13 | 16 => c == '-',
        10 => c == '_',
        _ => c.is_ascii_digit(),
    });
    let rest = &stem[time.len()..];
    time.len() == 19
        && shape
        && (rest.is_empty()
            || rest
                .strip_prefix('_')
                .is_some_and(|n| n.parse::<u32>().is_ok()))
}

async fn closed(events: &mut SessionEvents) -> CloseReason {
    match next_state(events).await {
        SessionState::Closed(reason) => reason,
        other => panic!("expected the session to close, got {other:?}"),
    }
}

#[tokio::test]
async fn an_ssh_session_is_logged_by_workspace_tree_path_host_and_start_time() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("Europe/Madrid/r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();

    let before = now();
    let (id, mut events) = open(&manager, &logs, &workspace, "Europe/Madrid/r1.yaml");
    connected(&mut events).await;
    let after = now();
    run(&manager, id, &mut events, "colors").await;
    run(&manager, id, &mut events, "lines 2").await;
    manager.close(id).unwrap();
    assert_eq!(closed(&mut events).await, CloseReason::ClosedLocally);

    let folder = log_root
        .path()
        .join("workspaces")
        .join("lab")
        .join("Europe")
        .join("Madrid")
        .join("r1");
    assert_eq!(
        logs.host_folder(&workspace, &HostId::new("Europe/Madrid/r1.yaml")),
        Some(folder.clone())
    );
    let files = logs_in(&folder);
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(is_start_time_name(&name), "{name}");
    // Named after the local time the session connected.
    assert!(
        (before.as_str()..=after.as_str()).contains(&&name[..19]),
        "{name} should be between {before} and {after}"
    );
    // Plain text: the colour sequences are gone, line ends are `\n`, and the
    // unfinished prompt line is written when the session closes.
    assert_eq!(
        support::log_body(&fs::read_to_string(&files[0]).unwrap()),
        "test-ssh$ colors\ndown up\ntest-ssh$ lines 2\nline 1\nline 2\ntest-ssh$\n"
    );
    // Nothing else was written anywhere under the log folder.
    assert_eq!(files_below(log_root.path()).len(), 1);
}

/// The local time now as log file names write it.
fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

#[tokio::test]
async fn hosts_beneath_a_folder_with_logging_off_are_not_logged() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[
        ("Secure/_folder.yaml", "logging: false\n".into()),
        ("Secure/fw1.yaml", host(&server, "")),
        ("Secure/Vault/fw2.yaml", host(&server, "")),
        ("Secure/audited.yaml", host(&server, "logging: true\n")),
        ("Branch/sw1.yaml", host(&server, "")),
    ]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();

    // What the resolved setting gives.
    let host_log = |id: &str| logs.host_log(&workspace, &HostId::new(id));
    assert_eq!(host_log("Secure/fw1.yaml"), None);
    assert_eq!(host_log("Secure/Vault/fw2.yaml"), None);
    assert!(host_log("Secure/audited.yaml").is_some());
    assert!(host_log("Branch/sw1.yaml").is_some());

    // A whole session to a host beneath the folder writes nothing.
    let (id, mut events) = open(&manager, &logs, &workspace, "Secure/Vault/fw2.yaml");
    connected(&mut events).await;
    run(&manager, id, &mut events, "lines 3").await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert_eq!(
        closed(&mut events).await,
        CloseReason::RemoteExited {
            exit_status: Some(0)
        }
    );
    assert_eq!(files_below(log_root.path()), Vec::<String>::new());

    // The host that turns it back on for itself is logged.
    let (id, mut events) = open(&manager, &logs, &workspace, "Secure/audited.yaml");
    connected(&mut events).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;
    let files = files_below(log_root.path());
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(
        files[0].starts_with("workspaces/lab/Secure/audited/"),
        "{files:?}"
    );
    assert_eq!(
        support::log_body(&fs::read_to_string(log_root.path().join(&files[0])).unwrap()),
        "test-ssh$ exit\n"
    );
}

#[tokio::test]
async fn each_connection_of_a_session_gets_its_own_log() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();

    let (id, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    connected(&mut events).await;
    run(&manager, id, &mut events, "lines 1").await;
    manager.close(id).unwrap();
    closed(&mut events).await;

    let mut events = manager.reconnect(id, SIZE).unwrap();
    connected(&mut events).await;
    run(&manager, id, &mut events, "lines 2").await;
    manager.close(id).unwrap();
    closed(&mut events).await;

    let (copy, mut events) = manager.duplicate(id, SIZE).unwrap();
    connected(&mut events).await;
    run(&manager, copy, &mut events, "lines 3").await;
    manager.close(copy).unwrap();
    closed(&mut events).await;

    let folder = log_root.path().join("workspaces").join("lab").join("r1");
    let files = logs_in(&folder);
    assert_eq!(files.len(), 3, "{files:?}");
    let mut contents: Vec<_> = files
        .iter()
        .map(|file| {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            assert!(is_start_time_name(&name), "{name}");
            support::log_body(&fs::read_to_string(file).unwrap())
        })
        .collect();
    contents.sort();
    assert_eq!(
        contents,
        [
            "test-ssh$ lines 1\nline 1\ntest-ssh$\n",
            "test-ssh$ lines 2\nline 1\nline 2\ntest-ssh$\n",
            "test-ssh$ lines 3\nline 1\nline 2\nline 3\ntest-ssh$\n",
        ]
    );
}

/// What a terminal in a tab that is not shown does with output (#102): it
/// parks it, keeping only the last `KEPT` bytes as a scrollback would,
/// and acknowledges each batch once parked, drawing nothing. Resolves to
/// the bytes kept once the session has closed.
fn park(mut events: SessionEvents) -> tokio::task::JoinHandle<Vec<u8>> {
    const KEPT: usize = 64 * 1024;
    tokio::spawn(async move {
        let mut kept = Vec::new();
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                kept.extend_from_slice(&bytes);
                if kept.len() > KEPT {
                    kept.drain(..kept.len() - KEPT);
                }
                events.acknowledge(bytes.len());
            }
        }
        kept
    })
}

#[tokio::test]
async fn a_session_whose_output_is_only_parked_is_read_and_logged_to_the_end() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    // The app's own window: 256 KiB unacknowledged pauses reading.
    let manager = support::manager();
    let (id, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    connected(&mut events).await;
    let parked = park(events);

    // Over 5 MiB, far beyond the window and the 1 MiB a hidden terminal
    // once took before it stopped acknowledging.
    const COUNT: u32 = 450_000;
    let listing = numbered_lines(COUNT);
    assert!(listing.len() > 5 << 20);
    manager
        .write(id, format!("lines {COUNT}\r").into_bytes())
        .unwrap();

    // All of it is in the log while the session still runs.
    let expected: String = std::iter::once(format!("test-ssh$ lines {COUNT}\n"))
        .chain((1..=COUNT).map(|n| format!("line {n}\n")))
        .collect();
    let folder = log_root.path().join("workspaces").join("lab").join("r1");
    let logged = tokio::time::timeout(4 * WAIT, async {
        loop {
            if let Some(file) = logs_in(&folder).first() {
                let text = support::log_body(&fs::read_to_string(file).unwrap());
                if text.len() >= expected.len() {
                    return text;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the log stopped growing: the session stopped being read");
    assert!(logged == expected, "the log is not the whole listing");

    manager.close(id).unwrap();
    let kept = parked.await.unwrap();
    // The consumer kept only the end, the prompt after the listing last.
    let end = [&listing[listing.len() - 1024..], PROMPT].concat();
    assert!(kept.ends_with(&end));
}

/// Waits until a log file in `folder` holds `wanted`; returns its text.
async fn logged_containing(folder: &Path, wanted: &str, what: &str) -> String {
    tokio::time::timeout(4 * WAIT, async {
        loop {
            if let Some(file) = logs_in(folder).first() {
                let text = fs::read_to_string(file).unwrap();
                if text.contains(wanted) {
                    return text;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} never reached the log"))
}

#[tokio::test]
async fn a_session_takes_input_after_a_flood_it_only_parked() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let (id, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    connected(&mut events).await;
    let parked = park(events);
    let folder = log_root.path().join("workspaces").join("lab").join("r1");

    // The smoke test's flood into a tab not shown: the shell prompts at
    // once and sends the lines a second later.
    const COUNT: u32 = 280_000;
    for key in format!("later-lines 1 {COUNT}\r").bytes() {
        manager.write(id, vec![key]).unwrap();
    }
    logged_containing(&folder, &format!("\nline {COUNT}\n"), "the flood").await;

    // Typed one key at a time, as in the terminal: echoed, then run.
    for key in "bell 0\r".bytes() {
        manager.write(id, vec![key]).unwrap();
    }
    logged_containing(&folder, "ding", "the command typed after the flood").await;

    manager.close(id).unwrap();
    parked.await.unwrap();
}

#[tokio::test]
async fn a_log_that_cannot_be_written_is_reported_and_the_session_goes_on() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    // The log folder is in the way: a file stands where it should be, as
    // good as a full or read-only disk for the logger.
    let temp = TempDir::new().unwrap();
    let blocked = temp.path().join("logs");
    fs::write(&blocked, "not a folder").unwrap();
    let logs = LogFolder::new(&blocked);
    let manager = support::manager();

    let (id, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let failure = tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::LogFailed(failure)) => return failure,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                other => panic!("expected the log failure, got {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for the log failure");
    assert!(
        failure.path.starts_with(&blocked),
        "{} should be under {}",
        failure.path.display(),
        blocked.display()
    );
    // The folder: there is no file to name.
    assert_eq!(
        Some(&failure.path),
        logs.host_folder(&workspace, &HostId::new("r1.yaml"))
            .as_ref()
    );
    assert!(failure.to_string().contains("not logged"), "{failure}");

    // The session works as before. Its first prompt may have come before the
    // failure.
    manager.write(id, b"lines 2\r".to_vec()).unwrap();
    output_ending_with(&mut events, &[b"line 2\r\n", PROMPT].concat()).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert_eq!(
        closed(&mut events).await,
        CloseReason::RemoteExited {
            exit_status: Some(0)
        }
    );
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "not a folder");
}

/// A disk that takes `delay` for each write.
fn slow_disk(log: SessionLog, delay: std::time::Duration) -> SessionLog {
    struct Slow(std::fs::File, std::time::Duration);
    impl std::io::Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.1);
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
    log.with_sink(move |file| Box::new(Slow(file, delay)))
}

/// A disk or share whose writes do not return until the gate opens (a hung
/// share): every write and flush waits on it.
#[derive(Clone, Default)]
struct Gate(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);

impl Gate {
    fn wait(&self) {
        let (open, opened) = &*self.0;
        let mut open = open.lock().unwrap();
        while !*open {
            open = opened.wait(open).unwrap();
        }
    }

    /// Lets the writes through, so that the log threads end.
    fn open(&self) {
        let (open, opened) = &*self.0;
        *open.lock().unwrap() = true;
        opened.notify_all();
    }

    /// A disk or share that does not give a log its file until the gate
    /// opens; what is written to the file then is not held up. `created`
    /// counts the files given. Gives way by itself in the end, so that a
    /// session that waits for it fails its test instead of hanging it.
    fn creation(&self, log: SessionLog, created: &Arc<AtomicUsize>) -> SessionLog {
        let (gate, created) = (self.clone(), created.clone());
        log.with_sink(move |file| {
            let (open, opened) = &*gate.0;
            let open = open.lock().unwrap();
            drop(opened.wait_timeout_while(open, 3 * WAIT, |open| !*open));
            created.fetch_add(1, Ordering::SeqCst);
            Box::new(file)
        })
    }

    fn disk(&self, log: SessionLog) -> SessionLog {
        struct Hung(std::fs::File, Gate);
        impl std::io::Write for Hung {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.1.wait();
                self.0.write(bytes)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.1.wait();
                self.0.flush()
            }
        }
        let gate = self.clone();
        log.with_sink(move |file| Box::new(Hung(file, gate.clone())))
    }
}

/// Reads and acknowledges a session's output until it ends with `end`,
/// collecting the log failures reported meanwhile.
async fn output_and_failures(
    events: &mut SessionEvents,
    end: &[u8],
    failures: &mut Vec<enodix_core::logging::LogFailure>,
) {
    let mut kept = Vec::new();
    tokio::time::timeout(4 * WAIT, async {
        while !kept.ends_with(end) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    kept.extend_from_slice(&bytes);
                    if kept.len() > 64 * 1024 {
                        kept.drain(..kept.len() - 64 * 1024);
                    }
                    events.acknowledge(bytes.len());
                }
                Some(SessionEvent::LogFailed(failure)) => failures.push(failure),
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await
    .expect("the session stopped being read");
}

/// Waits for the session to close, collecting the log failures reported
/// before; fails if that takes longer than the logger may wait for a hung
/// disk, with room to spare.
async fn closed_despite_the_disk(
    events: &mut SessionEvents,
    failures: &mut Vec<enodix_core::logging::LogFailure>,
) -> CloseReason {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::State(SessionState::Closed(reason))) => return reason,
                Some(SessionEvent::LogFailed(failure)) => failures.push(failure),
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(_) => {}
                None => panic!("the events ended without Closed"),
            }
        }
    })
    .await
    .expect("a hung disk kept the session from closing")
}

/// The day's list kept in `root`'s `jobs` folder.
fn activity_in(root: &Path) -> ActivityLog {
    ActivityLog::new(RunStore::new(root.join("jobs")))
}

/// Today's activity kept in `root`, once it lists something (it is
/// written off the session's thread).
async fn listed_today(root: &Path) -> Vec<enodix_core::activity::ActivityEntry> {
    let mut today = Vec::new();
    for _ in 0..100 {
        today = activity_in(root).day(&ActivityLog::today()).unwrap();
        if !today.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    today
}

/// The one log file below `root`, once it holds `wanted` (its thread may
/// still be writing it).
async fn log_once_it_holds(root: &Path, wanted: &str) -> String {
    let mut text = String::new();
    for _ in 0..100 {
        let logs: Vec<String> = files_below(root)
            .into_iter()
            .filter(|name| name.ends_with(".log"))
            .collect();
        assert!(logs.len() <= 1, "{logs:?}");
        if let Some(name) = logs.first() {
            text = fs::read_to_string(root.join(name)).unwrap();
            if text.contains(wanted) {
                return text;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no log holds {wanted:?}: {text}");
}

/// The line a log that gave up ends with (#363), checked for its parts.
fn gave_up_line(log: &str) -> &str {
    let line = log.lines().last().unwrap_or_default();
    assert!(
        line.starts_with(&format!("{APP_MARK} --- the log gave up at ")),
        "{line}"
    );
    assert!(line.ends_with(" ---"), "{line}");
    line
}

/// A session to `r1.yaml` logging through `disk`, connected.
async fn open_on_disk(
    disk: impl FnOnce(SessionLog) -> SessionLog,
) -> (
    TestSshServer,
    (TempDir, Workspace, TempDir),
    SessionManager,
    SessionId,
    SessionEvents,
) {
    let server = TestSshServer::start().await;
    let (temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    // The day's list beside the logs, for a log that cannot be closed.
    let logs = LogFolder::new(log_root.path()).with_activity(activity_in(log_root.path()));
    let manager = support::manager();
    let id = HostId::new("r1.yaml");
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    let log = disk(logs.host_log(&workspace, &id).unwrap());
    let (id, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (server, (temp, workspace, log_root), manager, id, events)
}

#[tokio::test]
async fn a_hung_disk_does_not_hold_the_session_back_and_ends_the_log() {
    let gate = Gate::default();
    // Room for 64 KiB: the 5 MiB listing cannot wait for this disk.
    let (_server, _folders, manager, id, mut events) =
        open_on_disk(|log| gate.disk(log).with_queue_limit(64 * 1024)).await;
    let mut failures = Vec::new();
    output_and_failures(&mut events, PROMPT, &mut failures).await;

    const COUNT: u32 = 450_000;
    let listing = numbered_lines(COUNT);
    manager
        .write(id, format!("lines {COUNT}\r").into_bytes())
        .unwrap();
    // The device is read to its prompt all the same.
    let end = [&listing[listing.len() - 1024..], PROMPT].concat();
    output_and_failures(&mut events, &end, &mut failures).await;
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].to_string().contains("too slow"),
        "{}",
        failures[0]
    );
    assert!(failures[0].to_string().contains("not logged"));

    // And it closes, with the disk still hung, reporting nothing more.
    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert_eq!(
        closed_despite_the_disk(&mut events, &mut failures).await,
        CloseReason::RemoteExited {
            exit_status: Some(0)
        }
    );
    assert_eq!(failures.len(), 1, "{failures:?}");
    gate.open();

    // Once the disk answers, the log says where it gave up, why and how
    // much it dropped, instead of looking like a log that ended (#363).
    let log = log_once_it_holds(_folders.2.path(), "the log gave up").await;
    let line = gave_up_line(&log);
    assert!(
        line.contains("the disk or share is too slow to keep up"),
        "{line}"
    );
    let dropped: u64 = line
        .split("; ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no count: {line}"));
    assert!(dropped > 0, "{line}");
    assert!(
        line.contains(
            "bytes of output waiting to be written were dropped, and nothing after them is in this log"
        ),
        "{line}"
    );
    // No footer: the session's end was not logged.
    assert!(!log.contains("# Ended: "), "{log}");
    // It was closed once the disk answered: not listed as a log that could
    // not be closed.
    let today = activity_in(_folders.2.path())
        .day(&ActivityLog::today())
        .unwrap();
    assert!(today.is_empty(), "{today:?}");
}

#[tokio::test]
async fn a_disk_that_never_finishes_writing_does_not_keep_the_session_from_closing() {
    let gate = Gate::default();
    let (_server, folders, manager, id, mut events) = open_on_disk(|log| gate.disk(log)).await;
    let mut failures = Vec::new();
    output_and_failures(&mut events, PROMPT, &mut failures).await;
    assert!(failures.is_empty(), "{failures:?}");

    // The prompt's write never returns: the log cannot be finished.
    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert_eq!(
        closed_despite_the_disk(&mut events, &mut failures).await,
        CloseReason::RemoteExited {
            exit_status: Some(0)
        }
    );
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].to_string().contains("not finished writing"),
        "{}",
        failures[0]
    );

    // Listed in today's activity as a log that could not be closed (#363).
    let root = folders.2.path();
    let today = listed_today(root).await;
    assert_eq!(today.len(), 1, "{today:?}");
    assert_eq!(today[0].kind, ActivityKind::Log);
    assert_eq!(
        today[0].what,
        "session log not closed: it was not finished writing when the session closed"
    );
    assert_eq!(today[0].hosts, ["r1"]);
    let file = today[0].outcome.clone().unwrap();
    assert!(file.ends_with(".log"), "{file}");
    assert!(today[0].operator.is_some());

    // When the write it was in returns, the file says it gave up.
    gate.open();
    let log = log_once_it_holds(root, "the log gave up").await;
    assert_eq!(fs::read_to_string(&file).unwrap(), log);
    let line = gave_up_line(&log);
    assert!(
        line.contains("it was not finished writing when the session closed"),
        "{line}"
    );
    assert!(!log.contains("# Ended: "), "{log}");
    // Listed once.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(
        activity_in(root).day(&ActivityLog::today()).unwrap().len(),
        1
    );
}

/// A log folder on a file server that answers late holds up no session (#492):
/// neither the one whose log it is nor the others, which share its threads
/// (here all of them, and the test, are on one).
#[tokio::test]
async fn sessions_open_and_work_while_the_files_of_their_logs_are_being_created() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let host = HostId::new("r1.yaml");
    let gate = Gate::default();
    let created = Arc::new(AtomicUsize::new(0));

    const SESSIONS: usize = 6;
    let mut sessions = Vec::new();
    for _ in 0..SESSIONS {
        let target = workspace
            .resolve_host(&host)
            .unwrap()
            .ssh_target(USERNAME.into(), PASSWORD.into());
        let log = gate.creation(logs.host_log(&workspace, &host).unwrap(), &created);
        sessions.push(manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log)));
    }
    let mut failures = Vec::new();
    for (id, events) in &mut sessions {
        assert_eq!(next_state(events).await, SessionState::Connecting);
        assert_eq!(next_state(events).await, SessionState::Connected);
        output_and_failures(events, PROMPT, &mut failures).await;
        manager.write(*id, b"lines 3\r".to_vec()).unwrap();
        output_and_failures(events, &[b"line 3\r\n", PROMPT].concat(), &mut failures).await;
    }
    assert_eq!(
        created.load(Ordering::SeqCst),
        0,
        "the sessions waited for the files of their logs"
    );
    assert!(failures.is_empty(), "{failures:?}");

    // Once the files are there, the logs have everything from the start.
    gate.open();
    for (id, events) in &mut sessions {
        manager.write(*id, b"exit\r".to_vec()).unwrap();
        closed(events).await;
    }
    let files = logs_in(&logs.host_folder(&workspace, &host).unwrap());
    assert_eq!(files.len(), SESSIONS, "{files:?}");
    for file in files {
        let log = fs::read_to_string(&file).unwrap();
        assert!(log.starts_with("# Session log\n"), "{log}");
        assert_eq!(
            support::log_body(&log),
            "test-ssh$ lines 3\nline 1\nline 2\nline 3\ntest-ssh$ exit\n"
        );
        assert!(
            log.ends_with("# Reason: closed by the device (exit status 0)\n"),
            "{log}"
        );
    }
}

#[tokio::test]
async fn a_log_whose_file_is_never_created_does_not_keep_the_session_from_closing() {
    let gate = Gate::default();
    let created = Arc::new(AtomicUsize::new(0));
    let (_server, folders, manager, id, mut events) =
        open_on_disk(|log| gate.creation(log, &created)).await;
    let mut failures = Vec::new();
    output_and_failures(&mut events, PROMPT, &mut failures).await;
    assert!(failures.is_empty(), "{failures:?}");

    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert_eq!(
        closed_despite_the_disk(&mut events, &mut failures).await,
        CloseReason::RemoteExited {
            exit_status: Some(0)
        }
    );
    assert_eq!(created.load(Ordering::SeqCst), 0);
    assert_eq!(failures.len(), 1, "{failures:?}");
    let why = "its file was not created by the time the session closed";
    assert_eq!(failures[0].reason, why);
    // The folder: the file has no name yet.
    let root = folders.2.path();
    let folder = LogFolder::new(root)
        .host_folder(&folders.1, &HostId::new("r1.yaml"))
        .unwrap();
    assert_eq!(failures[0].path, folder);

    // Listed in today's activity, as any log that could not be closed.
    let today = listed_today(root).await;
    assert_eq!(today.len(), 1, "{today:?}");
    assert_eq!(today[0].kind, ActivityKind::Log);
    assert_eq!(today[0].what, format!("session log not closed: {why}"));

    // A file created after all says that nothing is in it, and why.
    gate.open();
    let log = log_once_it_holds(root, "the log gave up").await;
    assert!(log.starts_with("# Session log\n"), "{log}");
    let line = gave_up_line(&log);
    assert!(line.contains(why), "{line}");
    assert!(line.contains("were dropped"), "{line}");
    assert!(!log.contains("test-ssh$"), "{log}");
    assert!(!log.contains("# Ended: "), "{log}");
}

#[tokio::test]
async fn a_disk_that_keeps_up_gets_every_byte_in_order_and_is_complete_at_close() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let id = HostId::new("r1.yaml");
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    // A little slow, with room for what the listing sends meanwhile.
    let log = slow_disk(
        logs.host_log(&workspace, &id).unwrap(),
        std::time::Duration::from_millis(2),
    );
    let (id, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log));
    connected(&mut events).await;

    const COUNT: u32 = 20_000;
    manager
        .write(id, format!("lines {COUNT}\r").into_bytes())
        .unwrap();
    output_ending_with(&mut events, PROMPT).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;

    // Complete the moment the session reports closed.
    let folder = log_root.path().join("workspaces").join("lab").join("r1");
    let raw = fs::read_to_string(&logs_in(&folder)[0]).unwrap();
    // The footer is behind all the output, on the same thread, and in the
    // file by the time the session reports closed.
    assert!(
        raw.ends_with("# Reason: closed by the device (exit status 0)\n"),
        "{}",
        &raw[raw.len().saturating_sub(200)..]
    );
    let text = support::log_body(&raw);
    let expected: String = std::iter::once(format!("test-ssh$ lines {COUNT}\n"))
        .chain((1..=COUNT).map(|n| format!("line {n}\n")))
        .collect();
    assert!(
        text.starts_with(&expected),
        "the log lost or reordered output"
    );
}

#[tokio::test]
async fn quick_connections_are_logged_by_their_address() {
    let server = TestSshServer::start().await;
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();

    let log = logs.quick_log("127.0.0.1");
    assert_eq!(
        log.folder(),
        log_root.path().join("quick connect").join("127.0.0.1")
    );
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log.clone()));
    connected(&mut events).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;
    let files = logs_in(&log.folder());
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(
        support::log_body(&fs::read_to_string(&files[0]).unwrap()),
        "test-ssh$ exit\n"
    );
}

#[test]
fn quick_connection_folders_have_portable_names() {
    let logs = LogFolder::new("logs");
    let folder = |name: &str| -> SessionLog { logs.quick_log(name) };
    let quick = Path::new("logs").join("quick connect");
    assert_eq!(folder("fe80::1").folder(), quick.join("fe80__1"));
    // A reserved device name on Windows.
    assert_eq!(folder("COM3").folder(), quick.join("_COM3"));
    assert_eq!(folder("").folder(), quick.join("_"));
    assert_eq!(folder("host.").folder(), quick.join("host_"));
}

#[test]
fn the_host_folder_can_be_created_before_any_session() {
    let (_temp, workspace) = workspace(&[("Core/r1.yaml", "address: 10.0.0.1\n".into())]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path().join("logs"));
    let id = HostId::new("Core/r1.yaml");
    let folder = logs.create_host_folder(&workspace, &id).unwrap();
    assert_eq!(
        folder,
        log_root
            .path()
            .join("logs")
            .join("workspaces")
            .join("lab")
            .join("Core")
            .join("r1")
    );
    assert!(folder.is_dir());
    assert!(logs
        .create_host_folder(&workspace, &HostId::new("missing.yaml"))
        .is_err());
}

/// Feeds `chunks` through a [`PlainText`] and returns all it gave.
fn plain(chunks: &[&[u8]]) -> String {
    let mut text = PlainText::new();
    let mut out = String::new();
    for chunk in chunks {
        out.push_str(&text.push(chunk));
    }
    out.push_str(&text.finish());
    out
}

#[test]
fn plain_text_drops_control_sequences() {
    // Colours, cursor addressing, private modes, a window title (ended by
    // BEL and by ST), a charset switch and keypad mode.
    assert_eq!(
        plain(&[
            b"\x1b[1;31mdown\x1b[0m \x1b[38;5;46mup\x1b[0m\r\n",
            b"\x1b[?1049h\x1b[2J\x1b[H\x1b]0;router\x07\x1b]2;r1\x1b\\\x1b(B\x1b=ok\x1b[?25h\r\n",
            b"\x07bell\x00\r\n",
        ]),
        "down up\nok\nbell\n"
    );
}

#[test]
fn plain_text_keeps_what_the_line_shows_after_edits() {
    // Backspace echo, a carriage return rewriting a progress line, a pager
    // prompt erased with backspaces and spaces, erase to end of line.
    assert_eq!(plain(&[b"r1# shw\x08 \x08ow ver\r\n"]), "r1# show ver\n");
    assert_eq!(plain(&[b"copy  10%\rcopy 100%\r\n"]), "copy 100%\n");
    assert_eq!(
        plain(&[
            b" --More-- ",
            b"\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08          \x08\x08\x08\x08\x08\x08\x08\x08\x08\x08",
            b"interface Gi0/1\r\n"
        ]),
        "interface Gi0/1\n"
    );
    assert_eq!(plain(&[b"abcdef\x1b[3D\x1b[K\r\n"]), "abc\n");
    assert_eq!(plain(&[b"abcdef\r\x1b[2K\x1b[Cxy\r\n"]), " xy\n");
    // Tabs stay; trailing blanks go.
    assert_eq!(plain(&[b"a\tb   \r\n"]), "a\tb\n");
}

#[test]
fn plain_text_applies_character_erase_delete_and_insert() {
    // Line editors redraw with these (readline, Junos).
    assert_eq!(plain(&[b"abcdef\x1b[4D\x1b[2X\r\n"]), "ab  ef\n");
    assert_eq!(plain(&[b"abcdef\x1b[4D\x1b[2P\r\n"]), "abef\n");
    assert_eq!(plain(&[b"abef\x1b[2D\x1b[2@cd\r\n"]), "abcdef\n");
    // The 8-bit CSI (U+009B) is a sequence too, and a control character
    // inside a sequence still acts.
    assert_eq!(plain(&["\u{9b}1mbold\r\n".as_bytes()]), "bold\n");
    assert_eq!(plain(&[b"one\x1b[1\n;2mtwo\x1b[0m\r\n"]), "one\ntwo\n");
}

/// What the terminal shows after a sequence it broke off, or on a row it went
/// down to, is in the log.
#[test]
fn plain_text_ends_sequences_and_lines_where_the_terminal_does() {
    for start in [
        "\x1b]", "\x1b]0;t", "\x1bP1$q", "\x1bX", "\x1b_", "\x1b[1", "\x1b(", "\x1b",
    ] {
        for end in ["\x18", "\x1a", "\u{80}", "\u{9c}"] {
            let text = format!("a{start}{end}b\r\nc\r\n");
            assert_eq!(plain(&[text.as_bytes()]), "ab\nc\n", "{text:?}");
        }
    }
    for down in [
        "\x0b", "\x0c", "\x1bD", "\x1bE", "\u{84}", "\u{85}", "\x1b[E", "\x1b\n",
    ] {
        let text = format!("one\r{down}\x1b[2Ktwo\r\n");
        assert_eq!(plain(&[text.as_bytes()]), "one\ntwo\n", "{text:?}");
    }
    let text = "one\x1b[Etwo\u{85}three\x1bEfour".as_bytes();
    assert_eq!(plain(&[text]), "one\ntwo\nthree\nfour\n");
}

/// What the terminal goes on showing is not written over in the log.
#[test]
fn plain_text_moves_the_cursor_where_the_terminal_does() {
    let far = "9".repeat(25);
    for (text, expected) in [
        // Column moves.
        ("warning\r\x1b[10`ok\r\n".to_string(), "warning  ok\n"),
        ("warning\r\x1b[9aok\r\n".into(), "warning  ok\n"),
        ("warning\r\x1b[Iok\r\n".into(), "warning ok\n"),
        ("a\x1b[2I\x1b[Zb\r\n".into(), "a       b\n"),
        // The cursor saved and restored.
        ("warning\x1b7\r\x1b8 ok\r\n".into(), "warning ok\n"),
        ("warning\x1b[s\r\x1b[u ok\r\n".into(), "warning ok\n"),
        (
            "warning\x1b[?1048h\r\x1b[?1048l ok\r\n".into(),
            "warning ok\n",
        ),
        // In a line before this one.
        ("a\x1b7\r\nwarning\r\x1b8ok\r\n".into(), "a\nwarning\nok\n"),
        ("\x1b8a\x1b7\r\x1b8b\r\n".into(), "ab\n"),
        // The other screen.
        (
            "warning\x1b[?1049h\r\x1b[Kmenu\x1b[?1049lok\r\n".into(),
            "warning\nmenu\nok\n",
        ),
        ("r1#\x1b[?1049l\x1b[?25h show\r\n".into(), "r1# show\n"),
        // Counts.
        (
            format!("warning\r\x1b[{far}C\x1b[71Dok\r\n"),
            "warning ok\n",
        ),
        ("warning\r\x1b[8:1Cok\r\n".into(), "warning ok\n"),
        ("warning\r\x1b[;8Cok\r\n".into(), "wokning\n"),
        // No count of a move or an insertion.
        ("ab\r\x1b[1 @c\r\n".into(), "cb\n"),
    ] {
        assert_eq!(plain_at(80, &[text.as_bytes()]), expected, "{text:?}");
    }
}

/// Moves down a long blank line are quick, however many a device sends.
#[test]
fn plain_text_takes_no_time_to_move_down_blank_rows() {
    let text = format!("{}{}", " ".repeat(4000), "\x1b[A\x1b[B".repeat(1_000_000));
    let begun = std::time::Instant::now();
    assert_eq!(plain_at(80, &[text.as_bytes()]).trim(), "");
    let took = begun.elapsed();
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
}

/// A device that sends without end does not fill the disk through the log.
#[tokio::test]
async fn a_log_gives_up_before_its_disk_is_full() {
    let (_server, folders, manager, id, mut events) =
        open_on_disk(|log| log.with_disk_reserve(u64::MAX)).await;
    let mut failures = Vec::new();
    output_and_failures(&mut events, PROMPT, &mut failures).await;
    const COUNT: u32 = 150_000;
    let listing = numbered_lines(COUNT);
    let command = format!("lines {COUNT}\r").into_bytes();
    manager.write(id, command).unwrap();
    let end = [&listing[listing.len() - 1024..], PROMPT].concat();
    output_and_failures(&mut events, &end, &mut failures).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed_despite_the_disk(&mut events, &mut failures).await;
    assert_eq!(failures.len(), 1, "{failures:?}");
    let why = failures[0].to_string();
    assert!(why.contains("the disk is nearly full"), "{why}");
    let log = log_once_it_holds(folders.2.path(), "the log gave up").await;
    assert!(gave_up_line(&log).contains("the disk is nearly full"));
    assert!(log.len() < listing.len());
}

#[test]
fn plain_text_survives_huge_cursor_moves_and_endless_lines() {
    // Device output decides the counts; none may blow up the line.
    let text = plain(&[b"\x1b[999999999Cx\x1b[999999999Gy\x1b[999999999@z\r\n"]);
    assert!(text.len() < 20_000, "{} bytes", text.len());
    assert!(text.ends_with("z\n"), "{:?}", &text[text.len() - 10..]);
    // A line longer than the longest kept goes on in the next.
    let long = "a".repeat(10_000);
    let text = plain(&[format!("{long}\r\n").as_bytes()]);
    assert_eq!(text.replace('\n', ""), long);
    assert!(text.lines().all(|line| line.len() <= 4096));
}

#[test]
fn plain_text_survives_the_largest_count_a_device_can_send() {
    for last in ['A', 'B', 'C', 'D', 'G', 'P', 'X', '@'] {
        for columns in [0, 2, 80] {
            let text = format!("abc\r\x1b[C\x1b[{}{last}\r\nend\r\n", usize::MAX);
            let text = plain_at(columns, &[text.as_bytes()]);
            assert!(text.ends_with("end\n"), "{last}: {text:?}");
        }
    }
}

#[test]
fn plain_text_handles_sequences_and_characters_split_across_reads() {
    assert_eq!(
        plain(&[
            b"\x1b[1;3",
            b"1mred\x1b",
            b"[0m \xe2\x94",
            b"\x82 box\r",
            b"\n"
        ]),
        "red \u{2502} box\n"
    );
    // Bytes that are not UTF-8 show as the replacement character.
    assert_eq!(plain(&[b"bad \xff byte\n"]), "bad \u{fffd} byte\n");
}

#[test]
fn plain_text_gives_complete_lines_and_the_rest_at_the_end() {
    let mut text = PlainText::new();
    assert_eq!(text.push(b"one\r\ntw"), "one\n");
    assert_eq!(text.push(b"o\r\nthree"), "two\n");
    assert_eq!(text.finish(), "three\n");
    assert_eq!(text.finish(), "");
    // Blank lines are kept.
    assert_eq!(plain(&[b"a\r\n\r\nb\r\n"]), "a\n\nb\n");
}

// Lines longer than the terminal is wide (#540). What the shells sent is
// captured from bash 5.2 and zsh 5.9 in a terminal of the width given.

/// [`plain`], in a terminal `columns` wide.
fn plain_at(columns: u32, chunks: &[&[u8]]) -> String {
    let mut text = PlainText::with_columns(columns);
    let mut out: String = chunks.iter().map(|chunk| text.push(chunk)).collect();
    out.push_str(&text.finish());
    out
}

/// The prompt and the command of the captures, as typed.
const TYPED: &str = "r1# echo interface GigabitEthernet1/0/24 description uplink to core-r1 port 12 VLAN 100 circuit ABC-12345 contact noc";

/// What bash sent as [`TYPED`] was typed at 80 columns, up to Enter.
const TYPED_AT_80: &[u8] = b"\x1b[?2004hr1# echo interface GigabitEthernet1/0/24 description uplink to core-r1 port 12 V \rLAN 100 circuit ABC-12345 contact noc";

/// What it sent on Enter: the command's output and the next prompt.
const ENTER: &[u8] = b"\r\n\x1b[?2004l\rinterface GigabitEthernet1/0/24 description uplink to core-r1 port 12 VLAN 100 circuit ABC-12345 contact noc\r\n\x1b[?2004hr1# ";

/// The log of [`TYPED`] and [`ENTER`].
fn typed_log() -> String {
    let output = TYPED.strip_prefix("r1# echo ").unwrap();
    format!("{TYPED}\n{output}\nr1#\n")
}

#[test]
fn a_command_longer_than_the_terminal_is_wide_is_logged_as_typed() {
    assert_eq!(plain_at(80, &[TYPED_AT_80, ENTER]), typed_log());
    // At 200 columns it fits.
    let typed = format!("\x1b[?2004h{TYPED}");
    assert_eq!(plain_at(200, &[typed.as_bytes(), ENTER]), typed_log());
    // Read a byte at a time.
    let bytes: Vec<&[u8]> = TYPED_AT_80.chunks(1).chain(ENTER.chunks(1)).collect();
    assert_eq!(plain_at(80, &bytes), typed_log());
}

#[test]
fn a_wrapped_command_edited_before_enter_is_logged_as_it_was_sent() {
    // `XYZ ` typed after `echo `, back in the first row; Enter goes down to
    // the last row first.
    let inserted = plain_at(
        80,
        &[
            TYPED_AT_80,
            b"\x1b[A\r\x1b[C\x1b[C\x1b[C\x1b[C",
            b"\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C",
            b"XYZ interface GigabitEthernet1/0/24 description uplink to core-r1 port 1\x1b[4@2 VL\x1b[A\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C",
            b"\r\n\r\r\n\x1b[?2004l\rXYZ\r\n",
        ],
    );
    let expected = TYPED.replacen("echo ", "echo XYZ ", 1);
    assert_eq!(inserted, format!("{expected}\nXYZ\n"));

    // Wiped with Ctrl-U and typed anew: the row below, blank now, is not
    // part of the line that Enter ends.
    let wiped = plain_at(
        80,
        &[
            TYPED_AT_80,
            b"\x1b[A\r\x1b[C\x1b[C\x1b[C\x1b[C\x1b[K\r\n\r\x1b[K\x1b[A\x1b[C\x1b[C\x1b[C\x1b[C",
            b"echo hi",
            b"\r\n\x1b[?2004l\rhi\r\n\x1b[?2004hr1# ",
        ],
    );
    assert_eq!(wiped, "r1# echo hi\nhi\nr1#\n");

    // zsh at 40 columns, 14 characters taken back: it ends the line with a
    // cursor down, not a line feed.
    let zsh = plain_at(
        40,
        &[
            b"r1# \x1b[K\x1b[?2004he\x08echo interface GigabitEthernet1/0/24 \r\x1b[K \r up",
            b"\x08 \x08\r  \x08\r\x1b[K\x1b[A\x1b[39C\x1b[K\x1b[1B\r\x1b[K\x1b[A\x1b[39C\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08",
            b"\x1b[?2004l\x1b[1B\rinterface GigabitEth\r\n",
        ],
    );
    assert_eq!(zsh, "r1# echo interface GigabitEth\ninterface GigabitEth\n");
}

#[test]
fn a_command_goes_on_in_the_log_after_the_terminal_became_narrower_or_wider() {
    // bash goes up by the rows it had and writes its line again.
    let command = &TYPED["r1# ".len()..];
    let mut text = PlainText::with_columns(80);
    let mut log = text.push(TYPED_AT_80);
    text.set_columns(60);
    log += &text.push(format!("\r\x1b[K\r\x1b[A\x1b[K\rr1# {command}zz").as_bytes());
    text.set_columns(120);
    log += &text.push(format!("\r\x1b[K\r\x1b[A\x1b[K\rr1# {command}zz").as_bytes());
    log += &text.push(b"yy\r\n\x1b[?2004l\rdone\r\n");
    assert_eq!(log, format!("{TYPED}zzyy\ndone\n"));
}

#[test]
fn a_program_that_does_not_know_the_width_takes_back_what_it_wrapped() {
    // `cat` reading a line at 40 columns: the system's own line editing,
    // which backs over the start of a row. 45 typed, 10 taken back.
    let typed = "a".repeat(45);
    let back = "\x08 \x08".repeat(10);
    let kept = format!("{}bcdefghijk", "a".repeat(35));
    let text = format!("{typed}{back}bcdefghijk\r\n{kept}\r\n");
    assert_eq!(
        plain_at(40, &[text.as_bytes()]),
        format!("{kept}\n{kept}\n")
    );
    // Enter pressed in the first row ends the line, wherever it is.
    let text = format!("{typed}{}\r\nok\r\n", "\x08".repeat(20));
    assert_eq!(plain_at(40, &[text.as_bytes()]), format!("{typed}\nok\n"));
}

#[test]
fn a_line_of_exactly_the_width_is_one_line() {
    let line = "a".repeat(40);
    let text = format!("{line}\r\n{line}\r\n\r\nend\r\n");
    assert_eq!(
        plain_at(40, &[text.as_bytes()]),
        format!("{line}\n{line}\n\nend\n")
    );
    // Written over from its start, before the terminal wraps.
    let text = format!("{line}\rbbb\r\n");
    assert_eq!(
        plain_at(40, &[text.as_bytes()]),
        format!("bbb{}\n", "a".repeat(37))
    );
}

#[test]
fn moves_and_erasing_stay_within_the_row_and_the_wrapped_line() {
    // To the right and left end of the second row, and no further.
    let first = "a".repeat(10);
    let shown = |then: &str| plain_at(10, &[format!("{first}bcdef{then}\r\n").as_bytes()]);
    assert_eq!(shown("\x1b[99Cx"), format!("{first}bcdef    x\n"));
    assert_eq!(shown("\x1b[99Dx"), format!("{first}xcdef\n"));
    assert_eq!(shown("\x1b[2Gx"), format!("{first}bxdef\n"));
    assert_eq!(shown("\x1b[99Ax\x1b[99B"), "aaaaaxaaaabcdef\n");
    // Erasing in the first row leaves the second where it is.
    assert_eq!(shown("\x1b[A\x1b[K\x1b[B"), "aaaaa     bcdef\n");
    assert_eq!(shown("\x1b[A\x1b[2K\rxyz\x1b[B"), "xyz       bcdef\n");
    assert_eq!(shown("\x1b[A\r\x1b[8P\x1b[B"), "aa        bcdef\n");
    assert_eq!(shown("\x1b[A\r\x1b[2@\x1b[B"), "  aaaaaaaabcdef\n");
    // To the end of the screen: the rows below, too.
    assert_eq!(shown("\x1b[A\x1b[J"), "aaaaa\n");
}

#[test]
fn a_line_taken_unfinished_goes_on_where_it_was() {
    // As when the app's note comes between a prompt and a long command: the
    // text still wraps where the terminal does.
    let mut text = PlainText::with_columns(80);
    let (prompt, command) = TYPED_AT_80.split_at(b"\x1b[?2004hr1# ".len());
    assert_eq!(text.push(prompt), "");
    assert_eq!(text.take_unfinished(), "r1#\n");
    assert_eq!(text.take_unfinished(), "");
    assert_eq!(text.push(command), "");
    let log = text.push(ENTER) + &text.finish();
    assert_eq!(log, typed_log().strip_prefix("r1# ").unwrap());
    // Written again from its start, it is all there again.
    let mut text = PlainText::with_columns(80);
    text.push(b"r1# sh");
    text.take_unfinished();
    assert_eq!(text.push(b"\r\x1b[Kr1# show\r\n"), "r1# show\n");
}

/// The width a job's sessions have, and none known.
#[test]
fn a_long_line_is_broken_at_the_same_place_at_any_width() {
    let line: String = ('a'..='z').cycle().take(10_000).collect();
    let line = format!("{line}\r\n");
    let expected = plain(&[line.as_bytes()]);
    assert_eq!(expected.lines().next().unwrap().len(), 4096);
    for columns in [80, 400, 4095, 4096] {
        assert_eq!(plain_at(columns, &[line.as_bytes()]), expected, "{columns}");
    }
}

#[test]
fn a_wrapped_line_does_not_grow_without_bound() {
    for columns in [1, 7, 80, 4095, 4096, 100_000, 0] {
        let long = "a".repeat(20_000);
        let text = plain_at(columns, &[format!("{long}\r\n").as_bytes()]);
        assert_eq!(text.replace('\n', ""), long, "{columns} columns");
        assert!(text.lines().all(|line| line.len() <= 4096));
        let text = plain_at(
            columns,
            &[b"a\x1b[999999999Bx\x1b[999999999Cy\x1b[999999999Az\x1b[999999999@\r\n"],
        );
        assert!(text.len() < 20_000, "{} bytes", text.len());
    }
}

#[tokio::test]
async fn a_character_cut_short_at_the_end_comes_before_the_footer() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let (session, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    connected(&mut events).await;
    // Typed, so echoed: the first of the two bytes of a character.
    manager.write(session, b"abc\xc3".to_vec()).unwrap();
    output_ending_with(&mut events, b"abc\xc3").await;
    manager.close(session).unwrap();
    closed(&mut events).await;

    let log = the_log_in(
        &logs
            .host_folder(&workspace, &HostId::new("r1.yaml"))
            .unwrap(),
    );
    let body = support::log_body(&log);
    assert_eq!(body, "test-ssh$ abc\u{fffd}\n");
    assert!(log.ends_with("(or when the app quit)\n"), "{log}");
}

#[tokio::test]
async fn the_log_wraps_at_the_width_of_the_session() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host(&server, ""))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let (session, mut events) = open(&manager, &logs, &workspace, "r1.yaml");
    connected(&mut events).await;

    // The shell shows what bash sent at 80 columns, the session's width.
    let raw = |bytes: &[u8]| format!("raw {}", support::hex(bytes));
    run(&manager, session, &mut events, &raw(TYPED_AT_80)).await;

    // At 50 columns, bash wraps elsewhere.
    let narrower = TerminalSize { cols: 50, rows: 24 };
    manager.resize(session, narrower).unwrap();
    run(&manager, session, &mut events, "size").await;
    let (first, rest) = TYPED.split_at(50);
    let (second, third) = rest.split_at(50);
    let at_50 = format!("\r\n{first} \r{second} \r{third}\r\n");
    run(&manager, session, &mut events, &raw(at_50.as_bytes())).await;

    // The app's note comes after the prompt; what is typed then goes on in
    // the column after it, and the last 5 of these are in the second row.
    assert!(manager.log_note(session, "a note"));
    let typed = format!("{}\x1b[99Db\r", "a".repeat(55 - PROMPT.len()));
    manager.write(session, typed.into_bytes()).unwrap();
    output_ending_with(&mut events, PROMPT).await;
    manager.close(session).unwrap();
    closed(&mut events).await;

    let log = the_log_in(
        &logs
            .host_folder(&workspace, &HostId::new("r1.yaml"))
            .unwrap(),
    );
    let body = support::log_body(&log);
    assert!(body.contains("\n50x24\n"), "{body}");
    assert_eq!(body.matches(TYPED).count(), 2, "{body}");
    let after = format!("a note\n{}baaaa\n", "a".repeat(50 - PROMPT.len()));
    assert!(body.contains(&after), "{body}");
}

// A header and a footer (#150): who was at this computer, where the
// session went and when and why it ended, so a log taken out of its folder
// still says what it is.

/// The `# ` lines a log starts with, without the mark.
fn header_of(log: &str) -> Vec<String> {
    log.lines()
        .take_while(|line| !line.is_empty())
        .map(|line| line.trim_start_matches("# ").to_owned())
        .collect()
}

/// The `# ` lines a log ends with, without the mark.
fn footer_of(log: &str) -> Vec<String> {
    let mut lines: Vec<String> = log
        .lines()
        .rev()
        .take_while(|line| !line.is_empty())
        .map(|line| line.trim_start_matches("# ").to_owned())
        .collect();
    lines.reverse();
    lines
}

/// The moment a header or footer line gives (`Started: ` and so on),
/// which must carry its zone.
fn moment_of(line: &str, label: &str) -> chrono::DateTime<chrono::FixedOffset> {
    let text = line
        .strip_prefix(label)
        .unwrap_or_else(|| panic!("{line} should start with {label}"));
    if let Some(utc) = text.strip_suffix('Z') {
        return chrono::NaiveDateTime::parse_from_str(utc, "%Y-%m-%d %H:%M:%S")
            .unwrap()
            .and_utc()
            .fixed_offset();
    }
    chrono::DateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S %:z")
        .unwrap_or_else(|error| panic!("{text} has no zone: {error}"))
}

/// The only log in `folder`.
fn the_log_in(folder: &Path) -> String {
    let files = logs_in(folder);
    assert_eq!(files.len(), 1, "{files:?}");
    fs::read_to_string(&files[0]).unwrap()
}

/// Opens the host, types `exit`, and returns the log it wrote.
async fn logged_exit(logs: &LogFolder, workspace: &Workspace, id: &str) -> String {
    let manager = support::manager();
    let (session, mut events) = open(&manager, logs, workspace, id);
    connected(&mut events).await;
    manager.write(session, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;
    the_log_in(&logs.host_folder(workspace, &HostId::new(id)).unwrap())
}

#[tokio::test]
async fn a_log_starts_with_who_where_and_when_and_ends_with_when_and_why() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("Core/r1.yaml", host(&server, "name: Core router\n"))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path()).with_app("Test app", "9.8.7");
    let manager = support::manager();
    let id = HostId::new("Core/r1.yaml");
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    let log = logs
        .host_log(&workspace, &id)
        .unwrap()
        .with_machine("alice", "WORKSTATION-7");

    let before = chrono::Local::now() - chrono::Duration::seconds(1);
    let (session, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log));
    connected(&mut events).await;
    run(&manager, session, &mut events, "lines 1").await;
    manager.close(session).unwrap();
    assert_eq!(closed(&mut events).await, CloseReason::ClosedLocally);
    let after = chrono::Local::now() + chrono::Duration::seconds(1);

    let text = the_log_in(&logs.host_folder(&workspace, &id).unwrap());
    let header = header_of(&text);
    assert_eq!(
        header[..8],
        [
            "Session log".to_owned(),
            "Host: Core router (id Core/r1.yaml)".to_owned(),
            format!("Address: 127.0.0.1:{}", server.port()),
            "Protocol: SSH".to_owned(),
            format!("Device user: {USERNAME}"),
            "Operating system user: alice".to_owned(),
            "Computer: WORKSTATION-7".to_owned(),
            "App: Test app 9.8.7".to_owned(),
        ]
    );
    assert_eq!(header.len(), 9, "{header:?}");
    let started = moment_of(&header[8], "Started: ");
    assert!(
        (before..=after).contains(&started.with_timezone(&chrono::Local)),
        "{started} should be between {before} and {after}"
    );

    // The device's text follows, then the end and why.
    assert_eq!(
        support::log_body(&text),
        "test-ssh$ lines 1\nline 1\ntest-ssh$\n",
        "{text}"
    );
    let footer = footer_of(&text);
    assert_eq!(footer.len(), 2, "{footer:?}");
    let ended = moment_of(&footer[0], "Ended: ");
    assert!(started <= ended && ended.with_timezone(&chrono::Local) <= after);
    assert_eq!(
        footer[1],
        "Reason: closed by the user (or when the app quit)"
    );
    assert!(text.ends_with("Reason: closed by the user (or when the app quit)\n"));

    // Never the secret: the device user is named, the password is not.
    assert!(!text.contains(PASSWORD), "{text}");
}

#[tokio::test]
async fn the_footer_says_whether_the_device_closed_the_session_or_it_was_lost() {
    let server = TestSshServer::start().await;
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();

    // The device closes it: a quick connection, which has no host id.
    let log = logs.quick_log("device");
    let (id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log.clone()));
    connected(&mut events).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;
    let text = the_log_in(&log.folder());
    let header = header_of(&text);
    assert!(
        header.iter().all(|line| !line.starts_with("Host: ")),
        "{header:?}"
    );
    assert!(
        header.contains(&format!("Address: 127.0.0.1:{}", server.port())),
        "{header:?}"
    );
    assert_eq!(
        footer_of(&text)[1],
        "Reason: closed by the device (exit status 0)"
    );

    // The connection goes away under it.
    let log = logs.quick_log("lost");
    let (_id, mut events) =
        manager.open_logged(SessionTarget::Ssh(server.target()), SIZE, Some(log.clone()));
    connected(&mut events).await;
    server.sever_connections();
    assert_eq!(closed(&mut events).await, CloseReason::ConnectionLost);
    let text = the_log_in(&log.folder());
    assert_eq!(footer_of(&text)[1], "Reason: lost (connection lost)");
}

#[tokio::test]
async fn each_connection_has_its_own_header_and_footer_and_the_header_names_the_jump_hosts() {
    let server = TestSshServer::start().await;
    let jump = TestSshServer::start().await;
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let manager = support::manager();
    let target = enodix_core::session::SshTarget {
        jump_hosts: vec![enodix_core::session::JumpHost {
            name: "edge".into(),
            host: "127.0.0.1".into(),
            port: jump.port(),
            username: USERNAME.into(),
            auth: enodix_core::session::SshAuth::Password(PASSWORD.into()),
            legacy_crypto: false,
            connect_timeout: std::time::Duration::from_secs(15),
            owner: None,
        }],
        ..server.target()
    };

    let log = logs.quick_log("behind-edge");
    let (id, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, Some(log.clone()));
    connected(&mut events).await;
    manager.close(id).unwrap();
    closed(&mut events).await;
    // A reconnection is another file, as before.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    connected(&mut events).await;
    manager.write(id, b"exit\r".to_vec()).unwrap();
    closed(&mut events).await;

    let files = logs_in(&log.folder());
    assert_eq!(files.len(), 2, "{files:?}");
    let reasons: Vec<String> = files
        .iter()
        .map(|file| {
            let text = fs::read_to_string(file).unwrap();
            assert!(text.starts_with("# Session log\n"), "{text}");
            assert!(
                header_of(&text).contains(&format!(
                    "Jump hosts: edge ({USERNAME}@127.0.0.1:{})",
                    jump.port()
                )),
                "{text}"
            );
            assert!(!text.contains(PASSWORD), "{text}");
            footer_of(&text).pop().unwrap()
        })
        .collect();
    assert_eq!(
        reasons,
        [
            "Reason: closed by the user (or when the app quit)",
            "Reason: closed by the device (exit status 0)"
        ]
    );
}

#[tokio::test]
async fn a_host_setting_turns_the_header_and_footer_off() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[
        ("Quiet/_folder.yaml", "log_header: false\n".into()),
        ("Quiet/a.yaml", host(&server, "")),
        ("Quiet/b.yaml", host(&server, "log_header: true\n")),
        ("c.yaml", host(&server, "")),
    ]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());

    // Inherited from the folder: the text and nothing else.
    assert_eq!(
        logged_exit(&logs, &workspace, "Quiet/a.yaml").await,
        "test-ssh$ exit\n"
    );
    // A host can turn it back on; and it is on unless set.
    for id in ["Quiet/b.yaml", "c.yaml"] {
        let text = logged_exit(&logs, &workspace, id).await;
        assert!(text.starts_with("# Session log\n"), "{id}: {text}");
        assert!(text.ends_with("(exit status 0)\n"), "{id}: {text}");
    }
}

#[tokio::test]
async fn line_timestamps_can_carry_the_zone_or_be_in_utc() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[
        (
            "offset.yaml",
            host(&server, "log_timestamps: true\nlog_time_zone: offset\n"),
        ),
        (
            "utc.yaml",
            host(&server, "log_timestamps: true\nlog_time_zone: utc\n"),
        ),
        ("local.yaml", host(&server, "log_timestamps: true\n")),
    ]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let stamp_of = |text: &str| {
        let first = support::log_body(text).lines().next().unwrap().to_owned();
        let end = first.find("] ").unwrap();
        first[1..end].to_owned()
    };

    // Today's output, unchanged, unless asked for: no zone.
    let text = logged_exit(&logs, &workspace, "local.yaml").await;
    let stamp = stamp_of(&text);
    assert!(
        chrono::NaiveDateTime::parse_from_str(&stamp, "%Y-%m-%d %H:%M:%S").is_ok(),
        "{stamp}"
    );
    assert!(!text.starts_with('['), "the header is not stamped");

    let text = logged_exit(&logs, &workspace, "offset.yaml").await;
    let stamp = stamp_of(&text);
    let stamped = chrono::DateTime::parse_from_str(&stamp, "%Y-%m-%d %H:%M:%S %:z").unwrap();
    assert_eq!(
        stamped.offset().local_minus_utc(),
        chrono::Local::now().offset().local_minus_utc()
    );

    let text = logged_exit(&logs, &workspace, "utc.yaml").await;
    let stamp = stamp_of(&text);
    let utc = chrono::NaiveDateTime::parse_from_str(
        stamp.strip_suffix('Z').unwrap(),
        "%Y-%m-%d %H:%M:%S",
    )
    .unwrap()
    .and_utc();
    assert!(
        (chrono::Utc::now() - utc).num_seconds().abs() < 60,
        "{stamp}"
    );
    // The header and footer say UTC too, with their zone.
    let started = moment_of(&header_of(&text).pop().unwrap(), "Started: ");
    assert_eq!(started.offset().local_minus_utc(), 0);
    assert!(footer_of(&text)[0].ends_with('Z'), "{text}");
}

#[test]
fn the_header_and_zone_settings_default_to_on_and_local_and_reject_other_zones() {
    let (_temp, workspace) = workspace(&[("a.yaml", "address: 10.0.0.1\n".into())]);
    let settings = workspace
        .resolve_host(&HostId::new("a.yaml"))
        .unwrap()
        .settings;
    assert!(settings.log_header.value);
    assert_eq!(
        settings.log_time_zone.value,
        enodix_core::workspace::LogTimeZone::Local
    );

    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("b.yaml"),
        "address: 10.0.0.2\nlog_time_zone: mars\n",
    )
    .unwrap();
    let problems = Workspace::open(temp.path()).unwrap().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].to_string().contains("log_time_zone"),
        "{problems:?}"
    );
}
