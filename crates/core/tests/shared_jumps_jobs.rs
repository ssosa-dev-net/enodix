//! Jobs through jump hosts whose connections are shared (#125): which hosts
//! pre-flight counts as runnable, "Log in now", what the start holds the job
//! to, and how often a bastion is logged in to while a job runs.

mod support;

use std::sync::Arc;
use std::time::Duration;

use enodix_core::approvals::Approvals;
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::Profiles;
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobPlan, JobStep, LogInError, LoginBackup,
    LoginBackupGate, LoginBackupOutcome, SessionLogin, SkipReason, StartError,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    HostKeyDecision, JumpLogin, JumpLoginError, JumpLoginEvent, JumpSharing, OpenError,
    OpenOptions, SessionEvent, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use support::jobs::{approved, folder, host, profile, run, snippet, Lab};
use support::{
    Stage, TestSshServer, CODE_QUESTION, ONE_TIME_CODE, OTP_USERNAME, PASSWORD, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WITHIN: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(20);

/// `count` hosts of the folder `Site` on `device`, behind the bastion, which
/// is outside it; `bastion` is its host file.
fn behind(bastion: String, device: &TestSshServer, count: usize) -> Lab {
    let mut files: Vec<(String, String)> = (1..=count)
        .map(|n| {
            (
                format!("Site/r{n:02}.yaml"),
                host(device, "ios", "jump_host: bastion.yaml\n"),
            )
        })
        .collect();
    files.push(("bastion.yaml".into(), bastion));
    files.push(("_snippets.yaml".into(), "Size: size\n".into()));
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    Lab::new(&files)
}

/// The bastion with no stored login: it asks.
fn asking(bastion: &TestSshServer) -> String {
    format!("address: 127.0.0.1\nport: {}\n", bastion.port())
}

/// The bastion with a stored password, for `username`; the one-time code
/// one has [`OTP_USERNAME`]'s.
fn stored(bastion: &TestSshServer) -> String {
    format!("{}credential_profile: bastion\n", asking(bastion))
}

fn profiles<'a>(lab: &'a Lab, manager: &SessionManager) -> Profiles<'a> {
    Profiles::new(&lab.store, &lab.workspace).with_shared_jumps(&manager.shared_jumps())
}

/// The plan of `step` on `Site`, as the app makes it.
fn plan_of(lab: &Lab, manager: &SessionManager, step: &JobStep) -> JobPlan {
    job::plan(
        &lab.workspace,
        &profiles(lab, manager),
        &folder("Site"),
        step,
    )
    .unwrap()
}

fn plan(lab: &Lab, manager: &SessionManager) -> JobPlan {
    plan_of(lab, manager, &snippet("Size"))
}

/// "Log in now" on the plan's one way.
fn log_in(lab: &Lab, manager: &SessionManager, plan: &JobPlan) -> JumpLogin {
    plan.log_in(
        manager,
        &profiles(lab, manager),
        0,
        manager.logins_generation(),
    )
    .unwrap()
}

/// Answers what `login` asks with `answers`, in turn, until it ends.
async fn answered(login: &mut JumpLogin, answers: &[&[&str]]) -> JumpLoginEvent {
    let mut answers = answers.iter();
    loop {
        let event = tokio::time::timeout(SOON, login.next())
            .await
            .expect("the login goes on")
            .expect("it ends with an outcome");
        match event {
            JumpLoginEvent::Prompt(prompt) => {
                let answers = answers.next().expect("one more question than expected");
                login.answers().answer(
                    prompt.id,
                    answers.iter().map(|answer| answer.to_string()).collect(),
                );
            }
            JumpLoginEvent::Notice(_) | JumpLoginEvent::Waiting(_) => {}
            event => return event,
        }
    }
}

/// Opens a terminal to the first host and logs in to the bastion with the
/// typed login.
async fn terminal(lab: &Lab, manager: &SessionManager) -> (SessionId, SessionEvents) {
    let target = profiles(lab, manager)
        .profile_target(&HostId::new("Site/r01.yaml"))
        .unwrap();
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    until_connected(manager, id, &mut events, &[&[USERNAME, PASSWORD]]).await;
    (id, events)
}

/// Answers the session's questions with `answers` until it is connected.
async fn until_connected(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    answers: &[&[&str]],
) {
    let mut answers = answers.iter();
    let connecting = async {
        loop {
            match events.next().await.expect("it connects") {
                SessionEvent::State(SessionState::Connected) => return,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason}"),
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                SessionEvent::Prompt(prompt) => {
                    let answers = answers.next().unwrap_or_else(|| panic!("asked {prompt:?}"));
                    let answers = answers.iter().map(|answer| answer.to_string()).collect();
                    manager.answer(id, answers).unwrap();
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(SOON, connecting)
        .await
        .expect("it connects in time");
}

fn all_done(ran: &support::jobs::Ran) {
    for host in &ran.report.hosts {
        assert_eq!(host.state, HostState::Done, "{}: {}", host.id, host.output);
    }
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + SOON;
    while !check() {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- Pre-flight ----

/// Behind a bastion that asks, hosts are left out until somebody has logged
/// in to it from the pre-flight; then they run over that one login, though
/// connections close with their last use.
#[tokio::test]
async fn logging_in_now_makes_the_hosts_behind_a_bastion_runnable() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 8);
    let manager = support::manager();
    manager
        .shared_jumps()
        .set_sharing(JumpSharing::for_minutes(0));

    let before = plan(&lab, &manager);
    assert!(before.hosts.is_empty());
    assert_eq!(before.skipped.len(), 8);
    assert_eq!(
        before.skipped[0].reason,
        SkipReason::JumpHostNeedsLogin {
            jump_host: "bastion.yaml".into()
        }
    );
    let [route] = before.routes.as_slice() else {
        panic!("one way, not {:?}", before.routes)
    };
    assert_eq!(route.jump_hosts, ["bastion.yaml"]);
    assert_eq!((route.hosts, route.skipped), (0, 8));
    assert!(route.open.is_none() && route.can_log_in);

    let mut login = log_in(&lab, &manager, &before);
    let ended = answered(&mut login, &[&[USERNAME, PASSWORD]]).await;
    assert!(matches!(ended, JumpLoginEvent::LoggedIn), "{ended:?}");
    drop(login);
    // Nothing uses it yet: the plan on screen keeps it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(bastion.connections_alive(), 1);

    let after = plan(&lab, &manager);
    drop(before);
    assert_eq!(after.hosts.len(), 8, "{:?}", after.skipped);
    let route = &after.routes[0];
    assert_eq!((route.hosts, route.skipped), (8, 0));
    assert_eq!(route.open.as_ref().unwrap().user, USERNAME);
    assert!(!route.can_log_in);
    let shown = serde_json::to_value(&after).unwrap();
    assert_eq!(shown["routes"][0]["jumpHosts"][0], "bastion.yaml");
    assert_eq!(shown["routes"][0]["open"]["user"], USERNAME);
    assert_eq!(shown["routes"][0]["canLogIn"], false);

    let options = approved(&after);
    let ran = run(&manager, after, options, WITHIN).await;
    all_done(&ran);
    assert_eq!(bastion.logins(), 1);
    assert_eq!(bastion.connections(), 1);
    // The job was its last use.
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// A tab's login to the bastion counts as well; without one the pre-flight
/// says nothing is open.
#[tokio::test]
async fn hosts_behind_a_bastion_a_tab_is_logged_in_to_are_runnable() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 3);
    let manager = support::manager();
    let _tab = terminal(&lab, &manager).await;

    let plan = plan(&lab, &manager);
    assert_eq!(plan.hosts.len(), 3, "{:?}", plan.skipped);
    let options = approved(&plan);
    all_done(&run(&manager, plan, options, WITHIN).await);
    assert_eq!(bastion.logins(), 1);

    // Another app, or a schedule, has no such connection.
    let elsewhere = support::manager();
    assert!(job::plan(
        &lab.workspace,
        &profiles(&lab, &elsewhere),
        &folder("Site"),
        &snippet("Size")
    )
    .unwrap()
    .hosts
    .is_empty());
}

/// Forgetting the plan gives the connection back.
#[tokio::test]
async fn a_plan_that_is_forgotten_keeps_nothing() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 1);
    let manager = support::manager();
    manager
        .shared_jumps()
        .set_sharing(JumpSharing::for_minutes(0));
    let before = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &before);
    answered(&mut login, &[&[USERNAME, PASSWORD]]).await;
    let mut after = plan(&lab, &manager);
    drop(before);
    let copy = after.clone();
    after.forget_logins();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(bastion.connections_alive(), 1);
    drop(copy);
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// Once its job has started, a plan kept to show what runs holds nothing:
/// the connection closes with the job.
#[tokio::test]
async fn a_started_plan_keeps_nothing() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 1);
    let manager = support::manager();
    manager
        .shared_jumps()
        .set_sharing(JumpSharing::for_minutes(0));
    let before = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &before);
    answered(&mut login, &[&[USERNAME, PASSWORD]]).await;
    let plan = plan(&lab, &manager);
    drop(before);
    let shown = plan.clone();
    let options = approved(&plan);
    all_done(&run(&manager, plan, options, WITHIN).await);
    eventually("it closes", || bastion.connections_alive() == 0).await;
    drop(shown);
}

/// The plan on screen is no use of the connection: a lock closes it.
#[tokio::test]
async fn a_lock_closes_what_only_a_plan_keeps() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 1);
    let manager = support::manager();
    let before = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &before);
    answered(&mut login, &[&[USERNAME, PASSWORD]]).await;
    let after = plan(&lab, &manager);
    manager.shared_jumps().lock();
    eventually("it closes", || bastion.connections_alive() == 0).await;
    let options = approved(&after);
    let gone = Some(StartError::JumpHostGone {
        jump_host: "bastion.yaml".into(),
    });
    // Said before a run is kept for it.
    assert_eq!(job::check(&after, &options).err(), gone);
    assert_eq!(job::start(&manager, after, options).err(), gone);
    assert_eq!(device.connections(), 0);
}

/// What was reviewed went over one connection: gone, or another login by
/// now, the job does not start.
#[tokio::test]
async fn a_job_does_not_start_over_another_login_than_the_one_reviewed() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 2);
    let manager = support::manager();
    let _tab = terminal(&lab, &manager).await;
    let reviewed = plan(&lab, &manager);
    manager.shared_jumps().close_all();
    eventually("it closes", || bastion.connections_alive() == 0).await;
    let _again = terminal(&lab, &manager).await;

    let options = approved(&reviewed);
    let refused = job::start(&manager, reviewed, options).err().unwrap();
    assert_eq!(
        refused.to_string(),
        "the connection to bastion.yaml that pre-flight counted on has changed since, so nothing was sent; plan the job again"
    );
    // Planned again, it goes over the new one.
    let plan = plan(&lab, &manager);
    let options = approved(&plan);
    all_done(&run(&manager, plan, options, WITHIN).await);
    assert_eq!(bastion.logins(), 2);
}

/// "Log in now" gives up when the pre-flight is closed, and says why it is
/// of no use to the job.
#[tokio::test]
async fn logging_in_now_can_be_given_up_and_says_why_it_does_not_help() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 1);
    let manager = support::manager();
    let before = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &before);
    let asked = tokio::time::timeout(SOON, login.next()).await.unwrap();
    assert!(
        matches!(asked, Some(JumpLoginEvent::Prompt(_))),
        "{asked:?}"
    );
    drop(login);
    eventually("it hangs up", || bastion.connections_alive() == 0).await;

    // A wrong password.
    let mut login = log_in(&lab, &manager, &before);
    match answered(&mut login, &[&[USERNAME, "wrong"]]).await {
        JumpLoginEvent::Failed(JumpLoginError::Open(OpenError::JumpHost { name, .. })) => {
            assert_eq!(name, "bastion.yaml");
        }
        other => panic!("{other:?}"),
    }

    // Its key trusted for this once.
    let unknown = SessionManager::new(KnownHosts::in_memory());
    let before = plan(&lab, &unknown);
    let mut login = log_in(&lab, &unknown, &before);
    let Some(JumpLoginEvent::HostKey(question)) = login.next().await else {
        panic!("its key is not known")
    };
    login
        .answers()
        .decide_host_key(question.id, HostKeyDecision::TrustOnce);
    match answered(&mut login, &[&[USERNAME, PASSWORD]]).await {
        JumpLoginEvent::Failed(error @ JumpLoginError::NotShared { .. }) => {
            assert!(error.to_string().contains("trust its host key"), "{error}");
        }
        other => panic!("{other:?}"),
    }
    eventually("it hangs up", || bastion.connections_alive() == 0).await;

    // Not shared at all.
    manager.shared_jumps().set_sharing(JumpSharing::never());
    let before = plan(&lab, &manager);
    assert!(!before.routes[0].can_log_in);
    let refused = before.log_in(&manager, &profiles(&lab, &manager), 0, 0);
    assert!(matches!(refused, Err(LogInError::NotSharing)));
}

/// The vault locked while it is asked: the login ends.
#[tokio::test]
async fn a_lock_ends_logging_in_now() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 1);
    let manager = support::manager();
    let before = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &before);
    login.next().await;
    manager.forget_logins();
    let ended = answered(&mut login, &[]).await;
    assert!(
        matches!(
            &ended,
            JumpLoginEvent::Failed(JumpLoginError::Open(OpenError::VaultLocked))
        ),
        "{ended:?}"
    );
    eventually("it hangs up", || bastion.connections_alive() == 0).await;
}

/// Where the connections are kept says nothing of what a job does: an
/// approval of an unattended run stands whether or not they are shared.
#[tokio::test]
async fn sharing_does_not_change_what_was_reviewed() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 2);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let own = lab.plan(&folder("Site"), &snippet("Size"));
    let shared = plan(&lab, &manager);
    assert_eq!(own.hosts.len(), 2);
    assert_eq!(own.review_digest(), shared.review_digest());
    assert_eq!(own.digest(), shared.digest());
    let debug = format!("{shared:?}");
    let folder = lab.root().to_string_lossy().replace('\\', "\\\\");
    assert!(!debug.contains(&folder), "the debug text names {folder}");
}

// ---- While it runs ----

/// With a stored login the job logs in to the bastion once, for all.
#[tokio::test]
async fn a_job_logs_in_to_its_bastion_once() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 12);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let plan = plan(&lab, &manager);
    assert!(plan.routes[0].can_log_in, "it might ask for a code");
    let options = approved(&plan);
    all_done(&run(&manager, plan, options, WITHIN).await);
    assert_eq!(bastion.logins(), 1);
}

/// The bastion wants a code after the stored password: one host finds out,
/// the others fail with what it was asked, and a tab that waited meanwhile
/// is asked and gets in.
#[tokio::test]
async fn a_bastion_that_asks_a_job_is_tried_once_and_a_waiting_tab_is_asked() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 20);
    lab.put(profile("bastion", OTP_USERNAME));
    let manager = support::manager();
    let plan = plan(&lab, &manager);
    let options = approved(&plan);
    bastion
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(300));
    let job = job::start(&manager, plan, options).unwrap();
    eventually("the job tries", || bastion.connections() == 1).await;
    let target = profiles(&lab, &manager)
        .profile_target(&HostId::new("Site/r01.yaml"))
        .unwrap();
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    until_connected(&manager, id, &mut events, &[&[ONE_TIME_CODE]]).await;

    let ran = support::jobs::follow(job, WITHIN, |_, _| {}).await;
    for host in &ran.report.hosts {
        let HostState::Failed { reason } = &host.state else {
            panic!("{}: {:?}", host.id, host.state)
        };
        assert!(reason.contains(CODE_QUESTION.trim()), "{reason}");
    }
    // The job's one attempt, and the tab's.
    assert_eq!(bastion.connections(), 2);
    assert_eq!(bastion.logins(), 1);
    assert_eq!(device.connections(), 1);
}

/// A stored password the bastion refuses is sent once, not once per host.
#[tokio::test]
async fn a_job_sends_a_refused_password_once() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 30);
    let mut wrong = profile("bastion", USERNAME);
    wrong.auth = enodix_core::credentials::ProfileAuth::Password {
        password: "wrong".into(),
    };
    lab.put(wrong);
    let manager = support::manager();
    let plan = plan(&lab, &manager);
    let options = JobOptions {
        parallel: 5,
        ..approved(&plan)
    };
    let ran = run(&manager, plan, options, WITHIN).await;
    for host in &ran.report.hosts {
        assert!(
            matches!(&host.state, HostState::Failed { reason } if reason.contains("bastion.yaml")),
            "{:?}",
            host.state
        );
    }
    assert_eq!(bastion.connections(), 1);
}

/// Starts a job of three hosts one at a time and calls `meanwhile` once the
/// first is done; each host's end.
async fn after_the_first(
    lab: &Lab,
    manager: &SessionManager,
    meanwhile: impl Fn(),
) -> Vec<HostState> {
    let plan = plan(lab, manager);
    assert_eq!(plan.hosts.len(), 3, "{:?}", plan.skipped);
    let options = JobOptions {
        parallel: 1,
        ..approved(&plan)
    };
    let job = job::start(manager, plan, options).unwrap();
    let mut done = false;
    let ran = support::jobs::follow(job, WITHIN, |_, event| {
        if let JobEvent::State {
            state: HostState::Done,
            ..
        } = event
        {
            if !std::mem::replace(&mut done, true) {
                meanwhile();
            }
        }
    })
    .await;
    ran.report
        .hosts
        .into_iter()
        .map(|host| host.state)
        .collect()
}

/// A job keeps its way in: a lock at lunch, or sharing turned off, does not
/// fail the hosts it had not reached.
#[tokio::test]
async fn a_running_job_goes_on_over_its_connection_after_a_lock() {
    type Change = fn(&SessionManager);
    let changes: [Change; 2] = [
        |manager| manager.shared_jumps().lock(),
        |manager| manager.shared_jumps().set_sharing(JumpSharing::never()),
    ];
    for change in changes {
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start_device("r1").await;
        let lab = behind(asking(&bastion), &device, 3);
        let manager = support::manager();
        let (tab, _events) = terminal(&lab, &manager).await;
        let ends = after_the_first(&lab, &manager, || {
            change(&manager);
            manager.close(tab).unwrap();
        })
        .await;
        assert_eq!(ends, vec![HostState::Done; 3]);
        assert_eq!(bastion.logins(), 1);
        eventually("it closes", || bastion.connections_alive() == 0).await;
    }
}

/// A job that outlasts the login of its jump host goes on over it: nobody is
/// there to log in again.
#[tokio::test]
async fn a_running_job_goes_on_past_the_longest_time_of_a_login() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 3);
    let manager = support::manager();
    let jumps = manager.shared_jumps();
    let (tab, _events) = terminal(&lab, &manager).await;
    let ends = after_the_first(&lab, &manager, || {
        // The login is that old from here on.
        jumps.set_sharing(JumpSharing {
            longest: Duration::ZERO,
            ..JumpSharing::default()
        });
        assert!(jumps.list().iter().all(|jump| jump.closing));
        manager.close(tab).unwrap();
    })
    .await;
    assert_eq!(ends, vec![HostState::Done; 3]);
    assert_eq!(bastion.logins(), 1);
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// Nor does it log in to a jump host beyond that one more than once: the
/// connection is the job's, though nobody else may use it.
#[tokio::test]
async fn a_job_past_that_time_logs_in_once_to_the_next_jump_host() {
    let outer = TestSshServer::start().await;
    let inner = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("outer.yaml", asking(&outer)),
        (
            "inner.yaml",
            format!("{}jump_host: outer.yaml\n", stored(&inner)),
        ),
        (
            "Site/r01.yaml",
            host(&device, "ios", "jump_host: outer.yaml\n"),
        ),
        (
            "Site/r02.yaml",
            host(&device, "ios", "jump_host: inner.yaml\n"),
        ),
        (
            "Site/r03.yaml",
            host(&device, "ios", "jump_host: inner.yaml\n"),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let jumps = manager.shared_jumps();
    let _tab = terminal(&lab, &manager).await;
    let ends = after_the_first(&lab, &manager, || {
        jumps.set_sharing(JumpSharing {
            longest: Duration::ZERO,
            ..JumpSharing::default()
        });
    })
    .await;
    assert_eq!(ends, vec![HostState::Done; 3]);
    assert_eq!((outer.logins(), inner.logins()), (1, 1));
}

/// What let the connection in was taken back: the job's next hosts do not go
/// over it, and have nobody to log in for them.
#[tokio::test]
async fn a_running_job_stops_using_a_connection_that_was_undone() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(asking(&bastion), &device, 3);
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    for server in [&bastion, &device] {
        known_hosts
            .remember("127.0.0.1", server.port(), server.host_key())
            .unwrap();
    }
    let manager = SessionManager::new(known_hosts);
    let _tab = terminal(&lab, &manager).await;
    let file = data.path().join(enodix_core::known_hosts::FILE_NAME);
    let key = bastion.host_key().to_openssh().unwrap();
    // Undone while the first host is on the device: whatever comes after it
    // looks at the file as it is now.
    device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let before = device.connections();
    let plan = plan(&lab, &manager);
    let options = JobOptions {
        parallel: 1,
        ..approved(&plan)
    };
    let job = job::start(&manager, plan, options).unwrap();
    eventually("the first host", || device.connections() == before + 1).await;
    let known = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{known}@revoked * {key}\n")).unwrap();
    let ran = support::jobs::follow(job, WITHIN, |_, _| {}).await;
    let ends: Vec<_> = ran.report.hosts.into_iter().map(|h| h.state).collect();
    assert_eq!(ends[0], HostState::Done);
    for end in &ends[1..] {
        assert!(
            matches!(end, HostState::Failed { reason } if reason.contains("revoked")),
            "{end:?}"
        );
    }
}

/// "Close shared connections" while a job runs: its other hosts fail saying
/// so, and it does not log in again, though it could.
#[tokio::test]
async fn closing_the_connections_bars_a_running_job_from_logging_in_again() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 3);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let ends = after_the_first(&lab, &manager, || {
        let ended = manager.shared_jumps().close_all();
        assert_eq!(ended.jobs, 1);
    })
    .await;
    assert_eq!(ends[0], HostState::Done);
    for end in &ends[1..] {
        assert!(
            matches!(end, HostState::Failed { reason } if reason.contains("you closed the shared connection")),
            "{end:?}"
        );
    }
    assert_eq!(bastion.logins(), 1);
}

/// Jobs that send and fetch a file go over it as well.
#[tokio::test]
async fn file_jobs_go_over_the_open_connection() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let served = TempDir::new().unwrap();
    device.serve_sftp(served.path());
    let lab = behind(asking(&bastion), &device, 2);
    let manager = support::manager();
    let _tab = terminal(&lab, &manager).await;

    let file = lab.temp.path().join("image.bin");
    std::fs::write(&file, b"an image").unwrap();
    let send = JobStep::SendFile {
        file: file.display().to_string(),
        destination: "/".into(),
        overwrite: true,
    };
    let plan = plan_of(&lab, &manager, &send);
    assert_eq!(plan.hosts.len(), 2, "{:?}", plan.skipped);
    let options = JobOptions {
        parallel: 1,
        ..approved(&plan)
    };
    all_done(&run(&manager, plan, options, WITHIN).await);
    let fetch = JobStep::FetchFile {
        path: "/image.bin".into(),
        folder: lab.folder("fetched").display().to_string(),
        overwrite: true,
    };
    let plan = plan_of(&lab, &manager, &fetch);
    let options = approved(&plan);
    all_done(&run(&manager, plan, options, WITHIN).await);
    assert_eq!(bastion.logins(), 1);
}

/// The backup on login of the very first session through a bastion that asks,
/// to a device with one channel per connection: its second connection goes
/// over the one just logged in to.
#[tokio::test]
async fn a_backup_on_login_goes_over_the_sessions_own_way_in() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    device.refuse_second_channel();
    let lab = Lab::new(&[
        ("bastion.yaml", asking(&bastion)),
        (
            "r1.yaml",
            host(
                &device,
                "ios",
                "jump_host: bastion.yaml\nbackup_on_login: true\n",
            ),
        ),
    ]);
    let manager = support::manager();
    let id = HostId::new("r1.yaml");
    let gate = LoginBackupGate::new(Approvals::in_memory());
    let configs = ConfigStore::new(lab.temp.path().join("configs"));
    let backup = LoginBackup::plan(
        &lab.workspace,
        &profiles(&lab, &manager),
        &id,
        SessionLogin::Profile,
        configs,
        &gate,
    )
    .unwrap();
    gate.approvals()
        .approve_login_backup(backup.key().clone())
        .unwrap();
    let target = profiles(&lab, &manager).profile_target(&id).unwrap();
    let options = OpenOptions {
        when_connected: Some(Arc::new(backup)),
        ..OpenOptions::default()
    };
    let (session, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    until_connected(&manager, session, &mut events, &[&[USERNAME, PASSWORD]]).await;
    let outcome = tokio::time::timeout(WITHIN, async {
        loop {
            match events.next().await.unwrap() {
                SessionEvent::Backup(LoginBackupOutcome::Started) => {}
                SessionEvent::Backup(outcome) => return outcome,
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(
        matches!(outcome, LoginBackupOutcome::Saved { .. }),
        "{outcome:?}"
    );
    assert_eq!(bastion.logins(), 1);
    assert_eq!(device.connections(), 2);
}

/// The jump host's profile is deleted while a job runs: its next hosts leave
/// the connection. The job logs in again with the login it was started with,
/// once and for itself alone; where that takes a code, they fail.
#[tokio::test]
async fn a_job_logs_in_for_itself_once_its_jump_hosts_profile_is_gone() {
    for (user, asks) in [(USERNAME, false), (OTP_USERNAME, true)] {
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start_device("r1").await;
        let lab = behind(stored(&bastion), &device, 4);
        lab.put(profile("bastion", user));
        let manager = support::manager();
        let shown = plan(&lab, &manager);
        let mut login = log_in(&lab, &manager, &shown);
        let codes: &[&[&str]] = if asks { &[&[ONE_TIME_CODE]] } else { &[] };
        let ended = answered(&mut login, codes).await;
        assert!(matches!(ended, JumpLoginEvent::LoggedIn), "{ended:?}");
        drop(shown);

        // Deleted while the first host is on the device.
        device
            .quirks()
            .pause_at(Stage::Login, Duration::from_millis(500));
        let plan = plan(&lab, &manager);
        let options = JobOptions {
            parallel: 1,
            ..approved(&plan)
        };
        let job = job::start(&manager, plan, options).unwrap();
        eventually("the first host", || device.connections() == 1).await;
        profiles(&lab, &manager).delete("bastion").unwrap();
        let ran = support::jobs::follow(job, WITHIN, |_, event| {
            let left = matches!(
                event,
                JobEvent::State {
                    state: HostState::Done,
                    ..
                }
            );
            let kept = manager.shared_jumps().list();
            assert!(!left || kept.iter().all(|jump| jump.closing), "{kept:?}");
        })
        .await;
        let ends: Vec<_> = ran.report.hosts.into_iter().map(|h| h.state).collect();
        assert_eq!(ends[0], HostState::Done);
        if asks {
            for end in &ends[1..] {
                assert!(
                    matches!(end, HostState::Failed { reason } if reason.contains("never answers")),
                    "{end:?}"
                );
            }
        } else {
            assert_eq!(ends, vec![HostState::Done; 4]);
            assert_eq!(bastion.logins(), 2);
        }
        // At once, not after the grace time.
        eventually("it closes", || bastion.connections_alive() == 0).await;
    }
}

/// The profile is deleted while a job's first login is under way. That one is
/// its host's alone; the others, which waited for it, share the next, made with
/// the login the job was started with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hosts_that_waited_share_one_login_with_a_profile_that_is_gone() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 8);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let plan = plan(&lab, &manager);
    bastion
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let options = JobOptions {
        parallel: 8,
        ..approved(&plan)
    };
    let job = job::start(&manager, plan, options).unwrap();
    eventually("the login", || bastion.connections() == 1).await;
    profiles(&lab, &manager).delete("bastion").unwrap();
    let ran = support::jobs::follow(job, WITHIN, |_, _| {}).await;
    all_done(&ran);
    assert_eq!(bastion.logins(), 2);
    eventually("it closes", || bastion.connections_alive() == 0).await;
}

/// A bastion with a stored login that carries three sessions for each
/// connection: a job logs in as often as its hosts need, whoever has a tab
/// open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_logs_in_again_when_the_open_connection_is_full() {
    for tab_open in [true, false] {
        let bastion = TestSshServer::start().await;
        let device = TestSshServer::start_device("r1").await;
        bastion.quirks().most_forwards(3);
        device
            .quirks()
            .pause_at(Stage::Login, Duration::from_millis(500));
        let lab = behind(stored(&bastion), &device, 10);
        lab.put(profile("bastion", USERNAME));
        let manager = support::manager();
        let _tab = match tab_open {
            true => Some(terminal(&lab, &manager).await),
            false => None,
        };
        let plan = plan(&lab, &manager);
        let options = JobOptions {
            parallel: 10,
            ..approved(&plan)
        };
        all_done(&run(&manager, plan, options, WITHIN).await);
        assert_eq!(bastion.logins(), 4, "a tab open: {tab_open}");
    }
}

/// The same where somebody answered the login: nobody would now, so the job
/// keeps to the connection it has, full or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_does_not_log_in_again_where_that_takes_a_person() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let lab = behind(stored(&bastion), &device, 3);
    lab.put(profile("bastion", OTP_USERNAME));
    let manager = support::manager();
    let shown = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &shown);
    let ended = answered(&mut login, &[&[ONE_TIME_CODE]]).await;
    assert!(matches!(ended, JumpLoginEvent::LoggedIn), "{ended:?}");
    bastion.quirks().most_forwards(1);
    device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let plan = plan(&lab, &manager);
    let options = JobOptions {
        parallel: 3,
        ..approved(&plan)
    };
    let ran = run(&manager, plan, options, WITHIN).await;
    let ends: Vec<_> = ran.report.hosts.into_iter().map(|h| h.state).collect();
    let done = ends.iter().filter(|end| **end == HostState::Done).count();
    assert_eq!(done, 1, "{ends:?}");
    for end in ends.iter().filter(|end| **end != HostState::Done) {
        assert!(
            matches!(end, HostState::Failed { reason } if reason.contains("ResourceShortage")),
            "{end:?}"
        );
    }
    assert_eq!(bastion.connections(), 1);
}

/// "Log in now" for a jump host behind one that opens no more channels on
/// the open connection logs in to that one again by itself.
#[tokio::test]
async fn logging_in_now_gets_past_a_jump_host_that_is_full() {
    let outer = TestSshServer::start().await;
    let inner = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    outer.quirks().most_forwards(1);
    let lab = Lab::new(&[
        ("outer.yaml", stored(&outer)),
        (
            "inner.yaml",
            format!("{}jump_host: outer.yaml\n", asking(&inner)),
        ),
        ("near.yaml", host(&device, "ios", "jump_host: outer.yaml\n")),
        (
            "Site/r01.yaml",
            host(&device, "ios", "jump_host: inner.yaml\n"),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(profile("bastion", USERNAME));
    let manager = support::manager();
    let target = profiles(&lab, &manager)
        .profile_target(&HostId::new("near.yaml"))
        .unwrap();
    let (tab, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    until_connected(&manager, tab, &mut events, &[]).await;
    let plan = plan(&lab, &manager);
    let mut login = log_in(&lab, &manager, &plan);
    let ended = answered(&mut login, &[&[USERNAME, PASSWORD]]).await;
    assert!(matches!(ended, JumpLoginEvent::LoggedIn), "{ended:?}");
    assert_eq!((outer.logins(), inner.logins()), (2, 1));
}
