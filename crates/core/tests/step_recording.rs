//! "Record…" on a session (#162): what the user types and the prompts the
//! device shows become a draft of steps, over SSH to a device-mode test
//! server. Each line typed is a step that waits for the prompt seen after
//! it; questions answered mid-command are answers; what is typed while the
//! device does not echo, or at a password question, is a placeholder and
//! never the text.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::guard::CommandGuard;
use enodix_core::layout::InputOrigin;
use enodix_core::paste::PasteSafety;
use enodix_core::platform::{PlatformDefinition, BUILT_IN_PLATFORMS};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    TerminalSize,
};
use enodix_core::steps::{
    Answer, Permission, RecordError, Recordings, RunEnd, RunEvent, Step, StepRuns, Steps, Wait,
};
use enodix_core::template::Variables;
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, unprivileged_prompt, EchoStyle,
    TestSshServer, CONFIRM, CONFIRMED, ENABLE_QUESTION, ENABLE_SECRET, WAIT,
};
use tokio::sync::mpsc;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// What the terminal was shown.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<u8>>>);

impl Shown {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// Waits until the terminal shows `text` `times` times in all.
    async fn wait_for(&self, text: &str, times: usize) {
        let deadline = Instant::now() + WAIT;
        while self.text().matches(text).count() < times {
            assert!(
                Instant::now() < deadline,
                "{text:?} not shown {times} times: {:?}",
                self.text()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// Takes the session's events as a window would.
fn consume(mut events: SessionEvents) -> Shown {
    let shown = Shown::default();
    let kept = shown.clone();
    tokio::spawn(async move {
        while let Some(event) = events.next().await {
            if let SessionEvent::Output(bytes) = event {
                events.acknowledge(bytes.len());
                kept.0.lock().unwrap().extend_from_slice(&bytes);
            }
        }
    });
    shown
}

/// A session to a device-mode server called `r1`, at its prompt.
async fn device(unprivileged: bool) -> (TestSshServer, SessionManager, SessionId, Shown) {
    let server = if unprivileged {
        TestSshServer::start_unprivileged_device("r1").await
    } else {
        TestSshServer::start_device("r1").await
    };
    let manager = SessionManager::new(known_hosts());
    let prompt = if unprivileged {
        unprivileged_prompt("r1")
    } else {
        device_prompt("r1")
    };
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &prompt).await;
    (server, manager, id, consume(events))
}

/// Sends `bytes` to the session as its terminal would, and gives the
/// recording the same copy the shell gives it.
fn send(
    manager: &SessionManager,
    recordings: &Recordings,
    id: SessionId,
    origin: InputOrigin,
    bytes: &str,
) {
    manager.write(id, bytes.as_bytes().to_vec()).unwrap();
    recordings.input(id, origin, bytes.as_bytes());
}

fn typed(manager: &SessionManager, recordings: &Recordings, id: SessionId, bytes: &str) {
    send(manager, recordings, id, InputOrigin::Typed, bytes);
}

fn ios() -> PlatformDefinition {
    BUILT_IN_PLATFORMS
        .iter()
        .find(|platform| platform.name == "ios")
        .unwrap()
        .definition()
}

/// The wait for the whole line `line`, as a recording without a platform
/// makes it.
fn whole_line(line: &str) -> Wait {
    Wait::For(format!(r"/(?m)^{}[ \t]*$/", regex::escape(line)))
}

#[tokio::test]
async fn typed_lines_become_steps_waiting_for_the_prompt_seen_after_them() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    assert!(recordings.recording(id));
    assert_eq!(
        recordings.start(&manager, id, None),
        Err(RecordError::AlreadyRecording)
    );

    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 1).await;
    typed(&manager, &recordings, id, "echo hello\r");
    shown.wait_for("r1# ", 2).await;
    // The terminal's reply to a query is not the user's.
    recordings.input(id, InputOrigin::Reply, b"\x1b[1;1R");

    let steps = recordings.stop(id).unwrap();
    assert!(!recordings.recording(id));
    // No platform: each waits for the very line the device showed.
    assert_eq!(
        steps,
        Steps::new(vec![
            Step::send("show hostname").waiting(whole_line("r1#")),
            Step::send("echo hello").waiting(whole_line("r1#")),
        ])
    );
    assert_eq!(steps.problem(), None);

    // The steps recorded run as they were typed, and their waits end.
    let plan = steps.fill(&Variables::new(), None).unwrap();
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
    let (report, mut events) = mpsc::unbounded_channel();
    runs.start(&manager, id, plan, &permission, move |event| {
        let _ = report.send(event);
    })
    .unwrap();
    let end = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(RunEvent::Ended { end, .. }) = events.recv().await {
                return end;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(end, RunEnd::Finished);
    shown.wait_for("hello\r\n", 2).await;
}

#[tokio::test]
async fn with_the_hosts_platform_a_step_waits_for_its_prompt() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, Some(&ios())).unwrap();
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 1).await;
    // A prompt the platform does not know: the line itself.
    typed(&manager, &recordings, id, "prompt odd!\r");
    shown.wait_for("odd!# ", 1).await;
    // Pasted lines are recorded as their lines too.
    send(&manager, &recordings, id, InputOrigin::Pasted, "prompt\r");
    shown.wait_for("r1# ", 2).await;

    let steps = recordings.stop(id).unwrap();
    assert_eq!(
        steps.steps,
        vec![
            Step::send("show hostname"),
            Step::send("prompt odd!").waiting(whole_line("odd!#")),
            Step::send("prompt"),
        ]
    );
    assert!(steps.answers.is_empty(), "{steps:?}");
}

#[tokio::test]
async fn a_password_typed_without_echo_is_a_placeholder_and_never_recorded() {
    let (_server, manager, id, shown) = device(true).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();

    typed(&manager, &recordings, id, "enable\r");
    shown.wait_for(ENABLE_QUESTION, 1).await;
    // Typed a key at a time, as a person does.
    for key in ENABLE_SECRET.chars() {
        typed(&manager, &recordings, id, &key.to_string());
    }
    typed(&manager, &recordings, id, "\r");
    shown.wait_for("r1# ", 1).await;
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 2).await;

    let steps = recordings.stop(id).unwrap();
    assert_eq!(
        steps.steps,
        vec![
            Step::send("enable").waiting(whole_line("r1#")),
            Step::send("show hostname").waiting(whole_line("r1#")),
        ]
    );
    assert_eq!(
        steps.answers,
        vec![Answer {
            when: ENABLE_QUESTION.trim().into(),
            send: "{{password}}".into(),
        }]
    );
    assert_eq!(steps.variables(), vec!["password".to_string()]);
    // The secret is nowhere in the draft, its debug output or its file
    // form, not even in part.
    let secret = ENABLE_SECRET;
    for text in [format!("{steps:?}"), serde_json::to_string(&steps).unwrap()] {
        assert!(!text.contains(secret), "{text}");
        assert!(!text.contains("sesame"), "{text}");
    }
    assert!(!format!("{recordings:?}").contains("sesame"));
}

#[tokio::test]
async fn a_line_the_device_does_not_echo_is_taken_as_secret() {
    let (server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 1).await;
    // No echo, at an ordinary prompt: no pattern says it is secret, the
    // missing echo does.
    server.quirks().echo(EchoStyle::Off);
    typed(&manager, &recordings, id, "echo topsecret\r");
    shown.wait_for("topsecret\r\n", 1).await;
    shown.wait_for("r1# ", 2).await;

    let steps = recordings.stop(id).unwrap();
    assert_eq!(
        steps
            .steps
            .iter()
            .map(|s| s.send.clone())
            .collect::<Vec<_>>(),
        vec![Some("show hostname".into()), Some("{{secret}}".into())]
    );
    assert!(!format!("{steps:?}").contains("topsecret"));
}

#[tokio::test]
async fn a_question_answered_mid_command_is_an_answer() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, Some(&ios())).unwrap();
    typed(&manager, &recordings, id, "ask Proceed with reload?\r");
    shown.wait_for(CONFIRM, 1).await;
    typed(&manager, &recordings, id, "y\r");
    shown.wait_for(&format!("{CONFIRMED}y"), 1).await;
    shown.wait_for("r1# ", 1).await;
    // A line typed and taken back with Ctrl+C is not recorded.
    typed(&manager, &recordings, id, "show nothing\x03");
    shown.wait_for("r1# ", 2).await;

    let steps = recordings.stop(id).unwrap();
    assert_eq!(steps.steps, vec![Step::send("ask Proceed with reload?")]);
    assert_eq!(
        steps.answers,
        vec![Answer {
            when: format!("Proceed with reload? {CONFIRM}"),
            send: "y".into(),
        }]
    );
    assert_eq!(steps.problem(), None);
}

#[tokio::test]
async fn a_discarded_recording_keeps_nothing() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 1).await;
    typed(&manager, &recordings, id, "half typed");

    assert!(recordings.discard(id));
    assert!(!recordings.recording(id));
    assert_eq!(recordings.stop(id), None);
    assert!(!recordings.discard(id));
    // Input after it is not recorded anywhere, and is still sent.
    typed(&manager, &recordings, id, "\r");
    shown.wait_for("r1# ", 2).await;

    // A new recording starts empty.
    recordings.start(&manager, id, None).unwrap();
    let steps = recordings.stop(id).unwrap();
    assert!(steps.steps.is_empty());
}

#[tokio::test]
async fn a_session_that_is_not_connected_is_not_recorded() {
    let (_server, manager, _id, _shown) = device(false).await;
    let recordings = Recordings::new();
    assert_eq!(
        recordings.start(&manager, SessionId(9999), None),
        Err(RecordError::NotConnected)
    );
}
