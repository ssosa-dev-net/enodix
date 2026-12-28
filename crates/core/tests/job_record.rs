//! What is sent to devices outside a session's log is in the record of the
//! logs (#495): a job's start, each host's result, its end, a snippet's
//! steps, pastes, scripts, approvals, runs that were deleted. The check names
//! a run that was changed or is missing, and a syslog server gets each line.
//!
//! Jobs of devices are run on the test SSH server; the others are recorded as
//! the shell and the headless binary do, from a plan that connects nowhere.

#[path = "support/log_world.rs"]
mod log_world;
#[path = "support/old_runs.rs"]
mod old_runs;
mod support;
#[path = "support/syslog.rs"]
mod syslog;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use enodix_core::activity::ActivityLog;
use enodix_core::approvals::{ApprovalKind, Approvals, KeptApprovals, ProxyCommandKey};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::results::{ResultsError, RunRecorder, RunStore, OUTPUT_FOLDER, RUN_FILE};
use enodix_core::job::{
    self, HostResult, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
};
use enodix_core::logging::{
    check_logs, check_logs_and_kept, wait_until_recorded, ActionRecord, KeptHere, LogCheck,
    LogCopies, LogFindingKind, LogFolder, WhyDeleted,
};
use enodix_core::session::{AgentApprovals, AgentForwardingKey};
use enodix_core::workspace::{HostId, Workspace};
use log_world::{forge, records, sha256};
use old_runs::make_old;
use serde_json::{json, Value};
use support::{unlistened_port, TestSshServer, PASSWORD, USERNAME, WAIT};
use syslog::{kinds, SyslogServer};
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(60);

/// The check of the log folder `folder` with the job runs `runs`.
fn check_logs_and_runs(
    folder: &Path,
    kept: Option<&str>,
    copy: bool,
    runs: &RunStore,
) -> std::io::Result<LogCheck> {
    let here = KeptHere {
        runs: Some(runs),
        ..KeptHere::default()
    };
    check_logs_and_kept(folder, kept, copy, here)
}

/// A computer's data: its job runs, its approvals and its logs, all in the
/// record of the log folder.
struct Place {
    temp: TempDir,
    logs: PathBuf,
    copies: LogCopies,
    record: ActionRecord,
    runs: RunStore,
    workspace: Workspace,
    logins: MemoryStore,
}

/// A place whose workspace has `files` (path, text) and an approved login.
fn place(files: &[(&str, String)]) -> Place {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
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
    let logins = MemoryStore::new();
    logins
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
    let logs = temp.path().join("logs");
    let copies = LogCopies::default();
    let record = ActionRecord::default();
    record.start(
        LogFolder::new(&logs)
            .with_app("terminal", "1.2.3")
            .with_copies(copies.clone()),
        "1.2.3",
        Approvals::in_data_folder(temp.path()),
    );
    Place {
        runs: RunStore::new(temp.path().join("jobs"))
            .with_app_version("1.2.3")
            .with_record(record.clone()),
        logs,
        copies,
        record,
        workspace,
        logins,
        temp,
    }
}

/// A host that is never connected to, unless `port` is a device's.
fn host(port: u16) -> String {
    format!("address: 127.0.0.1\nport: {port}\nplatform: frr\ncredential_profile: lab\n")
}

/// A place with the hosts r1 and r2, that are never connected to.
fn site() -> Place {
    place(&[
        ("Site/r1.yaml", host(1)),
        ("Site/r2.yaml", host(2)),
        ("_snippets.yaml", "show: show version\n".into()),
    ])
}

fn show() -> JobStep {
    JobStep::Snippet {
        name: "show".into(),
        answers: Default::default(),
        carry_on: false,
    }
}

fn target() -> JobTarget {
    JobTarget::Folder {
        path: "Site".into(),
    }
}

impl Place {
    fn plan(&self) -> JobPlan {
        let profiles = Profiles::new(&self.logins, &self.workspace);
        job::plan(&self.workspace, &profiles, &target(), &show()).unwrap()
    }

    fn id(&self) -> &str {
        self.workspace.id().unwrap()
    }

    fn begin(&self, plan: &JobPlan) -> RunRecorder {
        self.runs.begin(self.id(), &target(), plan).unwrap()
    }

    /// Keeps a run in which every host says `text` and is done; its id.
    fn run(&self, text: &str) -> String {
        let plan = self.plan();
        let mut recorder = self.begin(&plan);
        for host in &plan.hosts {
            said(&mut recorder, &host.id, text);
            is(&mut recorder, &host.id, HostState::Done);
        }
        finish(&mut recorder, &plan, text);
        self.settle();
        recorder.id().to_owned()
    }

    /// Logs go to another folder from now on, which has a record too.
    fn log_elsewhere(&self) -> PathBuf {
        let other = self.temp.path().join("other logs");
        self.record.set_preference(&other.to_string_lossy());
        let activity = ActivityLog::new(self.runs.clone()).with_record(self.record.clone());
        activity.steps_started("Upgrade", 7, "r1").unwrap();
        assert!(wait_until_recorded(&other, LONG));
        other
    }

    /// The folder of the run `run`.
    fn folder(&self, run: &str) -> PathBuf {
        self.runs.root().join(self.id()).join(run)
    }

    /// What a finding calls `file` of the run `run`.
    fn named(&self, run: &str, file: &str) -> String {
        format!("jobs/{}/{run}/{file}", self.id())
    }

    fn settle(&self) {
        assert!(wait_until_recorded(&self.logs, LONG));
    }

    fn check(&self) -> LogCheck {
        self.check_since(None)
    }

    fn check_since(&self, kept: Option<&str>) -> LogCheck {
        self.settle();
        check_logs_and_runs(&self.logs, kept, false, &self.runs).unwrap()
    }

    /// The lines of the record of `kind`.
    fn lines(&self, kind: &str) -> Vec<Value> {
        self.settle();
        lines_of(&self.logs, kind)
    }
}

fn text_of(logs: &Path) -> String {
    records(logs)
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect()
}

fn lines_of(logs: &Path, kind: &str) -> Vec<Value> {
    let text = text_of(logs);
    let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
    lines.filter(|line: &Value| line["kind"] == kind).collect()
}

fn is(recorder: &mut RunRecorder, host: &HostId, state: HostState) {
    let host = host.clone();
    recorder.record(&JobEvent::State { host, state }).unwrap();
}

fn said(recorder: &mut RunRecorder, host: &HostId, text: &str) {
    is(recorder, host, HostState::Running);
    let (host, text) = (host.clone(), text.to_owned());
    recorder.record(&JobEvent::Output { host, text }).unwrap();
}

/// The run ends with every host of `plan` done, having said `text`.
fn finish(recorder: &mut RunRecorder, plan: &JobPlan, text: &str) {
    end(recorder, plan, text).unwrap();
}

/// The same, on a disk that may not take it.
fn end(recorder: &mut RunRecorder, plan: &JobPlan, text: &str) -> Result<(), ResultsError> {
    let hosts = plan.hosts.iter().map(|host| HostResult {
        id: host.id.clone(),
        name: host.name.clone(),
        state: HostState::Done,
        output: text.to_owned(),
        backup: None,
        exit_status: None,
        facts: None,
        bytes: None,
        fetched: None,
        login_warnings: Vec::new(),
    });
    let report = JobReport {
        hosts: hosts.collect(),
        file: None,
        logins: Vec::new(),
    };
    recorder.record(&JobEvent::Finished(report))
}

/// What the check found, as (what is wrong, with what).
fn found(check: &LogCheck) -> Vec<(LogFindingKind, String)> {
    let findings = check.findings.iter();
    findings.map(|one| (one.kind, one.file.clone())).collect()
}

/// The issue's own words: the server receives a line for the job's start, for
/// each host's result and for its end.
#[tokio::test(flavor = "multi_thread")]
async fn a_syslog_server_gets_a_jobs_start_each_hosts_result_and_its_end() {
    let device = TestSshServer::start_device("r1").await;
    let place = place(&[
        ("Site/r1.yaml", host(device.port())),
        ("Site/r2.yaml", host(unlistened_port())),
        (
            "_snippets.yaml",
            "show: echo hello from the device\n".into(),
        ),
    ]);
    let server = SyslogServer::start();
    let address = server.address().parse().unwrap();
    place.copies.set(None, Some(address));

    let plan = place.plan();
    let digest = plan.review_digest();
    let mut recorder = place.begin(&plan);
    let mut job = job::start(&support::manager(), plan, JobOptions::default()).unwrap();
    let running = async {
        while let Some(event) = job.next().await {
            recorder.record(&event).unwrap();
        }
    };
    tokio::time::timeout(WAIT * 3, running).await.unwrap();

    // Neither what the device said nor the login is in any of them.
    let messages = server.until_a_job_ended(&["hello from", PASSWORD]);
    assert_eq!(
        kinds(&messages),
        ["begin", "jobStarted", "jobHost", "jobHost", "jobEnded"]
    );
    let start = &messages[1];
    let run = format!("{}/{}", place.id(), recorder.id());
    for message in &messages[1..] {
        assert_eq!(message["run"], json!(run));
        assert_eq!(message["id"], start["id"]);
    }
    assert_eq!(start["what"], "snippet show on folder Site");
    assert_eq!(start["digest"], json!(digest));
    assert_eq!(start["count"], 2);
    assert_eq!(start["hosts"][0]["id"], "Site/r1.yaml");
    assert_eq!(start["by"]["appVersion"], "1.2.3");
    assert!(!start["by"]["computer"].as_str().unwrap().is_empty());
    let ended = |host: &str| {
        let mut hosts = messages[2..4].iter();
        hosts.find(|message| message["host"] == host).unwrap()
    };
    assert_eq!(ended("Site/r1.yaml")["result"], "done");
    assert_eq!(ended("Site/r2.yaml")["result"], "failed");
    let output = fs::read(
        place
            .folder(recorder.id())
            .join(OUTPUT_FOLDER)
            .join("Site/r1.txt"),
    );
    assert_eq!(
        ended("Site/r1.yaml")["output"]["sha256"],
        json!(sha256(&output.unwrap()))
    );
    let end = &messages[4];
    assert_eq!((&end["done"], &end["failed"]), (&json!(1), &json!(1)));

    // And all of that is what the check finds.
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.unchanged, 1);
}

/// The issue's own words: the check names a job record that was changed or is
/// missing.
#[test]
fn the_check_names_a_run_that_was_changed_or_is_missing() {
    let place = site();
    let runs: Vec<String> = (0..5).map(|_| place.run("version 1\n")).collect();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.unchanged, 5);
    assert_eq!(check.runs.folder.as_deref(), Some(place.runs.root()));

    let output = format!("{OUTPUT_FOLDER}/Site/r1.txt");
    fs::write(place.folder(&runs[0]).join(&output), "version 2\n").unwrap();
    fs::remove_file(place.folder(&runs[1]).join(&output)).unwrap();
    let description = place.folder(&runs[2]).join(RUN_FILE);
    let text = fs::read_to_string(&description).unwrap();
    let changed = text.replacen("kind: done", "kind: cancelled", 1);
    assert_ne!(changed, text);
    fs::write(description, changed).unwrap();
    fs::remove_dir_all(place.folder(&runs[3])).unwrap();

    let check = place.check();
    assert!(!check.passed);
    assert_eq!(check.runs.unchanged, 1);
    let expected = [
        (LogFindingKind::Missing, place.named(&runs[1], &output)),
        (
            LogFindingKind::Missing,
            format!("jobs/{}/{}", place.id(), runs[3]),
        ),
        (LogFindingKind::Changed, place.named(&runs[0], &output)),
        (LogFindingKind::Changed, place.named(&runs[2], RUN_FILE)),
    ];
    assert_eq!(
        found(&check).into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from(expected)
    );
    let missing = check
        .findings
        .iter()
        .find(|one| one.file.ends_with(&runs[3]));
    let detail = &missing.unwrap().detail;
    assert!(detail.contains("snippet show on folder Site"), "{detail}");

    // The logs alone are still fine, and say how many runs there were.
    let logs = check_logs(&place.logs, None).unwrap();
    assert!(logs.passed, "{logs:?}");
    assert_eq!(logs.runs.elsewhere[0].runs, 5);
}

/// A line that says again what a run holds, however well it fits the chain,
/// explains no change.
#[test]
fn no_line_put_in_later_makes_a_changed_run_pass() {
    let place = site();
    let run = place.run("version 1\n");
    let kept = place.check().last.unwrap().hash;
    let output = format!("{OUTPUT_FOLDER}/Site/r1.txt");
    let text = b"version 2\n";
    fs::write(place.folder(&run).join(&output), text).unwrap();

    let mut again = place.lines("jobHost")[0].clone();
    assert_eq!(again["host"], "Site/r1.yaml");
    again["output"]["sha256"] = json!(sha256(text));
    let object = again.as_object_mut().unwrap();
    object.remove("prev");
    object.remove("at");
    forge(&place.logs, &[again]);
    let check = place.check();
    let kinds: Vec<_> = found(&check).into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(kinds, [LogFindingKind::Record, LogFindingKind::Changed]);

    // Taken away, with a line that the app deleted it: listed, and with a
    // hash kept elsewhere told as something that came after it.
    fs::remove_dir_all(place.folder(&run)).unwrap();
    let name = format!("{}/{run}", place.id());
    let id = place.lines("jobStarted")[0]["id"].clone();
    let by = place.lines("jobStarted")[0]["by"].clone();
    forge(
        &place.logs,
        &[json!({"kind": "runDeleted", "id": id, "run": name, "by": by, "why": "age"})],
    );
    let check = place.check_since(Some(&kept));
    assert_eq!(check.runs.deleted[0].run, name);
    assert_eq!(check.since_kept.unwrap().deleted_runs, [name]);
}

#[test]
fn a_run_the_user_or_its_age_deleted_is_listed_and_no_finding() {
    let place = site();
    let old = place.run("version 1\n");
    make_old(&place.folder(&old), &place.logs);
    let by_hand = place.run("version 1\n");
    let kept = place.check().last.unwrap().hash;
    // The newest run of a job stays, whatever its age.
    let newest = place.run("version 1\n");
    place.runs.delete(place.id(), &by_hand).unwrap();
    assert!(!place.folder(&by_hand).exists());

    let lines = place.lines("runDeleted");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["run"], json!(format!("{}/{by_hand}", place.id())));
    assert_eq!(lines[0]["why"], "user");
    assert_eq!(lines[0]["id"], place.lines("jobStarted")[1]["id"]);

    let done = place.runs.delete_older_than(30, None);
    assert_eq!((done.deleted, done.failed.len()), (1, 0));
    assert_eq!(place.lines("runDeleted")[1]["afterDays"], 30);

    let check = place.check_since(Some(&kept));
    assert!(check.passed, "{check:?}");
    let deleted: Vec<_> = check
        .runs
        .deleted
        .iter()
        .map(|run| (run.run.rsplit('/').next().unwrap(), run.why))
        .collect();
    assert_eq!(
        deleted,
        [
            (old.as_str(), WhyDeleted::Age),
            (by_hand.as_str(), WhyDeleted::User)
        ]
    );
    let what = check.runs.deleted[0].what.as_deref();
    assert_eq!(what, Some("snippet show on folder Site"));
    let since = check.since_kept.unwrap();
    let named = |run: &str| format!("{}/{run}", place.id());
    assert_eq!(since.deleted_runs, [named(&old), named(&by_hand)]);
    assert_eq!(since.started_runs, [named(&newest)]);
}

/// Its age is what its description says. Who changes that, and so has the app
/// delete the run, is found out: by the hash the record has, or, of a run that
/// has no end there, by when it began.
#[test]
fn a_run_made_older_than_it_is_is_named_though_the_app_deleted_it() {
    let place = site();
    let ended = place.run("version 1\n");
    let plan = place.plan();
    let recorder = place.begin(&plan);
    let cut_short = recorder.id().to_owned();
    drop(recorder);
    place.run("version 1\n");
    for run in [&ended, &cut_short] {
        let description = place.folder(run).join(RUN_FILE);
        let text = fs::read_to_string(&description).unwrap();
        fs::write(&description, text.replace(&run[..5], "2004-")).unwrap();
    }
    assert_eq!(place.runs.delete_older_than(30, None).deleted, 2);
    let check = place.check();
    let expected = [&ended, &cut_short]
        .map(|run| (LogFindingKind::Changed, place.named(run, RUN_FILE)))
        .to_vec();
    assert_eq!(found(&check), expected, "{check:?}");
    let changed: Vec<bool> = check.runs.deleted.iter().map(|run| run.changed).collect();
    assert_eq!(changed, [true, false]);
}

/// A run whose description a crash of the computer left empty can only be
/// deleted by hand, and does not say which run of the record it was.
#[test]
fn a_damaged_run_that_is_deleted_is_not_missing() {
    let place = site();
    let run = place.run("version 1\n");
    fs::write(place.folder(&run).join(RUN_FILE), "").unwrap();
    place.runs.delete(place.id(), &run).unwrap();
    assert!(place.lines("runDeleted")[0]["id"].is_null());
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    let what = check.runs.deleted[0].what.as_deref();
    assert_eq!(what, Some("snippet show on folder Site"));
    assert!(check.runs.deleted[0].changed);
}

/// A program that reads a file of a run does not keep the user from deleting
/// it, and the record is told.
#[test]
fn a_run_with_an_open_file_is_deleted_and_recorded() {
    let place = site();
    let run = place.run("version 1\n");
    let reading = fs::File::open(place.folder(&run).join(RUN_FILE)).unwrap();
    place.runs.delete(place.id(), &run).unwrap();
    let listed = place.runs.list(place.id()).unwrap();
    assert_eq!((listed.runs.len(), listed.damaged.len()), (0, 0));
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    drop(reading);
    let left = fs::read_dir(place.runs.root().join(place.id())).unwrap();
    assert_eq!(left.count(), 0);
}

/// Windows keeps a folder that is a program's current one, under its name.
#[cfg(windows)]
#[test]
fn a_run_whose_folder_a_program_is_in_is_deleted_and_recorded() {
    let place = site();
    let run = place.run("version 1\n");
    let mut program = std::process::Command::new("ping")
        .args(["-n", "120", "127.0.0.1"])
        .current_dir(place.folder(&run))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deleted = place.runs.delete(place.id(), &run);
    let listed = place.runs.list(place.id()).unwrap();
    let check = place.check();
    program.kill().unwrap();
    program.wait().unwrap();
    deleted.unwrap();
    assert_eq!((listed.runs.len(), listed.damaged.len()), (0, 0));
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    // The empty folder goes once it can.
    assert_eq!(place.runs.delete_older_than(0, None).failed.len(), 0);
    place.settle();
    assert!(!place.folder(&run).exists());
    assert_eq!(place.lines("runDeleted").len(), 1);
}

/// A run that could not be renamed is deleted where it is. If the app is
/// killed meanwhile, or the record is away, what is left is no damaged run,
/// and goes later.
#[test]
fn what_is_left_of_a_run_deleted_where_it_is_is_no_run() {
    let place = site();
    let run = place.run("version 1\n");
    let away = place.temp.path().join("away");
    let other = place.log_elsewhere();
    fs::rename(&place.logs, &away).unwrap();
    place.runs.delete(place.id(), &run).unwrap();
    place.settle();
    assert!(wait_until_recorded(&other, LONG));
    fs::rename(&away, &place.logs).unwrap();
    // As Windows leaves it.
    let folder = place.folder(&run);
    let renamed = folder.with_file_name(format!(".deleted-{run}"));
    fs::rename(&renamed, &folder).unwrap();
    fs::create_dir(folder.join(OUTPUT_FOLDER)).unwrap();
    fs::write(folder.join(OUTPUT_FOLDER).join("r1.txt"), "version 1\n").unwrap();

    let listed = place.runs.list(place.id()).unwrap();
    assert_eq!((listed.runs.len(), listed.damaged.len()), (0, 0));
    let again = place.runs.delete(place.id(), &run);
    assert!(matches!(again, Err(ResultsError::NoSuchRun(_))));
    let missing = (
        LogFindingKind::Missing,
        format!("jobs/{}/{run}", place.id()),
    );
    assert_eq!(found(&place.check()), [missing]);

    assert_eq!(place.runs.delete_older_than(0, None).failed.len(), 0);
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    assert!(!folder.exists());

    // Nor is a folder that stayed all the same.
    fs::create_dir(&folder).unwrap();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
}

/// The user moved the log folder, or copied it to a new one: the record of now
/// knows the runs, though they say that another folder has their record.
#[test]
fn a_run_deleted_after_the_log_folder_was_moved_is_no_finding() {
    let place = site();
    let (one, two) = (place.run("version 1\n"), place.run("version 1\n"));
    make_old(&place.folder(&one), &place.logs);
    place.run("version 1\n");
    let moved = place.temp.path().join("moved");
    fs::rename(&place.logs, &moved).unwrap();
    place.record.set_preference(&moved.to_string_lossy());
    place.runs.delete(place.id(), &two).unwrap();
    assert_eq!(place.runs.delete_older_than(30, None).deleted, 1);
    // The old folder may be back one day: until then nothing is told twice.
    for _ in 0..3 {
        place.runs.tell_deleted();
        assert!(wait_until_recorded(&moved, LONG));
    }
    assert_eq!(lines_of(&moved, "runDeleted").len(), 2);
    let check = check_logs_and_runs(&moved, None, false, &place.runs).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.runs.unchanged, check.runs.deleted.len()), (1, 2));
    place.settle();
    assert!(!place.logs.exists(), "a record was begun");

    // It is back, as a copy of the one of now that both go on from.
    let record = |logs: &Path| logs.join("integrity");
    fs::create_dir_all(record(&place.logs)).unwrap();
    for file in records(&moved) {
        let copy = record(&place.logs).join(file.file_name().unwrap());
        fs::copy(&file, copy).unwrap();
    }
    let last = place.runs.list(place.id()).unwrap().runs[0].id.clone();
    place.runs.delete(place.id(), &last).unwrap();
    place.runs.tell_deleted();
    assert!(wait_until_recorded(&moved, LONG));
    place.settle();
    for logs in [&place.logs, &moved] {
        let check = check_logs_and_runs(logs, None, false, &place.runs).unwrap();
        assert!(check.passed, "{check:?}");
        assert_eq!(check.runs.deleted.len(), 3);
    }
    let left = fs::read_dir(place.runs.root().join(place.id())).unwrap();
    assert_eq!(left.count(), 0);
}

/// A place for a share that is not there is an empty folder: whether the record
/// on it tells of the run cannot be said, so it is asked again.
#[test]
fn a_moved_log_folder_that_is_away_is_told_later_that_a_run_was_deleted() {
    let place = site();
    let run = place.run("version 1\n");
    let [share, mount] = ["share", "mount"].map(|name| place.temp.path().join(name));
    fs::rename(&place.logs, &share).unwrap();
    fs::create_dir(&mount).unwrap();
    place.record.set_preference(&mount.to_string_lossy());
    place.runs.delete(place.id(), &run).unwrap();
    assert!(wait_until_recorded(&mount, LONG));
    assert_eq!(fs::read_dir(&mount).unwrap().count(), 0);
    fs::remove_dir(&mount).unwrap();
    fs::rename(&share, &mount).unwrap();
    place.runs.tell_deleted();
    assert!(wait_until_recorded(&mount, LONG));
    let check = check_logs_and_runs(&mount, None, false, &place.runs).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
}

/// A file of the record from the days of the deleted run cannot be read. Its
/// line waits for another time, and keeps no other from being written.
#[test]
fn an_unreadable_day_of_the_record_holds_no_other_line_up() {
    let place = site();
    let run = place.run("version 1\n");
    let other = place.log_elsewhere();
    let old = place.folder(&run).with_file_name("2004-01-01_10-00-00");
    fs::rename(place.folder(&run), &old).unwrap();
    let unreadable = other.join("integrity/2004-01-01.jsonl");
    fs::create_dir(&unreadable).unwrap();
    place
        .runs
        .delete(place.id(), "2004-01-01_10-00-00")
        .unwrap();
    place.run("version 1\n");
    assert!(wait_until_recorded(&other, LONG));
    fs::remove_dir(&unreadable).unwrap();
    assert_eq!(lines_of(&other, "jobEnded").len(), 1);
    assert!(old.with_file_name(".deleted-2004-01-01_10-00-00").exists());
    // It is a record that does not know the run.
    place.runs.tell_deleted();
    assert!(wait_until_recorded(&other, LONG));
    assert!(!old.with_file_name(".deleted-2004-01-01_10-00-00").exists());
}

/// A run can be a link to a folder on another disk. Deleting it takes the link
/// away and leaves what is there, as it was before the run was one of the app.
#[cfg(unix)]
#[test]
fn deleting_a_run_that_is_a_link_takes_the_link_away() {
    let place = site();
    let run = place.run("version 1\n");
    let disk = place.temp.path().join("another disk");
    fs::rename(place.folder(&run), &disk).unwrap();
    std::os::unix::fs::symlink(&disk, place.folder(&run)).unwrap();
    place.runs.delete(place.id(), &run).unwrap();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    let left = fs::read_dir(place.runs.root().join(place.id())).unwrap();
    assert_eq!(left.count(), 0);
    let mut kept: Vec<_> = fs::read_dir(&disk)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [OUTPUT_FOLDER, RUN_FILE]);
}

/// Who writes a note into the folder for job results can have the app say that
/// a run was deleted, but not by somebody else or in a time to come.
#[test]
fn a_note_someone_wrote_says_nothing_of_who_and_when() {
    let place = site();
    let run = place.run("version 1\n");
    let id = place.lines("jobStarted")[0]["id"].clone();
    let folder = place.folder(&run);
    fs::remove_dir_all(&folder).unwrap();
    fs::create_dir(&folder).unwrap();
    let by = json!({"user": "somebody", "computer": "else", "appVersion": "9.9.9"});
    let name = format!("{}/{run}", place.id());
    let entry = json!({"kind": "runDeleted", "id": id, "run": name, "by": by, "why": "user"});
    let note = json!({
        "log_folder": &place.logs, "at": "2999-01-01T00:00:00+00:00", "entry": entry,
    });
    fs::write(folder.join("deleted.json"), note.to_string()).unwrap();
    place.runs.tell_deleted();
    let line = place.lines("runDeleted").remove(0);
    assert_eq!(line["by"]["appVersion"], "1.2.3", "{line}");
    assert_ne!(line["by"]["user"], "somebody", "{line}");
    assert!(!line["at"].as_str().unwrap().starts_with("2999"), "{line}");
}

/// Schedules that end in the same minute delete old runs at the same time.
#[test]
fn runs_that_several_delete_at_once_are_all_recorded() {
    let place = site();
    let runs: Vec<String> = (0..20).map(|_| place.run("version 1\n")).collect();
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let store = RunStore::new(place.runs.root()).with_record(place.record.clone());
                for run in &runs {
                    start.wait();
                    let _ = store.delete(place.id(), run);
                }
            });
        }
    });
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), runs.len());
    // One can have put its note into what another was emptying.
    assert_eq!(place.runs.delete_older_than(0, None).failed.len(), 0);
    let left = fs::read_dir(place.runs.root().join(place.id())).unwrap();
    assert_eq!(left.count(), 0);
}

/// The log folder is away while a run in its record is deleted, and logs go
/// somewhere else. The run goes, and the record is told once it is back.
#[test]
fn a_record_that_was_away_is_told_later_that_a_run_was_deleted() {
    let place = site();
    let (one, two) = (place.run("version 1\n"), place.run("version 1\n"));
    place.log_elsewhere();
    let away = place.temp.path().join("away");
    fs::rename(&place.logs, &away).unwrap();
    for run in [&one, &two] {
        place.runs.delete(place.id(), run).unwrap();
        assert!(!place.folder(run).exists());
    }
    assert!(wait_until_recorded(&place.logs, LONG));
    assert!(!place.logs.exists(), "a record was begun");
    assert!(place.runs.list(place.id()).unwrap().runs.is_empty());

    fs::rename(&away, &place.logs).unwrap();
    let check = place.check();
    let missing = [&one, &two].map(|run| {
        let name = format!("jobs/{}/{run}", place.id());
        (LogFindingKind::Missing, name)
    });
    assert_eq!(found(&check), missing);
    let detail = &check.findings[0].detail;
    assert!(detail.contains("could not tell the record yet"), "{detail}");

    // At the next start, or deletion by age. Twice says no more than once.
    place.runs.delete_older_than(0, None);
    place.runs.tell_deleted();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 2);
    let left = fs::read_dir(place.runs.root().join(place.id())).unwrap();
    assert_eq!(left.count(), 0);
}

/// A year is how long a note waits, not how long the record can be told: what
/// it says is tried once more, and only goes if that does not get in.
#[test]
fn after_a_year_a_record_is_told_once_more_that_a_run_was_deleted() {
    let place = site();
    let (one, two) = (place.run("version 1\n"), place.run("version 1\n"));
    let other = place.log_elsewhere();
    let away = place.temp.path().join("away");
    let runs = place.runs.root().join(place.id());
    let left = || fs::read_dir(&runs).unwrap().count();
    let year_old = |run: &str| {
        let note = runs.join(format!(".deleted-{run}/deleted.json"));
        let mut text: Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
        text["at"] = json!((chrono::Local::now() - chrono::Duration::days(400)).to_rfc3339());
        fs::write(&note, text.to_string()).unwrap();
    };
    let delete_away = |run: &str| {
        fs::rename(&place.logs, &away).unwrap();
        place.runs.delete(place.id(), run).unwrap();
        assert!(wait_until_recorded(&place.logs, LONG));
        assert!(wait_until_recorded(&other, LONG));
        year_old(run);
    };

    // It is back when the app starts after that time.
    delete_away(&one);
    fs::rename(&away, &place.logs).unwrap();
    place.runs.tell_deleted();
    let check = place.check();
    let deleted = |check: &LogCheck| check.runs.deleted.len();
    assert_eq!((check.passed, deleted(&check)), (true, 1), "{check:?}");
    assert_eq!(left(), 1);

    // It is gone for good.
    delete_away(&two);
    place.runs.tell_deleted();
    assert!(wait_until_recorded(&place.logs, LONG));
    assert!(!place.logs.exists(), "a record was begun");
    assert_eq!(left(), 0);
}

/// Two runs can have one name, the second they began in: the clock was set
/// back, or the first was deleted right away.
#[test]
fn a_run_with_the_name_of_a_deleted_one_is_another() {
    let place = site();
    let run = (0..50)
        .find_map(|_| {
            let first = place.run("version 1\n");
            fs::remove_dir_all(place.folder(&first)).unwrap();
            let second = place.run("version 2\n");
            (first == second).then_some(second)
        })
        .expect("two in one second");
    let check = place.check();
    let name = format!("jobs/{}/{run}", place.id());
    let of_that_name = found(&check).into_iter().filter(|(_, file)| {
        // Those before are missing too, by their own names.
        file.starts_with(&name)
    });
    let missing = (LogFindingKind::Missing, name.clone());
    assert_eq!(of_that_name.collect::<Vec<_>>(), [missing], "{check:?}");
    assert!(check.runs.unchanged >= 1);
}

/// The app shows runs that are behind a link, so they are checked. What cannot
/// be read is said to be that, not that every run is missing.
#[cfg(unix)]
#[test]
fn runs_behind_a_link_are_checked_and_a_link_to_nowhere_is_unreadable() {
    let place = site();
    let one = place.run("version 1\n");
    place.run("version 1\n");
    let runs = place.runs.root().join(place.id());
    let disk = place.temp.path().join("another disk");
    fs::rename(&runs, &disk).unwrap();
    std::os::unix::fs::symlink(&disk, &runs).unwrap();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.unchanged, 2);

    // So are those the app deletes, if only later.
    let away = place.temp.path().join("away");
    let other = place.temp.path().join("other logs");
    place.record.set_preference(&other.to_string_lossy());
    fs::rename(&place.logs, &away).unwrap();
    place.runs.delete(place.id(), &one).unwrap();
    place.settle();
    fs::rename(&away, &place.logs).unwrap();
    place.runs.delete_older_than(0, None);
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);

    fs::rename(&disk, place.temp.path().join("gone")).unwrap();
    let check = place.check();
    let expected = [(LogFindingKind::Unreadable, format!("jobs/{}", place.id()))];
    assert_eq!(found(&check), expected);
}

/// What could not be written has no hash, so nothing vouches for it.
#[test]
fn a_run_that_could_not_be_written_whole_is_not_called_unchanged() {
    let place = site();
    let plan = place.plan();
    let mut recorder = place.begin(&plan);
    let name = format!("{}/{}", place.id(), recorder.id());
    let output = place.folder(recorder.id()).join(OUTPUT_FOLDER);
    let file = output.join("Site/r1.txt");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(end(&mut recorder, &plan, "version 1\n").is_err());
    assert!(place.lines("jobHost")[0]["output"].is_null());
    fs::remove_dir(&file).unwrap();
    fs::write(&file, "version 2\n").unwrap();
    let check = place.check();
    assert_eq!(check.runs.not_whole, [name]);
    assert_eq!(check.runs.unchanged, 0);

    // The files it has a hash of are checked all the same.
    fs::write(output.join("Site/r2.txt"), "version 2\n").unwrap();
    let named = place.named(recorder.id(), &format!("{OUTPUT_FOLDER}/Site/r2.txt"));
    let expected = [(LogFindingKind::Changed, named)];
    assert_eq!(found(&place.check()), expected);
}

/// The line of a host that came to no login says of nothing that it was sent.
#[test]
fn a_host_that_was_sent_nothing_has_no_digest_of_it() {
    let place = place(&[
        ("Site/r1.yaml", host(1)),
        ("Site/r2.yaml", host(2)),
        ("Site/r3.yaml", host(3)),
        ("Site/r4.yaml", host(4)),
        ("_snippets.yaml", "show: show version\n".into()),
    ]);
    let plan = place.plan();
    let mut recorder = place.begin(&plan);
    let ids: Vec<HostId> = plan.hosts.iter().map(|host| host.id.clone()).collect();
    is(&mut recorder, &ids[0], HostState::Cancelled);
    is(&mut recorder, &ids[1], HostState::Connecting);
    let reason = "timed out".to_owned();
    is(&mut recorder, &ids[1], HostState::Failed { reason });
    is(&mut recorder, &ids[2], HostState::Connecting);
    said(&mut recorder, &ids[2], "version 1\n");
    is(&mut recorder, &ids[2], HostState::Cancelled);
    // A console that asks for a login nobody has.
    is(&mut recorder, &ids[3], HostState::Connecting);
    is(&mut recorder, &ids[3], HostState::Running);
    let reason = "it asks for a password".to_owned();
    is(&mut recorder, &ids[3], HostState::NotTried { reason });
    let told: Vec<_> = place
        .lines("jobHost")
        .iter()
        .map(|line| (line["started"].is_string(), line["sentDigest"].is_string()))
        .collect();
    let expected = [(false, false), (true, false), (true, true), (true, false)];
    assert_eq!(told, expected);
}

/// The copy the user chose is of the log folder of now. One of before is
/// copied on where there is a copy of it, but none is begun.
#[test]
fn telling_a_log_folder_of_before_begins_no_copy_of_it() {
    let place = site();
    let run = place.run("version 1\n");
    let other = place.temp.path().join("other logs");
    fs::create_dir(&other).unwrap();
    place.record.set_preference(&other.to_string_lossy());
    let share = place.temp.path().join("share");
    fs::create_dir(&share).unwrap();
    place.copies.set(Some(share.clone()), None);
    place.runs.delete(place.id(), &run).unwrap();
    assert_eq!(place.lines("runDeleted").len(), 1);
    assert!(wait_until_recorded(&other, LONG));
    assert!(place.copies.wait(LONG));
    assert_eq!(fs::read_dir(&share).unwrap().count(), 0);
}

/// Logs go somewhere else since a run was recorded: that it was deleted is
/// told where the run is known, or it would be missing there.
#[test]
fn a_run_is_deleted_in_the_record_it_is_in() {
    let place = site();
    let run = place.run("version 1\n");
    let other = place.temp.path().join("other logs");
    fs::create_dir_all(&other).unwrap();
    place.record.set_preference(&other.to_string_lossy());
    assert_eq!(place.record.folder().as_deref(), Some(other.as_path()));
    let later = place.run("version 1\n");
    place.runs.delete(place.id(), &run).unwrap();
    assert!(wait_until_recorded(&other, LONG));

    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.deleted.len(), 1);
    // The later run is not in this record, but in the other one.
    assert_eq!(check.runs.not_recorded, 1);
    let check = check_logs_and_runs(&other, None, false, &place.runs).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.runs.unchanged, check.runs.not_recorded), (1, 0));
    let started = &lines_of(&other, "jobStarted")[0];
    assert_eq!(started["run"], json!(format!("{}/{later}", place.id())));
    // It can be another customer's, and knows nothing of the first run.
    assert!(lines_of(&other, "runDeleted").is_empty());
}

#[test]
fn runs_kept_somewhere_else_are_counted_and_a_moved_folder_is_found() {
    let place = site();
    let run = place.run("version 1\n");
    // Another folder for job results (another user, say) knows nothing of it.
    let empty = RunStore::new(place.temp.path().join("other"));
    let check = check_logs_and_runs(&place.logs, None, false, &empty).unwrap();
    assert!(check.passed, "{check:?}");
    let elsewhere = &check.runs.elsewhere;
    assert_eq!((elsewhere.len(), elsewhere[0].runs), (1, 1));
    let folder = elsewhere[0].folder.as_deref();
    assert_eq!(folder, Some(&*place.runs.root().to_string_lossy()));

    // The folder moved there: each run is known by what it says of itself.
    fs::rename(place.runs.root(), empty.root()).unwrap();
    let check = check_logs_and_runs(&place.logs, None, false, &empty).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.runs.unchanged, check.runs.elsewhere.len()), (1, 0));
    let output = format!("{OUTPUT_FOLDER}/Site/r2.txt");
    let moved = empty.root().join(place.id()).join(&run);
    fs::write(moved.join(&output), "nothing\n").unwrap();
    let check = check_logs_and_runs(&place.logs, None, false, &empty).unwrap();
    let expected = [(LogFindingKind::Changed, place.named(&run, &output))];
    assert_eq!(found(&check), expected);
}

/// While a job runs, and after the app was killed in one, the hosts that
/// ended are checked and the run is named as unfinished.
#[test]
fn the_hosts_that_ended_are_checked_in_an_unfinished_run() {
    let place = site();
    let plan = place.plan();
    let mut recorder = place.begin(&plan);
    said(&mut recorder, &plan.hosts[0].id, "version 1\n");
    is(&mut recorder, &plan.hosts[0].id, HostState::Done);
    said(&mut recorder, &plan.hosts[1].id, "half a l");
    let before = place.check();
    assert!(before.passed, "{before:?}");
    let name = format!("{}/{}", place.id(), recorder.id());
    assert_eq!(before.runs.unfinished, std::slice::from_ref(&name));
    assert_eq!(before.runs.unchanged, 0);

    let output = |host: &str| format!("{OUTPUT_FOLDER}/Site/{host}.txt");
    let folder = place.folder(recorder.id());
    fs::write(folder.join(output("r1")), "version 2\n").unwrap();
    let check = place.check();
    let expected = [(
        LogFindingKind::Changed,
        place.named(recorder.id(), &output("r1")),
    )];
    assert_eq!(found(&check), expected);
    fs::write(folder.join(output("r1")), "version 1\n").unwrap();

    said(&mut recorder, &plan.hosts[1].id, "ine\n");
    is(&mut recorder, &plan.hosts[1].id, HostState::Done);
    finish(&mut recorder, &plan, "version 1\n");
    let check = place.check_since(Some(&before.last.unwrap().hash));
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.unchanged, 1);
    assert_eq!(check.since_kept.unwrap().finished_runs, [name]);
}

/// A piece of output that could not be written is written with the rest at the
/// end, and only then is it said what the file holds.
#[test]
fn an_output_written_again_at_the_end_is_recorded_as_it_is() {
    let place = site();
    let plan = place.plan();
    let mut recorder = place.begin(&plan);
    let host = plan.hosts[0].id.clone();
    let file = place
        .folder(recorder.id())
        .join(OUTPUT_FOLDER)
        .join("Site/r1.txt");
    // A folder in its place takes no text.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    is(&mut recorder, &host, HostState::Running);
    let text = "version 1\n".to_owned();
    let _ = recorder.record(&JobEvent::Output {
        host: host.clone(),
        text,
    });
    let state = HostState::Done;
    assert!(recorder.record(&JobEvent::State { host, state }).is_err());
    assert_eq!(place.lines("jobHost").len(), 0);
    fs::remove_dir(&file).unwrap();
    said(&mut recorder, &plan.hosts[1].id, "version 1\n");
    is(&mut recorder, &plan.hosts[1].id, HostState::Done);
    let _ = end(&mut recorder, &plan, "version 1\n");

    assert_eq!(fs::read_to_string(&file).unwrap(), "version 1\n");
    let hosts = place.lines("jobHost");
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[1]["output"]["sha256"], json!(sha256(b"version 1\n")));
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.unchanged, 1);
}

/// A job on many hosts names them all, in lines of a size a syslog server
/// takes as one message.
#[test]
fn a_job_on_many_hosts_names_them_all_in_lines_of_a_bounded_size() {
    let names: Vec<String> = (0..95)
        .map(|n| format!("Site/{}/r{n}.yaml", "a long folder name ".repeat(3).trim()))
        .collect();
    let mut files: Vec<(&str, String)> = names.iter().map(|name| (&**name, host(1))).collect();
    files.push(("_snippets.yaml", "show: show version\n".into()));
    let place = place(&files);
    let server = SyslogServer::start();
    let address = server.address().parse().unwrap();
    place.copies.set(None, Some(address));
    place.run("version 1\n");
    let received = server.until_a_job_ended(&["version 1"]);
    let hosts = kinds(&received)
        .iter()
        .filter(|kind| **kind == "jobHost")
        .count();
    assert_eq!(hosts, 95);

    let mut named = BTreeSet::new();
    let mut lines = place.lines("jobStarted");
    assert_eq!(lines[0]["count"], 95);
    lines.extend(place.lines("jobHosts"));
    assert!(lines.len() > 2, "{}", lines.len());
    for line in &lines {
        assert!(line.to_string().len() < 6000);
        let hosts = line["hosts"].as_array().unwrap().iter();
        named.extend(hosts.map(|host| host["id"].as_str().unwrap().to_owned()));
    }
    assert_eq!(named, names.into_iter().collect());
    assert_eq!(place.lines("jobHost").len(), 95);
    assert!(place.check().passed);
}

#[test]
fn a_scheduled_run_that_did_not_run_is_recorded_without_why() {
    let place = site();
    let runs = place.runs.clone().with_schedule("nightly");
    let run = runs
        .keep_not_run(place.id(), &target(), &show(), None, "the vault is locked")
        .unwrap();
    let lines = place.lines("jobNotRun");
    assert_eq!(lines[0]["schedule"], "nightly");
    assert_eq!(lines[0]["what"], "snippet show on folder Site");
    assert!(!lines[0].to_string().contains("vault"));
    assert_eq!(place.check().runs.unchanged, 1);
    let description = place.folder(&run).join(RUN_FILE);
    let text = fs::read_to_string(&description).unwrap();
    fs::write(description, text.replace("locked", "open")).unwrap();
    let expected = [(LogFindingKind::Changed, place.named(&run, RUN_FILE))];
    assert_eq!(found(&place.check()), expected);
}

/// Runs from before this, and a store that records nothing: said, and no
/// finding.
#[test]
fn a_run_no_record_tells_of_is_only_counted() {
    let place = site();
    let unrecorded = RunStore::new(place.runs.root());
    unrecorded
        .begin(place.id(), &target(), &place.plan())
        .unwrap();
    place.run("version 1\n");
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!((check.runs.unchanged, check.runs.not_recorded), (1, 1));
}

/// The copy of the record on a share tells of the runs too: here the record
/// beside the logs was made to fit a changed run, the copy was not.
#[test]
fn the_copy_of_the_record_tells_of_a_run_too() {
    let place = site();
    let base = place.temp.path().join("share");
    fs::create_dir(&base).unwrap();
    place.copies.set(Some(base.clone()), None);
    let run = place.run("version 1\n");
    assert!(place.copies.wait(LONG));
    let copy = fs::read_dir(&base).unwrap().next().unwrap().unwrap().path();
    let output = format!("{OUTPUT_FOLDER}/Site/r1.txt");
    let check = check_logs_and_runs(&copy, None, true, &place.runs).unwrap();
    assert!(check.passed && check.copy, "{check:?}");
    assert_eq!(check.runs.unchanged, 1);

    fs::write(place.folder(&run).join(&output), "version 2\n").unwrap();
    let check = check_logs_and_runs(&copy, None, true, &place.runs).unwrap();
    let expected = [(LogFindingKind::Changed, place.named(&run, &output))];
    assert_eq!(found(&check), expected);
}

/// The steps of a snippet, a paste, a script: who, what and where, never the
/// lines.
#[test]
fn steps_pastes_and_scripts_are_recorded_without_their_lines() {
    let place = site();
    let activity = ActivityLog::new(place.runs.clone()).with_record(place.record.clone());
    let sessions = ["r1".to_owned(), "r2".to_owned()];
    let lines = ["username admin secret hunter2".to_owned()];
    activity.steps_started("Upgrade", 7, "r1").unwrap();
    activity.paste_confirmed(&lines, &sessions).unwrap();
    activity.script_granted("audit.py", &sessions).unwrap();
    activity.script_sent("audit.py", &lines, "r1").unwrap();

    let actions = place.lines("action");
    let told: Vec<(&str, &str)> = actions
        .iter()
        .map(|line| {
            (
                line["action"].as_str().unwrap(),
                line["what"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("steps", "snippet Upgrade, steps 1 to 7"),
            ("paste", "paste of 1 line to 2 sessions"),
            ("scriptAllowed", "script audit.py may drive 2 sessions"),
            ("scriptSent", "script audit.py sent 1 line"),
        ]
    );
    assert_eq!(actions[1]["sessions"], json!(sessions));
    assert!(actions[1]["digest"].is_string());
    assert!(actions[0]["by"]["user"].is_string());
    assert!(!text_of(&place.logs).contains("hunter2"));
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.runs.actions, 4);
}

/// Approvals given or taken back, whichever way: never the arguments of a
/// proxy command, which can hold a password.
#[test]
fn approvals_given_and_taken_back_are_recorded_without_what_can_be_secret() {
    let place = site();
    let approvals = Approvals::in_data_folder(place.temp.path()).with_record(place.record.clone());
    let key = ProxyCommandKey {
        program: "tunnel.exe".into(),
        sha256: "SHA256:00".into(),
        args: vec!["--password".into(), "hunter2".into()],
        files: Vec::new(),
    };
    approvals.approve_proxy_command(key.clone()).unwrap();
    // Again: nothing changed.
    approvals.approve_proxy_command(key).unwrap();
    approvals.approve_anti_idle_text("hunter2 again").unwrap();
    let agents =
        AgentApprovals::in_data_folder(place.temp.path()).with_record(place.record.clone());
    let agent = AgentForwardingKey {
        workspace: place.id().to_owned(),
        folder: "lab".into(),
        host: "Site/r1.yaml".into(),
        address: "127.0.0.1".into(),
        port: 22,
        through: Vec::new(),
    };
    agents.remember(agent).unwrap();
    let kept = KeptApprovals::in_data_folder(place.temp.path()).with_record(&place.record);
    let taken = kept.take_back_all();
    assert!(taken.failed.is_empty(), "{taken:?}");

    let lines = place.lines("approval");
    // A short text can be guessed from its hash.
    assert_eq!(lines[1]["covers"], json!({}));
    let told: Vec<_> = lines
        .iter()
        .map(|line| {
            (
                line["given"].as_bool().unwrap(),
                serde_json::from_value(line["approval"].clone()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            (true, ApprovalKind::ProxyCommand),
            (true, ApprovalKind::AntiIdleText),
            (true, ApprovalKind::AgentForwarding),
            (false, ApprovalKind::ProxyCommand),
            (false, ApprovalKind::AntiIdleText),
            (false, ApprovalKind::AgentForwarding),
        ]
    );
    assert_eq!(lines[0]["covers"]["program"], "tunnel.exe");
    assert_eq!(lines[2]["covers"]["host"], "Site/r1.yaml");
    assert!(!text_of(&place.logs).contains("hunter2"));
}
