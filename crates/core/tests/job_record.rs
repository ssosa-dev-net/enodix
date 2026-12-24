//! What is sent to devices outside a session's log is in the record of the
//! logs (#495): a job's start, each host's result, its end, a snippet's
//! steps, pastes, scripts, approvals, runs that were deleted. The check names
//! a run that was changed or is missing, and a syslog server gets each line.
//!
//! Jobs of devices are run on the test SSH server; the others are recorded as
//! the shell and the headless binary do, from a plan that connects nowhere.

#[path = "support/log_world.rs"]
mod log_world;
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
use enodix_core::job::results::{RunRecorder, RunStore, OUTPUT_FOLDER, RUN_FILE};
use enodix_core::job::{
    self, HostResult, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
};
use enodix_core::logging::{
    check_logs, check_logs_and_runs, wait_until_recorded, ActionRecord, LogCheck, LogCopies,
    LogFindingKind, LogFolder, WhyDeleted,
};
use enodix_core::session::{AgentApprovals, AgentForwardingKey};
use enodix_core::workspace::{HostId, Workspace};
use log_world::{forge, records, sha256};
use serde_json::{json, Value};
use support::{unlistened_port, TestSshServer, PASSWORD, USERNAME, WAIT};
use syslog::{kinds, SyslogServer};
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(60);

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
    });
    let report = JobReport {
        hosts: hosts.collect(),
        file: None,
        logins: Vec::new(),
    };
    recorder.record(&JobEvent::Finished(report)).unwrap();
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
    let by_hand = place.run("version 1\n");
    let kept = place.check().last.unwrap().hash;
    let old = place.run("version 1\n");
    // The newest run of a job stays, whatever its age.
    let newest = place.run("version 1\n");
    place.runs.delete(place.id(), &by_hand).unwrap();
    assert!(!place.folder(&by_hand).exists());

    let lines = place.lines("runDeleted");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["run"], json!(format!("{}/{by_hand}", place.id())));
    assert_eq!(lines[0]["why"], "user");
    assert_eq!(lines[0]["id"], place.lines("jobStarted")[0]["id"]);

    // Made older than it is, as its description says; then the app deletes it
    // by age and says so.
    let description = place.folder(&old).join(RUN_FILE);
    let text = fs::read_to_string(&description).unwrap();
    let year = &old[..4];
    fs::write(&description, text.replace(&format!("{year}-"), "2001-")).unwrap();
    let done = place.runs.delete_older_than(30, None);
    assert_eq!((done.deleted, done.failed.len()), (1, 0));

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
            (by_hand.as_str(), WhyDeleted::User),
            (old.as_str(), WhyDeleted::Age)
        ]
    );
    let what = check.runs.deleted[0].what.as_deref();
    assert_eq!(what, Some("snippet show on folder Site"));
    let since = check.since_kept.unwrap();
    assert_eq!(since.deleted_runs, [format!("{}/{by_hand}", place.id())]);
    let started = [old, newest].map(|run| format!("{}/{run}", place.id()));
    assert_eq!(since.started_runs, started);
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
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        finish(&mut recorder, &plan, "version 1\n");
    }));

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
        .keep_not_run(place.id(), &target(), &show(), "the vault is locked")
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
    };
    agents.remember(agent).unwrap();
    let kept = KeptApprovals::in_data_folder(place.temp.path()).with_record(&place.record);
    let taken = kept.take_back_all();
    assert!(taken.failed.is_empty(), "{taken:?}");

    let lines = place.lines("approval");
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
