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
use support::raw::RawDevice;
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, unprivileged_prompt, EchoStyle,
    TestSshServer, CONFIRM, CONFIRMED, CONTINUE, ENABLE_QUESTION, ENABLE_SECRET, WAIT,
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
    // Typed and echoed, never sent: no step, and no part of the last wait.
    typed(&manager, &recordings, id, "show hostn");
    shown.wait_for("r1# show hostn", 1).await;

    let steps = recordings.stop(id).unwrap().steps;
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

    let steps = recordings.stop(id).unwrap().steps;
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

    let steps = recordings.stop(id).unwrap().steps;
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

    let steps = recordings.stop(id).unwrap().steps;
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

    let steps = recordings.stop(id).unwrap().steps;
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
    let steps = recordings.stop(id).unwrap().steps;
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

/// Each secret, written inside a line, as the user would: typed, pasted
/// (a configuration, a filled snippet) and recalled (a line edited with a
/// key the recording does not follow, so the echo says what it is).
const INLINE: &[(InputOrigin, &str, &str)] = &[
    (InputOrigin::Typed, "username admin secret ", "s3cr3tA"),
    (InputOrigin::Typed, "enable secret 5 ", "s3cr3tB"),
    (InputOrigin::Typed, "snmp-server community ", "s3cr3tC"),
    (InputOrigin::Pasted, "pre-shared-key ", "s3cr3tD"),
    (
        InputOrigin::Pasted,
        "ntp authentication-key 1 md5 ",
        "s3cr3tE",
    ),
    (InputOrigin::Pasted, "key-string 7 ", "s3cr3tF"),
    (InputOrigin::Typed, "\x01key ", "s3cr3tG"),
    (InputOrigin::Typed, "auth sha ", "s3cr3tH"),
];

#[tokio::test]
async fn a_secret_inside_a_line_is_a_placeholder_and_never_recorded() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    for (at, (origin, line, secret)) in INLINE.iter().enumerate() {
        send(
            &manager,
            &recordings,
            id,
            *origin,
            &format!("{line}{secret}\r"),
        );
        shown.wait_for("r1# ", at + 1).await;
    }
    // Lines with the same words and nothing secret stay as typed.
    typed(&manager, &recordings, id, "crypto key generate rsa\r");
    shown.wait_for("r1# ", INLINE.len() + 1).await;

    let recorded = recordings.stop(id).unwrap();
    let sends: Vec<String> = recorded
        .steps
        .steps
        .iter()
        .map(|step| step.send.clone().unwrap())
        .collect();
    assert_eq!(
        sends,
        vec![
            "username admin secret {{secret}}",
            "enable secret 5 {{secret_2}}",
            "snmp-server community {{secret_3}}",
            "pre-shared-key {{secret_4}}",
            "ntp authentication-key 1 md5 {{secret_5}}",
            "key-string 7 {{secret_6}}",
            "key {{secret_7}}",
            "auth sha {{secret_8}}",
            "crypto key generate rsa",
        ]
    );
    // Each masked step is named in the draft's notes.
    assert_eq!(recorded.notes.len(), INLINE.len(), "{:?}", recorded.notes);
    assert!(
        recorded.notes[0].starts_with("Step 1:"),
        "{:?}",
        recorded.notes
    );
    for text in [
        format!("{recorded:?}"),
        serde_json::to_string(&recorded).unwrap(),
    ] {
        for (_, _, secret) in INLINE {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

/// Lines whose secret runs to the end of the line, or follows `=`: each
/// line, what the draft should send, and the values it must not show.
const TO_THE_END: &[(&str, &str, &[&str])] = &[
    (
        "local-user x password irreversible-cipher Hu4weiA",
        "local-user x password irreversible-cipher {{secret}}",
        &["Hu4weiA"],
    ),
    (
        "password cipher Hu4weiB",
        "password cipher {{secret_2}}",
        &["Hu4weiB"],
    ),
    (
        "password simple Hu4weiC two words",
        "password simple {{secret_3}}",
        &["Hu4weiC", "two words"],
    ),
    (
        "username a password 1234 role network-admin",
        "username a password {{secret_4}} role network-admin",
        &["1234"],
    ),
    (
        "/user add name=a password=Mikr0tikA group=full",
        "/user add name=a password={{secret_5}} group=full",
        &["Mikr0tikA"],
    ),
    // On a menu of secrets, `name=` is one too.
    (
        "/ppp secret add name=Us3rB secret=Mikr0tikB",
        "/ppp secret add name={{secret_6}} secret={{secret_7}}",
        &["Us3rB", "Mikr0tikB"],
    ),
    ("set passwd F0rtiA", "set passwd {{secret_8}}", &["F0rtiA"]),
    (
        "set psksecret F0rtiB",
        "set psksecret {{secret_9}}",
        &["F0rtiB"],
    ),
    (
        "/snmp community add name=C0mmA addresses=10.0.0.0/8",
        "/snmp community add name={{secret_10}} addresses=10.0.0.0/8",
        &["C0mmA"],
    ),
    (
        "/ip ipsec peer add address=1.2.3.4 secret=Ips3cA",
        "/ip ipsec peer add address=1.2.3.4 secret={{secret_11}}",
        &["Ips3cA"],
    ),
    // A password that is a type word, alone after the keyword.
    ("password plain", "password {{secret_12}}", &["plain"]),
    (
        "username b secret hash",
        "username b secret {{secret_13}}",
        &["hash"],
    ),
    (
        "set password= Sp4ceA",
        "set password= {{secret_14}}",
        &["Sp4ceA"],
    ),
    (
        "sshpass -p Fl4gA ssh admin@r1",
        "sshpass -p {{secret_15}} ssh admin@r1",
        &["Fl4gA"],
    ),
    (
        "tool --password Fl4gB --host r1",
        "tool --password {{secret_16}} --host r1",
        &["Fl4gB"],
    ),
];

#[tokio::test]
async fn a_secret_to_the_end_of_the_line_is_masked_whole() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    for (at, (line, _, _)) in TO_THE_END.iter().enumerate() {
        typed(&manager, &recordings, id, &format!("{line}\r"));
        shown.wait_for("r1# ", at + 1).await;
    }

    let recorded = recordings.stop(id).unwrap();
    let sends: Vec<String> = recorded
        .steps
        .steps
        .iter()
        .map(|step| step.send.clone().unwrap())
        .collect();
    let expected: Vec<&str> = TO_THE_END.iter().map(|(_, send, _)| *send).collect();
    assert_eq!(sends, expected);
    assert_eq!(
        recorded.notes.len(),
        TO_THE_END.len(),
        "{:?}",
        recorded.notes
    );
    for text in [
        format!("{recorded:?}"),
        serde_json::to_string(&recorded).unwrap(),
    ] {
        for (_, _, secrets) in TO_THE_END {
            for secret in *secrets {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }
}

#[tokio::test]
async fn lines_that_go_on_with_a_secret_are_secret_until_the_prompt_returns() {
    let (_server, manager, id, shown) = device(false).await;
    let continuation = std::str::from_utf8(CONTINUE).unwrap();
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    typed(
        &manager,
        &recordings,
        id,
        "multiline username a password first-H4lf\r",
    );
    shown.wait_for(continuation, 1).await;
    for (at, line) in ["second-H4lf", "third-H4lf", "fourth-H4lf"]
        .iter()
        .enumerate()
    {
        typed(&manager, &recordings, id, &format!("{line}\r"));
        shown.wait_for(continuation, at + 2).await;
    }
    typed(&manager, &recordings, id, ".\r");
    shown.wait_for("r1# ", 1).await;
    typed(&manager, &recordings, id, "show clock\r");
    shown.wait_for("r1# ", 2).await;

    let recorded = recordings.stop(id).unwrap();
    let sends: Vec<String> = recorded
        .steps
        .steps
        .iter()
        .map(|step| step.send.clone().unwrap())
        .collect();
    assert_eq!(
        sends,
        vec![
            "multiline username a password {{secret}}",
            "{{secret_2}}",
            "{{secret_3}}",
            "{{secret_4}}",
            "{{secret_5}}",
            // Back at the prompt: the line typed.
            "show clock",
        ]
    );
    assert_eq!(recorded.notes.len(), 5, "{:?}", recorded.notes);
    for text in [
        format!("{recorded:?}"),
        serde_json::to_string(&recorded).unwrap(),
    ] {
        assert!(!text.contains("H4lf"), "{text}");
    }
}

#[tokio::test]
async fn a_password_typed_ahead_is_not_judged_by_the_line_before() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    // Both lines at once: the second goes before the device showed
    // anything of the first, whose echo holds the same word.
    typed(
        &manager,
        &recordings,
        id,
        "echo ssh -l admin 10.0.0.1\radmin\r",
    );
    shown.wait_for("r1# ", 2).await;

    let steps = recordings.stop(id).unwrap().steps;
    assert_eq!(
        steps
            .steps
            .iter()
            .map(|s| s.send.clone())
            .collect::<Vec<_>>(),
        vec![
            Some("echo ssh -l admin 10.0.0.1".into()),
            Some("{{secret}}".into())
        ]
    );
}

/// What the device still echoes when the next line comes, or the recording
/// stops, is in no wait: a secret in it would be saved with the steps.
#[tokio::test]
async fn an_echo_that_has_not_ended_is_in_no_wait() {
    // Whole, in part, and broken by the device where its own line is full.
    for echo in [
        "username bob secret Hunter2",
        "username bob secret Hun",
        "username bob secret Hu\r\nnter2",
    ] {
        for next in [Some("show clock\r"), None] {
            let device = RawDevice::answering(b"r1# ", &[echo.as_bytes()]).await;
            let manager = SessionManager::new(known_hosts());
            let target = SessionTarget::Raw(device.telnet_target());
            let (id, mut events) = manager.open(target, SIZE);
            assert_eq!(next_state(&mut events).await, SessionState::Connecting);
            assert_eq!(next_state(&mut events).await, SessionState::Connected);
            let recordings = Recordings::new();
            recordings.start(&manager, id, None).unwrap();
            let shown = consume(events);
            shown.wait_for("r1# ", 1).await;
            typed(&manager, &recordings, id, "username bob secret Hunter2\r");
            shown.wait_for(echo, 1).await;
            if let Some(next) = next {
                typed(&manager, &recordings, id, next);
            }
            let recorded = recordings.stop(id).unwrap();
            let kept = serde_json::to_string(&recorded).unwrap();
            assert!(!kept.contains("Hu"), "{echo:?} {next:?}: {kept}");
            assert!(!kept.contains("nter2"), "{echo:?} {next:?}: {kept}");
            assert_eq!(recorded.steps.steps[0].wait, whole_line("r1#"));
        }
    }
}

/// A path of another system is masked as any line, not as RouterOS's.
#[tokio::test]
async fn a_line_that_starts_with_a_slash_is_masked_too() {
    let lines = [
        (
            "/system aaa authentication admin-user password NewPass1",
            "/system aaa authentication admin-user password {{secret}}",
        ),
        (
            "/configure system security user bob password NewPass1",
            "/configure system security user bob password {{secret_2}}",
        ),
        (
            "/system snmp community NewPass1",
            "/system snmp community {{secret_3}}",
        ),
        (
            "/interface wireless set 0 wpa2-pre-shared-key=NewPass1 comment=key",
            "/interface wireless set 0 wpa2-pre-shared-key={{secret_4}} comment=key",
        ),
        ("/ppp secret print", "/ppp secret print"),
    ];
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    for (at, (line, _)) in lines.iter().enumerate() {
        typed(&manager, &recordings, id, &format!("{line}\r"));
        shown.wait_for("r1# ", at + 1).await;
    }
    let recorded = recordings.stop(id).unwrap();
    let sends = recorded.steps.steps.iter().map(|s| s.send.clone().unwrap());
    assert_eq!(
        sends.collect::<Vec<_>>(),
        lines.map(|(_, expected)| expected.to_string())
    );
}

/// What a recording makes of `lines`, each typed once the prompt is back.
async fn recorded_of(lines: &[&str]) -> (Vec<String>, Vec<String>) {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    for (at, line) in lines.iter().enumerate() {
        typed(&manager, &recordings, id, &format!("{line}\r"));
        shown.wait_for("r1# ", at + 1).await;
    }
    let recorded = recordings.stop(id).unwrap();
    let steps = recorded.steps.steps.into_iter();
    (steps.map(|s| s.send.unwrap()).collect(), recorded.notes)
}

#[tokio::test]
async fn values_that_a_command_or_the_line_before_tells_are_masked() {
    let lines = [
        (
            "/interface wifi security add name=office passphrase=Hidden1 pin=Hidden2",
            "/interface wifi security add name=office passphrase={{secret}} pin={{secret_2}}",
        ),
        (
            "/tool fetch url=\"ftp://bob:Hidden3@host/x\"",
            "/tool fetch url=\"ftp://bob:{{secret_3}}@host/x\"",
        ),
        (
            "/container envs add name=db value=Hidden4",
            "/container envs add name=db value={{secret_4}}",
        ),
        ("/snmp community", "/snmp community"),
        ("add name=Hidden5", "add name={{secret_5}}"),
        (
            "config system snmp community",
            "config system snmp community",
        ),
        ("edit 1", "edit 1"),
        ("set name \"Hidden6\"", "set name {{secret_6}}"),
        ("next", "next"),
        ("end", "end"),
        ("set name \"inside\"", "set name \"inside\""),
        ("interface Vlan10", "interface Vlan10"),
        ("hsrp 10", "hsrp 10"),
        ("authentication Hidden7", "authentication {{secret_7}}"),
        ("tacacs server T", "tacacs server T"),
        ("key 1234", "key {{secret_8}}"),
        ("exit", "exit"),
        ("key 1234", "key 1234"),
        ("key 12345678", "key {{secret_9}}"),
        ("radius server R", "radius server R"),
        ("key chain KC", "key chain KC"),
        ("key 1", "key 1"),
        ("set community 65000:100", "set community 65000:100"),
        (
            "mysql -uroot -pHidden8 mydb",
            "mysql -uroot -p{{secret_10}} mydb",
        ),
        ("ssh -p2222 host", "ssh -p2222 host"),
    ];
    // `exit` would end the session of the test's device.
    let lines = lines.map(|(line, expected)| match line {
        "exit" => ("quit", "quit"),
        _ => (line, expected),
    });
    let (sends, _) = recorded_of(&lines.map(|(line, _)| line)).await;
    assert_eq!(sends, lines.map(|(_, expected)| expected));
}

#[tokio::test]
async fn the_lines_of_a_pasted_key_are_never_recorded() {
    let body = "MIIEpAIBAAKCAQEA7bq0hiddenHIDDEN0123456789abcdefABCDEF+/0123456789";
    let (sends, notes) = recorded_of(&[
        "-----BEGIN RSA PRIVATE KEY-----",
        body,
        "aGlkZGVu",
        "-----END RSA PRIVATE KEY-----",
        "show clock",
        body,
        "-----BEGIN RSA PRIVATE KEY-----",
        "aGlkZGVu",
        "show clock",
        "show",
    ])
    .await;
    assert_eq!(
        sends,
        [
            "-----BEGIN RSA PRIVATE KEY-----",
            "{{secret}}",
            "{{secret_2}}",
            "-----END RSA PRIVATE KEY-----",
            "show clock",
            // Without its marks too.
            "{{secret_3}}",
            // One that was given up.
            "-----BEGIN RSA PRIVATE KEY-----",
            "{{secret_4}}",
            "show clock",
            "show",
        ]
    );
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("a key or a certificate"), "{notes:?}");
}

#[tokio::test]
async fn a_line_echoed_as_asterisks_is_taken_as_secret() {
    let (server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    server.quirks().echo(EchoStyle::Stars);
    typed(&manager, &recordings, id, "echo hidden\r");
    shown.wait_for("r1# ", 1).await;

    let steps = recordings.stop(id).unwrap().steps;
    assert_eq!(steps.steps[0].send.as_deref(), Some("{{secret}}"));
    assert!(!format!("{steps:?}").contains("hidden"));
}

#[tokio::test]
async fn a_prompt_that_comes_in_pieces_is_waited_for_whole() {
    let server = TestSshServer::start_device("r1").await;
    server.set_shell_start(vec![
        (Duration::from_millis(50), b"r".to_vec()),
        (Duration::from_millis(150), b"1# ".to_vec()),
    ]);
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let recordings = Recordings::new();
    // From before the prompt's first piece.
    recordings.start(&manager, id, None).unwrap();
    let shown = consume(events);
    shown.wait_for("r1# ", 1).await;
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 2).await;
    typed(&manager, &recordings, id, "echo hi\r");
    shown.wait_for("r1# ", 3).await;

    let steps = recordings.stop(id).unwrap().steps;
    assert_eq!(
        steps.steps,
        vec![
            Step::send("show hostname").waiting(whole_line("r1#")),
            Step::send("echo hi").waiting(whole_line("r1#")),
        ]
    );
}

#[tokio::test]
async fn lines_typed_after_late_output_with_no_prompt_are_steps() {
    // The smoke test's screen: a prompt, then words printed late by a
    // stopped run, so recording starts with no prompt on the last line.
    let server = TestSshServer::start_device("r1").await;
    server.set_shell_start(vec![
        (Duration::from_millis(20), b"r1# kept-23".to_vec()),
        (
            Duration::from_millis(100),
            b"\r\nstay-a\r\nstay-b\r\n".to_vec(),
        ),
    ]);
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let shown = consume(events);
    shown.wait_for("stay-b\r\n", 1).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    typed(&manager, &recordings, id, "show hostname\r");
    shown.wait_for("r1# ", 2).await;
    typed(&manager, &recordings, id, "echo hi\r");
    shown.wait_for("r1# ", 3).await;

    let recorded = recordings.stop(id).unwrap();
    assert_eq!(
        recorded.steps.steps,
        vec![
            Step::send("show hostname").waiting(whole_line("r1#")),
            Step::send("echo hi").waiting(whole_line("r1#")),
        ]
    );
    assert!(recorded.notes.is_empty(), "{:?}", recorded.notes);
}

#[tokio::test]
async fn a_second_different_answer_to_a_question_is_dropped_and_said() {
    let (_server, manager, id, shown) = device(false).await;
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    for (at, answer) in ["y", "n"].iter().enumerate() {
        typed(&manager, &recordings, id, "ask Proceed?\r");
        shown.wait_for(CONFIRM, at + 1).await;
        typed(&manager, &recordings, id, &format!("{answer}\r"));
        shown.wait_for("r1# ", at + 1).await;
    }
    let recorded = recordings.stop(id).unwrap();
    assert_eq!(recorded.steps.steps.len(), 2);
    assert_eq!(
        recorded.steps.answers,
        vec![Answer {
            when: format!("Proceed? {CONFIRM}"),
            send: "y".into(),
        }]
    );
    assert_eq!(recorded.notes.len(), 1, "{:?}", recorded.notes);
    assert!(recorded.notes[0].contains("only the first answer is kept"));
}

#[tokio::test]
async fn what_only_the_session_echoed_locally_is_no_echo() {
    use enodix_core::session::{EnterSends, LineOptions, LocalEcho};
    use support::raw::RawDevice;
    // A console that asks for a password the patterns do not know, and
    // echoes nothing: the session echoes what is typed (local echo on).
    let device =
        RawDevice::sending(vec![(Duration::from_millis(300), b"Kennwort: ".to_vec())]).await;
    let mut target = device.telnet_target();
    target.line = LineOptions {
        enter_sends: EnterSends::Cr,
        local_echo: LocalEcho::On,
    };
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Raw(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let recordings = Recordings::new();
    recordings.start(&manager, id, None).unwrap();
    let shown = consume(events);
    shown.wait_for("Kennwort: ", 1).await;
    typed(&manager, &recordings, id, "geheim\r");
    // The terminal shows it: the session echoed it.
    shown.wait_for("geheim", 1).await;

    let recorded = recordings.stop(id).unwrap();
    assert_eq!(recorded.steps.steps[0].send.as_deref(), Some("{{secret}}"));
    assert!(!format!("{recorded:?}").contains("geheim"));
}
