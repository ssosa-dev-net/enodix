//! One host tries a stored password first (#488): a job, a schedule or many
//! tabs opened at once send a wrong password to one host, not to all of
//! them, since every host counts against the same shared account. The hosts
//! that were held say so, and a right password still lets as many in at once
//! as before.

mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, FixedOffset, Local};
use enodix_core::credentials::{
    AuthDraft, CredentialProfile, LoginPlaces, ProfileAuth, ProfileDraft, Profiles,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    HostState, JobEvent, JobOptions, JobPlan, JobStep, JobTarget, ProfileLogin,
};
use enodix_core::session::{
    CloseReason, HeldLogin, JumpUse, LoginMethods, OpenError, OpenOptions, SessionEvent,
    SessionEvents, SessionManager, SessionState, SessionTarget, SshAuth, SshTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use support::jobs::{folder, host, host_at, run, snippet, Lab, Ran};
use support::raw::RawDevice;
use support::telnet::{TestTelnetServer, ENABLE_SECRET};
use support::{
    known_hosts, output_ending_with, Misbehaviour, Stage, TestSshServer, ASKED_USERNAME, PASSWORD,
    USERNAME,
};

/// Long enough for any of these jobs.
const WITHIN: Duration = Duration::from_secs(60);
const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WRONG: &str = "last month's password";

/// The profile `lab` with `password`.
fn with_password(username: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: "lab".into(),
        username: username.into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: None,
    }
}

/// `count` hosts, all of them `device`, and the snippet `Check`, which takes
/// a moment on each.
fn site(device: &TestSshServer, count: usize) -> Lab {
    let mut files = vec![(
        "_snippets.yaml".to_string(),
        "Check: pause 400\n".to_string(),
    )];
    for n in 1..=count {
        files.push((format!("Site/r{n:02}.yaml"), host(device, "frr", "")));
    }
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    Lab::new(&files)
}

/// The logins `device` saw with a password that was wrong, or was sent at
/// least: over either method.
fn sent_to(device: &TestSshServer) -> usize {
    device.quirks().password_attempts() + device.quirks().interactive_attempts()
}

/// The names of the hosts in each of the states: failed, not tried, done.
fn outcome(ran: &Ran) -> (Vec<&str>, Vec<&str>, Vec<&str>) {
    let of = |wanted: fn(&HostState) -> bool| -> Vec<&str> {
        ran.report
            .hosts
            .iter()
            .filter(|host| wanted(&host.state))
            .map(|host| host.name.as_str())
            .collect()
    };
    (
        of(|state| matches!(state, HostState::Failed { .. })),
        of(|state| matches!(state, HostState::NotTried { .. })),
        of(|state| matches!(state, HostState::Done | HostState::AlreadyThere)),
    )
}

/// Checks that one host failed and every other was not tried because of it.
fn one_refused_and_the_rest_not_tried(ran: &Ran) {
    let (failed, not_tried, done) = outcome(ran);
    let [refused] = failed[..] else {
        panic!("one host failed: {failed:?}, {:?}", ran.report.hosts);
    };
    assert!(done.is_empty(), "{done:?}");
    assert_eq!(not_tried.len(), ran.report.hosts.len() - 1);
    for host in &ran.report.hosts {
        if let HostState::NotTried { reason } = &host.state {
            assert_eq!(*reason, format!("{refused} refused the password"));
        }
    }
}

async fn run_check(manager: &SessionManager, lab: &Lab, options: JobOptions) -> Ran {
    let plan = lab.plan(&folder("Site"), &snippet("Check"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    run(manager, plan, options, WITHIN).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_reaches_one_of_forty_hosts() {
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&device, 40);
    lab.put(with_password(USERNAME, WRONG));

    let options = JobOptions::default();
    assert_eq!(options.parallel, 10);
    let ran = run_check(&support::manager(), &lab, options).await;

    one_refused_and_the_rest_not_tried(&ran);
    assert!(sent_to(&device) <= 2, "{} wrong logins", sent_to(&device));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_a_device_asks_for_itself_goes_to_one_host_too() {
    // It refuses the password method and then asks its own question.
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&device, 40);
    lab.put(with_password(ASKED_USERNAME, WRONG));

    let ran = run_check(&support::manager(), &lab, JobOptions::default()).await;

    one_refused_and_the_rest_not_tried(&ran);
    assert_eq!(device.quirks().password_attempts(), 1);
    assert_eq!(device.quirks().interactive_answers(), [WRONG]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_right_password_lets_ten_in_at_once_after_the_first() {
    let device = TestSshServer::start_device("r1").await;
    device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(300));
    let lab = site(&device, 40);
    let plan = lab.plan(&folder("Site"), &snippet("Check"));

    let manager = support::manager();
    let job = enodix_core::job::start(&manager, plan, JobOptions::default()).unwrap();
    let mut first = true;
    let ran = support::jobs::follow(job, WITHIN, |_, event| {
        let running = matches!(
            event,
            enodix_core::job::JobEvent::State {
                state: HostState::Running,
                ..
            }
        );
        if running && std::mem::take(&mut first) {
            assert_eq!(device.quirks().password_attempts(), 1, "one went first");
        }
    })
    .await;

    let (_, _, done) = outcome(&ran);
    assert_eq!(done.len(), 40, "{:?}", ran.report.hosts);
    assert_eq!(device.most_connections_open(), 10);
    assert_eq!(device.quirks().password_attempts(), 40);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_only_asks_itself_still_works_in_a_job() {
    // #123: it offers both methods and accepts keyboard-interactive alone.
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&device, 12);
    lab.put(with_password(ASKED_USERNAME, PASSWORD));
    let manager = support::manager();

    let ran = run_check(&manager, &lab, JobOptions::default()).await;
    let (_, _, done) = outcome(&ran);
    assert_eq!(done.len(), 12, "{:?}", ran.report.hosts);
    assert!(device.quirks().password_attempts() >= 1);

    // From then on the password goes the way that worked, and once.
    let before = device.quirks().password_attempts();
    device.quirks().interactive_answers();
    let ran = run_check(&manager, &lab, JobOptions::default()).await;
    let (_, _, done) = outcome(&ran);
    assert_eq!(done.len(), 12, "{:?}", ran.report.hosts);
    assert_eq!(device.quirks().password_attempts(), before);
    assert_eq!(device.quirks().interactive_answers().len(), 12);
}

/// `r01`, whose own account has another password, and the devices that take
/// the profile's.
async fn a_stranger_among(count: usize) -> (TestSshServer, Vec<TestSshServer>, Lab) {
    let stranger = TestSshServer::start_device("r01").await;
    stranger.quirks().refuse_password_method();
    let mut devices = Vec::new();
    let mut files = vec![
        ("_snippets.yaml".to_string(), "Check: echo ok\n".to_string()),
        ("Site/r01.yaml".into(), host(&stranger, "frr", "")),
    ];
    for n in 2..=count {
        let device = TestSshServer::start_device(&format!("r{n:02}")).await;
        files.push((format!("Site/r{n:02}.yaml"), host(&device, "frr", "")));
        devices.push(device);
    }
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    let lab = Lab::new(&files);
    (stranger, devices, lab)
}

#[tokio::test]
async fn going_on_anyway_tries_every_host_and_the_next_run_needs_no_yes() {
    let (_stranger, devices, lab) = a_stranger_among(4).await;
    let manager = support::manager();
    let one_at_a_time = JobOptions {
        parallel: 1,
        ..JobOptions::default()
    };

    let ran = run_check(&manager, &lab, one_at_a_time.clone()).await;
    one_refused_and_the_rest_not_tried(&ran);
    assert_eq!(devices.iter().map(sent_to).sum::<usize>(), 0);

    let anyway = JobOptions {
        go_on_anyway: true,
        ..one_at_a_time.clone()
    };
    let ran = run_check(&manager, &lab, anyway).await;
    let (failed, not_tried, done) = outcome(&ran);
    assert_eq!(failed, ["r01"]);
    assert!(not_tried.is_empty(), "{not_tried:?}");
    assert_eq!(done, ["r02", "r03", "r04"]);

    // Those whose login worked go first now, whatever the plan's order.
    let ran = run_check(&manager, &lab, one_at_a_time).await;
    let (failed, not_tried, done) = outcome(&ran);
    assert_eq!(failed, ["r01"]);
    assert!(not_tried.is_empty(), "{not_tried:?}");
    assert_eq!(done, ["r02", "r03", "r04"]);
    let names: Vec<&str> = ran.report.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["r01", "r02", "r03", "r04"], "still in plan order");
}

#[tokio::test]
async fn the_hosts_that_work_are_remembered_from_one_run_of_the_app_to_the_next() {
    let (_stranger, _devices, lab) = a_stranger_among(3).await;
    let data = lab.folder("data");
    let started = || {
        SessionManager::new(known_hosts()).with_login_methods(LoginMethods::in_data_folder(&data))
    };
    let anyway = JobOptions {
        go_on_anyway: true,
        ..JobOptions::default()
    };
    run_check(&started(), &lab, anyway).await;
    // It is written in the background.
    let file = data.join(enodix_core::session::LOGIN_METHODS_FILE);
    let until = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&file).is_ok_and(|text| text.matches("password").count() >= 2) {
        assert!(Instant::now() < until, "nothing kept");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let ran = run_check(&started(), &lab, JobOptions::default()).await;
    let (failed, not_tried, done) = outcome(&ran);
    assert_eq!(failed, ["r01"]);
    assert!(not_tried.is_empty(), "{not_tried:?}");
    assert_eq!(done, ["r02", "r03"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_is_typed_at_one_telnet_login() {
    let device = TestTelnetServer::start().await;
    let telnet = host_at(
        device.port(),
        "ios",
        "protocol: telnet\nanswer_login: true\n",
    );
    let mut files = vec![("_snippets.yaml", "Check: size\n".to_string())];
    for path in [
        "Site/r1.yaml",
        "Site/r2.yaml",
        "Site/r3.yaml",
        "Site/r4.yaml",
    ] {
        files.push((path, telnet.clone()));
    }
    let lab = Lab::new(&files);
    lab.put(with_password(USERNAME, WRONG));
    let manager = support::manager();

    // The one that tries it is asked again, and then waits for a prompt.
    let options = JobOptions {
        command_timeout: Duration::from_secs(3),
        ..JobOptions::default()
    };
    let ran = run_check(&manager, &lab, options).await;
    let (failed, not_tried, _) = outcome(&ran);
    assert_eq!(failed.len(), 1, "{:?}", ran.report.hosts);
    assert_eq!(not_tried.len(), 3, "{:?}", ran.report.hosts);
    let HostState::NotTried { reason } = ran.state(&format!("Site/{}.yaml", not_tried[0])) else {
        unreachable!()
    };
    assert_eq!(*reason, format!("{} refused the password", failed[0]));
    assert_eq!(device.logins(), [(USERNAME.to_string(), WRONG.to_string())]);

    // The right one lets them all in.
    lab.put(CredentialProfile {
        name: "lab".into(),
        username: USERNAME.into(),
        auth: ProfileAuth::Password {
            password: PASSWORD.into(),
        },
        enable_secret: Some(ENABLE_SECRET.into()),
    });
    let ran = run_check(&manager, &lab, JobOptions::default()).await;
    let (_, _, done) = outcome(&ran);
    assert_eq!(done.len(), 4, "{:?}", ran.report.hosts);
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_and_fetching_a_file_hold_the_rest_too() {
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&device, 8);
    lab.put(with_password(USERNAME, WRONG));
    let file = lab.folder("files").join("image.bin");
    std::fs::write(&file, b"an image").unwrap();
    let send = JobStep::SendFile {
        file: file.display().to_string(),
        destination: "/image.bin".into(),
        overwrite: false,
    };
    let fetch = JobStep::FetchFile {
        path: "/image.bin".into(),
        folder: lab.folder("fetched").display().to_string(),
        overwrite: false,
    };
    for step in [send, fetch] {
        let before = sent_to(&device);
        let plan = lab.plan(&folder("Site"), &step);
        assert_eq!(plan.hosts.len(), 8, "{:?}", plan.skipped);
        let ran = run(&support::manager(), plan, JobOptions::default(), WITHIN).await;
        one_refused_and_the_rest_not_tried(&ran);
        assert!(sent_to(&device) - before <= 2);
    }
}

/// Runs the snippet on `target` as `options` say, kept in `runs`, and gives
/// the plan's profiles held for the next one.
async fn kept(
    manager: &SessionManager,
    lab: &Lab,
    runs: &RunStore,
    target: &JobTarget,
    options: JobOptions,
) -> Ran {
    // As the app plans it: the logins of jump hosts have their profiles.
    let profiles =
        Profiles::new(&lab.store, &lab.workspace).with_shared_jumps(&manager.shared_jumps());
    let plan =
        enodix_core::job::plan(&lab.workspace, &profiles, target, &snippet("Check")).unwrap();
    let mut recorder = runs.begin(&lab.id(), target, &plan).unwrap();
    let job = enodix_core::job::start(manager, plan, options).unwrap();
    let mut ran =
        support::jobs::follow(job, WITHIN, |_, event| recorder.record(event).unwrap()).await;
    ran.events.clear();
    ran
}

#[tokio::test]
async fn a_schedule_is_held_after_a_refusal_until_something_is_done_about_it() {
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&device, 3);
    lab.put(with_password(USERNAME, WRONG));
    let runs = RunStore::new(lab.folder("runs"));
    let places = LoginPlaces::in_memory();
    let profiles = || Profiles::new(&lab.store, &lab.workspace).with_places(places.clone());
    let manager = support::manager();
    let site = folder("Site");
    let held = |plan: &JobPlan| {
        let profiles = profiles();
        runs.held_logins(
            &lab.id(),
            &site,
            &snippet("Check"),
            &plan.login_profiles(),
            |name| profiles.changed_at(name),
        )
    };
    let plan = lab.plan(&site, &snippet("Check"));
    assert_eq!(
        plan.login_profiles(),
        BTreeMap::from([("lab".to_string(), true)])
    );
    assert_eq!(held(&plan), []);

    // The first night: one host finds out.
    let ran = kept(&manager, &lab, &runs, &site, JobOptions::default()).await;
    one_refused_and_the_rest_not_tried(&ran);
    let refused = outcome(&ran).0[0].to_string();
    let [ProfileLogin {
        profile,
        refused: Some(login),
        ..
    }] = &ran.report.logins[..]
    else {
        panic!("{:?}", ran.report.logins);
    };
    assert_eq!((profile.as_str(), &login.host), ("lab", &refused));

    // The second and the third: no host is logged in to at all.
    let sent = sent_to(&device);
    for _ in 0..2 {
        let logins = held(&plan);
        assert_eq!(logins.len(), 1);
        let options = JobOptions {
            held_logins: logins,
            ..JobOptions::default()
        };
        let ran = kept(&manager, &lab, &runs, &site, options).await;
        assert_eq!(outcome(&ran).1.len(), 3, "{:?}", ran.report.hosts);
        let HostState::NotTried { reason } = ran.state("Site/r01.yaml") else {
            unreachable!()
        };
        assert!(
            reason.starts_with(&format!("{refused} refused the password on 20"))
                && reason.contains("the profile lab was not changed since"),
            "{reason}"
        );
        assert_eq!(sent_to(&device), sent);
    }

    // Another job's schedule is not held by it.
    let other = runs.held_logins(
        &lab.id(),
        &folder(""),
        &snippet("Check"),
        &plan.login_profiles(),
        |_| None,
    );
    assert_eq!(other, []);

    // The profile is changed: it runs again.
    tokio::time::sleep(Duration::from_millis(5)).await;
    profiles()
        .save(
            Some("lab"),
            &ProfileDraft {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: AuthDraft::Password {
                    password: Some(PASSWORD.into()),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    assert_eq!(held(&plan), []);
}

#[tokio::test]
async fn a_schedule_goes_on_once_the_job_was_let_in_by_hand() {
    let (stranger, _devices, lab) = a_stranger_among(3).await;
    let runs = RunStore::new(lab.folder("runs"));
    let manager = support::manager();
    let site = folder("Site");
    let held = || {
        runs.held_logins(
            &lab.id(),
            &site,
            &snippet("Check"),
            &BTreeMap::from([("lab".to_string(), true)]),
            |_| None,
        )
    };
    let one_at_a_time = JobOptions {
        parallel: 1,
        ..JobOptions::default()
    };
    kept(&manager, &lab, &runs, &site, one_at_a_time).await;
    assert_eq!(held().len(), 1);

    // The hosts that were not tried, by hand.
    let rest = JobTarget::Hosts {
        ids: vec![HostId::new("Site/r02.yaml"), HostId::new("Site/r03.yaml")],
    };
    let ran = kept(&manager, &lab, &runs, &rest, JobOptions::default()).await;
    assert_eq!(outcome(&ran).2, ["r02", "r03"]);
    assert_eq!(held(), []);

    // The next night r01 fails alone.
    let ran = kept(&manager, &lab, &runs, &site, JobOptions::default()).await;
    assert_eq!(outcome(&ran).0, ["r01"]);
    assert_eq!(outcome(&ran).2, ["r02", "r03"]);
    assert!(sent_to(&stranger) <= 4);
}

/// What holds the next scheduled run of `Check` on the folder `Site`, whose
/// profile was changed at `changed`.
fn held_next(lab: &Lab, runs: &RunStore, changed: Option<DateTime<FixedOffset>>) -> Vec<HeldLogin> {
    runs.held_logins(
        &lab.id(),
        &folder("Site"),
        &snippet("Check"),
        &BTreeMap::from([("lab".to_string(), true)]),
        |_| changed,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_is_held_once_two_devices_hung_up_on_the_password() {
    // #622: they drop the connection instead of refusing it.
    let device = TestSshServer::start_device("r1").await;
    device
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let lab = site(&device, 4);
    let runs = RunStore::new(lab.folder("runs"));
    let manager = support::manager();
    let site = folder("Site");
    let before = Local::now().fixed_offset();

    // The first night: two hosts find out.
    let ran = kept(&manager, &lab, &runs, &site, JobOptions::default()).await;
    let (failed, not_tried, _) = outcome(&ran);
    assert_eq!(
        (failed.len(), not_tried.len()),
        (2, 2),
        "{:?}",
        ran.report.hosts
    );
    let of = |host: &str| format!("Site/{host}.yaml");
    let HostState::NotTried { reason } = ran.state(&of(not_tried[0])) else {
        unreachable!()
    };
    let hosts = reason
        .strip_suffix(" did not say whether the password is right")
        .unwrap_or_else(|| panic!("{reason}"));
    for host in &failed {
        assert!(hosts.contains(host), "{hosts}: {failed:?}");
    }
    assert_eq!(device.quirks().passwords_sent(), 2);

    // The second and the third: no host is logged in to at all.
    for _ in 0..2 {
        let held = held_next(&lab, &runs, None);
        assert_eq!(held.len(), 1);
        assert!(held[0].unanswered);
        assert_eq!((held[0].profile.as_str(), &*held[0].host), ("lab", hosts));
        let options = JobOptions {
            held_logins: held,
            ..JobOptions::default()
        };
        let ran = kept(&manager, &lab, &runs, &site, options).await;
        assert_eq!(outcome(&ran).1.len(), 4, "{:?}", ran.report.hosts);
        let HostState::NotTried { reason } = ran.state("Site/r01.yaml") else {
            unreachable!()
        };
        assert!(
            reason.starts_with(&format!("{hosts} did not say on 20"))
                && reason.contains("the profile lab was not changed since"),
            "{reason}"
        );
        assert_eq!(device.quirks().passwords_sent(), 2);
    }

    // A profile changed since lets it go on, and one changed before does not.
    let now = Local::now().fixed_offset();
    assert_eq!(held_next(&lab, &runs, Some(now)), []);
    assert_eq!(held_next(&lab, &runs, Some(before)).len(), 1);

    // So does a run by hand that is let in.
    device
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(1));
    let ran = kept(&manager, &lab, &runs, &site, JobOptions::default()).await;
    assert_eq!(outcome(&ran).2.len(), 4, "{:?}", ran.report.hosts);
    assert_eq!(held_next(&lab, &runs, None), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_device_that_hangs_up_holds_no_schedule() {
    let device = TestSshServer::start_device("r1").await;
    device
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let lab = site(&device, 1);
    let runs = RunStore::new(lab.folder("runs"));
    let manager = support::manager();
    let ran = kept(
        &manager,
        &lab,
        &runs,
        &folder("Site"),
        JobOptions::default(),
    )
    .await;
    assert_eq!(outcome(&ran).0, ["r01"]);
    assert_eq!(device.quirks().passwords_sent(), 1);
    assert_eq!(ran.report.logins, []);
    assert_eq!(held_next(&lab, &runs, None), []);
}

/// Consoles that ask for a login and answer it with `after`, and then each
/// line with `prompt`; the workspace they are in, as `Site/r1`, `Site/r2`, …
async fn consoles(count: usize, after: &[u8], prompt: &[u8]) -> (Vec<RawDevice>, Lab) {
    let shown = [after, prompt].concat();
    let next = [b"\r\n", prompt].concat();
    let mut answers: Vec<&[u8]> = vec![b"\r\nPassword: ", &shown];
    answers.extend([&next[..]; 6]);
    let mut devices = Vec::new();
    let mut files = vec![("_snippets.yaml".to_string(), "Check: size\n".to_string())];
    for n in 1..=count {
        let device = RawDevice::answering(b"\r\nUsername: ", &answers).await;
        let more = "protocol: telnet\nanswer_login: true\n";
        files.push((
            format!("Site/r{n}.yaml"),
            host_at(device.port(), "ios", more),
        ));
        devices.push(device);
    }
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    (devices, Lab::new(&files))
}

/// Consoles that show so much after the password that the session no longer
/// looks for their prompt, and the job still finds it (#622).
#[tokio::test(flavor = "multi_thread")]
async fn consoles_that_let_the_job_in_late_hold_no_schedule() {
    let line = [&[b'='; 78][..], b"\r\n"].concat();
    for prompt in [&b"r1#"[..], b"<HUAWEI>"] {
        let (_devices, lab) = consoles(2, &line.repeat(500), prompt).await;
        lab.put(with_password(USERNAME, PASSWORD));
        let runs = RunStore::new(lab.folder("runs"));
        let site = folder("Site");
        let options = JobOptions::default();
        let ran = kept(&support::manager(), &lab, &runs, &site, options).await;
        assert_eq!(outcome(&ran).2.len(), 2, "{:?}", ran.report.hosts);
        let logins = &ran.report.logins;
        assert_eq!(logins.len(), 1, "{logins:?}");
        assert_eq!(logins[0].refused, None);
        assert_eq!(held_next(&lab, &runs, None), []);
    }
}

/// The job goes on at a line that ends as a prompt does, but the device
/// refused the password before it: that lets nobody else send it (#622).
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_after_a_refusal_lets_no_other_console_try() {
    let (devices, lab) = consoles(5, b"\r\nAccess denied\r\n", b"<HUAWEI>").await;
    lab.put(with_password(USERNAME, WRONG));
    let runs = RunStore::new(lab.folder("runs"));
    let site = folder("Site");
    let ran = kept(
        &support::manager(),
        &lab,
        &runs,
        &site,
        JobOptions::default(),
    )
    .await;
    assert_eq!(outcome(&ran).1.len(), 3, "{:?}", ran.report.hosts);
    let got_it = |device: &&RawDevice| {
        let received = device.received();
        received
            .windows(WRONG.len())
            .any(|bytes| bytes == WRONG.as_bytes())
    };
    assert_eq!(devices.iter().filter(got_it).count(), 2);
    assert_eq!(held_next(&lab, &runs, None).len(), 1);
}

/// The refusal may stand on the line of the prompt itself (#658).
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_on_the_prompts_own_line_goes_to_no_other_console() {
    let (devices, lab) = consoles(5, b"\r\n", b"Access denied. Retry>").await;
    lab.put(with_password(USERNAME, WRONG));
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    let ran = run_check(&support::manager(), &lab, options).await;
    assert_eq!(outcome(&ran).1.len(), 4, "{:?}", ran.report.hosts);
    let sent = |device: &&RawDevice| {
        let received = device.received();
        received
            .windows(WRONG.len())
            .any(|bytes| bytes == WRONG.as_bytes())
    };
    assert_eq!(devices.iter().filter(sent).count(), 1);
}

/// A device that ends the connection as there were too many failures has
/// refused the password, and not only hung up on it (#658).
#[tokio::test(flavor = "multi_thread")]
async fn too_many_authentication_failures_are_a_refusal() {
    // The request that asks which methods there are is the one allowed.
    let device = TestSshServer::start_tuned(|config| config.max_auth_attempts = 1).await;
    let lab = site(&device, 4);
    lab.put(with_password(USERNAME, WRONG));
    let runs = RunStore::new(lab.folder("runs"));
    let site = folder("Site");
    let options = JobOptions::default();
    let ran = kept(&support::manager(), &lab, &runs, &site, options).await;
    one_refused_and_the_rest_not_tried(&ran);
    let refused = ran.report.hosts.iter().find_map(|host| match &host.state {
        HostState::Failed { reason } => Some(reason.as_str()),
        _ => None,
    });
    let refused = refused.expect("one failed");
    assert!(
        refused.contains("Too many authentication attempts"),
        "{refused}"
    );
    let held = held_next(&lab, &runs, None);
    assert_eq!(held.len(), 1);
    assert!(!held[0].unanswered);
}

/// The jump host in front of a device that refused the password accepts it in
/// a later run, in which the device says nothing of it (#658).
#[tokio::test(flavor = "multi_thread")]
async fn a_jump_host_that_lets_in_lets_go_no_schedule_a_device_holds() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    device.quirks().refuse_password_method();
    let jump = format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
        bastion.port()
    );
    let lab = Lab::new(&[
        ("_snippets.yaml", "Check: echo ok\n".to_string()),
        ("b1.yaml", jump),
        ("Site/r1.yaml", host(&device, "frr", "jump_host: b1.yaml\n")),
    ]);
    let runs = RunStore::new(lab.folder("runs"));
    let site = folder("Site");
    let options = JobOptions::default();
    let ran = kept(&support::manager(), &lab, &runs, &site, options.clone()).await;
    assert_eq!(outcome(&ran).0, ["r1"], "{:?}", ran.report.hosts);
    let held = held_next(&lab, &runs, None);
    assert_eq!(held.len(), 1);
    assert!(held[0].by_device);

    device
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    // Another start of the app: no connection to the jump host is open yet.
    let ran = kept(&support::manager(), &lab, &runs, &site, options).await;
    assert!(ran.report.logins[0].by_jump_host, "{:?}", ran.report.logins);
    assert_eq!(held_next(&lab, &runs, None), held);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_holds_no_schedule() {
    // Every host is tried, and none has answered yet.
    let device = TestSshServer::start_device("r1").await;
    device
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Stall);
    let lab = site(&device, 3);
    let runs = RunStore::new(lab.folder("runs"));
    let site = folder("Site");
    let plan = lab.plan(&site, &snippet("Check"));
    let mut recorder = runs.begin(&lab.id(), &site, &plan).unwrap();
    let options = JobOptions {
        go_on_anyway: true,
        ..JobOptions::default()
    };
    let mut job = enodix_core::job::start(&support::manager(), plan, options).unwrap();
    let ended = async {
        while device.quirks().passwords_sent() < 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        job.cancel();
        loop {
            let event = job.next().await.expect("the job goes on");
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(report) = event {
                return report;
            }
        }
    };
    let report = tokio::time::timeout(WITHIN, ended).await.expect("it ends");
    assert_eq!(report.logins, []);
    assert_eq!(held_next(&lab, &runs, None), []);
}

/// Follows a session until it is connected or closed.
async fn settled(events: &mut SessionEvents) -> SessionState {
    let settling = async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::State(SessionState::Connecting) => {}
                SessionEvent::State(state) => return state,
                SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
                _ => {}
            }
        }
    };
    tokio::time::timeout(WITHIN, settling)
        .await
        .expect("it settles")
}

/// Opens `count` tabs on `device` that the user asked for in one go.
fn open_together(
    manager: &SessionManager,
    device: &TestSshServer,
    password: &str,
    count: usize,
) -> Vec<SessionEvents> {
    let asked = SystemTime::now();
    (0..count)
        .map(|_| {
            let target = SshTarget {
                auth: SshAuth::Password(password.into()),
                ..device.target()
            };
            let options = OpenOptions {
                jumps: JumpUse::default().together(asked),
                ..OpenOptions::default()
            };
            manager
                .open_with(SessionTarget::Ssh(target), SIZE, options)
                .1
        })
        .collect()
}

#[tokio::test]
async fn many_tabs_opened_at_once_send_a_wrong_password_once() {
    let device = TestSshServer::start().await;
    let manager = support::manager();
    let mut refused = 0;
    let mut not_tried = 0;
    for mut events in open_together(&manager, &device, WRONG, 12) {
        let state = settled(&mut events).await;
        let SessionState::Closed(CloseReason::Failed(error)) = &state else {
            panic!("{state:?}");
        };
        match error {
            OpenError::NotTried(why) => {
                assert!(why.refused);
                assert_eq!(
                    error.to_string(),
                    "not tried: 127.0.0.1 refused the password"
                );
                not_tried += 1;
            }
            _ => refused += 1,
        }
    }
    assert_eq!((refused, not_tried), (1, 11));
    assert!(sent_to(&device) <= 2);

    for mut events in open_together(&manager, &device, PASSWORD, 12) {
        assert_eq!(settled(&mut events).await, SessionState::Connected);
    }
}

#[tokio::test]
async fn a_tab_opened_by_hand_is_never_held() {
    let device = TestSshServer::start().await;
    let manager = support::manager();
    for mut events in open_together(&manager, &device, WRONG, 3) {
        settled(&mut events).await;
    }
    let sent = sent_to(&device);
    let target = SshTarget {
        auth: SshAuth::Password(WRONG.into()),
        ..device.target()
    };
    let (_, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    let state = settled(&mut events).await;
    assert!(
        !matches!(
            state,
            SessionState::Closed(CloseReason::Failed(OpenError::NotTried(_)))
        ),
        "{state:?}"
    );
    assert!(sent_to(&device) > sent);

    let (_, mut events) = manager.open(SessionTarget::Ssh(device.target()), SIZE);
    assert_eq!(settled(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, support::PROMPT).await;
}
