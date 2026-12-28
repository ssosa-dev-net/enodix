//! No login waits without an end for another host's (#488): a device that
//! says nothing after the password, one that never gets to its login and a
//! question left open hold the others for a while only, and what a wait
//! costs is not counted against the host that waits. How the gate itself
//! decides is in `login_gate.rs`.

mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime};

use enodix_core::credentials::{CredentialProfile, ProfileAuth, Profiles};
use enodix_core::job::{self, HostState, Job, JobEvent, JobOptions, JobStep};
use enodix_core::session::{
    CloseReason, HostWay, JumpUse, LoginMethods, OpenError, OpenOptions, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth, SshTarget,
    TerminalSize, LOGIN_METHODS_FILE,
};
use enodix_core::workspace::HostId;
use russh::MethodKind;
use support::jobs::{folder, host, host_at, profile, run, snippet, Lab, Ran};
use support::raw::RawDevice;
use support::telnet::{EchoMode, TestTelnetServer, ENABLE_SECRET};
use support::{
    known_hosts, next_prompt, next_state, Misbehaviour, Stage, TestSshServer, ASKED_USERNAME,
    INTERACTIVE_ONLY_USERNAME, ONE_TIME_CODE, OTP_USERNAME, PASSWORD, USERNAME,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WITHIN: Duration = Duration::from_secs(60);
const WRONG: &str = "last month's password";

/// A manager whose logins wait for `patience` for another's.
fn patient_for(patience: Duration) -> SessionManager {
    support::manager().with_login_patience(patience)
}

/// The profile `name` with `password`.
fn with_password(name: &str, password: &str) -> CredentialProfile {
    CredentialProfile {
        name: name.into(),
        username: USERNAME.into(),
        auth: ProfileAuth::Password {
            password: password.into(),
        },
        enable_secret: Some(ENABLE_SECRET.into()),
    }
}

/// A workspace whose folder `Site` has the hosts `hosts`, as `r1`, `r2`, …,
/// and the snippet `Check`; `more` are other files.
fn site(hosts: &[String], more: &[(&str, String)]) -> Lab {
    let mut files = vec![("_snippets.yaml".to_string(), "Check: size\n".to_string())];
    for (n, text) in hosts.iter().enumerate() {
        files.push((format!("Site/r{}.yaml", n + 1), text.clone()));
    }
    let more = more
        .iter()
        .map(|(path, text)| (path.to_string(), text.clone()));
    files.extend(more);
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.clone()))
        .collect();
    Lab::new(&files)
}

fn telnet(port: u16) -> String {
    host_at(port, "ios", "protocol: telnet\nanswer_login: true\n")
}

/// Opens the telnet host `id` of `lab` with others asked for at `asked`.
fn open_console(
    manager: &SessionManager,
    lab: &Lab,
    id: &str,
    asked: SystemTime,
) -> (SessionId, SessionEvents) {
    let session = Profiles::new(&lab.store, &lab.workspace)
        .host_session(&HostId::new(id), HostWay::Telnet)
        .unwrap();
    let options = OpenOptions {
        jumps: JumpUse::default().together(asked),
        ..OpenOptions::default()
    };
    manager.open_host(session, SIZE, options)
}

/// Opens a tab on `device` with others asked for at `asked`.
fn open_tab(
    manager: &SessionManager,
    device: &TestSshServer,
    username: &str,
    asked: SystemTime,
) -> (SessionId, SessionEvents) {
    let target = SshTarget {
        username: username.into(),
        auth: SshAuth::Password(PASSWORD.into()),
        ..device.target()
    };
    let options = OpenOptions {
        jumps: JumpUse::default().together(asked),
        ..OpenOptions::default()
    };
    manager.open_with(SessionTarget::Ssh(target), SIZE, options)
}

/// Reads until the console's password was answered; what the pane showed.
async fn password_answered(events: &mut SessionEvents) -> String {
    let mut shown = Vec::new();
    let answered = async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend_from_slice(&bytes);
                }
                SessionEvent::LoginAnswered(answered) if answered.password => return,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("closed: {reason}"),
                _ => {}
            }
        }
    };
    let answered = tokio::time::timeout(Duration::from_secs(20), answered).await;
    let shown = String::from_utf8_lossy(&shown).into_owned();
    assert!(answered.is_ok(), "not answered: {shown:?}");
    shown
}

/// Goes on reading a session nobody looks at.
fn keep_reading(mut events: SessionEvents) {
    tokio::spawn(async move {
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                events.acknowledge(bytes.len());
            }
        }
    });
}

fn states(ran: &Ran) -> Vec<&HostState> {
    ran.report.hosts.iter().map(|host| &host.state).collect()
}

/// What each host said it waited for, in order; `None` once it no longer
/// did.
fn waited(ran: &Ran) -> BTreeMap<&str, Vec<Option<&str>>> {
    let mut waited: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
    for event in &ran.events {
        if let JobEvent::WaitsFor { host, what } = event {
            waited
                .entry(host.as_str())
                .or_default()
                .push(what.as_deref());
        }
    }
    waited
}

async fn check(manager: &SessionManager, lab: &Lab, options: JobOptions) -> Ran {
    let plan = lab.plan(&folder("Site"), &snippet("Check"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    run(manager, plan, options, WITHIN).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_with_a_menu_after_its_login_holds_the_others_for_a_while_only() {
    let menu = RawDevice::answering(
        b"\r\nUsername: ",
        &[b"\r\nPassword: ", b"\r\n1) Status\r\n2) Shell\r\nSelect: "],
    )
    .await;
    let good = TestTelnetServer::start().await;
    let lab = site(&[telnet(menu.port()), telnet(good.port())], &[]);
    lab.put(with_password("lab", PASSWORD));
    let manager = patient_for(Duration::from_secs(4));
    let asked = SystemTime::now();

    let (_, mut r1) = open_console(&manager, &lab, "Site/r1.yaml", asked);
    password_answered(&mut r1).await;
    keep_reading(r1);
    let (_, mut r2) = open_console(&manager, &lab, "Site/r2.yaml", asked);
    let shown = password_answered(&mut r2).await;

    assert!(
        shown.contains("the login is answered later: it waits for r1 to accept the same password"),
        "{shown:?}"
    );
    until(|| !good.logins().is_empty()).await;
    assert_eq!(
        good.logins(),
        [(USERNAME.to_string(), PASSWORD.to_string())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_known_to_let_in_that_says_nothing_now_does_not_hold_the_others() {
    let first = RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", b"\r\nr1> "]).await;
    let port = first.port();
    let good = TestTelnetServer::start().await;
    let lab = site(&[telnet(port), telnet(good.port())], &[]);
    lab.put(with_password("lab", "another"));
    let manager = patient_for(Duration::from_secs(1));

    // r1 lets in with another password, which is changed then.
    let (id, mut r1) = open_console(&manager, &lab, "Site/r1.yaml", SystemTime::now());
    password_answered(&mut r1).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    manager.close(id).unwrap();
    lab.put(with_password("lab", PASSWORD));

    // It is in use elsewhere now: it takes the connection and shows nothing.
    drop(first);
    let listener = tokio::time::timeout(WITHIN, async {
        loop {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => return listener,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .unwrap();
    let asked = SystemTime::now();
    let (_, r1) = open_console(&manager, &lab, "Site/r1.yaml", asked);
    let (_silent, _) = listener.accept().await.unwrap();
    keep_reading(r1);
    let (_, mut r2) = open_console(&manager, &lab, "Site/r2.yaml", asked);
    password_answered(&mut r2).await;
    until(|| !good.logins().is_empty()).await;
    assert_eq!(
        good.logins(),
        [(USERNAME.to_string(), PASSWORD.to_string())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_that_hangs_after_the_password_does_not_fail_the_others_of_a_job() {
    let hung = RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", b"\r\n"]).await;
    let mut hosts = vec![telnet(hung.port())];
    let mut good = Vec::new();
    for _ in 0..3 {
        // They come to their login after it.
        let slow: Vec<&[u8]> = vec![b"Welcome\r\n"; 10];
        let device = TestTelnetServer::start_with_banner(EchoMode::Remote, &slow).await;
        hosts.push(telnet(device.port()));
        good.push(device);
    }
    let lab = site(&hosts, &[]);
    lab.put(with_password("lab", PASSWORD));

    // They wait for longer than they may be quiet.
    let options = JobOptions {
        command_timeout: Duration::from_secs(3),
        ..JobOptions::default()
    };
    let ran = check(&support::manager(), &lab, options).await;
    let states = states(&ran);
    assert!(
        matches!(states[0], HostState::Failed { reason } if reason.starts_with("no prompt after logging in")),
        "{states:?}"
    );
    for state in &states[1..] {
        assert_eq!(**state, HostState::Done, "{states:?}");
    }
    // They say so meanwhile (#622): for the one that hangs, and then perhaps
    // for the next.
    let waited = waited(&ran);
    let for_r1 = Some("r1 to accept the same password");
    assert!(waited.values().any(|said| said[0] == for_r1), "{waited:?}");
    for said in waited.values() {
        assert_eq!(said.last(), Some(&None), "{waited:?}");
    }
}

/// A console that echoes what it was given on a line it never ends: why the
/// login failed names that line, without the password.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_echoed_on_the_last_line_is_in_no_reason() {
    let echo = format!("\r\nlogging in with {PASSWORD}");
    let device =
        RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", echo.as_bytes()]).await;
    let lab = site(&[telnet(device.port())], &[]);
    lab.put(with_password("lab", PASSWORD));
    let options = JobOptions {
        command_timeout: Duration::from_secs(2),
        ..JobOptions::default()
    };
    let ran = check(&support::manager(), &lab, options).await;
    let HostState::Failed { reason } = states(&ran)[0] else {
        panic!("{:?}", states(&ran));
    };
    assert!(reason.contains("logging in with"), "{reason}");
    assert!(!reason.contains(PASSWORD), "{reason}");
}

/// Consoles with `login on-success log` and no `logging synchronous`: a log
/// message right after the first prompt, and no prompt after it (#513). The
/// device took the password all the same, so nobody is kept waiting or left
/// out for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_log_message_after_the_prompt_does_not_keep_the_others_from_their_login() {
    let mut devices = Vec::new();
    for _ in 0..5 {
        let device = TestTelnetServer::start().await;
        device.log_with(
            support::telnet::AFTER_LOGIN,
            "%SEC_LOGIN-5-LOGIN_SUCCESS: Login Success [user: lab]",
        );
        devices.push(device);
    }
    let hosts: Vec<String> = devices.iter().map(|d| telnet(d.port())).collect();
    let lab = site(&hosts, &[]);
    lab.put(with_password("lab", PASSWORD));

    let ran = check(&support::manager(), &lab, JobOptions::default()).await;

    for state in states(&ran) {
        assert_eq!(*state, HostState::Done, "{:?}", states(&ran));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_the_platform_does_not_describe_lets_the_others_go() {
    let mut devices = Vec::new();
    for prompt in ["<HUAWEI>", "FGT60 # ", "[admin@MikroTik] > "] {
        for _ in 0..2 {
            let prompt = format!("\r\n{prompt}");
            let answers: [&[u8]; 2] = [b"\r\nPassword: ", prompt.as_bytes()];
            devices.push(RawDevice::answering(b"\r\nUsername: ", &answers).await);
        }
    }
    let hosts: Vec<String> = devices.iter().map(|device| telnet(device.port())).collect();
    let lab = site(&hosts, &[]);
    lab.put(with_password("lab", PASSWORD));
    let manager = support::manager();
    let asked = SystemTime::now();

    let tabs: Vec<SessionEvents> = (1..=devices.len())
        .map(|n| open_console(&manager, &lab, &format!("Site/r{n}.yaml"), asked).1)
        .collect();
    let answered = tabs.into_iter().map(|mut events| {
        tokio::spawn(async move {
            password_answered(&mut events).await;
            keep_reading(events);
        })
    });
    for tab in answered.collect::<Vec<_>>() {
        tab.await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_slow_to_refuse_get_a_wrong_password_twice_at_most() {
    let mut devices = Vec::new();
    for _ in 0..6 {
        let device = TestSshServer::start_device("r1").await;
        // Each way of sending it takes most of the time a host may take.
        device
            .quirks()
            .pause_at(Stage::Login, Duration::from_millis(2500));
        devices.push(device);
    }
    let hosts: Vec<String> = devices
        .iter()
        .map(|device| host(device, "frr", ""))
        .collect();
    let lab = site(&hosts, &[]);
    lab.put(CredentialProfile {
        name: "lab".into(),
        username: ASKED_USERNAME.into(),
        auth: ProfileAuth::Password {
            password: WRONG.into(),
        },
        enable_secret: None,
    });
    let manager = patient_for(Duration::from_secs(3));
    let ran = check(&manager, &lab, JobOptions::default()).await;
    let sent: usize = devices
        .iter()
        .map(|device| {
            device.quirks().password_attempts() + device.quirks().interactive_answers().len()
        })
        .sum();
    assert!((1..=2).contains(&sent), "{sent}: {:?}", states(&ran));
}

/// IOS logs the refusal on the console right behind the question it asks
/// again, with no line end: the others get no wrong password for that.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_hidden_by_a_log_message_holds_the_other_consoles() {
    let refusal: &[u8] = b"\r\n% Login invalid\r\n\r\nUsername: \r\n*Dec 25 23:47:35.063: \
        %SEC_LOGIN-4-LOGIN_FAILED: Login failed [user: lab] [Reason: BadPassword]";
    let mut hosts = Vec::new();
    let mut devices = Vec::new();
    for _ in 0..3 {
        let device = RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", refusal]).await;
        hosts.push(telnet(device.port()));
        devices.push(device);
    }
    let lab = site(&hosts, &[]);
    lab.put(with_password("lab", WRONG));
    let options = JobOptions {
        command_timeout: Duration::from_secs(3),
        ..JobOptions::default()
    };
    let ran = check(&support::manager(), &lab, options).await;
    let states = states(&ran);
    let refused = |state: &&&HostState| matches!(state, HostState::Failed { reason } if reason.starts_with("the device refused the login"));
    let held = |state: &&&HostState| matches!(state, HostState::NotTried { .. });
    assert_eq!(states.iter().filter(refused).count(), 1, "{states:?}");
    assert_eq!(states.iter().filter(held).count(), 2, "{states:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_jump_host_that_waits_does_not_fail_the_hosts_behind_it() {
    let hung = RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", b"\r\n"]).await;
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let jump_host = format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nconnect_timeout: 1\n",
        bastion.port()
    );
    let lab = site(
        &vec![host(&device, "frr", "jump_host: b.yaml\n"); 4],
        &[("b.yaml", jump_host), ("hung.yaml", telnet(hung.port()))],
    );
    lab.put(with_password("lab", PASSWORD));
    let manager = patient_for(Duration::from_secs(5));
    let (_id, mut tab) = open_console(&manager, &lab, "hung.yaml", SystemTime::now());
    password_answered(&mut tab).await;
    keep_reading(tab);

    // The jump host waits for the console for longer than it may take to
    // connect, and nobody is asked anything.
    let plan = job::plan(
        &lab.workspace,
        &Profiles::new(&lab.store, &lab.workspace).with_shared_jumps(&manager.shared_jumps()),
        &folder("Site"),
        &snippet("Check"),
    )
    .unwrap();
    let ran = run(&manager, plan, JobOptions::default(), WITHIN).await;
    let states = states(&ran);
    assert!(
        states.iter().all(|state| **state == HostState::Done),
        "{states:?}"
    );
    assert_eq!(bastion.logins(), 1);
    // One host logs in there, once the console was given up, and the others
    // wait for that (#622).
    let waited = waited(&ran);
    let first_said = |what: &str| {
        let said = waited.values().filter(|said| said[0] == Some(what));
        said.count()
    };
    assert_eq!(first_said("hung to accept the same password"), 1);
    assert_eq!(
        first_said("the login to the jump host b.yaml"),
        3,
        "{waited:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_waits_for_no_card_of_a_tab_that_a_jump_host_waits_for() {
    let asking = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let bastion = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let device = TestSshServer::start_device("r1").await;
    let jump_host = format!(
        "address: 127.0.0.1\nport: {}\ncredential_profile: lab\nconnect_timeout: 1\n",
        bastion.port()
    );
    let lab = site(
        &vec![host(&device, "frr", "jump_host: b.yaml\n"); 3],
        &[("b.yaml", jump_host)],
    );
    lab.put(profile("lab", INTERACTIVE_ONLY_USERNAME));
    let manager = patient_for(Duration::from_secs(1));
    let shared = manager.shared_jumps();
    let profiles = Profiles::new(&lab.store, &lab.workspace).with_shared_jumps(&shared);

    // Two tabs opened together: the first asks its user, and the second
    // waits for it at the jump host.
    let asked = SystemTime::now();
    let (_first, mut tab) = open_tab(&manager, &asking, INTERACTIVE_ONLY_USERNAME, asked);
    assert_eq!(next_state(&mut tab).await, SessionState::Connecting);
    next_prompt(&mut tab).await;
    let session = profiles
        .host_session(&HostId::new("Site/r1.yaml"), HostWay::Ssh { typed: None })
        .unwrap();
    let options = OpenOptions {
        jumps: JumpUse::default().together(asked),
        ..OpenOptions::default()
    };
    let (_second, mut behind) = manager.open_host(session, SIZE, options);
    assert!(waits(&mut behind).await);
    keep_reading(behind);

    let plan = job::plan(
        &lab.workspace,
        &profiles,
        &folder("Site"),
        &snippet("Check"),
    )
    .unwrap();
    let ran = run(&manager, plan, JobOptions::default(), WITHIN).await;
    let states = states(&ran);
    assert!(
        states
            .iter()
            .all(|state| matches!(state, HostState::Failed { reason }
            if reason.contains("its login is being answered in another tab"))),
        "{states:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_left_open_holds_no_job() {
    let device = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let plain = TestSshServer::start_device("r1").await;
    let lab = site(&[host(&plain, "frr", "")], &[]);
    lab.put(profile("lab", INTERACTIVE_ONLY_USERNAME));
    let manager = patient_for(Duration::from_secs(1));
    let (_id, mut tab) = open_tab(
        &manager,
        &device,
        INTERACTIVE_ONLY_USERNAME,
        SystemTime::now(),
    );
    assert_eq!(next_state(&mut tab).await, SessionState::Connecting);
    next_prompt(&mut tab).await;

    // The job sends the password itself, though nobody answers.
    let ran = check(&manager, &lab, JobOptions::default()).await;
    let sent = plain.quirks().password_attempts();
    assert!(sent >= 1, "{:?}", states(&ran));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_left_open_holds_the_tabs_opened_with_it() {
    let device = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let manager = patient_for(Duration::from_secs(1));
    let asked = SystemTime::now();
    let (first, mut tab) = open_tab(&manager, &device, INTERACTIVE_ONLY_USERNAME, asked);
    assert_eq!(next_state(&mut tab).await, SessionState::Connecting);
    next_prompt(&mut tab).await;
    let (second, mut other) = open_tab(&manager, &device, INTERACTIVE_ONLY_USERNAME, asked);

    // The user takes longer than a device may.
    let mut said = None;
    let waits = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match other.next().await.unwrap() {
                SessionEvent::Waiting(what) => said = what,
                SessionEvent::Prompt(prompt) => panic!("asked too: {prompt:?}"),
                _ => {}
            }
        }
    });
    assert!(waits.await.is_err());
    assert_eq!(
        said.as_deref(),
        Some("127.0.0.1 to accept the same password")
    );
    manager.answer(first, vec![ONE_TIME_CODE.into()]).unwrap();
    assert_eq!(next_state(&mut tab).await, SessionState::Connected);
    let asked_too = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let SessionEvent::Prompt(_) = other.next().await.unwrap() {
                return;
            }
        }
    });
    asked_too.await.expect("the other tab goes on");
    manager.answer(second, vec![ONE_TIME_CODE.into()]).unwrap();
    assert_eq!(next_state(&mut other).await, SessionState::Connected);
}

/// Opens `count` tabs on `device` at once, answers each question with the
/// right code, and gives how each ended.
async fn tabs_with_codes(device: &TestSshServer, count: usize) -> Vec<SessionState> {
    let manager = support::manager();
    let asked = SystemTime::now();
    let mut tabs: Vec<_> = (0..count)
        .map(|_| open_tab(&manager, device, OTP_USERNAME, asked))
        .collect();
    let mut ended = Vec::new();
    // In the order they are asked, which is not that of the tabs.
    let followed = tabs.drain(..).map(|(id, mut events)| {
        let manager = manager.clone();
        tokio::spawn(async move {
            loop {
                match events.next().await.expect("the session goes on") {
                    SessionEvent::Prompt(_) => {
                        manager.answer(id, vec![ONE_TIME_CODE.into()]).unwrap();
                    }
                    SessionEvent::State(SessionState::Connecting) => {}
                    SessionEvent::State(state) => return state,
                    _ => {}
                }
            }
        })
    });
    for tab in followed.collect::<Vec<_>>() {
        let state = tokio::time::timeout(WITHIN, tab).await.expect("it settles");
        ended.push(state.unwrap());
    }
    ended
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_factor_that_names_a_password_is_no_refusal() {
    let device = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    device.quirks().ask_code_as("Token password: ");
    for state in tabs_with_codes(&device, 4).await {
        assert_eq!(state, SessionState::Connected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_asked_for_again_is_a_refusal_whatever_the_user_types() {
    let device = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    // The same question as the one the password answered.
    device.quirks().ask_code_as(support::PASSWORD_QUESTION);
    let ended = tabs_with_codes(&device, 4).await;
    let connected = ended
        .iter()
        .filter(|state| **state == SessionState::Connected)
        .count();
    let not_tried = ended.iter().filter(|state| {
        matches!(state, SessionState::Closed(CloseReason::Failed(OpenError::NotTried(why))) if why.refused)
    });
    assert_eq!((connected, not_tried.count()), (1, 3), "{ended:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jump_host_that_refuses_the_password_holds_the_other_jump_hosts() {
    let first = TestSshServer::start().await;
    let second = TestSshServer::start().await;
    let device = TestSshServer::start_device("r1").await;
    let bastion = |server: &TestSshServer| {
        format!(
            "address: 127.0.0.1\nport: {}\ncredential_profile: ways\n",
            server.port()
        )
    };
    let hosts = [
        host(&device, "frr", "jump_host: b1.yaml\n"),
        host(&device, "frr", "jump_host: b2.yaml\n"),
    ];
    let more = [("b1.yaml", bastion(&first)), ("b2.yaml", bastion(&second))];
    let lab = site(&hosts, &more);
    lab.put(with_password("ways", WRONG));
    lab.put(profile("lab", USERNAME));

    let ran = check(&support::manager(), &lab, JobOptions::default()).await;
    let sent = |server: &TestSshServer| {
        server.quirks().password_attempts() + server.quirks().interactive_attempts()
    };
    assert!(sent(&first) + sent(&second) <= 2);
    assert!(sent(&first) == 0 || sent(&second) == 0);
    let states = states(&ran);
    let not_tried: Vec<&String> = states
        .iter()
        .filter_map(|state| match state {
            HostState::NotTried { reason } => Some(reason),
            _ => None,
        })
        .collect();
    let [reason] = not_tried[..] else {
        panic!("{states:?}");
    };
    assert!(
        reason.starts_with("the jump host b") && reason.contains(" refused the password"),
        "{reason}"
    );
    assert_eq!(device.quirks().password_attempts(), 0);

    // The right one lets both through.
    lab.put(with_password("ways", PASSWORD));
    let ran = check(&support::manager(), &lab, JobOptions::default()).await;
    assert_eq!(self::states(&ran), [&HostState::Done, &HostState::Done]);
}

/// Whether the session says within a second that it waits for another's
/// login.
async fn waits(events: &mut SessionEvents) -> bool {
    let waits = async {
        loop {
            if let SessionEvent::Waiting(Some(_)) = events.next().await.unwrap() {
                return;
            }
        }
    };
    let waits = tokio::time::timeout(Duration::from_secs(1), waits).await;
    waits.is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_hangs_up_on_a_login_that_waits_is_connected_to_again() {
    // Of two tabs that connect at once, one waits, connected already or
    // before it connects: until the first of them.
    for _ in 0..10 {
        let manager = support::manager();
        let asked = SystemTime::now();
        let mut devices = Vec::new();
        for _ in 0..2 {
            let device = TestSshServer::start().await;
            device
                .quirks()
                .pause_at(Stage::Login, Duration::from_secs(3));
            devices.push(device);
        }
        let mut tabs: Vec<_> = devices
            .iter()
            .map(|device| open_tab(&manager, device, USERNAME, asked).1)
            .collect();
        let waiting = usize::from(!waits(&mut tabs[0]).await);
        if devices[waiting].connections() == 0 {
            continue;
        }
        devices[waiting].sever_connections();

        for tab in &mut tabs {
            assert_eq!(connected(tab).await, SessionState::Connected);
        }
        assert_eq!(devices[waiting].connections(), 2);
        assert_eq!(devices[waiting].quirks().password_attempts(), 1);
        return;
    }
    panic!("none waited once connected");
}

async fn until(what: impl Fn() -> bool) {
    let last = Instant::now() + WITHIN;
    while !what() {
        assert!(Instant::now() < last, "it does not happen");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The state after connecting.
async fn connected(events: &mut SessionEvents) -> SessionState {
    loop {
        match next_state(events).await {
            SessionState::Connecting => {}
            state => return state,
        }
    }
}

/// Six hosts, all of them `device`, whose login takes `pause`.
async fn slow_site(device: &TestSshServer, pause: Duration) -> Lab {
    device.quirks().pause_at(Stage::Login, pause);
    site(&vec![host(device, "frr", ""); 6], &[])
}

/// A snippet, a file sent and a file fetched.
fn steps(lab: &Lab) -> [JobStep; 3] {
    let file = lab.folder("files").join("image.bin");
    std::fs::write(&file, b"an image").unwrap();
    [
        snippet("Check"),
        JobStep::SendFile {
            file: file.display().to_string(),
            destination: "/image.bin".into(),
            overwrite: false,
        },
        JobStep::FetchFile {
            path: "/image.bin".into(),
            folder: lab.folder("fetched").display().to_string(),
            overwrite: false,
        },
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_ends_the_waits_and_gives_the_turn_back() {
    let device = TestSshServer::start_device("r1").await;
    let lab = slow_site(&device, Duration::from_secs(20)).await;
    let manager = support::manager();
    for step in steps(&lab) {
        let before = device.connections();
        let plan = lab.plan(&folder("Site"), &step);
        let mut job = job::start(&manager, plan, JobOptions::default()).unwrap();
        until(|| device.connections() == before + 6).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        job.cancel();
        let report = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let JobEvent::Finished(report) = job.next().await.unwrap() {
                    return report;
                }
            }
        });
        let report = report.await.expect("it ends at once");
        for host in &report.hosts {
            // Never "not tried": the job was cancelled, and that is what
            // each host says.
            assert_eq!(host.state, HostState::Cancelled, "{step:?}");
        }
    }

    device.quirks().pause_at(Stage::Login, Duration::ZERO);
    let ran = check(&manager, &lab, JobOptions::default()).await;
    assert!(states(&ran).iter().all(|state| **state == HostState::Done));
}

/// Reads `job`'s events until `count` of its hosts wait for another.
async fn waiting(job: &mut Job, count: usize) {
    let waits = async {
        let mut left = count;
        while left > 0 {
            let event = job.next().await.expect("the job goes on");
            if matches!(event, JobEvent::WaitsFor { what: Some(_), .. }) {
                left -= 1;
            }
        }
    };
    let waits = tokio::time::timeout(WITHIN, waits).await;
    assert!(waits.is_ok(), "{count} hosts never waited");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_password_is_sent_once_a_job_is_cancelled() {
    let device = TestSshServer::start_device("r1").await;
    device
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Stall);
    let lab = site(&vec![host(&device, "frr", ""); 6], &[]);
    let manager = support::manager();
    for step in steps(&lab) {
        let sent = device.quirks().passwords_sent();
        let plan = lab.plan(&folder("Site"), &step);
        let mut job = job::start(&manager, plan, JobOptions::default()).unwrap();
        // One tries it, and the others wait.
        waiting(&mut job, 5).await;
        until(|| device.quirks().passwords_sent() == sent + 1).await;
        job.cancel();
        while job.next().await.is_some() {}
        // What was on its way arrives.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(device.quirks().passwords_sent(), sent + 1, "{step:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_password_is_typed_at_a_console_once_a_job_is_cancelled() {
    let hung = RawDevice::answering(b"\r\nUsername: ", &[b"\r\nPassword: ", b"\r\n"]).await;
    // It comes to its login after that one.
    let slow: Vec<&[u8]> = vec![b"Welcome\r\n"; 10];
    let good = TestTelnetServer::start_with_banner(EchoMode::Remote, &slow).await;
    let lab = site(&[telnet(hung.port()), telnet(good.port())], &[]);
    lab.put(with_password("lab", PASSWORD));
    let plan = lab.plan(&folder("Site"), &snippet("Check"));
    let mut job = job::start(&support::manager(), plan, JobOptions::default()).unwrap();
    waiting(&mut job, 1).await;
    job.cancel();
    while job.next().await.is_some() {}
    // What was on its way arrives.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(good.logins(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_says_which_host_the_others_wait_for() {
    let device = TestSshServer::start_device("r1").await;
    let lab = slow_site(&device, Duration::from_secs(2)).await;
    // None is known to take the login, so that any may be the first.
    for step in steps(&lab) {
        let manager = support::manager();
        let plan = lab.plan(&folder("Site"), &step);
        let ran = run(&manager, plan, JobOptions::default(), WITHIN).await;
        // One tries it, and those that came meanwhile name that one.
        let waited = waited(&ran);
        assert!((1..=5).contains(&waited.len()), "{step:?}: {waited:?}");
        let what = |name: &str| format!("{name} to accept the same password");
        let first = ran.report.hosts.iter().find(|host| {
            let named = |said: &Vec<_>| *said == [Some(&*what(&host.name)), None];
            !waited.contains_key(host.id.as_str()) && waited.values().all(named)
        });
        assert!(first.is_some(), "{step:?}: {waited:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_of_the_vault_ends_the_waits_and_sends_nothing_more() {
    let device = TestSshServer::start_device("r1").await;
    let lab = slow_site(&device, Duration::from_secs(4)).await;
    let manager = support::manager();
    let locker = manager.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        locker.forget_logins();
    });
    let ran = check(&manager, &lab, JobOptions::default()).await;
    assert_eq!(device.quirks().password_attempts(), 1);
    let locked = states(&ran).into_iter().filter(|state| {
        matches!(state, HostState::Failed { reason } if reason.contains("the vault was locked"))
    });
    assert!(locked.count() >= 5, "{:?}", states(&ran));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tab_that_reconnects_by_itself_sends_a_refused_password_once() {
    let device = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Ssh(device.target()), SIZE);
    assert_eq!(connected(&mut events).await, SessionState::Connected);
    // The password is changed on the device, which then restarts.
    device.quirks().refuse_password_method();
    device.cut_connections().await;
    assert!(matches!(
        connected(&mut events).await,
        SessionState::Closed(_)
    ));

    let mut events = manager.reconnect_automatically(id, SIZE).unwrap();
    let state = connected(&mut events).await;
    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
    let sent = device.quirks().password_attempts();
    for _ in 0..3 {
        let mut events = manager.reconnect_automatically(id, SIZE).unwrap();
        let state = connected(&mut events).await;
        assert!(
            matches!(
                &state,
                SessionState::Closed(CloseReason::Failed(OpenError::NotTried(why))) if why.refused
            ),
            "{state:?}"
        );
    }
    assert_eq!(device.quirks().password_attempts(), sent);
    // By hand it goes.
    let mut events = manager.reconnect(id, SIZE).unwrap();
    connected(&mut events).await;
    assert!(device.quirks().password_attempts() > sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_runs_when_what_the_devices_took_cannot_be_kept() {
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&vec![host(&device, "frr", ""); 4], &[]);
    let data = lab.folder("data");
    // A folder in its place: it can be neither read nor written.
    std::fs::create_dir_all(data.join(LOGIN_METHODS_FILE)).unwrap();
    let manager =
        SessionManager::new(known_hosts()).with_login_methods(LoginMethods::in_data_folder(&data));
    let ran = check(&manager, &lab, JobOptions::default()).await;
    assert!(states(&ran).iter().all(|state| **state == HostState::Done));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_of_a_job_start_in_order() {
    let device = TestSshServer::start_device("r1").await;
    let lab = site(&vec![host(&device, "frr", ""); 20], &[]);
    let manager = support::manager();
    let plan = lab.plan(&folder("Site"), &snippet("Check"));
    let planned: Vec<HostId> = plan.hosts.iter().map(|host| host.id.clone()).collect();
    let options = JobOptions {
        parallel: 1,
        ..JobOptions::default()
    };
    let started = tokio::spawn(async move {
        let mut job = job::start(&manager, plan, options).unwrap();
        let mut started = Vec::new();
        loop {
            match job.next().await.unwrap() {
                JobEvent::Finished(_) => return started,
                JobEvent::State {
                    host,
                    state: HostState::Connecting,
                } => started.push(host),
                _ => {}
            }
        }
    });
    assert_eq!(started.await.unwrap(), planned);
}
