//! Keepalives with a setting of their own, and anti-idle (#111): how often
//! an SSH session checks that the link answers, how many unanswered checks
//! it takes to lose it, and what a session sends the device every so often
//! to keep it from logging the user out. Observed on the wire (a link that
//! counts what crosses it) and as what the in-process devices receive. The
//! settings are read from workspace files through the public API.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::guard::CommandGuard;
use enodix_core::job::{self, HostState, JobEvent, JobOptions, JobStep, JobTarget};
use enodix_core::layout::{WindowId, Windows};
use enodix_core::paste::PasteSafety;
use enodix_core::session::{
    AgentApprovals, AntiIdle, AntiIdleText, CloseReason, HostKeyDecision, HostKeyQuestion,
    Keepalive, OpenOptions, RemoteForwardApprovals, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshTarget, TelnetTarget, TerminalSize,
    X11Approvals, ANTI_IDLE_TEXT_ALGORITHM,
};
use enodix_core::steps::{Permission, RunEnd, RunEvent, Step, StepRuns, Steps};
use enodix_core::template::Variables;
use enodix_core::workspace::{
    EditError, Effective, Encoding, HostId, Interval, Origin, Settings, Workspace,
    MAX_ANTI_IDLE_SEND_BYTES, MAX_INTERVAL_SECONDS, MAX_KEEPALIVE_MAX,
};
use support::proxy::LinkProxy;
use support::raw::RawDevice;
use support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use support::{
    next_state, output_ending_with, output_until_closed, TestSshServer, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// How long a session may take to notice a silent link with a keepalive of
/// 300 ms and the default count of two: room for a loaded machine.
const NOTICED: Duration = Duration::from_secs(12);

async fn open(manager: &SessionManager, target: SshTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    (id, events)
}

/// What the session outputs during `duration`, acknowledged; panics if it
/// closes meanwhile.
async fn output_for(events: &mut SessionEvents, duration: Duration) -> Vec<u8> {
    let deadline = tokio::time::Instant::now() + duration;
    let mut received = Vec::new();
    while let Ok(next) = tokio::time::timeout_at(deadline, events.next()).await {
        match next {
            Some(SessionEvent::Output(bytes)) => {
                events.acknowledge(bytes.len());
                received.extend_from_slice(&bytes);
            }
            other => panic!("expected output or quiet, got {other:?}"),
        }
    }
    received
}

fn count(haystack: &[u8], needle: u8) -> usize {
    haystack.iter().filter(|&&byte| byte == needle).count()
}

fn typed(text: &str, every: Duration) -> Option<AntiIdle> {
    Some(AntiIdle {
        every,
        send: Some(AntiIdleText::new(text)),
    })
}

fn typed_z(every: Duration) -> Option<AntiIdle> {
    typed("Z", every)
}

/// A manager whose computer has approved the anti-idle texts `texts`
/// (#340).
fn approving(texts: &[&str]) -> (SessionManager, Approvals) {
    let approvals = Approvals::in_memory();
    for text in texts {
        approvals.approve_anti_idle_text(text).unwrap();
    }
    (
        support::manager().with_approvals(approvals.clone()),
        approvals,
    )
}

/// A manager on a computer that has approved the text `Z`, which the
/// tests of what anti-idle types use.
fn manager() -> SessionManager {
    approving(&["Z"]).0
}

// What the keepalive setting does to a session.

#[tokio::test(flavor = "multi_thread")]
async fn with_keepalive_off_the_session_sends_nothing_while_idle() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    // A connect timeout of a second: by default a keepalive would go out
    // about every second.
    let target = SshTarget {
        connect_timeout: Duration::from_secs(1),
        keepalive: Keepalive::Off,
        ..link.target()
    };
    let (_id, mut events) = open(&manager, target).await;
    let (sent, answered) = (link.writes_to_server(), link.writes_to_client());

    let output = output_for(&mut events, Duration::from_millis(3500)).await;

    assert_eq!(output, b"");
    assert_eq!(
        link.writes_to_server(),
        sent,
        "the session sent a keepalive"
    );
    assert_eq!(link.writes_to_client(), answered);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_keepalive_off_a_silent_link_is_not_noticed() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    let target = SshTarget {
        connect_timeout: Duration::from_secs(1),
        keepalive: Keepalive::Off,
        ..link.target()
    };
    let (_id, mut events) = open(&manager, target).await;

    link.stall();

    // By default it would be lost in about three seconds.
    assert_eq!(output_for(&mut events, Duration::from_secs(5)).await, b"");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_keepalive_interval_is_what_the_setting_says_not_the_connect_timeout() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    // The default connect timeout, 15 s: only the setting can make this
    // many keepalives go out.
    let target = SshTarget {
        keepalive: Keepalive::Every(Duration::from_secs(1)),
        ..link.target()
    };
    assert_eq!(target.connect_timeout, Duration::from_secs(15));
    let (_id, mut events) = open(&manager, target).await;
    let (sent, answered) = (link.writes_to_server(), link.writes_to_client());

    let output = output_for(&mut events, Duration::from_millis(3500)).await;

    assert_eq!(output, b"");
    let keepalives = link.writes_to_server() - sent;
    assert!(
        (2..=6).contains(&keepalives),
        "{keepalives} keepalives in 3.5 s"
    );
    assert!(link.writes_to_client() > answered);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_link_is_lost_after_the_number_of_unanswered_keepalives_the_setting_allows() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    let target = SshTarget {
        keepalive: Keepalive::Every(Duration::from_millis(300)),
        keepalive_max: 8,
        ..link.target()
    };
    let (_id, mut events) = open(&manager, target).await;

    link.stall();
    let started = Instant::now();
    // The default of two would end it in about a second.
    assert_eq!(
        output_for(&mut events, Duration::from_millis(1800)).await,
        b""
    );
    let (_, reason) = output_until_closed(&mut events, NOTICED).await;

    assert_eq!(reason, CloseReason::ConnectionLost);
    assert!(
        started.elapsed() >= Duration::from_millis(2400),
        "lost after {:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_defaults_are_a_keepalive_per_connect_timeout_and_no_anti_idle() {
    let server = TestSshServer::start().await;
    let target = server.target();
    assert_eq!(target.keepalive, Keepalive::PerConnectTimeout);
    assert_eq!(target.anti_idle, None);
}

/// IOS-XE answers no keepalive while a command is in a slow part (#667).
#[test]
fn unless_set_the_keepalives_unanswered_last_three_minutes() {
    let timeout = Duration::from_secs(15);
    let every = |seconds| Keepalive::Every(Duration::from_secs(seconds));
    for (keepalive, connect_timeout, most) in [
        (Keepalive::PerConnectTimeout, timeout, 11),
        (Keepalive::PerConnectTimeout, 2 * timeout, 5),
        (every(5), timeout, 35),
        (every(7), timeout, 25),
        // Never fewer than two, nor more than the setting takes.
        (every(60), timeout, 2),
        (every(3600), timeout, 2),
        (every(1), timeout, MAX_KEEPALIVE_MAX),
        (Keepalive::Off, timeout, 2),
    ] {
        assert_eq!(
            keepalive.default_max(connect_timeout),
            most,
            "{keepalive:?} {connect_timeout:?}"
        );
    }
}

// Anti-idle over SSH.

#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_without_a_string_sends_something_the_device_does_not_show() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    let target = SshTarget {
        // Nothing else crosses the link.
        keepalive: Keepalive::Off,
        anti_idle: Some(AntiIdle {
            every: Duration::from_millis(300),
            send: None,
        }),
        ..link.target()
    };
    let (_id, mut events) = open(&manager, target).await;
    let sent = link.writes_to_server();

    let output = output_for(&mut events, Duration::from_millis(1800)).await;

    assert_eq!(output, b"", "the device showed it");
    let messages = link.writes_to_server() - sent;
    assert!(
        (3..=8).contains(&messages),
        "{messages} messages in 1.8 s at 300 ms"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_with_a_string_types_it_into_the_device_at_the_interval() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(300)),
        ..server.target()
    };
    let (_id, mut events) = open(&manager, target).await;

    let output = output_for(&mut events, Duration::from_millis(1700)).await;

    // The device echoes what it is typed: about five rounds in 1.7 s.
    let typed = count(&output, b'Z');
    assert!((3..=7).contains(&typed), "{typed} strings in {output:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_anti_idle_nothing_is_typed() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let (_id, mut events) = open(&manager, server.target()).await;

    assert_eq!(
        output_for(&mut events, Duration::from_millis(800)).await,
        b""
    );
}

/// A session in the multi-send group is never typed into by anti-idle: the
/// string due while it is a member is dropped, and the next one goes out
/// once the session has left the group.
#[tokio::test(flavor = "multi_thread")]
async fn an_anti_idle_string_is_never_sent_to_a_session_in_the_multi_send_group() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let mut windows = Windows::new();
    windows.share_group_with(manager.multi_send_sessions());
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(200)),
        ..server.target()
    };
    let (id, mut events) = open(&manager, target).await;
    let tab = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.attach_session(WindowId::MAIN, tab, id).unwrap();

    windows.join_group(WindowId::MAIN, tab).unwrap();
    assert!(manager.multi_send_sessions().contains(id));
    let output = output_for(&mut events, Duration::from_millis(1200)).await;
    assert_eq!(count(&output, b'Z'), 0, "typed into a member: {output:?}");

    windows.leave_group(WindowId::MAIN, tab).unwrap();
    assert!(!manager.multi_send_sessions().contains(id));
    let output = output_for(&mut events, Duration::from_millis(1000)).await;
    assert!(count(&output, b'Z') >= 2, "{output:?}");

    // Ending the group empties the set the manager reads.
    windows.join_group(WindowId::MAIN, tab).unwrap();
    assert!(manager.multi_send_sessions().contains(id));
    windows.end_group();
    assert!(!manager.multi_send_sessions().contains(id));
}

/// A member tab moved to another window is still a member, and closing a
/// member tab takes its session out of the group.
#[tokio::test(flavor = "multi_thread")]
async fn the_group_the_manager_reads_follows_a_tab_moved_or_closed() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let mut windows = Windows::new();
    windows.share_group_with(manager.multi_send_sessions());
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(200)),
        ..server.target()
    };
    let (id, mut events) = open(&manager, target).await;
    let tab = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.attach_session(WindowId::MAIN, tab, id).unwrap();
    windows.join_group(WindowId::MAIN, tab).unwrap();

    let other = windows.open_session_window();
    let moved = windows.move_session(WindowId::MAIN, tab, other).unwrap();
    assert!(manager.multi_send_sessions().contains(id));
    let output = output_for(&mut events, Duration::from_millis(900)).await;
    assert_eq!(count(&output, b'Z'), 0, "typed into a member: {output:?}");

    windows.layout_mut(other).unwrap().close_tab(moved).unwrap();
    assert!(!manager.multi_send_sessions().contains(id));
}

/// What the user writes starts the wait for anti-idle again: nothing is
/// typed while the user keeps typing, and the string comes after a pause.
#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_waits_for_a_pause_in_what_the_user_types() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(500)),
        ..server.target()
    };
    let (id, mut events) = open(&manager, target).await;

    let mut output = Vec::new();
    for _ in 0..10 {
        manager.write(id, b"a".to_vec()).unwrap();
        output.extend(output_for(&mut events, Duration::from_millis(200)).await);
    }
    assert_eq!(count(&output, b'Z'), 0, "typed meanwhile: {output:?}");
    assert!(count(&output, b'a') >= 5, "{output:?}");

    let output = output_for(&mut events, Duration::from_millis(1500)).await;
    assert!(count(&output, b'Z') >= 1, "{output:?}");
}

/// No string is typed between the lines of a snippet's steps.
///
/// The session is idle until the run starts, so anti-idle may type a string
/// before it (300 ms pass quickly on a loaded machine, #394): that is the
/// string doing its job, not a fault. The run's first step is an empty
/// line, so such a string is sent as a command of its own rather than in
/// front of `drip`, and only what the device echoed from `drip`'s line to
/// the prompt that ends the run counts. A string typed while the run waits
/// at that prompt would keep the run from finishing there.
#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_is_not_typed_while_snippet_steps_run() {
    let server = TestSshServer::start_device("r1").await;
    let manager = manager();
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(300)),
        ..server.target()
    };
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let prompt = support::device_prompt("r1");
    output_ending_with(&mut events, &prompt).await;

    // `drip` shows a line every 700 ms for about two seconds, then the prompt.
    let plan = Steps::new(vec![Step::send(""), Step::send("drip 3 700")])
        .fill(&Variables::new(), None)
        .unwrap();
    let permission = Permission {
        safety: PasteSafety::default(),
        confirm_multi_line: true,
        previewed: plan.digest(),
        confirmed: true,
        in_group: false,
        guard: CommandGuard::everywhere(),
        guard_outside_production: false,
    };
    let runs = StepRuns::new();
    let (report, mut reported) = tokio::sync::mpsc::unbounded_channel();
    runs.start(&manager, id, plan, &permission, move |event| {
        if let RunEvent::Ended { end, .. } = event {
            let _ = report.send(end);
        }
    })
    .unwrap();
    let mut output = Vec::new();
    while runs.running(id) {
        output.extend(output_for(&mut events, Duration::from_millis(100)).await);
    }
    let shown = String::from_utf8_lossy(&output);
    let end = tokio::time::timeout(Duration::from_secs(5), reported.recv())
        .await
        .expect("the run's end was not reported");
    assert_eq!(end, Some(RunEnd::Finished), "{shown:?}");
    // From the line `drip` was typed on (a string typed meanwhile would
    // show there too) to the prompt after its last line.
    let prompt = String::from_utf8_lossy(&prompt);
    let run = shown
        .find("drip 3 700")
        .and_then(|at| shown[..at].rfind('\n').map(|start| start + 1))
        .and_then(|from| {
            let last = from + shown[from..].find("line 3\r\n")?;
            Some(&shown[from..last + shown[last..].find(&*prompt)?])
        });
    let Some(run) = run else {
        panic!("drip did not run: {shown:?}");
    };
    assert_eq!(
        count(run.as_bytes(), b'Z'),
        0,
        "typed during the run: {shown:?}"
    );

    // Afterwards the session is typed into again.
    let output = output_for(&mut events, Duration::from_millis(1200)).await;
    assert!(count(&output, b'Z') >= 1, "{output:?}");
}

/// A job never types the host's anti-idle string into the device.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_never_receives_the_hosts_anti_idle_string() {
    let server = TestSshServer::start_device("r1").await;
    let host = format!(
        "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\n\
         anti_idle: 1\nanti_idle_send: Q\n",
        server.port()
    );
    let (_temp, workspace) =
        workspace_of(&[("r1.yaml", &host), ("_snippets.yaml", "Slow: drip 4 700\n")]);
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
    let step = JobStep::Snippet {
        name: "Slow".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let plan = job::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &JobTarget::Folder {
            path: String::new(),
        },
        &step,
    )
    .unwrap();
    let manager = manager();
    let mut running = job::start(&manager, plan, JobOptions::default()).unwrap();
    let report = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let JobEvent::Finished(report) = running.next().await.expect("no report") {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");
    let host = &report.hosts[0];
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    assert!(host.output.contains("line 4"), "{}", host.output);
    assert!(
        !host.output.contains('Q'),
        "typed into a job: {}",
        host.output
    );
}

/// Without a string the group does not matter: nothing is typed anywhere.
#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_without_a_string_goes_on_in_the_multi_send_group() {
    let server = TestSshServer::start().await;
    let link = LinkProxy::to_ssh(&server).await;
    let manager = manager();
    let mut windows = Windows::new();
    windows.share_group_with(manager.multi_send_sessions());
    let target = SshTarget {
        keepalive: Keepalive::Off,
        anti_idle: Some(AntiIdle {
            every: Duration::from_millis(300),
            send: None,
        }),
        ..link.target()
    };
    let (id, mut events) = open(&manager, target).await;
    let tab = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.attach_session(WindowId::MAIN, tab, id).unwrap();
    windows.join_group(WindowId::MAIN, tab).unwrap();
    let sent = link.writes_to_server();

    let output = output_for(&mut events, Duration::from_millis(1500)).await;

    assert_eq!(output, b"");
    assert!(link.writes_to_server() >= sent + 3);
}

/// Anti-idle is not the user typing: it is counted against no input queue,
/// so the user's own input goes on working beside it.
#[tokio::test(flavor = "multi_thread")]
async fn anti_idle_does_not_get_in_the_way_of_what_the_user_types() {
    let server = TestSshServer::start().await;
    let manager = manager();
    let target = SshTarget {
        anti_idle: Some(AntiIdle {
            every: Duration::from_millis(100),
            send: None,
        }),
        ..server.target()
    };
    let (id, mut events) = open(&manager, target).await;

    output_for(&mut events, Duration::from_millis(500)).await;

    manager.write(id, b"size\r".to_vec()).unwrap();
    let output = output_for(&mut events, Duration::from_millis(600)).await;
    assert!(String::from_utf8_lossy(&output).contains("80x24"));
}

// Anti-idle over telnet.

async fn telnet_shell(
    manager: &SessionManager,
    target: TelnetTarget,
) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Telnet(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    manager
        .write(id, format!("{USERNAME}\r").into_bytes())
        .unwrap();
    output_ending_with(&mut events, PASSWORD_PROMPT).await;
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    output_ending_with(&mut events, TELNET_PROMPT).await;
    (id, events)
}

#[tokio::test(flavor = "multi_thread")]
async fn telnet_anti_idle_without_a_string_sends_a_nop_the_device_does_not_show() {
    let server = TestTelnetServer::start().await;
    let manager = manager();
    let target = TelnetTarget {
        line: Default::default(),
        tls: None,
        anti_idle: Some(AntiIdle {
            every: Duration::from_millis(300),
            send: None,
        }),
        ..server.target()
    };
    let (_id, mut events) = telnet_shell(&manager, target).await;
    let before = server.nops();

    let output = output_for(&mut events, Duration::from_millis(1700)).await;

    assert_eq!(output, b"");
    let nops = server.nops() - before;
    assert!((3..=7).contains(&nops), "{nops} NOPs in 1.7 s");
}

#[tokio::test(flavor = "multi_thread")]
async fn telnet_anti_idle_with_a_string_types_it_except_in_the_multi_send_group() {
    let server = TestTelnetServer::start().await;
    let manager = manager();
    let mut windows = Windows::new();
    windows.share_group_with(manager.multi_send_sessions());
    let target = TelnetTarget {
        line: Default::default(),
        tls: None,
        anti_idle: typed_z(Duration::from_millis(200)),
        ..server.target()
    };
    let (id, mut events) = telnet_shell(&manager, target).await;
    let tab = windows.layout_mut(WindowId::MAIN).unwrap().open_tab();
    windows.attach_session(WindowId::MAIN, tab, id).unwrap();

    windows.join_group(WindowId::MAIN, tab).unwrap();
    let output = output_for(&mut events, Duration::from_millis(1000)).await;
    assert_eq!(count(&output, b'Z'), 0, "typed into a member: {output:?}");

    windows.leave_group(WindowId::MAIN, tab).unwrap();
    let output = output_for(&mut events, Duration::from_millis(1000)).await;
    assert!(count(&output, b'Z') >= 2, "{output:?}");
}

// The text is typed only once approved on this computer (#340).

/// The anti-idle question a session asks before connecting.
async fn anti_idle_question(events: &mut SessionEvents) -> HostKeyQuestion {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    tokio::time::timeout(support::WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::HostKey(question)) => return question,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                other => panic!("expected the anti-idle question, got {other:?}"),
            }
        }
    })
    .await
    .expect("no anti-idle question")
}

/// Answers `question`, then waits for the shell's prompt.
async fn answer(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
    question: &HostKeyQuestion,
    decision: HostKeyDecision,
) {
    manager
        .decide_host_key_question(id, question.id, decision)
        .unwrap();
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unapproved_text_is_asked_about_and_not_typed_when_refused() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let target = SshTarget {
        anti_idle: typed_z(Duration::from_millis(200)),
        ..server.target()
    };
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);

    let question = anti_idle_question(&mut events).await;
    assert_eq!(question.key.algorithm, ANTI_IDLE_TEXT_ALGORITHM);
    let asked = question.anti_idle.as_deref().expect("about the text");
    assert_eq!(asked.shown, "Z");
    assert!(!asked.production);
    assert_eq!(question.cannot_remember, None);
    answer(
        &manager,
        id,
        &mut events,
        &question,
        HostKeyDecision::Cancel,
    )
    .await;

    // Refused: the session connects all the same, and types nothing.
    let output = output_for(&mut events, Duration::from_millis(1200)).await;
    assert_eq!(count(&output, b'Z'), 0, "typed though refused: {output:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_text_is_typed_without_asking_again_and_a_changed_one_asks() {
    let server = TestSshServer::start().await;
    let (manager, approvals) = approving(&[]);
    let target = |text: &str| SshTarget {
        anti_idle: typed(text, Duration::from_millis(200)),
        ..server.target()
    };

    let (id, mut first) = manager.open(SessionTarget::Ssh(target("Z")), SIZE);
    let question = anti_idle_question(&mut first).await;
    answer(
        &manager,
        id,
        &mut first,
        &question,
        HostKeyDecision::TrustAndRemember,
    )
    .await;
    let output = output_for(&mut first, Duration::from_millis(1000)).await;
    assert!(count(&output, b'Z') >= 2, "{output:?}");
    assert!(approvals.anti_idle_text_approved(&AntiIdleText::new("Z").digest()));

    // Another session with the same text: not asked.
    let (_other, mut events) = open(&manager, target("Z")).await;
    let output = output_for(&mut events, Duration::from_millis(1000)).await;
    assert!(count(&output, b'Z') >= 2, "{output:?}");

    // A changed text asks again.
    let (_changed, mut events) = manager.open(SessionTarget::Ssh(target("ZY")), SIZE);
    let question = anti_idle_question(&mut events).await;
    assert_eq!(question.anti_idle.unwrap().shown, "ZY");

    // Taken back (#211): the tab it was said in asks at its next
    // connection.
    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept.take_back_all().taken, 1);
    manager.close(id).unwrap();
    while !matches!(next_state(&mut first).await, SessionState::Closed(_)) {}
    let mut events = manager.reconnect(id, SIZE).unwrap();
    let question = anti_idle_question(&mut events).await;
    assert_eq!(question.anti_idle.unwrap().shown, "Z");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_with_a_line_break_is_asked_about_in_every_tab_and_never_remembered() {
    let server = TestSshServer::start().await;
    let (manager, approvals) = approving(&[]);
    let target = SshTarget {
        anti_idle: typed("Z\r", Duration::from_millis(300)),
        ..server.target()
    };

    let (id, mut events) = manager.open(SessionTarget::Ssh(target.clone()), SIZE);
    let question = anti_idle_question(&mut events).await;
    assert_eq!(question.anti_idle.as_deref().unwrap().shown, "Z\\r");
    assert!(question.cannot_remember.is_some(), "{question:?}");
    // Even "always" sends it in this tab only.
    answer(
        &manager,
        id,
        &mut events,
        &question,
        HostKeyDecision::TrustAndRemember,
    )
    .await;
    let output = output_for(&mut events, Duration::from_millis(1000)).await;
    assert!(count(&output, b'Z') >= 1, "{output:?}");
    assert!(!approvals.anti_idle_text_approved(&AntiIdleText::new("Z\r").digest()));

    let (_next, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    anti_idle_question(&mut events).await;
}

/// A host's text, through the workspace and the profiles.
fn host_target(server: &TestSshServer, settings: &str, platforms: &str) -> SshTarget {
    let host = format!(
        "address: 127.0.0.1\nport: {}\nanti_idle: 1\n{settings}",
        server.port()
    );
    let (_temp, workspace) =
        workspace_of(&[("r1.yaml", host.as_str()), ("_platforms.yaml", platforms)]);
    let store = MemoryStore::new();
    Profiles::new(&store, &workspace)
        .prompted_target(&HostId::new("r1.yaml"), USERNAME.into(), PASSWORD.into())
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_runs_a_guarded_command_is_never_typed_nor_asked_about() {
    let server = TestSshServer::start().await;
    let target = host_target(&server, "anti_idle_send: \"reload\\r\"\n", "");
    let text = target.anti_idle.as_ref().unwrap().send.as_ref().unwrap();
    assert_eq!(text.guarded(), Some("rel[oad]"));

    // Even approved.
    let (manager, _) = approving(&["reload\r"]);
    let (_id, mut events) = open(&manager, target).await;
    let output = output_for(&mut events, Duration::from_millis(2500)).await;
    assert!(
        !String::from_utf8_lossy(&output).contains("reload"),
        "{output:?}"
    );

    // What a workspace's platform definition guards counts too.
    let target = host_target(
        &server,
        "platform: mine\nanti_idle_send: \"nuke all\\r\"\n",
        "mine:\n  prompt: '>'\n  guarded_commands: 'nuke'\n",
    );
    let text = target.anti_idle.as_ref().unwrap().send.as_ref().unwrap();
    assert_eq!(text.guarded(), Some("nuke"));
}

/// Control characters do not hide a guarded command from the guard: not
/// NUL after it, nor a line cleared with Ctrl-U or erased with backspace
/// or DEL before it, nor a word erased with Ctrl-W. Nor does IOS's help
/// question mark (#446).
#[test]
fn control_characters_do_not_hide_a_guarded_command() {
    let guard = CommandGuard::everywhere();
    for text in [
        "reload\0\r",
        "x\u{15}reload\r",
        "rel\u{8}\u{8}\u{8}reload\r",
        "abc\u{7f}\u{7f}\u{7f}reload\r",
        "show \u{17}\u{17}reload\r",
        "re\u{1b}load\r",
        "re\u{200b}load\r",
        "reload?\r",
        "x\u{15}rel?oad\r",
    ] {
        let checked = AntiIdleText::new(text).guarded_by(&guard);
        assert_eq!(checked.guarded(), Some("rel[oad]"), "{text:?}");
    }
    for text in [" ", "\0", "show clock\r", "x\u{8}y"] {
        assert_eq!(
            AntiIdleText::new(text).guarded_by(&guard).guarded(),
            None,
            "{text:?}"
        );
    }
    // NUL is a control character like the others: never kept.
    assert!(AntiIdleText::new("\0").why_asked_every_time().is_some());
    assert!(AntiIdleText::new(" ").why_asked_every_time().is_none());
}

/// Between two keys that run the line, or completed by a tab (#470): also
/// where the next interval brings the tab, and where a key moved the cursor.
#[test]
fn a_command_between_two_controls_or_completed_by_a_tab_is_never_typed() {
    let guard = CommandGuard::everywhere();
    for text in [
        "x\u{f}reload\u{f}y",
        "x\u{f}re\0load\u{1a}y",
        "rebo\t\r",
        "\t\rrebo",
        "bo\u{1}re\t\r",
    ] {
        let checked = AntiIdleText::new(text).guarded_by(&guard);
        let why = checked.refusal(Encoding::Utf8);
        assert!(
            why.as_deref().is_some_and(|why| why.contains("guarded")),
            "{text:?}: {why:?}"
        );
    }
    for text in ["\t", " \t\r", "\u{f}", "\u{1}\t", "show ver\t\r"] {
        let checked = AntiIdleText::new(text).guarded_by(&guard);
        assert_eq!(checked.refusal(Encoding::Utf8), None, "{text:?}");
    }
}

/// The text is typed again at every interval (#462): what it leaves on the
/// command line and what it begins with make one line.
#[test]
fn a_text_that_runs_a_guarded_command_only_when_repeated_is_guarded() {
    let guard = CommandGuard::everywhere();
    for text in [
        "load\rre",
        "load\nre",
        "oad in 5\r\nrel",
        "erase\rwrite ",
        "oad\rshow clock; rel",
        // With what hides a command inside one line: a tab, IOS's help,
        // control characters.
        "load\rr\te",
        "\tload\rre",
        "load\rre?",
        "load\rrex\u{8}",
        "\u{8}load\rrex",
        "load\rshow\u{15}re",
        // Run with no Enter: Ctrl-O in readline, Ctrl-Z in IOS
        // configuration mode.
        "load\u{f}re",
        "load\u{1a}re",
        // Keypad Enter, also in one interval, and cut in two by it.
        "load\u{1b}OMre",
        "\u{1b}OMreload\r",
        "show clock\u{1b}OMreload\r",
        "show clock\u{1b}OMreload\u{1b}OM",
        "OMreload\r\u{1b}",
    ] {
        let checked = AntiIdleText::new(text).guarded_by(&guard);
        assert!(checked.guarded().is_some(), "{text:?}");
    }
    for text in [
        " ",
        "\r",
        "\n",
        " \u{8}",
        "Z",
        "re",
        "show clock\r",
        "\rshow clock",
        "show clock\rshow ver",
        "\u{15}show clock\r",
        "load\r",
        "load\rre\r",
        "\u{1b}OM",
        "show clock\u{1b}OM",
    ] {
        let checked = AntiIdleText::new(text).guarded_by(&guard);
        assert_eq!(checked.guarded(), None, "{text:?}");
        assert!(!checked.brings_back_text(), "{text:?}");
    }
}

/// What a key that brings back earlier text puts on the line cannot be read
/// from the text: `re` run by one interval comes back with Ctrl-P in the
/// next, `load` is typed after it, and Enter runs `reload`.
#[test]
fn a_text_with_a_key_that_brings_back_earlier_text_is_found() {
    for text in [
        "\u{10}load\rre\r",
        "re\r\u{10}load\r",
        "load\u{15}re\u{19}\r",
        "re\r\u{10}\u{10}\u{e}load\r",
        "\u{12}rel\r",
        "re\u{17}\u{1f}load\r",
        "re\r\u{1b}[Aload\r",
        "re\r\u{1b}OAload\r",
        "re\r\u{1b}[1;5Aload\r",
        "\u{1b}[B",
        "\u{1b}OB",
        "re\r\u{1b}pload\r",
        "show re\r\u{1b}.load\r",
        // Whole only when typed again.
        "[Aload\rre\r\u{1b}",
    ] {
        assert!(AntiIdleText::new(text).brings_back_text(), "{text:?}");
    }
    for text in [
        " ",
        "\0",
        " \u{8}",
        "\u{c}",
        "\u{15}show clock\r",
        "\u{1b}",
        "\u{1b}[C\u{1b}[D",
        "\u{1b}OC",
        "[A",
        "show interface Ap1\r",
    ] {
        assert!(!AntiIdleText::new(text).brings_back_text(), "{text:?}");
    }
}

/// A key that moves the cursor or edits inside the line puts what follows
/// it, or takes letters away, where the guard cannot read it: `load`,
/// Ctrl-A and `re` run `reload` on a device that edits lines as Emacs does.
/// Such a text is refused when its letters could make a guarded command.
#[test]
fn a_text_that_could_make_a_guarded_command_by_moving_the_cursor_is_refused() {
    let back = |key: &str, times: usize| key.repeat(times);
    let guard = CommandGuard::everywhere();
    for text in [
        "load\u{1}re\r".to_string(),
        "load\u{1}re".into(),
        "LOAD\u{1}RE\r".into(),
        format!("load{}re\r", back("\u{2}", 4)),
        format!("load{}re\r", back("\u{1b}[D", 4)),
        format!("load{}re\r", back("\u{1b}OD", 4)),
        format!("load{}re\r", back("\u{9b}D", 4)),
        "load\u{1b}[Hre\r".into(),
        "load\u{1b}OHre\r".into(),
        "load\u{1b}[1~re\r".into(),
        "load\u{1b}bre\r".into(),
        "load\u{1b}[1;5Dre\r".into(),
        // Letters swapped, and taken away inside the line.
        "reloda\u{14}\r".into(),
        format!("relxoad{}\u{4}\r", back("\u{2}", 4)),
        format!("relxoad{}\u{1b}[3~\r", back("\u{1b}[D", 4)),
        "xreload\u{1}\u{6}\u{8}\r".into(),
        "reload x\u{1b}b\u{b}\r".into(),
        "xx reload\u{1}\u{1b}d\r".into(),
        // Words in another order.
        "erase \u{1}write \r".into(),
        // The line begun by one interval, moved in by the next.
        "re\rshow clock\r\u{5}load\u{1}".into(),
        "show clock\rload\u{1}re\r".into(),
    ] {
        let checked = AntiIdleText::new(text.as_str()).guarded_by(&guard);
        let why = checked.refusal(Encoding::Utf8);
        assert!(
            why.as_deref().is_some_and(|why| why.contains("guarded")),
            "{text:?}: {why:?}"
        );
    }
    // On a host of each platform, whose commands may be shorter.
    let guards = [None, Some("ios"), Some("nxos"), Some("eos"), Some("junos")]
        .into_iter()
        .chain([Some("frr"), Some("srlinux")])
        .map(|platform| CommandGuard::for_platform(platform, &[]));
    for guard in guards {
        for text in [
            // What console servers take for a break, or as their escape.
            "~b",
            "~B",
            "~break",
            "\r~b",
            "\r~break",
            "\u{1}b",
            "\u{1}B",
            "\u{1}break",
            "\u{2}b",
            "\u{1a}b",
            "\u{1c}b",
            "\u{1d}b",
            "\u{1d}send brk\r",
            "\u{5}cl0",
            "\u{5}cl1",
            "\u{1}\u{6}",
            "\u{1b}b",
            "\u{1b}B",
            // What keeps a session from being logged out.
            " \u{8}",
            "\u{1b}[C",
            "\u{1b}[C\u{1b}[D",
            "\u{1}\u{5}",
            "\u{1}\u{b}show clock\r",
            // Followed exactly, so read as before.
            "\u{15}show version\r",
            "show vers\u{8}\u{7f}rsion\r",
            // The key is on another line than the letters.
            "\u{1}\rshow version\r",
        ] {
            let checked = AntiIdleText::new(text).guarded_by(&guard);
            assert_eq!(checked.refusal(Encoding::Utf8), None, "{text:?}");
        }
    }
}

/// What is guarded with no platform and on each built-in one.
fn every_guard() -> Vec<(&'static str, CommandGuard)> {
    ["", "srlinux", "eos", "frr", "ios", "nxos", "junos"]
        .into_iter()
        .map(|name| (name, CommandGuard::for_platform(Some(name), &[])))
        .collect()
}

/// A text that some key or escape makes a guarded command of is refused on
/// every platform, whatever a device makes of the key.
fn assert_refused_everywhere(texts: &[&str]) {
    for (platform, guard) in every_guard() {
        for text in texts {
            let checked = AntiIdleText::new(*text).guarded_by(&guard);
            let why = checked.refusal(Encoding::Utf8);
            assert!(
                why.as_deref().is_some_and(|why| why.contains("guarded")),
                "{platform:?} {text:?}: {why:?}"
            );
        }
    }
}

/// Ctrl-V and Ctrl-Q put the next key on the line as it is, and Ctrl-] and
/// Escape take it: a backspace or an Enter after one is no backspace and no
/// Enter, and a letter after one may be gone. A shell runs `reload` for each
/// of these.
#[test]
fn a_key_that_takes_the_next_one_does_not_hide_a_guarded_command() {
    assert_refused_everywhere(&[
        "rex\u{16}\u{7f}\u{7f}\u{7f}load\r",
        "rex\u{11}\u{7f}\u{7f}\u{7f}load\r",
        "re\u{1d}xload\r",
        "re\u{16}\r\u{7f}load\r",
        "load\u{1}\u{1d}\rre\r",
        "re\u{1b}xload\r",
        "rebx\u{16}\u{7f}\u{7f}\u{7f}oot\r",
        "re\u{1d}xboot\r",
        // The key at the end, what it takes at the start of the next time.
        "xload\rre\u{1d}",
        // A backspace that rubs out something else than the character
        // before it: a word key that stops at a mark, a tab the device
        // took, half a character.
        "re-x\u{17}\u{8}load\r",
        "rex\t\u{7f}load\r",
        "re\u{e9}\u{7f}\u{7f}load\r",
    ]);
}

/// A console server takes its escape out of what is typed, with the
/// letters after it that name what to do (`~b`, `~break`, Ctrl-Z and `b`,
/// Ctrl-E and `cl0`): the device gets the rest.
#[test]
fn a_console_servers_escape_does_not_hide_a_guarded_command() {
    assert_refused_everywhere(&[
        "\r~breload\r",
        "~breload",
        "\r~breakreload\r",
        "\r~.reload\r",
        "\u{1a}breload\r",
        "\u{1}breload\r",
        "\u{1c}breload\r",
        "\u{5}cl0reload\r",
        "\u{15}breload\r",
        // In the middle of a line, and joined up when typed again.
        "re~bload\r",
        "re~breakload\r",
        "load\r~bre",
        "re\u{1a}bload\r",
        // An escape the console server was set to.
        "\r#breload\r",
        "\r!breload\r",
    ]);
}

/// A backspace after an escape does not rub out the letter the console
/// server took with it, but one on the device's line: here the `x`.
#[test]
fn a_backspace_after_a_console_servers_escape_does_not_hide_a_guarded_command() {
    let mut texts = Vec::new();
    for escape in [
        "~b", "~break", "~.", "\u{5}cw", "\u{5}cl0", "\u{1a}b", "\u{1d}xy",
    ] {
        for rubs_out in ['\u{7f}', '\u{8}'] {
            texts.push(format!("rexload\u{2}\u{2}\u{2}\u{2}{escape}{rubs_out}\r"));
            texts.push(format!("rex{escape}{rubs_out}load\r"));
        }
    }
    // Twice over, and an escape that takes its letter from the next time.
    texts.push("rexxload\u{1}\u{6}\u{6}\u{6}\u{6}~b\u{7f}~b\u{7f}\r".into());
    texts.push("b\u{7f}load\rrex~".into());
    assert_refused_everywhere(&texts.iter().map(String::as_str).collect::<Vec<_>>());
}

/// What console servers take for a break, and what keeps a session from
/// being logged out, is refused on no platform.
#[test]
fn ordinary_break_sequences_and_anti_idle_texts_are_not_refused() {
    for (platform, guard) in every_guard() {
        for text in [
            "~b",
            "\r~b",
            "~break",
            "\r~break",
            "~.",
            "\r~.",
            "~B",
            "\u{1}b",
            "\u{1a}b",
            "\u{5}cl0",
            "\u{1d}send brk",
            "\u{1d}send brk\r",
            "\u{1c}",
            "\u{1e}b",
            "\u{7f}",
            "\r ",
            " \r",
            "\r",
            " ",
            " \u{8}",
            "show clock\r",
            "show version\r",
            "show users\r",
            "show ip interface brief\r",
            "! idle\r",
            "# keepalive\r",
            "\u{15}show version\r",
            "\u{15}show reload\r",
        ] {
            let checked = AntiIdleText::new(text).guarded_by(&guard);
            assert_eq!(
                checked.refusal(Encoding::Utf8),
                None,
                "{platform:?} {text:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_whose_effect_cannot_be_read_is_never_typed_nor_asked_about() {
    for text in [
        "\u{10}load\rre\r",
        "\u{1b}[A\r",
        "load\u{1b}OMre",
        "load\u{1}re\r",
    ] {
        let device = RawDevice::sending(Vec::new()).await;
        let send = AntiIdleText::new(text).guarded_by(&CommandGuard::everywhere());
        let target = TelnetTarget {
            anti_idle: Some(AntiIdle {
                every: Duration::from_millis(200),
                send: Some(send),
            }),
            ..device.telnet_target()
        };
        // Even approved.
        let (manager, _) = approving(&[text]);
        let (_id, mut events) = manager.open(SessionTarget::Raw(target), SIZE);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        // With no question, which would come here.
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(device.received(), b"", "{text:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guarded_command_hidden_by_control_characters_is_never_typed_even_approved() {
    let server = TestSshServer::start().await;
    for text in [
        "reload\0\r",
        "x\u{15}reload\r",
        "rel\u{8}\u{8}\u{8}reload\r",
        "load\rre",
    ] {
        let target = host_target(
            &server,
            &format!("anti_idle_send: {}\n", serde_json::to_string(text).unwrap()),
            "",
        );
        let read = target.anti_idle.as_ref().unwrap().send.as_ref().unwrap();
        assert_eq!(read.text(), text);
        assert_eq!(read.guarded(), Some("rel[oad]"));
        let (manager, _) = approving(&[text]);
        let (_id, mut events) = open(&manager, target).await;
        let output = output_for(&mut events, Duration::from_millis(1500)).await;
        assert!(
            !String::from_utf8_lossy(&output).contains("reload"),
            "{text:?}: {output:?}"
        );
    }
}

// #541: a guarded command that ends in a number needs a digit in the text,
// whatever a control key does to its letters.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_with_no_digit_cannot_make_a_command_that_needs_a_number() {
    let server = TestSshServer::start().await;
    for key in ['\u{8}', '\u{1}'] {
        for (end, guarded) in [("", false), ("1", true)] {
            let text = format!("sw tr al vl{key} {end}");
            let target = host_target(
                &server,
                &format!(
                    "platform: ios\nanti_idle_send: {}\n",
                    serde_json::to_string(&text).unwrap()
                ),
                "",
            );
            let read = target.anti_idle.as_ref().unwrap().send.as_ref().unwrap();
            assert_eq!(read.guarded().is_some(), guarded, "{text:?}");
        }
    }
}

// A character the host's encoding lacks goes out as `?`, IOS's help key
// (#446): `rel€oad` on a Latin-1 host is `rel?oad` on the wire, and runs
// `reload`. Such a text is refused, as a paste is.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_the_host_s_encoding_cannot_hold_is_never_typed_nor_asked_about() {
    let server = TestSshServer::start().await;
    let host = format!(
        "address: 127.0.0.1\nport: {}\nencoding: iso-8859-1\nanti_idle: 1\n\
         anti_idle_send: \"rel€oad\\r\"\n",
        server.port()
    );
    let (_temp, workspace) = workspace_of(&[("r1.yaml", host.as_str())]);
    let id = HostId::new("r1.yaml");
    let store = MemoryStore::new();
    let target = Profiles::new(&store, &workspace)
        .prompted_target(&id, USERNAME.into(), PASSWORD.into())
        .unwrap();
    let options = OpenOptions {
        encoding: workspace.resolve_host(&id).unwrap().paste_safety().encoding,
        ..OpenOptions::default()
    };
    assert_eq!(options.encoding, Encoding::Iso8859_1);
    let manager = support::manager();
    let (_id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    // With no question, which would come here.
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    let output = output_for(&mut events, Duration::from_millis(2500)).await;
    assert_eq!(String::from_utf8_lossy(&output), "");

    // Even approved, and with nothing guarded in it. What the encoding
    // holds is typed in it, and UTF-8 holds everything.
    for (text, encoding, sent) in [
        ("€", Encoding::Iso8859_1, None),
        ("é", Encoding::Iso8859_1, Some(&b"\xe9"[..])),
        ("€", Encoding::Windows1252, Some(b"\x80")),
        ("€", Encoding::Utf8, Some("€".as_bytes())),
    ] {
        let device = RawDevice::sending(Vec::new()).await;
        let target = TelnetTarget {
            anti_idle: typed(text, Duration::from_millis(200)),
            ..device.telnet_target()
        };
        let options = OpenOptions {
            encoding,
            ..OpenOptions::default()
        };
        let (manager, _) = approving(&[text]);
        let (_id, mut events) = manager.open_with(SessionTarget::Raw(target), SIZE, options);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let received = device.received();
        match sent {
            None => assert_eq!(received, b"", "{text} in {encoding:?}"),
            Some(sent) => assert!(received.starts_with(sent), "{text}: {received:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_a_production_host_the_question_says_so() {
    let server = TestSshServer::start().await;
    let target = host_target(
        &server,
        "environment: production\nanti_idle_send: \" \"\n",
        "",
    );
    let manager = support::manager();
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);

    let question = anti_idle_question(&mut events).await;
    let asked = question.anti_idle.unwrap();
    assert!(asked.production);
    assert_eq!(asked.shown, " ");
    assert_eq!(asked.every_secs, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_tcp_to_this_computer_gets_no_unapproved_text_either() {
    let device = RawDevice::sending(Vec::new()).await;
    let target = TelnetTarget {
        anti_idle: typed_z(Duration::from_millis(200)),
        ..device.telnet_target()
    };

    // Nobody answers: nothing is sent, the device is not even reached.
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Raw(target.clone()), SIZE);
    let question = anti_idle_question(&mut events).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(device.received(), b"");
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(count(&device.received(), b'Z'), 0);
    manager.close(id).unwrap();

    // Approved on this computer: typed.
    let (approved, _) = approving(&["Z"]);
    let (_id, mut events) = approved.open(SessionTarget::Raw(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(count(&device.received(), b'Z') >= 2);
}

// The settings.

fn workspace_of(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (file, text) in files {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn from<T>(value: T, origin: Origin) -> Effective<T> {
    Effective { value, origin }
}

fn folder(path: &str) -> Origin {
    Origin::Folder { path: path.into() }
}

#[test]
fn the_settings_inherit_like_the_others_and_default_to_how_it_always_was() {
    let (_temp, workspace) = workspace_of(&[
        (
            "Far/_folder.yaml",
            "keepalive: 60\nkeepalive_max: 5\nanti_idle: 120\nanti_idle_send: \"\\r\"\n",
        ),
        ("Far/a.yaml", "address: 10.9.0.1\n"),
        (
            "Far/b.yaml",
            "address: 10.9.0.2\nkeepalive: off\nkeepalive_max: 1\nanti_idle: off\n",
        ),
        ("c.yaml", "address: 10.0.0.3\n"),
    ]);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let settings = |id: &str| workspace.resolve_host(&HostId::new(id)).unwrap().settings;

    let a = settings("Far/a.yaml");
    assert_eq!(
        a.keepalive,
        Some(from(Interval::Seconds(60), folder("Far")))
    );
    assert_eq!(a.keepalive_max, from(5, folder("Far")));
    assert_eq!(a.anti_idle, from(Interval::Seconds(120), folder("Far")));
    assert_eq!(
        a.anti_idle_send,
        Some(from("\r".to_string(), folder("Far")))
    );

    let b = settings("Far/b.yaml");
    assert_eq!(b.keepalive, Some(from(Interval::Off, Origin::Host)));
    assert_eq!(b.keepalive_max, from(1, Origin::Host));
    assert_eq!(b.anti_idle, from(Interval::Off, Origin::Host));
    // Inherited next to an off: the string stays set, unused.
    assert_eq!(
        b.anti_idle_send,
        Some(from("\r".to_string(), folder("Far")))
    );

    let c = settings("c.yaml");
    assert_eq!(c.keepalive, None);
    assert_eq!(c.keepalive_max, from(11, Origin::Default));
    assert_eq!(c.anti_idle, from(Interval::Off, Origin::Default));
    assert_eq!(c.anti_idle_send, None);
}

#[test]
fn the_settings_reach_the_targets_of_a_host() {
    let (_temp, workspace) = workspace_of(&[
        (
            "Far/_folder.yaml",
            "keepalive: 60\nkeepalive_max: 5\nanti_idle: 120\nanti_idle_send: \"x\"\n",
        ),
        ("Far/a.yaml", "address: 10.9.0.1\n"),
        ("Far/off.yaml", "address: 10.9.0.2\nkeepalive: off\n"),
        ("Far/quiet.yaml", "address: 10.9.0.3\nanti_idle: off\n"),
        ("Far/t.yaml", "address: 10.9.0.4\nprotocol: telnet\n"),
        ("plain.yaml", "address: 10.0.0.3\nanti_idle: 30\n"),
        ("none.yaml", "address: 10.0.0.4\n"),
    ]);
    let ssh = |id: &str| {
        workspace
            .resolve_host(&HostId::new(id))
            .unwrap()
            .ssh_target(USERNAME.into(), PASSWORD.into())
    };

    let a = ssh("Far/a.yaml");
    assert_eq!(a.keepalive, Keepalive::Every(Duration::from_secs(60)));
    assert_eq!(a.keepalive_max, 5);
    assert_eq!(
        a.anti_idle,
        Some(AntiIdle {
            every: Duration::from_secs(120),
            send: Some(AntiIdleText::new("x"))
        })
    );
    assert_eq!(ssh("Far/off.yaml").keepalive, Keepalive::Off);
    assert_eq!(ssh("Far/quiet.yaml").anti_idle, None);
    // Without a string: nothing the device shows.
    assert_eq!(
        ssh("plain.yaml").anti_idle,
        Some(AntiIdle {
            every: Duration::from_secs(30),
            send: None
        })
    );
    let none = ssh("none.yaml");
    assert_eq!(none.keepalive, Keepalive::PerConnectTimeout);
    assert_eq!(none.keepalive_max, 11);
    assert_eq!(none.anti_idle, None);

    let telnet = workspace
        .resolve_host(&HostId::new("Far/t.yaml"))
        .unwrap()
        .telnet_target();
    assert_eq!(telnet.anti_idle, a.anti_idle);

    // Through the profiles, which add the jump hosts, the same.
    let store = MemoryStore::new();
    let through = Profiles::new(&store, &workspace)
        .prompted_target(&HostId::new("Far/a.yaml"), USERNAME.into(), PASSWORD.into())
        .unwrap();
    assert_eq!(through.keepalive, a.keepalive);
    assert_eq!(through.anti_idle, a.anti_idle);
}

#[test]
fn the_settings_are_written_to_the_file_and_cleared_again() {
    let (temp, mut workspace) = workspace_of(&[("_folder.yaml", "description: x\n")]);

    let mut settings = Settings {
        keepalive: Some(Interval::Seconds(45)),
        keepalive_max: Some(4),
        anti_idle: Some(Interval::Seconds(90)),
        anti_idle_send: Some(" ".into()),
        ..Settings::default()
    };
    workspace.write_folder_settings("", &settings).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("_folder.yaml")).unwrap(),
        "description: x\nkeepalive: 45\nkeepalive_max: 4\nanti_idle: 90\nanti_idle_send: ' '\n"
    );
    let reopened = Workspace::open(temp.path()).unwrap();
    assert_eq!(reopened.folder("").unwrap().settings, {
        let mut read = settings.clone();
        read.anti_idle_send = Some(" ".into());
        read
    });

    settings.keepalive = Some(Interval::Off);
    settings.anti_idle = Some(Interval::Off);
    workspace.write_folder_settings("", &settings).unwrap();
    let text = fs::read_to_string(temp.path().join("_folder.yaml")).unwrap();
    assert!(text.contains("keepalive: off\n"), "{text}");
    assert!(text.contains("anti_idle: off\n"), "{text}");

    workspace
        .write_folder_settings("", &Settings::default())
        .unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("_folder.yaml")).unwrap(),
        "description: x\n"
    );
}

#[test]
fn settings_out_of_range_are_refused_when_written_and_reported_when_read() {
    let (_temp, workspace) = workspace_of(&[]);
    let refused = |edit: Settings| {
        let mut workspace = workspace.clone();
        matches!(
            workspace.write_folder_settings("", &edit),
            Err(EditError::Invalid(_))
        )
    };
    assert!(refused(Settings {
        keepalive: Some(Interval::Seconds(0)),
        ..Settings::default()
    }));
    assert!(refused(Settings {
        keepalive: Some(Interval::Seconds(MAX_INTERVAL_SECONDS + 1)),
        ..Settings::default()
    }));
    assert!(refused(Settings {
        anti_idle: Some(Interval::Seconds(0)),
        ..Settings::default()
    }));
    assert!(refused(Settings {
        keepalive_max: Some(0),
        ..Settings::default()
    }));
    assert!(refused(Settings {
        keepalive_max: Some(MAX_KEEPALIVE_MAX + 1),
        ..Settings::default()
    }));
    assert!(refused(Settings {
        anti_idle_send: Some("x".repeat(MAX_ANTI_IDLE_SEND_BYTES + 1)),
        ..Settings::default()
    }));
    assert!(!refused(Settings {
        keepalive: Some(Interval::Seconds(MAX_INTERVAL_SECONDS)),
        keepalive_max: Some(MAX_KEEPALIVE_MAX),
        ..Settings::default()
    }));

    for text in [
        "keepalive: 0\n",
        "keepalive: soon\n",
        "keepalive: -5\n",
        "anti_idle: 100000\n",
        "keepalive_max: 0\n",
        "anti_idle_send: 5\n",
    ] {
        let (_temp, workspace) = workspace_of(&[("a.yaml", &format!("address: 10.0.0.1\n{text}"))]);
        assert!(
            !workspace.problems().is_empty(),
            "{text:?} was not reported"
        );
    }
}

#[test]
fn the_interval_is_a_number_or_off_over_the_ipc() {
    let settings = Settings {
        keepalive: Some(Interval::Off),
        anti_idle: Some(Interval::Seconds(30)),
        ..Settings::default()
    };
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["keepalive"], "off");
    assert_eq!(json["anti_idle"], 30);
    assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), settings);
    assert!(serde_json::from_value::<Interval>(serde_json::json!("sometimes")).is_err());
}
