//! Who ran what (#153): a snippet's steps and a confirmed paste write one
//! line into the session's log (by the host's `log_actions` setting, on
//! unless set) and an entry into the day's list, which also holds the job
//! runs kept that day.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::activity::{ActivityKind, ActivityLog};
use enodix_core::guard::CommandGuard;
use enodix_core::job::results::RunStore;
use enodix_core::logging::LogFolder;
use enodix_core::paste::{PasteGate, PasteRules, PasteSafety, SessionNow};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize,
};
use enodix_core::steps::{Permission, RunEnd, RunEvent, Step, StepRuns, Steps};
use enodix_core::template::Variables;
use enodix_core::workspace::{HostId, Workspace};
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, TestSshServer, PASSWORD, USERNAME,
    WAIT,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

struct Lab {
    _temp: TempDir,
    _server: TestSshServer,
    logs: PathBuf,
    manager: SessionManager,
    session: SessionId,
    events: tokio::task::JoinHandle<()>,
    activity: ActivityLog,
}

/// A session to the workspace host `r1` (a device-mode server) whose
/// settings are `settings`, logged as they say, at its prompt, with an
/// activity list in the temporary folder.
async fn lab(settings: &str) -> Lab {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        format!("address: 127.0.0.1\nport: {}\n{settings}", server.port()),
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    assert!(workspace.problems().is_empty());
    let logs = LogFolder::new(temp.path().join("logs"));
    let id = HostId::new("r1.yaml");
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    let manager = SessionManager::new(known_hosts());
    let (session, mut events) = manager.open_logged(
        SessionTarget::Ssh(target),
        SIZE,
        logs.host_log(&workspace, &id),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &device_prompt("r1")).await;
    let events = tokio::spawn(consume(events));
    Lab {
        activity: ActivityLog::new(RunStore::new(temp.path().join("jobs")))
            .with_app_version("1.2.3"),
        logs: temp.path().join("logs"),
        _temp: temp,
        _server: server,
        manager,
        session,
        events,
    }
}

/// Acknowledges the session's output until it closes.
async fn consume(mut events: SessionEvents) {
    while let Some(event) = events.next().await {
        if let SessionEvent::Output(bytes) = event {
            events.acknowledge(bytes.len());
        }
    }
}

impl Lab {
    /// Closes the session, waits for its log to be complete and reads it.
    async fn log(self) -> String {
        let _ = self.manager.close(self.session);
        tokio::time::timeout(WAIT, self.events)
            .await
            .expect("the session did not close")
            .unwrap();
        let mut found = Vec::new();
        collect_logs(&self.logs, &mut found);
        assert_eq!(found.len(), 1, "{found:?}");
        fs::read_to_string(&found[0]).unwrap()
    }
}

fn collect_logs(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
            // The record of the logs, not one of them (#154).
            continue;
        }
        if path.is_dir() {
            collect_logs(&path, found);
        } else {
            found.push(path);
        }
    }
}

/// Runs two steps of the snippet `Upgrade` on the lab's session and waits
/// for the end.
async fn run_upgrade(lab: &Lab, runs: &StepRuns) -> RunEnd {
    let plan = Steps::new(vec![Step::send("echo one"), Step::send("echo two")])
        .fill(&Variables::new(), None)
        .unwrap()
        .named("Upgrade");
    let permission = Permission {
        safety: PasteSafety::default(),
        confirm_multi_line: true,
        previewed: plan.digest(),
        confirmed: true,
        in_group: false,
        guard: CommandGuard::everywhere(),
        guard_outside_production: false,
    };
    let (report, mut events) = mpsc::unbounded_channel();
    runs.start(&lab.manager, lab.session, plan, &permission, move |event| {
        let _ = report.send(event);
    })
    .unwrap();
    tokio::time::timeout(WAIT * 2, async {
        while let Some(event) = events.recv().await {
            if let RunEvent::Ended { end, .. } = event {
                return end;
            }
        }
        panic!("the run told no end");
    })
    .await
    .expect("the run did not end")
}

fn now(lab: &Lab) -> SessionNow {
    SessionNow {
        safety: PasteSafety::default(),
        guard: CommandGuard::everywhere(),
        connection: lab.manager.connection(lab.session),
    }
}

#[tokio::test]
async fn a_steps_run_is_noted_in_the_session_log_and_the_days_list() {
    let lab = lab("").await;
    let runs = StepRuns::new().with_activity(lab.activity.clone());
    assert_eq!(run_upgrade(&lab, &runs).await, RunEnd::Finished);

    let entries = lab.activity.day(&ActivityLog::today()).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    let entry = &entries[0];
    assert_eq!(entry.kind, ActivityKind::Steps);
    assert_eq!(entry.what, "snippet Upgrade, steps 1 to 2");
    // A session opened by hand has no host name to give: its number.
    assert_eq!(entry.hosts, [format!("session {}", lab.session.0)]);
    let operator = entry.operator.as_ref().unwrap();
    assert_eq!(operator.app_version, "1.2.3");
    assert!(!operator.user.is_empty() && !operator.computer.is_empty());
    // No digest: the steps' own covers the answers typed.
    assert_eq!(entry.digest, None);
    // Never the lines themselves.
    assert!(!format!("{entry:?}").contains("echo one"));

    let log = lab.log().await;
    let started = log
        .find("\u{a7} --- snippet Upgrade, steps 1 to 2, started ---\n")
        .unwrap_or_else(|| panic!("{log}"));
    let first_line = log.find("echo one").unwrap();
    let ended = log
        .find("--- snippet Upgrade, steps 1 to 2, ended: every step ran ---\n")
        .unwrap_or_else(|| panic!("{log}"));
    // Before the first line went out, and after the last answer.
    assert!(started < first_line && first_line < ended, "{log}");
    // On a line of its own, after the prompt the device had shown.
    assert!(log[..started].ends_with('\n'), "{log}");
}

#[tokio::test]
async fn a_confirmed_paste_is_noted_and_one_nobody_confirmed_is_not() {
    let lab = lab("").await;
    let gate = PasteGate::new();

    // Asks (several lines): noted only after the yes.
    let asked = gate.plan(
        lab.session,
        "echo a\necho b\n",
        now(&lab),
        PasteRules::default(),
    );
    assert!(asked.plan.confirm);
    assert!(gate.approve_noted(&asked.token, &lab.manager, Some(&lab.activity)));
    // A second yes is no second paste.
    assert!(gate.approve_noted(&asked.token, &lab.manager, Some(&lab.activity)));

    // Cancelled: nothing.
    let cancelled = gate.plan(lab.session, "x\ny\n", now(&lab), PasteRules::default());
    gate.forget(&cancelled.token);
    assert!(!gate.approve_noted(&cancelled.token, &lab.manager, Some(&lab.activity)));

    // Does not ask (one line, no line break): nothing to confirm.
    let plain = gate.plan(lab.session, "echo c", now(&lab), PasteRules::default());
    assert!(!plain.plan.confirm);
    assert!(gate.approve_noted(&plain.token, &lab.manager, Some(&lab.activity)));

    let entries = lab.activity.day(&ActivityLog::today()).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].kind, ActivityKind::Paste);
    assert_eq!(entries[0].what, "paste of 2 lines");
    assert_eq!(entries[0].hosts, [format!("session {}", lab.session.0)]);
    assert!(!format!("{:?}", entries[0]).contains("echo a"));

    let log = lab.log().await;
    assert_eq!(
        log.matches("--- paste of 2 lines confirmed ---\n").count(),
        1
    );
    assert_eq!(log.matches("--- paste of").count(), 1, "{log}");
}

/// The lines of `log` that start with the app's mark (#363).
fn marked(log: &str) -> Vec<&str> {
    log.lines()
        .filter(|line| line.starts_with(enodix_core::logging::APP_MARK))
        .collect()
}

#[tokio::test]
async fn a_device_cannot_print_a_line_that_passes_for_the_apps_note() {
    let lab = lab("").await;
    // The device prints what looks like the app's note, mark and all,
    // also behind characters an editor shows nothing for (#363): a
    // zero-width space, a byte order mark, a word joiner, a left-to-right
    // mark, a direction embedding and isolate, and several together.
    let forged = "\u{a7} --- paste of 2 lines confirmed ---";
    let hidden = [
        "",
        "\u{200B}",
        "\u{FEFF}",
        "\u{2060}",
        "\u{200E}",
        "\u{202A}",
        "\u{2066}",
        "\u{200B}\u{202E}\u{FEFF}",
    ];
    for prefix in hidden {
        lab.manager
            .write(lab.session, format!("echo {prefix}{forged}\r").into_bytes())
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let gate = PasteGate::new();
    let asked = gate.plan(
        lab.session,
        "echo a\necho b\n",
        now(&lab),
        PasteRules::default(),
    );
    assert!(gate.approve_noted(&asked.token, &lab.manager, Some(&lab.activity)));

    let log = lab.log().await;
    // One line is the app's: the real note.
    assert_eq!(marked(&log), [forged], "{log}");
    // The device's are there, as it printed them, a space in front.
    for prefix in hidden {
        assert!(
            log.contains(&format!("\n {prefix}{forged}\n")),
            "{prefix:?}: {log}"
        );
    }
}

#[tokio::test]
async fn the_log_note_is_off_with_log_actions_off_and_the_list_still_has_it() {
    let lab = lab("log_actions: false\n").await;
    let runs = StepRuns::new().with_activity(lab.activity.clone());
    assert_eq!(run_upgrade(&lab, &runs).await, RunEnd::Finished);
    let gate = PasteGate::new();
    let asked = gate.plan(lab.session, "a\nb\n", now(&lab), PasteRules::default());
    assert!(gate.approve_noted(&asked.token, &lab.manager, Some(&lab.activity)));

    let kinds: Vec<_> = lab
        .activity
        .day(&ActivityLog::today())
        .unwrap()
        .iter()
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(kinds.len(), 2, "{kinds:?}");
    let log = lab.log().await;
    assert!(!log.contains("---"), "{log}");
    assert!(log.contains("echo one"), "the output is logged as ever");
}

#[test]
fn the_days_list_holds_runs_steps_and_pastes_newest_first_and_other_days_apart() {
    let temp = TempDir::new().unwrap();
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs")));
    activity.steps_started("Upgrade", 3, "r1").unwrap();
    activity
        .paste_confirmed(&vec![String::from("x\n"); 12], &["r1".into(), "r2".into()])
        .unwrap();
    let today = ActivityLog::today();
    let entries = activity.day(&today).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.kind, entry.what.as_str()))
            .collect::<Vec<_>>(),
        [
            (ActivityKind::Paste, "paste of 12 lines to 2 sessions"),
            (ActivityKind::Steps, "snippet Upgrade, steps 1 to 3"),
        ]
    );
    assert!(activity.day("2001-02-03").unwrap().is_empty());
    // A day is a day: nothing that names a path.
    assert!(activity.day("../jobs").is_err());
    assert!(activity.day("2001-2-3").is_err());

    // A line cut short by a crash hides nothing else.
    let file = temp
        .path()
        .join("jobs")
        .join(".activity")
        .join(format!("{today}.jsonl"));
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str("{\"at\": \"cut");
    fs::write(&file, text).unwrap();
    assert_eq!(activity.day(&today).unwrap().len(), 2);

    // The next entry starts a line of its own, not on the cut one.
    activity.steps_started("Next", 1, "r1").unwrap();
    assert_eq!(activity.day(&today).unwrap().len(), 3);

    // Nor does one cut in the middle of a character.
    let mut bytes = fs::read(&file).unwrap();
    bytes.extend_from_slice(b"{\"at\": \"Z\xc3\n");
    fs::write(&file, bytes).unwrap();
    assert_eq!(activity.day(&today).unwrap().len(), 3);
}

#[test]
fn the_activity_file_holds_nothing_a_guess_could_confirm() {
    let temp = TempDir::new().unwrap();
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs")));
    let password = "hunter2";
    // A password pasted alone on a line, and one typed as a step's answer.
    activity
        .paste_confirmed(&[format!("{password}\n")], &["r1".into()])
        .unwrap();
    activity.steps_started("Login", 2, "r1").unwrap();

    let folder = temp.path().join("jobs").join(".activity");
    let day = fs::read_to_string(folder.join(format!("{}.jsonl", ActivityLog::today()))).unwrap();
    assert!(!day.contains(password), "{day}");
    // Not a plain SHA-256 of the line either: it needs the install's key.
    let plain: String = {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let line = format!("{password}\n");
        hash.update((line.len() as u64).to_le_bytes());
        hash.update(line.as_bytes());
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    };
    assert!(!day.contains(&plain), "{day}");
    let entries = activity.day(&ActivityLog::today()).unwrap();
    let paste = entries
        .iter()
        .find(|e| e.kind == ActivityKind::Paste)
        .unwrap();
    assert_eq!(paste.digest.as_ref().map(String::len), Some(64));
    // Steps keep no digest at all.
    assert!(entries
        .iter()
        .filter(|e| e.kind == ActivityKind::Steps)
        .all(|e| e.digest.is_none()));
    // The same text digests the same, so the app can tell a paste repeated.
    activity
        .paste_confirmed(&[format!("{password}\n")], &["r2".into()])
        .unwrap();
    let digests: Vec<_> = activity
        .day(&ActivityLog::today())
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == ActivityKind::Paste)
        .map(|e| e.digest)
        .collect();
    assert_eq!(digests.len(), 2);
    assert_eq!(digests[0], digests[1]);
}

#[test]
fn a_damaged_workspace_folder_does_not_hide_the_day() {
    let temp = TempDir::new().unwrap();
    let jobs = temp.path().join("jobs");
    let today = ActivityLog::today();
    // A run folder of today with no readable description, and a file where
    // a workspace folder should be.
    fs::create_dir_all(jobs.join("ws").join(format!("{today}_10-00-00"))).unwrap();
    fs::write(jobs.join("stray"), "x").unwrap();
    let activity = ActivityLog::new(RunStore::new(&jobs));
    activity.steps_started("Ok", 1, "r1").unwrap();
    assert_eq!(activity.day(&today).unwrap().len(), 1);
}

#[tokio::test]
async fn a_note_carries_the_time_when_the_log_does() {
    let lab = lab("log_timestamps: true
")
    .await;
    let gate = PasteGate::new();
    let asked = gate.plan(
        lab.session,
        "a
b
",
        now(&lab),
        PasteRules::default(),
    );
    assert!(gate.approve_noted(&asked.token, &lab.manager, None));
    let log = lab.log().await;
    let line = log
        .lines()
        .find(|line| line.contains("--- paste of 2 lines confirmed ---"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(line.starts_with("[20"), "{line}");
}

#[test]
fn a_key_of_the_wrong_length_is_left_alone_and_no_digest_is_written() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("jobs").join(".activity");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(".key"), b"short").unwrap();
    let activity = ActivityLog::new(RunStore::new(temp.path().join("jobs")));
    activity
        .paste_confirmed(&["a".to_string()], &["r1".into()])
        .unwrap();
    assert_eq!(fs::read(folder.join(".key")).unwrap(), b"short");
    let entries = activity.day(&ActivityLog::today()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].digest, None);

    // A good key made once is kept, whoever asks next.
    let other = TempDir::new().unwrap();
    let activity = ActivityLog::new(RunStore::new(other.path().join("jobs")));
    activity
        .paste_confirmed(&["a".to_string()], &["r1".into()])
        .unwrap();
    let key = fs::read(other.path().join("jobs/.activity/.key")).unwrap();
    assert_eq!(key.len(), 32);
    activity
        .paste_confirmed(&["b".to_string()], &["r1".into()])
        .unwrap();
    assert_eq!(
        fs::read(other.path().join("jobs/.activity/.key")).unwrap(),
        key
    );
}
