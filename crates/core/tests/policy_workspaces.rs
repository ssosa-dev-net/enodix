//! What a policy (#176) does about workspaces, which are written by others:
//! the scripts and programs one may have this computer start, and the
//! folders one is opened from.
//!
//! The policy is replaced for the whole process, so the tests take turns.

#[path = "support/policy.rs"]
mod policy_here;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobReport, JobStep, JobTarget, ScriptOptions, StartError,
};
use enodix_core::session::{
    CloseReason, HostKeyDecision, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize,
};
use enodix_core::workspace::{HostId, OpenError, Workspace};
use policy_here::policy;
use support::jobs::{host, Lab};
use support::python::FakePython;
use support::{manager, next_host_key_question, next_state, TestSshServer};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

const NO_SCRIPTS: &str = "script_jobs: forbidden\n";
const NO_COMMANDS: &str = "proxy_commands: forbidden\n";

// --- Script jobs ---

/// Started, the interpreter leaves `ran` behind.
fn start(lab: &Lab, step: &JobStep, ran: &Path) -> Result<job::Job, StartError> {
    let quoted = ran.display();
    let python = FakePython::running(
        lab.temp.path(),
        "python",
        &format!("echo ran> \"{quoted}\""),
        &format!("echo ran > '{quoted}'"),
    );
    let plan = lab.plan(&JobTarget::Folder { path: "".into() }, step);
    let options = JobOptions {
        script: Some(ScriptOptions {
            interpreter: python.path,
            cli: None,
            environment: Vec::new(),
            agent: None,
            tunnels: None,
        }),
        ..JobOptions::default()
    };
    job::start(&manager(), plan, options)
}

async fn finish(mut job: job::Job) -> JobReport {
    let ends = async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("it ends") {
                return report;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), ends)
        .await
        .expect("in time")
}

#[tokio::test]
async fn script_jobs_forbidden_runs_none_and_fills_in_all_the_same() {
    let in_force = policy("");
    let lab = Lab::new(&[
        (
            "r1.yaml",
            "address: 192.0.2.1\nplatform: ios\ncredential_profile: lab\n".into(),
        ),
        ("show.py", "print('hello')\n".into()),
    ]);
    let ran = lab.temp.path().join("ran");
    let script = JobStep::Script {
        path: "show.py".into(),
    };
    let report = finish(start(&lab, &script, &ran).unwrap()).await;
    assert_eq!(report.hosts[0].state, HostState::Done);
    fs::remove_file(&ran).unwrap();

    in_force.becomes(NO_SCRIPTS);
    let Err(refused) = start(&lab, &script, &ran) else {
        panic!("it started")
    };
    assert_eq!(
        refused.to_string(),
        "your organisation does not allow jobs that run a script of the workspace"
    );
    assert!(!ran.exists());

    // The app's own module is no script of the workspace.
    finish(start(&lab, &JobStep::Enrich, &ran).unwrap()).await;
    assert!(ran.exists());
}

// --- Proxy commands ---

/// The session to `r1.yaml`, reached through the relay, which leaves `ran`
/// behind.
fn through_a_command(server: &TestSshServer, ran: &Path) -> (Lab, SessionTarget) {
    let relay = env!("CARGO_BIN_EXE_enodix-test-relay");
    let command = format!(
        "proxy_command: '\"{relay}\" --pid-file \"{}\" 127.0.0.1 %p'\n",
        ran.display()
    );
    let lab = Lab::new(&[("r1.yaml", host(server, "frr", &command))]);
    let target = Profiles::new(&lab.store, &lab.workspace)
        .profile_target(&HostId::new("r1.yaml"))
        .unwrap();
    (lab, SessionTarget::Ssh(target))
}

async fn failure(manager: &SessionManager, target: SessionTarget) -> (SessionId, String) {
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(error)) => (id, error.to_string()),
        other => panic!("{other:?}"),
    }
}

const NOT_RUN: &str = " was not run: your organisation does not allow proxy commands";

#[tokio::test]
async fn proxy_commands_forbidden_starts_none_and_asks_nobody() {
    let in_force = policy(NO_COMMANDS);
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let ran = temp.path().join("ran");
    let (_lab, target) = through_a_command(&server, &ran);
    let manager = manager();

    let (_, said) = failure(&manager, target.clone()).await;
    assert!(said.ends_with(NOT_RUN), "{said}");
    // Not around it either.
    assert_eq!(server.logins(), 0);

    // The rule comes while the user is asked: their yes is too late, for this
    // tab's next try too.
    in_force.becomes("");
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert!(question.proxy_command.is_some());
    in_force.becomes(NO_COMMANDS);
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    for _ in 0..2 {
        let state = next_state(&mut events).await;
        let SessionState::Closed(CloseReason::Failed(error)) = state else {
            panic!("{state:?}");
        };
        assert!(error.to_string().ends_with(NOT_RUN), "{error}");
        events = manager.reconnect(id, SIZE).unwrap();
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    }
    assert!(!ran.exists(), "nothing was started");
    assert_eq!(server.logins(), 0);
}

// --- The folders a workspace is opened from ---

/// A folder with a workspace in it, below `temp`.
fn workspace_in(temp: &TempDir, path: &str) -> PathBuf {
    let folder = temp.path().join(path);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("r1.yaml"), "address: 192.0.2.1\n").unwrap();
    folder
}

fn only(folders: &[PathBuf]) -> String {
    let items = folders
        .iter()
        .map(|folder| format!("  - '{}'\n", folder.display()));
    format!("workspace_folders:\n{}", items.collect::<String>())
}

fn refused(opened: Result<Workspace, OpenError>) -> String {
    match opened {
        Ok(workspace) => panic!("{} is open", workspace.root().display()),
        Err(error) => error.reason,
    }
}

#[test]
fn workspace_folders_set_opens_workspaces_nowhere_else() {
    let temp = TempDir::new().unwrap();
    let ours = workspace_in(&temp, "ours");
    let deep = workspace_in(&temp, "ours/region/madrid");
    let mine = workspace_in(&temp, "mine");
    let alike = workspace_in(&temp, "ours too");
    let shared = temp.path().join("shared");
    let _in_force = policy(&only(&[ours.clone(), shared.clone()]));

    for allowed in [&ours, &deep, &ours.join("region/../region/madrid")] {
        Workspace::open(allowed).unwrap();
    }
    let said = format!(
        "your organisation allows workspaces in these folders only: {}, {}",
        ours.display(),
        shared.display()
    );
    for not_allowed in [
        mine.clone(),
        alike,
        ours.join("../mine"),
        temp.path().to_path_buf(),
    ] {
        assert_eq!(refused(Workspace::open(&not_allowed)), said);
    }
    // What is wrong with the folder itself comes first.
    let gone = refused(Workspace::open(temp.path().join("gone")));
    assert!(gone.contains("there is no such folder"), "{gone}");

    // Nor is a new one made anywhere else.
    let new = temp.path().join("new/one");
    for elsewhere in [new.clone(), ours.join("not there/../../new/one")] {
        assert_eq!(refused(Workspace::create(elsewhere)), said);
        assert!(!new.exists());
        assert!(!ours.join("not there").exists());
    }
    Workspace::create(shared.join("new/one")).unwrap();
}

#[cfg(unix)]
#[test]
fn workspace_folders_set_goes_by_where_a_link_leads() {
    use std::os::unix::fs::symlink;
    let temp = TempDir::new().unwrap();
    let ours = workspace_in(&temp, "ours");
    let mine = workspace_in(&temp, "mine");
    symlink(&mine, ours.join("way out")).unwrap();
    symlink(&ours, temp.path().join("way in")).unwrap();

    let _in_force = policy(&only(&[temp.path().join("way in")]));
    refused(Workspace::open(ours.join("way out")));
    refused(Workspace::create(ours.join("way out/new")));
    refused(Workspace::create(ours.join("no/../way out/new")));
    assert!(!mine.join("new").exists());
    Workspace::open(temp.path().join("way in")).unwrap();
    Workspace::open(&ours).unwrap();
}

/// Outside Windows a `\` is a letter of a name like any other.
#[cfg(unix)]
#[test]
fn workspace_folders_set_takes_no_name_that_only_looks_like_one_inside() {
    let temp = TempDir::new().unwrap();
    let ours = workspace_in(&temp, "ours");
    let beside = workspace_in(&temp, r"ours\inside");
    let longer = workspace_in(&temp, "ours too");

    let _in_force = policy(&only(std::slice::from_ref(&ours)));
    refused(Workspace::open(&beside));
    refused(Workspace::open(&longer));
    Workspace::open(workspace_in(&temp, "ours/inside")).unwrap();
}

#[cfg(windows)]
#[test]
fn workspace_folders_set_goes_by_the_folder_however_it_is_written() {
    let temp = TempDir::new().unwrap();
    let ours = workspace_in(&temp, "Ours");
    let written = ours.display().to_string();
    let _in_force = policy(&only(&[written.to_uppercase().replace('\\', "/").into()]));
    Workspace::open(&ours).unwrap();
    Workspace::open(written.to_lowercase()).unwrap();
}

/// What is open can be worked in to the end: it is read again and saved.
#[test]
fn workspace_folders_set_closes_no_open_workspace() {
    let temp = TempDir::new().unwrap();
    let ours = workspace_in(&temp, "ours");
    let mine = workspace_in(&temp, "mine");
    let in_force = policy("");
    let mut workspace = Workspace::open(&mine).unwrap();
    in_force.becomes(&only(&[ours]));

    fs::write(mine.join("r2.yaml"), "address: 192.0.2.2\n").unwrap();
    assert!(workspace.refresh().unwrap());
    assert!(workspace.host(&HostId::new("r2.yaml")).is_some());
    workspace.create_folder("", "Madrid").unwrap();
    assert!(mine.join("Madrid").is_dir());
    let again = Workspace::load_again(workspace.opened_root()).unwrap();
    assert!(workspace.refresh_with(Ok(again)).is_ok());

    refused(Workspace::open(&mine));
}
