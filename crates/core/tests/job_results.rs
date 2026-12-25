//! Job results: runs kept in a temporary data folder, outside the
//! workspace, keyed by the workspace id; listed, read, searched, compared,
//! exported, deleted and planned again.

mod support;

use std::fs;
#[cfg(unix)]
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::diff::DiffLine;
use enodix_core::job::results::{
    OutputRef, ResultsError, RunRecorder, RunStore, OUTPUT_FOLDER, RUN_FILE,
};
use enodix_core::job::{
    self, HostResult, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    RunningJobs, SkipReason, APP_CLOSED, APP_CLOSE_WAIT,
};
use enodix_core::workspace::{HostId, Workspace};
use support::workspaces::files;
use support::{EchoStyle, TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

/// A workspace with an id, made of `files` (relative path, text).
fn workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

/// A host on the loopback address, port `port`, driven by frr.
fn host(port: u16) -> String {
    format!("address: 127.0.0.1\nport: {port}\nplatform: frr\n")
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

fn snippet(name: &str) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: Default::default(),
        carry_on: false,
    }
}

fn folder(path: &str) -> JobTarget {
    JobTarget::Folder { path: path.into() }
}

fn plan(workspace: &Workspace, store: &MemoryStore, target: &JobTarget, step: &JobStep) -> JobPlan {
    job::plan(workspace, &Profiles::new(store, workspace), target, step).unwrap()
}

fn id(workspace: &Workspace) -> &str {
    workspace.id().expect("the test workspace has an id")
}

fn output(run: &str, host: &str) -> OutputRef {
    OutputRef {
        run: run.into(),
        host: HostId::new(host),
    }
}

/// Records, by hand, a run of `plan` in which each host shows `outputs`
/// (in plan order) and ends done.
fn record_finished(recorder: &mut RunRecorder, plan: &JobPlan, outputs: &[&str]) {
    let mut hosts = Vec::new();
    for (host, text) in plan.hosts.iter().zip(outputs) {
        for state in [HostState::Connecting, HostState::Running] {
            recorder
                .record(&JobEvent::State {
                    host: host.id.clone(),
                    state,
                })
                .unwrap();
        }
        recorder
            .record(&JobEvent::Output {
                host: host.id.clone(),
                text: text.to_string(),
            })
            .unwrap();
        hosts.push(HostResult {
            id: host.id.clone(),
            name: host.name.clone(),
            state: HostState::Done,
            output: text.to_string(),
            backup: None,
            exit_status: None,
            facts: None,
            bytes: None,
            fetched: None,
            login_warnings: Vec::new(),
        });
    }
    recorder
        .record(&JobEvent::Finished(JobReport {
            hosts,
            file: None,
            logins: Vec::new(),
        }))
        .unwrap();
}

/// Two hosts in `Site`, whose `show` snippet is planned without
/// connecting (the ports are never used).
fn site(temp: &TempDir) -> (Workspace, MemoryStore, JobPlan) {
    let workspace = workspace(
        temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(1)),
            ("Site/Core/r2.yaml", host(2)),
            ("_snippets.yaml", "show: show version\n".into()),
        ],
    );
    let store = store(&workspace);
    let planned = plan(&workspace, &store, &folder("Site"), &snippet("show"));
    (workspace, store, planned)
}

#[tokio::test]
async fn a_run_is_kept_outside_the_workspace_with_one_text_file_per_host() {
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("Site/Core/r2.yaml", host(r2.port())),
            ("Site/off.yaml", "address: 127.0.0.1\n".into()),
            ("_snippets.yaml", "hello: echo hello {{name}}\n".into()),
        ],
    );
    let before = files(workspace.root());
    let store = store(&workspace);
    let planned = plan(&workspace, &store, &folder("Site"), &snippet("hello"));
    assert_eq!(planned.skipped.len(), 1);

    let runs = RunStore::new(temp.path().join("data").join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let kept = recorder.run().clone();
    assert!(!kept.ended());
    assert!(kept.hosts.iter().all(|h| h.state == HostState::Waiting));

    let mut job = job::start(&support::manager(), planned, JobOptions::default()).unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");

    // The workspace is untouched; the run is under the store, by id.
    assert_eq!(files(workspace.root()), before);
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    assert_eq!(
        files(&folder_of_run),
        [
            format!("{OUTPUT_FOLDER}/"),
            format!("{OUTPUT_FOLDER}/Site/"),
            format!("{OUTPUT_FOLDER}/Site/Core/"),
            format!("{OUTPUT_FOLDER}/Site/Core/r2.txt"),
            format!("{OUTPUT_FOLDER}/Site/r1.txt"),
            RUN_FILE.to_string(),
        ]
    );
    for result in &report.hosts {
        assert_eq!(result.state, HostState::Done, "{}", result.output);
        let kept = runs
            .output(id(&workspace), &output(&run_id, result.id.as_str()))
            .unwrap();
        assert_eq!(kept, result.output);
        assert!(kept.contains(&format!("hello {}\n", result.name)), "{kept}");
    }
    let run = runs.run(id(&workspace), &run_id).unwrap();
    assert!(run.ended());
    assert_eq!(run.id, run_id);
    assert_eq!(run.workspace, id(&workspace));
    assert_eq!(run.target, folder("Site"));
    assert_eq!(run.step, snippet("hello"));
    assert!(run.hosts.iter().all(|h| h.state == HostState::Done));
    assert_eq!(run.skipped.len(), 1);
    assert_eq!(run.skipped[0].id.as_str(), "Site/off.yaml");
    assert!(
        run.skipped[0].reason.contains("platform"),
        "{:?}",
        run.skipped
    );
}

#[test]
fn runs_are_listed_newest_first_and_survive_a_restart() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let root = temp.path().join("jobs");
    let ids: Vec<String> = {
        let runs = RunStore::new(&root);
        (0..3)
            .map(|n| {
                let mut recorder = runs
                    .begin(id(&workspace), &folder("Site"), &planned)
                    .unwrap();
                record_finished(&mut recorder, &planned, &[&format!("run {n}\n"), "x\n"]);
                recorder.id().to_string()
            })
            .collect()
    };
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        3
    );

    // A new store on the same folder: as after restarting the app.
    let runs = RunStore::new(&root);
    let list = runs.list(id(&workspace)).unwrap();
    assert!(list.damaged.is_empty());
    let listed: Vec<&str> = list.runs.iter().map(|run| run.id.as_str()).collect();
    let newest_first: Vec<&str> = ids.iter().rev().map(String::as_str).collect();
    assert_eq!(listed, newest_first);
    assert!(list.runs.iter().all(|run| run.ended()));
    assert_eq!(
        runs.output(id(&workspace), &output(&ids[0], "Site/r1.yaml"))
            .unwrap(),
        "run 0\n"
    );

    // Another workspace's runs are kept apart.
    assert!(runs.list("another-workspace").unwrap().runs.is_empty());
}

#[test]
fn a_run_the_app_did_not_finish_is_listed_without_an_end() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let r1 = planned.hosts[0].id.clone();
    for state in [HostState::Connecting, HostState::Running] {
        recorder
            .record(&JobEvent::State {
                host: r1.clone(),
                state,
            })
            .unwrap();
    }
    recorder
        .record(&JobEvent::Output {
            host: r1.clone(),
            text: "half way\n".into(),
        })
        .unwrap();
    drop(recorder);

    let list = RunStore::new(runs.root()).list(id(&workspace)).unwrap();
    let run = &list.runs[0];
    assert!(!run.ended());
    assert_eq!(run.host(&r1).unwrap().state, HostState::Running);
    assert_eq!(run.hosts[1].state, HostState::Waiting);
    assert_eq!(
        runs.output(id(&workspace), &output(&run.id, r1.as_str()))
            .unwrap(),
        "half way\n"
    );
    assert_eq!(
        runs.output(id(&workspace), &output(&run.id, "Site/Core/r2.yaml"))
            .unwrap(),
        ""
    );
}

/// Closing the app (#124) cancels a snippet job as Cancel does: its kept
/// run ends, each host cancelled with its output so far, and says the app
/// was closed. A job that had finished keeps no such reason. (A crash or a
/// kill leaves the run without an end, listed as above.)
#[tokio::test]
async fn closing_the_app_ends_a_snippet_job_and_its_run_says_why() {
    let r1 = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("_snippets.yaml", "wait: hang\nquick: echo quick\n".into()),
        ],
    );
    let store = store(&workspace);
    let runs = RunStore::new(temp.path().join("jobs"));
    let jobs = RunningJobs::new();
    let manager = support::manager();
    let follow = |name: &str| {
        let planned = plan(&workspace, &store, &folder("Site"), &snippet(name));
        let recorder = runs
            .begin(id(&workspace), &folder("Site"), &planned)
            .unwrap();
        let mut job = job::start(&manager, planned, JobOptions::default()).unwrap();
        let mut run = jobs.follow(job.canceller(), recorder);
        let run_id = run.run().to_string();
        let (states, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let recording = tokio::spawn(async move {
            while let Some(event) = job.next().await {
                run.record(&event).unwrap();
                if let JobEvent::State { state, .. } = event {
                    let _ = states.send(state);
                }
            }
        });
        (run_id, recording, async move {
            while let Some(state) = heard.recv().await {
                if state == HostState::Running {
                    return;
                }
            }
        })
    };

    // A job that finished before the app closed.
    let (quick, recording, _) = follow("quick");
    tokio::time::timeout(WAIT * 3, recording)
        .await
        .expect("the quick job finished")
        .unwrap();

    let (waiting, recording, running) = follow("wait");
    tokio::time::timeout(WAIT * 3, running)
        .await
        .expect("the host runs the snippet");
    let closing = jobs.clone();
    let left = tokio::task::spawn_blocking(move || closing.end_all(APP_CLOSED, APP_CLOSE_WAIT))
        .await
        .unwrap();
    assert_eq!(left, 0);
    recording.await.unwrap();

    let list = RunStore::new(runs.root()).list(id(&workspace)).unwrap();
    let kept = list.runs.iter().find(|run| run.id == waiting).unwrap();
    assert!(kept.ended());
    assert_eq!(kept.cancel_reason.as_deref(), Some(APP_CLOSED));
    assert_eq!(kept.hosts[0].state, HostState::Cancelled);
    let shown = runs
        .output(id(&workspace), &output(&waiting, "Site/r1.yaml"))
        .unwrap();
    // The output so far (at least the prompt it logged in to).
    assert!(shown.contains("r1#"), "{shown}");
    let finished = list.runs.iter().find(|run| run.id == quick).unwrap();
    assert_eq!(finished.hosts[0].state, HostState::Done);
    assert_eq!(finished.cancel_reason, None);
}

#[test]
fn search_shows_which_hosts_hold_a_text() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    record_finished(
        &mut recorder,
        &planned,
        &[
            "r1# show version\nVersion 10.2\nUptime 3 days\nr1# ",
            "r2# show version\nVersion 9.1\nr2# ",
        ],
    );
    let run = recorder.id().to_string();
    let ws = id(&workspace);

    let hits = runs.search(ws, &run, "uptime").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].host.as_str(), "Site/r1.yaml");
    assert_eq!(hits[0].name, "r1");
    assert_eq!(hits[0].count, 1);
    assert_eq!(hits[0].lines[0].number, 3);
    assert_eq!(hits[0].lines[0].text, "Uptime 3 days");

    let hits = runs.search(ws, &run, "VERSION").unwrap();
    let hosts: Vec<&str> = hits.iter().map(|hit| hit.host.as_str()).collect();
    assert_eq!(hosts, ["Site/r1.yaml", "Site/Core/r2.yaml"]);
    assert!(hits.iter().all(|hit| hit.count == 2));

    assert!(runs.search(ws, &run, "nowhere").unwrap().is_empty());
    assert!(runs.search(ws, &run, "  ").unwrap().is_empty());
}

#[test]
fn two_hosts_or_one_host_in_two_runs_compare_line_by_line() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace);
    let mut first = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut first, &planned, &["a\nb\nc\n", "a\nB\nc\n"]);
    let mut second = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut second, &planned, &["a\nb\nc\nd\n", "a\nB\nc\n"]);
    let (first, second) = (first.id().to_string(), second.id().to_string());

    let hosts = runs
        .compare(
            ws,
            &output(&first, "Site/r1.yaml"),
            &output(&first, "Site/Core/r2.yaml"),
        )
        .unwrap();
    let changed: Vec<&DiffLine> = hosts.iter().filter(|line| line.differs()).collect();
    assert_eq!(
        changed,
        [
            &DiffLine::Removed {
                old: 2,
                text: "b".into()
            },
            &DiffLine::Added {
                new: 2,
                text: "B".into()
            },
        ]
    );

    let runs_apart = runs
        .compare(
            ws,
            &output(&first, "Site/r1.yaml"),
            &output(&second, "Site/r1.yaml"),
        )
        .unwrap();
    assert_eq!(
        runs_apart.last(),
        Some(&DiffLine::Added {
            new: 4,
            text: "d".into()
        })
    );
    assert_eq!(runs_apart.iter().filter(|l| l.differs()).count(), 1);

    assert!(matches!(
        runs.compare(
            ws,
            &output(&first, "Site/nope.yaml"),
            &output(&first, "Site/r1.yaml")
        ),
        Err(ResultsError::NoSuchHost { .. })
    ));
}

#[test]
fn a_run_is_exported_to_a_chosen_folder_and_deleted_from_disk() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace);
    let mut kept = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut kept, &planned, &["one\n", "two\n"]);
    let mut other = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut other, &planned, &["three\n", "four\n"]);
    let (kept, other) = (kept.id().to_string(), other.id().to_string());

    let chosen = temp.path().join("chosen");
    fs::create_dir(&chosen).unwrap();
    let copy = runs.export(ws, &kept, &chosen).unwrap();
    assert_eq!(copy, chosen.join(&kept));
    assert_eq!(
        files(&copy),
        [
            "output/".to_string(),
            "output/Site/".into(),
            "output/Site/Core/".into(),
            "output/Site/Core/r2.txt".into(),
            "output/Site/r1.txt".into(),
            RUN_FILE.into(),
        ]
    );
    assert_eq!(
        fs::read_to_string(copy.join("output/Site/r1.txt")).unwrap(),
        "one\n"
    );
    // Saving again does not write over the first copy.
    let again = runs.export(ws, &kept, &chosen).unwrap();
    assert_eq!(again, chosen.join(format!("{kept}_2")));
    assert!(matches!(
        runs.export(ws, &kept, &chosen.join("missing")),
        Err(ResultsError::NotAFolder(_))
    ));

    runs.delete(ws, &kept).unwrap();
    assert!(!runs.root().join(ws).join(&kept).exists());
    let listed: Vec<String> = runs
        .list(ws)
        .unwrap()
        .runs
        .into_iter()
        .map(|run| run.id)
        .collect();
    assert_eq!(listed, [other]);
    assert!(matches!(
        runs.run(ws, &kept),
        Err(ResultsError::NoSuchRun(_))
    ));
    assert!(matches!(
        runs.delete(ws, &kept),
        Err(ResultsError::NoSuchRun(_))
    ));
    // The export stays.
    assert!(copy.join(RUN_FILE).is_file());
}

#[test]
fn run_again_plans_the_same_step_and_target_against_the_workspace_as_it_is() {
    let temp = TempDir::new().unwrap();
    let (workspace, store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace).to_string();
    let mut recorder = runs.begin(&ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut recorder, &planned, &["", ""]);
    let by_folder = recorder.id().to_string();
    let hosts = JobTarget::Hosts {
        ids: vec![
            HostId::new("Site/r1.yaml"),
            HostId::new("Site/Core/r2.yaml"),
        ],
    };
    let listed = plan(&workspace, &store, &hosts, &snippet("show"));
    let mut recorder = runs.begin(&ws, &hosts, &listed).unwrap();
    record_finished(&mut recorder, &listed, &["", ""]);
    let by_hosts = recorder.id().to_string();

    // Since: r2 is gone, r3 is new in the folder.
    let root = workspace.root().to_path_buf();
    fs::remove_file(root.join("Site/Core/r2.yaml")).unwrap();
    fs::write(root.join("Site/r3.yaml"), host(3)).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let profiles = Profiles::new(&store, &workspace);

    let again =
        job::plan_again(&workspace, &profiles, &runs.run(&ws, &by_folder).unwrap()).unwrap();
    assert_eq!(again.step, snippet("show"));
    let ids: Vec<&str> = again.hosts.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["Site/r1.yaml", "Site/r3.yaml"]);
    assert!(again.skipped.is_empty());
    assert!(again.ready());

    let again = job::plan_again(&workspace, &profiles, &runs.run(&ws, &by_hosts).unwrap()).unwrap();
    let ids: Vec<&str> = again.hosts.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["Site/r1.yaml"]);
    assert_eq!(again.skipped.len(), 1);
    assert_eq!(again.skipped[0].reason, SkipReason::Gone);

    // A snippet removed since cannot be planned.
    fs::write(root.join("_snippets.yaml"), "other: x\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let profiles = Profiles::new(&store, &workspace);
    assert!(job::plan_again(&workspace, &profiles, &runs.run(&ws, &by_folder).unwrap()).is_err());
}

#[test]
fn damaged_runs_are_listed_apart_and_bad_names_are_refused() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace);
    let mut good = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut good, &planned, &["", ""]);
    let damaged = runs.root().join(ws).join("2020-01-01_00-00-00");
    fs::create_dir_all(&damaged).unwrap();
    fs::write(damaged.join(RUN_FILE), "hosts: [not, a, run\n").unwrap();
    fs::create_dir_all(runs.root().join(ws).join("empty")).unwrap();

    let list = runs.list(ws).unwrap();
    assert_eq!(list.runs.len(), 1);
    let damaged: Vec<&str> = list.damaged.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(damaged, ["empty", "2020-01-01_00-00-00"]);
    // A damaged run can still be deleted.
    runs.delete(ws, "2020-01-01_00-00-00").unwrap();

    for bad in ["..", ".", "", "a/b", "a\\b"] {
        assert!(matches!(
            runs.list(bad),
            Err(ResultsError::BadWorkspaceId(_))
        ));
        assert!(runs.run(ws, bad).is_err(), "{bad:?}");
        assert!(runs.delete(ws, bad).is_err(), "{bad:?}");
    }
    assert!(runs.delete(ws, &format!("../{ws}")).is_err());
    assert!(runs.root().join(ws).is_dir());
}

/// The folder a run is copied to can be on a slow disk (#494): here the copy
/// waits at a file that says nothing until the test lets it.
#[cfg(unix)]
#[test]
fn a_run_being_copied_holds_up_no_other_and_is_not_deleted() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace);
    let mut kept = runs.begin(ws, &folder("Site"), &planned).unwrap();
    record_finished(&mut kept, &planned, &["one\n", "two\n"]);
    let kept = kept.id().to_string();
    let chosen = temp.path().join("chosen");
    fs::create_dir(&chosen).unwrap();
    let slow = runs.root().join(ws).join(&kept).join("output/Site/r1.txt");
    fs::remove_file(&slow).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&slow).status();
    assert!(made.unwrap().success());

    let copying = std::thread::spawn({
        let (runs, ws, kept, chosen) = (runs.clone(), ws.to_string(), kept.clone(), chosen.clone());
        move || runs.export(&ws, &kept, &chosen)
    });
    let until = Instant::now() + Duration::from_secs(20);
    while !chosen.join(&kept).exists() {
        assert!(Instant::now() < until, "the copy does not begin");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The next job starts, and is asked about, meanwhile.
    let (started, start) = std::sync::mpsc::channel();
    std::thread::spawn({
        let (runs, ws, planned) = (runs.clone(), ws.to_string(), planned.clone());
        move || {
            let next = runs.begin(&ws, &folder("Site"), &planned).unwrap();
            let running = runs.running(&ws);
            let _ = started.send((next.id().to_string(), running));
        }
    });
    let (next, running) = start
        .recv_timeout(Duration::from_secs(20))
        .expect("a job starts while a run is copied");
    assert_eq!(running, [next]);
    assert!(matches!(
        runs.delete(ws, &kept),
        Err(ResultsError::BeingCopied(_))
    ));
    assert!(runs.root().join(ws).join(&kept).join(RUN_FILE).is_file());

    // It is no file that can be copied: nothing is left of half a copy.
    drop(fs::OpenOptions::new().write(true).open(&slow).unwrap());
    copying.join().unwrap().unwrap_err();
    assert!(!chosen.join(&kept).exists());
    runs.delete(ws, &kept).unwrap();
}

#[test]
fn a_running_run_is_neither_deleted_nor_exported() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&workspace);
    let chosen = temp.path().join("chosen");
    fs::create_dir(&chosen).unwrap();

    let mut recorder = runs.begin(ws, &folder("Site"), &planned).unwrap();
    let running = recorder.id().to_string();
    // Another handle on the same store (as the shell's commands use).
    let other = runs.clone();
    assert_eq!(other.running(ws), std::slice::from_ref(&running));
    assert!(other.running("another-workspace").is_empty());
    assert!(matches!(
        other.delete(ws, &running),
        Err(ResultsError::Running(_))
    ));
    assert!(matches!(
        other.export(ws, &running, &chosen),
        Err(ResultsError::Running(_))
    ));
    assert!(runs.root().join(ws).join(&running).join(RUN_FILE).is_file());

    record_finished(&mut recorder, &planned, &["", ""]);
    assert!(other.running(ws).is_empty());
    other.export(ws, &running, &chosen).unwrap();

    // A recorder dropped before the end (the app closing) lets go too.
    let dropped = runs.begin(ws, &folder("Site"), &planned).unwrap();
    let interrupted = dropped.id().to_string();
    drop(dropped);
    assert!(runs.running(ws).is_empty());
    runs.delete(ws, &interrupted).unwrap();
    runs.delete(ws, &running).unwrap();
}

/// A snippet step answering `answers`.
fn answering(name: &str, answers: &[(&str, &str)]) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: answers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        carry_on: false,
    }
}

#[tokio::test]
async fn a_kept_run_holds_no_secret_answer_and_its_echo_is_masked() {
    let r1 = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            (
                "_snippets.yaml",
                "pw: configure vlan {{vlan}} pass {{enable_password}}\n".into(),
            ),
        ],
    );
    let store = store(&workspace);
    let step = answering("pw", &[("vlan", "42"), ("enable_password", "hunter2xyz")]);
    let planned = plan(&workspace, &store, &folder("Site"), &step);
    assert!(planned.ready());
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let mut job = job::start(&support::manager(), planned, JobOptions::default()).unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            // What the interface would be shown, too.
            if let JobEvent::Output { text, .. } = &event {
                assert!(!text.contains("hunter2xyz"), "{text}");
            }
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");

    let shown = &report.hosts[0].output;
    assert_eq!(report.hosts[0].state, HostState::Done, "{shown}");
    assert!(shown.contains("configure vlan 42 pass ********"), "{shown}");
    // Nothing on disk holds it, in the description or in the output.
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    for file in files(&folder_of_run).iter().filter(|f| !f.ends_with('/')) {
        let text = fs::read_to_string(folder_of_run.join(file)).unwrap();
        assert!(!text.contains("hunter2xyz"), "{file}: {text}");
    }
    let description = fs::read_to_string(folder_of_run.join(RUN_FILE)).unwrap();
    assert!(description.contains("vlan"), "{description}");
    assert!(!description.contains("enable_password"), "{description}");

    // Run again asks for it, and only for it.
    let kept = runs.run(id(&workspace), &run_id).unwrap();
    assert_eq!(kept.step, answering("pw", &[("vlan", "42")]));
    let again = job::plan_again(&workspace, &Profiles::new(&store, &workspace), &kept).unwrap();
    assert!(!again.ready());
    assert_eq!(again.missing_variables, ["enable_password"]);
}

/// Keeps a run in `runs`, then writes its description back as an older
/// version did, with `step_yaml` for its step: returns the run's folder.
fn run_kept_by_an_older_version(
    runs: &RunStore,
    workspace: &Workspace,
    planned: &JobPlan,
    step_yaml: &str,
) -> std::path::PathBuf {
    let mut recorder = runs.begin(id(workspace), &folder("Site"), planned).unwrap();
    record_finished(&mut recorder, planned, &["pass hunter2xyz\n", "two\n"]);
    let folder = runs.root().join(id(workspace)).join(recorder.id());
    let text = fs::read_to_string(folder.join(RUN_FILE)).unwrap();
    let start = text.find("step:").unwrap();
    let end = text[start..].find("\nstarted:").unwrap() + start + 1;
    let old = format!("{}step:\n{step_yaml}{}", &text[..start], &text[end..]);
    fs::write(folder.join(RUN_FILE), old).unwrap();
    folder
}

#[test]
fn old_runs_are_cleaned_once_of_secret_answers_and_nothing_else() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let with_secrets = "  kind: snippet\n  name: show\n  answers:\n    enable_password: hunter2xyz\n    snmp_community: public123\n    vlan: '42'\n";
    let dirty = run_kept_by_an_older_version(&runs, &workspace, &planned, with_secrets);
    let plain = "  kind: snippet\n  name: show\n  answers:\n    vlan: '7'\n";
    let untouched = run_kept_by_an_older_version(&runs, &workspace, &planned, plain);
    let script = run_kept_by_an_older_version(
        &runs,
        &workspace,
        &planned,
        "  kind: script\n  path: tools/key.py\n",
    );
    let before: Vec<String> = [&dirty, &untouched, &script]
        .iter()
        .map(|f| fs::read_to_string(f.join(RUN_FILE)).unwrap())
        .collect();
    let outputs_before = files(&dirty);
    let output_text = fs::read_to_string(dirty.join("output/Site/r1.txt")).unwrap();
    // A stale file of an interrupted clean-up is no harm.
    fs::write(dirty.join("run.yaml.cleaning"), "half").unwrap();

    // Read now, an old run already shows no secret.
    let ws = id(&workspace);
    let shown = runs
        .run(ws, dirty.file_name().unwrap().to_str().unwrap())
        .unwrap();
    assert_eq!(shown.step, answering("show", &[("vlan", "42")]));

    let cleaned = runs.clean_secret_answers();
    assert_eq!((cleaned.runs, cleaned.answers), (1, 2), "{cleaned:?}");
    assert!(cleaned.failed.is_empty());
    let after = fs::read_to_string(dirty.join(RUN_FILE)).unwrap();
    assert!(!after.contains("hunter2xyz") && !after.contains("public123"));
    assert!(after.contains("vlan") && after.contains("42"), "{after}");
    // Only those two lines are gone from the description.
    let expected: Vec<&str> = before[0]
        .lines()
        .filter(|l| !l.contains("enable_password") && !l.contains("snmp_community"))
        .collect();
    let got: Vec<&str> = after.lines().collect();
    assert_eq!(got, expected);
    assert_eq!(
        fs::read_to_string(untouched.join(RUN_FILE)).unwrap(),
        before[1]
    );
    assert_eq!(
        fs::read_to_string(script.join(RUN_FILE)).unwrap(),
        before[2]
    );
    assert_eq!(
        fs::read_to_string(dirty.join("output/Site/r1.txt")).unwrap(),
        output_text
    );
    let mut now = files(&dirty);
    now.retain(|f| f != "run.yaml.cleaning");
    let mut was = outputs_before;
    was.retain(|f| f != "run.yaml.cleaning");
    assert_eq!(now, was);

    // Twice: nothing more to do, nothing rewritten.
    assert_eq!(runs.clean_secret_answers(), Default::default());
    assert_eq!(fs::read_to_string(dirty.join(RUN_FILE)).unwrap(), after);
}

#[test]
fn the_clean_up_reports_once_and_leaves_a_damaged_run_as_it_was() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let dirty = run_kept_by_an_older_version(
        &runs,
        &workspace,
        &planned,
        "  kind: snippet\n  name: show\n  answers:\n    enable_password: hunter2xyz\n",
    );
    let broken = temp
        .path()
        .join("jobs")
        .join(id(&workspace))
        .join("2020-01-01_00-00-00");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join(RUN_FILE), "step: [unclosed\n").unwrap();

    let first = runs.clean_secret_answers_once().expect("the first start");
    assert_eq!((first.runs, first.answers), (1, 1));
    assert_eq!(first.failed.len(), 1, "{first:?}");
    assert_eq!(
        fs::read_to_string(broken.join(RUN_FILE)).unwrap(),
        "step: [unclosed\n"
    );
    // A failure means it looks again at the next start.
    let second = runs.clean_secret_answers_once().expect("tried again");
    assert_eq!((second.runs, second.failed.len()), (0, 1));
    fs::remove_dir_all(&broken).unwrap();
    let third = runs.clean_secret_answers_once().expect("last try");
    assert!(third.failed.is_empty());
    assert!(runs.clean_secret_answers_once().is_none());
    assert!(!fs::read_to_string(dirty.join(RUN_FILE))
        .unwrap()
        .contains("hunter2xyz"));
}

#[tokio::test]
async fn a_failure_reason_that_quotes_the_line_sent_hides_the_secret_answer() {
    let r1 = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("_snippets.yaml", "pw: hang {{snmp_community}}\n".into()),
        ],
    );
    let store = store(&workspace);
    // Quotes and a backslash: a reason shows the line escaped.
    let secret = r#"s3cr"et\comm"#;
    let step = answering("pw", &[("snmp_community", secret)]);
    let planned = plan(&workspace, &store, &folder("Site"), &step);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let options = JobOptions {
        command_timeout: std::time::Duration::from_secs(1),
        command_limit: std::time::Duration::from_secs(2),
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), planned, options).unwrap();
    let mut seen = Vec::new();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            seen.push(format!("{event:?}"));
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");

    let HostState::Failed { reason } = &report.hosts[0].state else {
        panic!("{:?}", report.hosts[0].state);
    };
    assert!(
        reason.starts_with("no prompt after \"hang ********\""),
        "{reason}"
    );
    // Neither an event, nor the report, nor any file holds it, plain or
    // as the reason quotes it.
    let escaped = format!("{secret:?}");
    let escaped = &escaped[1..escaped.len() - 1];
    for text in &seen {
        assert!(!text.contains(secret) && !text.contains(escaped), "{text}");
    }
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    for file in files(&folder_of_run).iter().filter(|f| !f.ends_with('/')) {
        let text = fs::read_to_string(folder_of_run.join(file)).unwrap();
        assert!(!text.contains(secret) && !text.contains(escaped), "{text}");
    }
    let kept = runs.run(id(&workspace), &run_id).unwrap();
    assert!(
        matches!(&kept.hosts[0].state, HostState::Failed { reason } if reason.contains("hang ********")),
        "{:?}",
        kept.hosts[0].state
    );
}

#[test]
fn old_failure_reasons_are_cleaned_read_and_exported_without_the_secret() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let host = planned.hosts[0].id.clone();
    recorder
        .record(&JobEvent::State {
            host: host.clone(),
            state: HostState::Failed {
                reason:
                    "no prompt after \"hang s3cr3tcomm\": the device showed nothing more for 1 s"
                        .into(),
            },
        })
        .unwrap();
    record_finished(&mut recorder, &planned, &["", ""]);
    let kept = runs.root().join(id(&workspace)).join(recorder.id());
    let ws = id(&workspace);
    let run_id = recorder.id().to_string();
    // Written as an older version did: the answer in the step, the reason
    // quoting it, and a host name that holds the same text, which stays.
    let text = fs::read_to_string(kept.join(RUN_FILE)).unwrap();
    let start = text.find("step:").unwrap();
    let end = text[start..].find("\nstarted:").unwrap() + start + 1;
    let old = format!(
        "{}step:\n  kind: snippet\n  name: show\n  answers:\n    snmp_community: s3cr3tcomm\n{}",
        &text[..start],
        &text[end..]
    )
    .replace(
        "state:\n    kind: done\n  file: output/Site/r1.txt",
        "state:\n    kind: failed\n    reason: 'no prompt after \"hang s3cr3tcomm\": the device showed nothing more for 1 s'\n  file: output/Site/r1.txt",
    )
    .replace("name: r1", "name: s3cr3tcomm-r1");
    fs::write(kept.join(RUN_FILE), &old).unwrap();
    assert!(old.contains("reason: 'no prompt after \"hang s3cr3tcomm\""));

    // Read before the clean-up, a run shows no secret.
    let shown = runs.run(ws, &run_id).unwrap();
    assert!(
        matches!(&shown.hosts[0].state, HostState::Failed { reason } if reason.contains("hang ********")),
        "{:?}",
        shown.hosts[0].state
    );
    // Exported before the clean-up, it is cleaned in the copy only.
    let out = temp.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let copy = runs.export(ws, &run_id, &out).unwrap();
    let exported = fs::read_to_string(copy.join(RUN_FILE)).unwrap();
    assert!(!exported.contains("hang s3cr3tcomm") && !exported.contains("snmp_community"));
    assert_eq!(fs::read_to_string(kept.join(RUN_FILE)).unwrap(), old);

    let cleaned = runs.clean_secret_answers();
    assert_eq!((cleaned.runs, cleaned.answers), (1, 1), "{cleaned:?}");
    let after = fs::read_to_string(kept.join(RUN_FILE)).unwrap();
    assert!(after.contains("hang ********"), "{after}");
    assert!(!after.contains("hang s3cr3tcomm"), "{after}");
    // Only the answer and the reason changed: the name that happens to
    // hold the same text is not rewritten.
    assert!(after.contains("name: s3cr3tcomm-r1"), "{after}");
    assert_eq!(runs.clean_secret_answers(), Default::default());
}

/// Runs `step` of `snippets` on one device with short timeouts and keeps
/// it: the report and the run's id.
async fn run_kept(
    temp: &TempDir,
    snippets: &str,
    step: &JobStep,
) -> (JobReport, RunStore, Workspace, String) {
    let (report, _, runs, workspace, run_id) =
        run_kept_echoing(temp, EchoStyle::Normal, snippets, step).await;
    (report, runs, workspace, run_id)
}

/// [`run_kept`] on a device that echoes in `echo`'s style; also gives every
/// event the job sent, as text.
async fn run_kept_echoing(
    temp: &TempDir,
    echo: EchoStyle,
    snippets: &str,
    step: &JobStep,
) -> (JobReport, Vec<String>, RunStore, Workspace, String) {
    let r1 = TestSshServer::start_device("r1").await;
    r1.quirks().echo(echo);
    let workspace = workspace(
        temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("_snippets.yaml", snippets.into()),
        ],
    );
    let store = store(&workspace);
    let planned = plan(&workspace, &store, &folder("Site"), step);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let options = JobOptions {
        command_timeout: std::time::Duration::from_secs(1),
        command_limit: std::time::Duration::from_secs(2),
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), planned, options).unwrap();
    let mut events = Vec::new();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            events.push(format!("{event:?}"));
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");
    drop(r1);
    (report, events, runs, workspace, run_id)
}

#[tokio::test]
async fn short_or_common_answers_do_not_turn_ordinary_output_into_asterisks() {
    let temp = TempDir::new().unwrap();
    // A one-character answer, one equal to a word the output shows, and one
    // inside a longer word of it. Each line is printed back by the device.
    let snippets = "k: |\n  echo 10.1.1.1 a {{key_id}} and a plan\n  echo show interfaces {{psk}} showing\n  echo banana {{token}} bananas\n";
    let step = answering("k", &[("key_id", "a"), ("psk", "show"), ("token", "an")]);
    let (report, runs, workspace, run_id) = run_kept(&temp, snippets, &step).await;
    let shown = &report.hosts[0].output;
    assert_eq!(report.hosts[0].state, HostState::Done, "{shown}");
    // What the device printed is the device's: every word is there.
    for printed in [
        "10.1.1.1 a a and a plan",
        "show interfaces show showing",
        "banana an bananas",
    ] {
        assert!(shown.lines().any(|l| l == printed), "{printed}: {shown}");
    }
    // Only the echo of what was typed hides the answers.
    for echoed in [
        "echo 10.1.1.1 a ******** and a plan",
        "echo show interfaces ******** showing",
        "echo banana ******** bananas",
    ] {
        assert!(shown.contains(echoed), "{echoed}: {shown}");
    }
    assert_eq!(shown.matches("********").count(), 3, "{shown}");
    // Kept as it was shown, and the run asks again.
    let kept = runs
        .output(id(&workspace), &output(&run_id, "Site/r1.yaml"))
        .unwrap();
    assert_eq!(&kept, shown);
}

#[tokio::test]
async fn a_short_answer_in_a_failure_reason_is_hidden_where_it_was_typed_only() {
    let temp = TempDir::new().unwrap();
    // "a" is in "hang", in "after" and in "a" itself.
    let step = answering("hang", &[("key_id", "a")]);
    let (report, runs, workspace, run_id) = run_kept(&temp, "hang: hang {{key_id}}\n", &step).await;
    let HostState::Failed { reason } = &report.hosts[0].state else {
        panic!("{:?}", report.hosts[0].state);
    };
    assert_eq!(
        reason,
        "no prompt after \"hang ********\": the device showed nothing more for 1 s"
    );
    let kept = runs.run(id(&workspace), &run_id).unwrap();
    assert_eq!(kept.hosts[0].state, report.hosts[0].state);
    let shown = &report.hosts[0].output;
    assert!(shown.contains("hang ********"), "{shown}");
}

/// An old description whose step answers `answer` to `key_id` and whose
/// first host failed with `reason`; returns its folder.
fn old_failure(
    runs: &RunStore,
    workspace: &Workspace,
    planned: &JobPlan,
    answer: &str,
    reason: &str,
) -> std::path::PathBuf {
    let mut recorder = runs.begin(id(workspace), &folder("Site"), planned).unwrap();
    record_finished(&mut recorder, planned, &["", ""]);
    let kept = runs.root().join(id(workspace)).join(recorder.id());
    let text = fs::read_to_string(kept.join(RUN_FILE)).unwrap();
    let start = text.find("step:").unwrap();
    let end = text[start..].find("\nstarted:").unwrap() + start + 1;
    let old = format!(
        "{}step:\n  kind: snippet\n  name: show\n  answers:\n    key_id: '{answer}'\n{}",
        &text[..start],
        &text[end..]
    )
    .replace(
        "state:\n    kind: done\n  file: output/Site/r1.txt",
        &format!("state:\n    kind: failed\n    reason: '{reason}'\n  file: output/Site/r1.txt"),
    );
    fs::write(kept.join(RUN_FILE), old).unwrap();
    kept
}

#[test]
fn the_clean_up_never_rewrites_text_it_cannot_tell_from_the_answer() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let tiny_reason = "no prompt after \"key 1\": the device showed nothing more for 10 s";
    let tiny = old_failure(&runs, &workspace, &planned, "1", tiny_reason);
    let inside_reason =
        "no prompt after \"echo banana ban\": the device showed nothing more for 1 s";
    let inside = old_failure(&runs, &workspace, &planned, "ban", inside_reason);
    let word_reason =
        "no prompt after \"show interfaces showing show\": the device showed nothing more for 1 s";
    let word = old_failure(&runs, &workspace, &planned, "show", word_reason);
    let sure_reason = "no prompt after \"key s3cr3t\": the device showed nothing more for 1 s";
    let sure = old_failure(&runs, &workspace, &planned, "s3cr3t", sure_reason);

    let cleaned = runs.clean_secret_answers();
    assert_eq!((cleaned.runs, cleaned.answers), (4, 4), "{cleaned:?}");
    let reason_of = |folder: &std::path::PathBuf| {
        let text = fs::read_to_string(folder.join(RUN_FILE)).unwrap();
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with("reason:"))
            .unwrap()
            .trim();
        let value = line.strip_prefix("reason: ").unwrap();
        format!("reason: {}", value.trim_matches(char::from(39)))
    };
    // Too short to tell from ordinary text ("1" is in "10"): as it was.
    assert_eq!(reason_of(&tiny), format!("reason: {tiny_reason}"));
    assert_eq!(reason_of(&inside), format!("reason: {inside_reason}"));
    // A whole word is hidden where it was typed, not in a longer word.
    assert_eq!(
        reason_of(&word),
        "reason: no prompt after \"******** interfaces showing ********\": the device showed nothing more for 1 s"
    );
    assert_eq!(
        reason_of(&sure),
        "reason: no prompt after \"key ********\": the device showed nothing more for 1 s"
    );
    // And it says what it left.
    assert_eq!(cleaned.left.len(), 3, "{:?}", cleaned.left);
    assert!(cleaned
        .left
        .iter()
        .all(|what| what.contains("the failure reason of Site/r1.yaml")));
    // The answers themselves are gone from all four.
    for folder in [&tiny, &inside, &word, &sure] {
        assert!(!fs::read_to_string(folder.join(RUN_FILE))
            .unwrap()
            .contains("key_id"));
    }
}

// Where an answer to a secret-looking variable can reach kept text, and
// the test of each (#94):
//
// - the device's echo of the line, in the kept output file, the `Output`
//   events and the report: `the_echo_is_hidden_whatever_its_blanks_*`,
//   `an_echo_wrapped_*`, `an_echo_that_arrives_in_two_reads_*`, and
//   `a_device_that_does_not_echo_*` (nothing is removed);
// - what a command prints: the device's, kept as printed
//   (`short_or_common_answers_*`);
// - failure reasons, in the `State` events, the report and `run.yaml`:
//   `a_failure_reason_that_quotes_*`, `a_short_answer_in_a_failure_*`,
//   `a_session_that_ends_*` (the privilege-password question quotes the
//   same shown line; no test device asks it of a snippet line);
// - the step in `run.yaml`: `a_kept_run_holds_no_secret_answer_*`;
// - the cancellation of a run: `a_cancelled_run_keeps_no_secret_answer`;
// - runs kept before: the clean-up tests, reading and exporting one;
// - the job log: there is none; a job's text is its events, its report and
//   the run's files, all covered above.

/// Everything a run of `snippet` (one line holding the answer
/// `s3cr3tcomm` to `snmp_community`) on a device echoing in `style`
/// left: the report's output, and nothing anywhere holds the answer.
async fn the_echo_of(snippet: &str, style: EchoStyle) -> String {
    let temp = TempDir::new().unwrap();
    let step = answering("s", &[("snmp_community", "s3cr3tcomm")]);
    let (report, events, runs, workspace, run_id) =
        run_kept_echoing(&temp, style, &format!("s: {snippet}\n"), &step).await;
    let shown = report.hosts[0].output.clone();
    assert_eq!(report.hosts[0].state, HostState::Done, "{shown}");
    for text in &events {
        assert!(!text.contains("s3cr3tcomm"), "{style:?}: {text}");
    }
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    for file in files(&folder_of_run).iter().filter(|f| !f.ends_with('/')) {
        let text = fs::read_to_string(folder_of_run.join(file)).unwrap();
        assert!(!text.contains("s3cr3tcomm"), "{style:?} {file}: {text}");
    }
    let kept = runs
        .output(id(&workspace), &output(&run_id, "Site/r1.yaml"))
        .unwrap();
    assert_eq!(kept, shown);
    shown
}

#[tokio::test]
async fn the_echo_is_hidden_whatever_its_blanks_are() {
    // Trailing spaces and a tab, the echo showing them or not.
    for style in [EchoStyle::Normal, EchoStyle::TrimBlanks] {
        let shown = the_echo_of("\"configure set {{snmp_community}}   \\t\"", style).await;
        assert_eq!(
            shown.lines().filter(|l| l.contains("********")).count(),
            1,
            "{style:?}: {shown}"
        );
        assert!(
            shown
                .lines()
                .any(|l| l.starts_with("r1# configure set ********")),
            "{style:?}: {shown}"
        );
    }
    // Leading blanks.
    let shown = the_echo_of("\"   configure set {{snmp_community}}\"", EchoStyle::Normal).await;
    assert!(
        shown
            .lines()
            .any(|l| l.trim_end().ends_with("configure set ********")),
        "{shown}"
    );
    // Several blanks inside the line stay the device's own.
    let shown = the_echo_of(
        "\"configure   set\\t{{snmp_community}}\"",
        EchoStyle::Normal,
    )
    .await;
    assert_eq!(shown.matches("********").count(), 1, "{shown}");
    assert!(!shown.contains("s3cr3t"), "{shown}");
}

#[tokio::test]
async fn an_echo_wrapped_at_the_terminal_width_is_hidden_whole() {
    // The secret falls across a line break at 20 and at 25 bytes.
    for width in [20, 25, 7] {
        let shown = the_echo_of(
            "\"configure set community {{snmp_community}} ro\"",
            EchoStyle::WrapAt(width),
        )
        .await;
        assert!(
            shown.contains("configure set community ********"),
            "{width}: {shown}"
        );
        assert!(!shown.contains("s3cr3"), "{width}: {shown}");
    }
}

#[tokio::test]
async fn an_echo_wrapped_over_more_lines_than_it_holds_is_hidden_too() {
    // Two bytes to a line: the echo takes 20 lines, more than are held.
    let shown = the_echo_of(
        "\"configure set community {{snmp_community}} ro\"",
        EchoStyle::WrapAt(2),
    )
    .await;
    let joined: String = shown.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!joined.contains("s3cr3tcomm"), "{shown}");
    assert!(shown.contains("********"), "{shown}");
    // Whole, not cut after the lines it holds.
    assert!(
        !shown.lines().any(|l| l == "s3" || l == "cr" || l == "3t"),
        "{shown}"
    );
}

#[tokio::test]
async fn an_echo_that_arrives_in_two_reads_is_hidden_whole() {
    // "r1# " then the line: the pause comes in the middle of the secret.
    let shown = the_echo_of(
        "\"configure set {{snmp_community}}\"",
        EchoStyle::PauseAfter(17, std::time::Duration::from_millis(400)),
    )
    .await;
    assert!(shown.contains("r1# configure set ********"), "{shown}");
}

#[tokio::test]
async fn a_device_that_does_not_echo_loses_nothing_from_its_output() {
    let temp = TempDir::new().unwrap();
    // The device prints text that holds the answer and the line before it.
    let step = answering("s", &[("snmp_community", "s3cr3tcomm")]);
    let snippets = "s: |\n  configure set {{snmp_community}}\n  echo r1# configure set s3cr3tcomm\n  echo show s3cr3tcomm\n";
    let (report, _, _, _, _) = run_kept_echoing(&temp, EchoStyle::Off, snippets, &step).await;
    let shown = &report.hosts[0].output;
    assert_eq!(report.hosts[0].state, HostState::Done, "{shown}");
    // Nothing was echoed, so nothing is rewritten: those two lines are the
    // device's output.
    assert!(!shown.contains("********"), "{shown}");
    assert!(
        shown.lines().any(|l| l == "r1# configure set s3cr3tcomm"),
        "{shown}"
    );
    assert!(shown.lines().any(|l| l == "show s3cr3tcomm"), "{shown}");
}

#[tokio::test]
async fn a_session_that_ends_before_the_last_line_quotes_the_line_hidden() {
    let temp = TempDir::new().unwrap();
    let step = answering("s", &[("snmp_community", "s3cr3tcomm")]);
    // A line that ends the session with more lines after it.
    let (report, events, runs, workspace, run_id) = run_kept_echoing(
        &temp,
        EchoStyle::Normal,
        "s: |\n  exit {{snmp_community}}\n  echo done\n",
        &step,
    )
    .await;
    let HostState::Failed { reason } = &report.hosts[0].state else {
        panic!("{:?} {}", report.hosts[0].state, report.hosts[0].output);
    };
    assert!(reason.contains("\"exit ********\""), "{reason}");
    for text in &events {
        assert!(!text.contains("s3cr3tcomm"), "{text}");
    }
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    for file in files(&folder_of_run).iter().filter(|f| !f.ends_with('/')) {
        let text = fs::read_to_string(folder_of_run.join(file)).unwrap();
        assert!(!text.contains("s3cr3tcomm"), "{file}: {text}");
    }
}

#[tokio::test]
async fn a_cancelled_run_keeps_no_secret_answer() {
    let r1 = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("_snippets.yaml", "hang: hang {{snmp_community}}\n".into()),
        ],
    );
    let store = store(&workspace);
    let step = answering("hang", &[("snmp_community", "s3cr3tcomm")]);
    let planned = plan(&workspace, &store, &folder("Site"), &step);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs
        .begin(id(&workspace), &folder("Site"), &planned)
        .unwrap();
    let run_id = recorder.id().to_string();
    let mut job = job::start(&support::manager(), planned, JobOptions::default()).unwrap();
    let mut events = Vec::new();
    let mut cancelled = false;
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            events.push(format!("{event:?}"));
            // The line is typed and the device has gone quiet.
            if !cancelled
                && matches!(&event, JobEvent::Output { text, .. } if text.contains("hang"))
            {
                cancelled = true;
                job.cancel();
            }
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");
    assert!(cancelled);
    assert_eq!(report.hosts[0].state, HostState::Cancelled);
    for text in &events {
        assert!(!text.contains("s3cr3tcomm"), "{text}");
    }
    let folder_of_run = runs.root().join(id(&workspace)).join(&run_id);
    for file in files(&folder_of_run).iter().filter(|f| !f.ends_with('/')) {
        let text = fs::read_to_string(folder_of_run.join(file)).unwrap();
        assert!(!text.contains("s3cr3tcomm"), "{file}: {text}");
    }
}

// --- Who ran it (#153) ---

/// `Site` with two snippets, planned for each.
fn two_snippets(temp: &TempDir) -> (Workspace, JobPlan, JobPlan) {
    let workspace = workspace(
        temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(1)),
            ("Site/Core/r2.yaml", host(2)),
            (
                "_snippets.yaml",
                "show: show version\nclock: show clock\n".into(),
            ),
        ],
    );
    let store = store(&workspace);
    let show = plan(&workspace, &store, &folder("Site"), &snippet("show"));
    let clock = plan(&workspace, &store, &folder("Site"), &snippet("clock"));
    (workspace, show, clock)
}

#[test]
fn a_run_says_who_ran_it_when_each_host_ran_and_a_digest_of_what_it_was_sent() {
    let temp = TempDir::new().unwrap();
    let (workspace, show, clock) = two_snippets(&temp);
    let runs = RunStore::new(temp.path().join("jobs")).with_app_version("9.8.7");

    let mut recorder = runs.begin(id(&workspace), &folder("Site"), &show).unwrap();
    let begun = recorder.run().clone();
    let operator = begun.operator.clone().expect("a new run has its operator");
    assert_eq!(operator.app_version, "9.8.7");
    assert!(!operator.user.trim().is_empty(), "{operator:?}");
    assert!(!operator.computer.trim().is_empty(), "{operator:?}");
    // No host has started: no times yet. Both are to be sent the same lines.
    assert!(begun
        .hosts
        .iter()
        .all(|host| host.started.is_none() && host.ended.is_none()));
    let digests: Vec<String> = begun
        .hosts
        .iter()
        .map(|host| {
            host.sent_digest
                .clone()
                .expect("a snippet run has a digest")
        })
        .collect();
    assert_eq!(digests[0], digests[1]);
    assert_eq!(digests[0].len(), 64, "{}", digests[0]);

    record_finished(&mut recorder, &show, &["one\n", "two\n"]);
    let run = runs.run(id(&workspace), recorder.id()).unwrap();
    assert_eq!(run.operator, Some(operator));
    for host in &run.hosts {
        let (started, ended) = (host.started.as_ref().unwrap(), host.ended.as_ref().unwrap());
        assert!(started <= ended, "{started} {ended}");
        assert!(started.as_str() >= run.started.as_str(), "{started}");
        assert!(ended.as_str() <= run.ended.as_deref().unwrap(), "{ended}");
        assert_eq!(host.sent_digest.as_ref(), Some(&digests[0]));
    }

    // Another snippet sends other lines: another digest.
    let other = runs.begin(id(&workspace), &folder("Site"), &clock).unwrap();
    assert_ne!(other.run().hosts[0].sent_digest, Some(digests[0].clone()));
}

#[test]
fn a_run_kept_before_operators_were_recorded_still_loads() {
    let temp = TempDir::new().unwrap();
    let (workspace, show, _clock) = two_snippets(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs.begin(id(&workspace), &folder("Site"), &show).unwrap();
    record_finished(&mut recorder, &show, &["one\n", "two\n"]);
    let run_id = recorder.id().to_string();
    let file = runs
        .root()
        .join(id(&workspace))
        .join(&run_id)
        .join(RUN_FILE);

    // As an older version wrote it: none of the new fields.
    let mut document: serde_norway::Value =
        serde_norway::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let map = document.as_mapping_mut().unwrap();
    assert!(map.remove("operator").is_some());
    for host in map.get_mut("hosts").unwrap().as_sequence_mut().unwrap() {
        let host = host.as_mapping_mut().unwrap();
        for key in ["started", "ended", "sent_digest"] {
            assert!(host.remove(key).is_some(), "{key}");
        }
    }
    fs::write(&file, serde_norway::to_string(&document).unwrap()).unwrap();

    let run = RunStore::new(runs.root())
        .run(id(&workspace), &run_id)
        .unwrap();
    assert!(run.ended());
    assert_eq!(run.operator, None);
    assert!(run
        .hosts
        .iter()
        .all(|host| host.started.is_none() && host.ended.is_none() && host.sent_digest.is_none()));
    let list = RunStore::new(runs.root()).list(id(&workspace)).unwrap();
    assert!(list.damaged.is_empty());
    assert_eq!(list.runs.len(), 1);
}

#[test]
fn the_days_list_holds_the_runs_started_that_day_with_their_operator() {
    let temp = TempDir::new().unwrap();
    let (workspace, show, _clock) = two_snippets(&temp);
    let runs = RunStore::new(temp.path().join("jobs"));
    let mut recorder = runs.begin(id(&workspace), &folder("Site"), &show).unwrap();
    record_finished(&mut recorder, &show, &["one\n", "two\n"]);
    // Another workspace's run is in the list too: it is the user's day.
    runs.begin("another-workspace", &folder("Site"), &show)
        .unwrap();

    let activity = enodix_core::activity::ActivityLog::new(runs.clone());
    let day = enodix_core::activity::ActivityLog::today();
    let entries = activity.day(&day).unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    let ended = entries
        .iter()
        .find(|entry| entry.workspace.as_deref() == Some(id(&workspace)))
        .unwrap();
    assert_eq!(ended.what, "snippet show on folder Site");
    assert_eq!(ended.outcome.as_deref(), Some("2 done"));
    assert_eq!(ended.operator, recorder.run().operator);
    assert_eq!(ended.workspace.as_deref(), Some(id(&workspace)));
    assert_eq!(ended.hosts.len(), 2);
    let unfinished = entries
        .iter()
        .find(|entry| entry.workspace.as_deref() == Some("another-workspace"))
        .unwrap();
    assert_eq!(unfinished.outcome.as_deref(), Some("not finished"));
    // Not the day before.
    assert!(activity.day("2001-02-03").unwrap().is_empty());
}

/// A run recorded by another process (the headless binary, #159) counts as
/// running in this one: listed among the running runs, never deleted or
/// exported half written. Played with a second store on the same folder,
/// which shares nothing in memory with the first. Once its recorder is
/// gone (the run ended, or the process was killed) it is an ordinary run.
#[test]
fn a_run_another_process_records_counts_as_running() {
    let temp = TempDir::new().unwrap();
    let (workspace, _store, planned) = site(&temp);
    let ws = id(&workspace);
    let recording = RunStore::new(temp.path().join("jobs"));
    let recorder = recording.begin(ws, &folder("Site"), &planned).unwrap();
    let run = recorder.id().to_string();

    let elsewhere = RunStore::new(temp.path().join("jobs"));
    assert_eq!(elsewhere.running(ws), std::slice::from_ref(&run));
    assert!(matches!(
        elsewhere.delete(ws, &run),
        Err(ResultsError::Running(_))
    ));
    let to = temp.path().join("exported");
    fs::create_dir_all(&to).unwrap();
    assert!(matches!(
        elsewhere.export(ws, &run, &to),
        Err(ResultsError::Running(_))
    ));

    drop(recorder);
    assert!(elsewhere.running(ws).is_empty());
    elsewhere.delete(ws, &run).unwrap();
}

/// An unattended run stopped where it was started (Ctrl+C in the headless
/// binary, #159) cancels its hosts, and its kept run says so.
#[tokio::test]
async fn an_unattended_run_stopped_is_kept_as_interrupted() {
    let r1 = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(r1.port())),
            ("_snippets.yaml", "wait: hang\n".into()),
        ],
    );
    let store = store(&workspace);
    let runs = RunStore::new(temp.path().join("jobs"));
    let planned = plan(&workspace, &store, &folder("Site"), &snippet("wait"));
    let outcome = tokio::time::timeout(
        WAIT * 3,
        job::run_unattended(
            &support::manager(),
            &runs,
            id(&workspace),
            &folder("Site"),
            planned,
            JobOptions::default(),
            tokio::time::sleep(std::time::Duration::from_secs(2)),
        ),
    )
    .await
    .expect("the run ended")
    .unwrap();
    assert_eq!(outcome.report.hosts[0].state, HostState::Cancelled);
    let kept = runs.run(id(&workspace), &outcome.run).unwrap();
    assert!(kept.ended());
    assert_eq!(kept.cancel_reason.as_deref(), Some(job::INTERRUPTED));
    assert!(runs.running(id(&workspace)).is_empty());
    assert!(!runs
        .root()
        .join(id(&workspace))
        .join(&outcome.run)
        .join(job::results::RUNNING_FILE)
        .exists());
}

/// A scheduled run that did not run (#329) is kept like any other: listed,
/// ended when it started, with no hosts, naming its schedule and why, and
/// with no secret-looking answer in its step.
#[test]
fn a_scheduled_run_that_did_not_run_is_kept_saying_why() {
    let temp = TempDir::new().unwrap();
    let runs = RunStore::new(temp.path().join("jobs")).with_schedule("Nightly");
    let target = JobTarget::Folder {
        path: "Site".into(),
    };
    let step = answering("show", &[("vlan", "42"), ("enable_password", "hunter2xyz")]);
    let id = runs
        .keep_not_run("ws-1", &target, &step, None, "the vault is locked")
        .unwrap();

    let listed = runs.list("ws-1").unwrap();
    assert!(listed.damaged.is_empty(), "{:?}", listed.damaged);
    assert_eq!(listed.runs.len(), 1);
    let run = &listed.runs[0];
    assert_eq!(run.id, id);
    assert_eq!(run.schedule.as_deref(), Some("Nightly"));
    assert_eq!(run.not_run.as_deref(), Some("the vault is locked"));
    assert_eq!(run.ended.as_deref(), Some(run.started.as_str()));
    assert!(run.hosts.is_empty() && run.skipped.is_empty());
    assert_eq!(run.target, target);
    assert!(runs.running("ws-1").is_empty());
    let text = fs::read_to_string(temp.path().join("jobs/ws-1").join(&id).join(RUN_FILE)).unwrap();
    assert!(!text.contains("hunter2xyz"), "{text}");
    assert!(text.contains("42"), "{text}");

    // A run begun through the same store names the schedule too; one
    // begun elsewhere names none, and has no reason not to have run.
    let other = RunStore::new(temp.path().join("jobs"));
    let id = other
        .keep_not_run("ws-1", &target, &step, None, "plan changed")
        .unwrap();
    let run = other.run("ws-1", &id).unwrap();
    assert_eq!(run.schedule, None);
}

/// A run says which saved job it was started from (#602), also once it is run
/// again, as long as that job still does the same; its name is as the
/// workspace writes it now.
#[test]
fn a_run_names_the_saved_job_it_was_started_from() {
    let temp = TempDir::new().unwrap();
    let jobs = "Versions:\n  snippet: show\n  folder: Site\n";
    let files = |jobs: &str| {
        [
            ("Site/_folder.yaml", "credential_profile: lab\n".to_string()),
            ("Site/r1.yaml", host(22)),
            (
                "_snippets.yaml",
                "show: show version\nother: show clock\n".into(),
            ),
            ("_jobs.yaml", jobs.into()),
        ]
    };
    let before = workspace(&temp, &files(jobs));
    let store = store(&before);
    let runs = RunStore::new(temp.path().join("jobs"));
    let ws = id(&before).to_string();
    let saved_job_of = |target: &JobTarget, plan: &JobPlan| {
        let mut recorder = runs.begin(&ws, target, plan).unwrap();
        record_finished(&mut recorder, plan, &["version 1\n"]);
        runs.run(&ws, recorder.id()).unwrap()
    };

    let profiles = Profiles::new(&store, &before);
    let (target, planned) = job::plan_saved(&before, &profiles, "versions").unwrap();
    let run = saved_job_of(&target, &planned);
    assert_eq!(run.saved_job.as_deref(), Some("Versions"));
    let again = job::plan_again(&before, &profiles, &run).unwrap();
    assert_eq!(again.saved_job.as_deref(), Some("Versions"));

    // The same step started from no saved job names none, and its
    // description is as it was before there was a name.
    let by_hand = plan(&before, &store, &target, &snippet("show"));
    let by_hand = saved_job_of(&target, &by_hand);
    assert_eq!(by_hand.saved_job, None);
    let description = runs.root().join(&ws).join(&by_hand.id).join(RUN_FILE);
    let text = fs::read_to_string(description).unwrap();
    assert!(!text.contains("saved_job"), "{text}");

    // Now the job does something else, or is gone.
    for changed in ["Versions:\n  snippet: other\n  folder: Site\n", "{}\n"] {
        fs::write(before.root().join("_jobs.yaml"), changed).unwrap();
        let after = Workspace::open(before.root()).unwrap();
        let profiles = Profiles::new(&store, &after);
        let again = job::plan_again(&after, &profiles, &run).unwrap();
        assert_eq!(again.saved_job, None, "{changed}");
    }
}

/// What another process keeps changes the mark (#602): a run that comes, goes
/// on, ends or goes. What the store's own process keeps does not while it
/// runs, and listing the runs never does.
#[test]
fn the_mark_of_the_runs_changes_with_what_another_process_keeps() {
    let temp = TempDir::new().unwrap();
    let (workspace, _, planned) = site(&temp);
    let ws = id(&workspace);
    let app = RunStore::new(temp.path().join("jobs"));
    // Another store counts as another process: it shares no list of runs.
    let other = RunStore::new(temp.path().join("jobs"));
    let mut last = app.mark(ws).unwrap();
    let mut changed = |what: &str, expected: bool| {
        let now = app.mark(ws).unwrap();
        assert_eq!(now != last, expected, "{what}");
        last = now;
        app.list(ws).unwrap();
        assert_eq!(app.mark(ws).unwrap(), last, "listed after: {what}");
    };
    changed("nothing kept yet", false);

    let mut recorder = other.begin(ws, &folder("Site"), &planned).unwrap();
    changed("a run began", true);
    changed("nothing happened", false);
    recorder
        .record(&JobEvent::State {
            host: planned.hosts[0].id.clone(),
            state: HostState::Connecting,
        })
        .unwrap();
    recorder.flush().unwrap();
    changed("a host went on", true);
    record_finished(&mut recorder, &planned, &["one\n", "two\n"]);
    let run = recorder.id().to_string();
    drop(recorder);
    changed("it ended", true);
    changed("nothing happened since", false);
    // Looked at between the making of a run's folder and its description.
    let description = other.root().join(ws).join(&run).join(RUN_FILE);
    let aside = temp.path().join("aside.yaml");
    fs::rename(&description, &aside).unwrap();
    app.list(ws).unwrap();
    changed("its description is not there", true);
    fs::rename(&aside, &description).unwrap();
    changed("its description came", true);
    other.delete(ws, &run).unwrap();
    changed("it was deleted", true);

    let mut own = app.begin(ws, &folder("Site"), &planned).unwrap();
    changed("a run of its own began", true);
    record_finished(&mut own, &planned, &["one\n", "two\n"]);
    changed("its own went on and ended", false);
}

/// A run begins though another process looks at that very moment whether it is
/// going (#602), which takes the lock for an instant.
#[test]
fn looking_at_the_runs_never_keeps_one_from_beginning() {
    let temp = TempDir::new().unwrap();
    let (workspace, _, planned) = site(&temp);
    let ws = id(&workspace);
    let root = temp.path().join("jobs");
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let looking = RunStore::new(&root);
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    looking.running(ws);
                }
            });
        }
        let runs = RunStore::new(&root);
        let begun: Vec<_> = (0..300)
            .map(|_| {
                let begun = runs
                    .begin(ws, &folder("Site"), &planned)
                    .map(|recorder| recorder.id().to_string());
                // The fewer there are, the more often each is looked at.
                // (One looked at right now may stay, on Windows.)
                begun.map(|run| drop(runs.delete(ws, &run)))
            })
            .collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        for one in begun {
            one.unwrap();
        }
    });
}
