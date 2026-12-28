//! A snippet's steps (#23): read from and written to the snippets file,
//! filled for a host, and run on an open session over SSH, telnet and
//! serial, as the device sees it: each line sent only once the device is
//! back at its prompt, questions answered, the run stopped at an error, a
//! timeout, the user's stop or input, or the session's end.

mod support;

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::approvals::Approvals;
use enodix_core::credentials::Profiles;
use enodix_core::guard::CommandGuard;
use enodix_core::job::{self, JobStep, JobTarget, LineKind};
use enodix_core::keymap::{KeyAction, ResolvedKey};
use enodix_core::layout::InputOrigin;
use enodix_core::paste::{confirms_steps, plan_paste, PasteRules, PasteSafety};
use enodix_core::platform::built_in_platforms;
use enodix_core::preferences::Preferences;
use enodix_core::session::{
    OutputOptions, SerialParameters, SerialTarget, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize,
};
use enodix_core::steps::{
    unsafe_value, CalledOff, Capture, Condition, Permission, RunEnd, RunEvent, StartError, Step,
    StepField, StepRuns, Steps, StepsPlan, Wait, DEFAULT_PROMPT, MAX_KEPT_CHARS,
};
use enodix_core::template::Variables;
use enodix_core::workspace::{Environment, ExpandError, HostId, Snippet, Workspace, SNIPPETS_FILE};
use support::serial::VirtualSerialPorts;
use support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use support::{
    device_prompt, known_hosts, next_state, output_ending_with, unprivileged_prompt, TestSshServer,
    CONFIRM, CONFIRMED, ENABLE_SECRET, HALT_REST, INVALID_INPUT, PASSWORD, USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

// --- The snippets file ---

const SAVE_CONFIG: &str = r#"Save the configuration:
  group: Changes
  timeout: 60
  answer:
    "Destination filename": ""
    "[confirm]": "{{confirm}}"
  stop:
    - "% Invalid input"
    - /% Incomplete.*/
  steps:
    - copy running-config startup-config
    - send: reload in {{minutes}}
      wait: /Proceed with reload\?/
      timeout: 10
    - send: "y"
      wait: none
    - wait: prompt
    - wait: Press RETURN
Show version: show version
"#;

fn save_config() -> Steps {
    Steps::new(vec![
        Step::send("copy running-config startup-config"),
        Step::send("reload in {{minutes}}")
            .waiting(Wait::For(r"/Proceed with reload\?/".into()))
            .within(10),
        Step::send("y").waiting(Wait::Nothing),
        Step {
            send: None,
            wait: Wait::Prompt,
            timeout_secs: None,
            condition: None,
            capture: Vec::new(),
        },
        Step::wait_for("Press RETURN"),
    ])
    .answering("Destination filename", "")
    .answering("[confirm]", "{{confirm}}")
    .stopping_at("% Invalid input")
    .stopping_at("/% Incomplete.*/")
    .within(60)
}

/// A workspace whose snippets file holds `snippets`, with a host `r1` on
/// the platform `platform` (none: no platform).
fn workspace_with(snippets: &str, platform: Option<&str>) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let platform = platform.map_or(String::new(), |name| format!("platform: {name}\n"));
    fs::write(
        root.join("r1.yaml"),
        format!("address: 10.0.0.1\nsite: MAD1\n{platform}"),
    )
    .unwrap();
    fs::write(root.join(SNIPPETS_FILE), snippets).unwrap();
    let workspace = Workspace::open(root).unwrap();
    (temp, workspace)
}

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

#[test]
fn steps_are_read_from_the_snippets_file() {
    let (_temp, workspace) = workspace_with(SAVE_CONFIG, None);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let snippet = workspace.snippet("save the configuration").unwrap();
    assert_eq!(snippet.group.as_deref(), Some("Changes"));
    assert_eq!(snippet.text, "");
    assert_eq!(snippet.steps.as_ref(), Some(&save_config()));
    // The variables of the lines sent and of the answers, in order.
    assert_eq!(snippet.variables(), ["minutes", "confirm"]);
    // A plain snippet beside it keeps its text.
    let plain = workspace.snippet("Show version").unwrap();
    assert_eq!(plain.steps, None);
    assert_eq!(plain.text, "show version");
    // Found by what the steps say.
    let found: Vec<&str> = workspace
        .find_snippets("reload")
        .into_iter()
        .map(|snippet| snippet.name.as_str())
        .collect();
    assert_eq!(found, ["Save the configuration"]);
}

#[test]
fn saved_steps_read_back_the_same() {
    let (temp, mut workspace) = workspace_with("Show version: show version\n", None);
    let snippet = Snippet::with_steps("Save the configuration", save_config()).in_group("Changes");
    workspace.save_snippet(None, &snippet).unwrap();
    // Also a step waiting for a pattern spelled as a keyword.
    let keyword = Snippet::with_steps(
        "Keyword",
        Steps::new(vec![Step::send("x").waiting(Wait::For("prompt".into()))]),
    );
    workspace.save_snippet(None, &keyword).unwrap();

    let reopened = Workspace::open(temp.path()).unwrap();
    assert!(reopened.problems().is_empty(), "{:?}", reopened.problems());
    assert_eq!(
        reopened.snippet("Save the configuration").unwrap(),
        &snippet
    );
    assert_eq!(
        reopened
            .snippet("Keyword")
            .unwrap()
            .steps
            .as_ref()
            .unwrap()
            .steps[0]
            .wait,
        Wait::For("/prompt/".into())
    );
    // A line that waits for the prompt is written as the line alone.
    let file = fs::read_to_string(temp.path().join(SNIPPETS_FILE)).unwrap();
    assert!(
        file.contains("- copy running-config startup-config\n"),
        "{file}"
    );
    // Renaming keeps the steps.
    let renamed = Snippet {
        name: "Save it".into(),
        ..snippet.clone()
    };
    workspace
        .save_snippet(
            workspace
                .snippet("Save the configuration")
                .cloned()
                .as_ref(),
            &renamed,
        )
        .unwrap();
    let reopened = Workspace::open(temp.path()).unwrap();
    assert_eq!(reopened.snippet("Save it").unwrap().steps, snippet.steps);
}

#[test]
fn a_snippet_with_steps_comes_back_from_the_interface_as_it_went() {
    // The editor saves a snippet's name and group with its steps as it
    // was given them (camelCase over IPC).
    let snippet = Snippet::with_steps("Save", save_config());
    let json = serde_json::to_value(&snippet).unwrap();
    assert_eq!(json["steps"]["timeoutSecs"], 60);
    assert_eq!(json["steps"]["steps"][0]["wait"]["kind"], "prompt");
    assert_eq!(json["steps"]["steps"][2]["wait"]["kind"], "nothing");
    assert_eq!(
        json["steps"]["steps"][1]["wait"],
        serde_json::json!({"kind": "for", "pattern": r"/Proceed with reload\?/"})
    );
    let back: Snippet = serde_json::from_value(json).unwrap();
    assert_eq!(back, snippet);
    // A plain snippet has no `steps` at all.
    let plain = serde_json::to_value(Snippet::new("Show", "show version")).unwrap();
    assert!(plain.get("steps").is_none());
}

#[test]
fn badly_written_steps_are_problems_and_left_out() {
    let cases = [
        ("both: {text: a, steps: [b]}\n", "both `text` and `steps`"),
        ("neither: {group: x}\n", "missing `text`"),
        ("empty: {steps: []}\n", "it has no steps"),
        (
            "odd key: {steps: [{send: a, then: b}]}\n",
            "unknown key `then`",
        ),
        (
            "idle: {steps: [{timeout: 5}]}\n",
            "neither `send` nor `wait`",
        ),
        (
            "bad regex: {steps: [{send: a, wait: /(/}]}\n",
            "cannot be used",
        ),
        (
            "no wait at all: {steps: [{send: a, wait: none}, {wait: none}]}\n",
            "step 2",
        ),
        ("zero: {timeout: 0, steps: [a]}\n", "timeout must be from 1"),
        ("text with stop: {text: a, stop: x}\n", "go with `steps`"),
        (
            "bad answer: {answer: [x], steps: [a]}\n",
            "`answer` must map",
        ),
    ];
    for (file, expected) in cases {
        let (_temp, workspace) = workspace_with(file, None);
        assert!(workspace.snippets().is_empty(), "{file}");
        let problems = format!("{:?}", workspace.problems());
        assert!(problems.contains(expected), "{file}: {problems}");
    }
}

#[test]
fn saving_steps_that_cannot_run_is_refused() {
    let (_temp, mut workspace) = workspace_with("Show version: show version\n", None);
    let bad = Snippet::with_steps("Bad", Steps::new(vec![Step::wait_for("/[unclosed/")]));
    let error = workspace.save_snippet(None, &bad).unwrap_err();
    assert!(error.to_string().contains("cannot be used"), "{error}");
}

#[test]
fn steps_are_filled_from_the_host_and_answers_and_wait_for_its_platform_prompt() {
    let file = "Ping: {steps: ['ping {{address}} source {{source}}'], answer: {'Password:': '{{secret}}'}}\n";
    let (_temp, workspace) = workspace_with(file, Some("cisco_ios"));
    let missing = workspace
        .plan_snippet_steps("ping", Some(&r1()), &Variables::new())
        .unwrap_err();
    let ExpandError::Missing(missing) = missing else {
        panic!("expected missing variables, got {missing:?}");
    };
    assert_eq!(missing.names, ["source", "secret"]);

    let answers: Variables = [("source", "lo0"), ("secret", "s3cret")]
        .into_iter()
        .collect();
    let plan = workspace
        .plan_snippet_steps("ping", Some(&r1()), &answers)
        .unwrap();
    assert_eq!(plan.lines(), ["ping 10.0.0.1 source lo0"]);
    assert_eq!(
        plan.prompt(),
        workspace.host_platform(&r1()).unwrap().prompt
    );
    // The preview names each rule (with what it answers: the user checks
    // it), then each step.
    assert_eq!(
        plan.preview(),
        [
            "Whenever \u{201c}Password:\u{201d} shows: answer \u{201c}s3cret\u{201d}",
            "1. Send \u{201c}ping 10.0.0.1 source lo0\u{201d}, wait for the prompt (up to 30 s)",
        ]
    );
    // No host (a quick connection): the default prompt, only answers.
    let answers: Variables = [("address", "192.0.2.1"), ("source", "lo0"), ("secret", "")]
        .into_iter()
        .collect();
    let plan = workspace
        .plan_snippet_steps("ping", None, &answers)
        .unwrap();
    assert_eq!(plan.prompt(), DEFAULT_PROMPT);
}

#[test]
fn a_snippet_with_steps_is_never_sent_as_lines() {
    let (_temp, workspace) = workspace_with(SAVE_CONFIG, None);
    let answers = Variables::new();
    assert_eq!(
        workspace.expand_snippet("Save the configuration", None, &answers),
        Err(ExpandError::HasSteps("Save the configuration".into()))
    );
    // Nor to the multi-send group.
    assert_eq!(
        workspace.expand_snippet_for_each("Save the configuration", &[None, None], &answers),
        Err(ExpandError::HasSteps("Save the configuration".into()))
    );
    // And a plain snippet has no steps to run.
    assert!(matches!(
        workspace.plan_snippet_steps("Show version", None, &answers),
        Err(ExpandError::NoSteps(_))
    ));
}

#[test]
fn steps_are_confirmed_as_a_paste_and_always_on_production() {
    let lab = PasteSafety {
        environment: Some(Environment::Lab),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    let production = PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    assert!(confirms_steps(&lab, true));
    assert!(!confirms_steps(&lab, false));
    assert!(confirms_steps(&production, false));
    assert!(confirms_steps(&PasteSafety::default(), true));
}

#[test]
fn a_job_plans_a_snippet_with_steps_as_steps_never_as_lines() {
    let lab = support::jobs::Lab::new(&[
        (SNIPPETS_FILE, SAVE_CONFIG.to_string()),
        ("r1.yaml", support::jobs::host_at(22, "cisco_ios", "")),
    ]);
    let profiles = Profiles::new(&lab.store, &lab.workspace);
    let step = JobStep::Snippet {
        name: "Save the configuration".into(),
        answers: [("minutes", "5"), ("confirm", "y")]
            .into_iter()
            .map(|(name, answer)| (name.to_string(), answer.to_string()))
            .collect(),
        carry_on: false,
    };
    // Its steps run on each host (#162): pre-flight shows them, and no
    // line of them as a line of a snippet.
    let planned = job::plan(
        &lab.workspace,
        &profiles,
        &JobTarget::Folder { path: "".into() },
        &step,
    )
    .unwrap();
    assert!(planned.ready());
    let kinds: Vec<LineKind> = planned.hosts[0].lines.iter().map(|l| l.kind).collect();
    assert!(kinds.contains(&LineKind::Step), "{kinds:?}");
    assert!(!kinds.contains(&LineKind::Line), "{kinds:?}");
    // A snippet of lines still plans.
    let lines = JobStep::Snippet {
        name: "Show version".into(),
        answers: Default::default(),
        carry_on: false,
    };
    assert!(job::plan(
        &lab.workspace,
        &profiles,
        &JobTarget::Folder { path: "".into() },
        &lines
    )
    .is_ok());
}

#[test]
fn the_steps_run_are_those_shown() {
    let answers: Variables = [("minutes", "5"), ("confirm", "")].into_iter().collect();
    let shown = |snippets: &str, platform: Option<&str>, answers: &Variables| {
        let (_temp, workspace) = workspace_with(snippets, platform);
        workspace
            .plan_snippet_steps("Save the configuration", Some(&r1()), answers)
            .unwrap()
    };
    let checked = shown(SAVE_CONFIG, None, &answers);
    // The same snippet for the same host is the same run.
    assert_eq!(
        shown(SAVE_CONFIG, None, &answers).digest(),
        checked.digest()
    );
    let manager = SessionManager::new(known_hosts());
    let runs = StepRuns::new();
    let refused =
        |now: StepsPlan| runs.start(&manager, SessionId(1), now, &allowed(&checked), |_| {});
    // The file changed since: another line.
    let edited = SAVE_CONFIG.replace("reload in", "reload at");
    assert_eq!(
        refused(shown(&edited, None, &answers)).unwrap_err(),
        StartError::Changed
    );
    // Another answer.
    let other: Variables = [("minutes", "50"), ("confirm", "")].into_iter().collect();
    assert_eq!(
        refused(shown(SAVE_CONFIG, None, &other)).unwrap_err(),
        StartError::Changed
    );
    // The host's platform, and so its prompt.
    assert_eq!(
        refused(shown(SAVE_CONFIG, Some("cisco_ios"), &answers)).unwrap_err(),
        StartError::Changed
    );
    // Another stop pattern.
    let stops = SAVE_CONFIG.replace("% Invalid input", "% Bad input");
    assert_eq!(
        refused(shown(&stops, None, &answers)).unwrap_err(),
        StartError::Changed
    );
    assert_eq!(
        StartError::Changed.to_string(),
        "the snippet changed since you checked it, so nothing was sent; look again"
    );
}

// --- Running on a session ---

/// Everything the session showed, as its consumer keeps acknowledging it.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<u8>>>);

impl Shown {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// Takes the session's events as a window would: output acknowledged and
/// kept, until the session closes.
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

async fn connected(
    manager: &SessionManager,
    target: SessionTarget,
    first: &[u8],
) -> (SessionId, Shown) {
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    if !first.is_empty() {
        output_ending_with(&mut events, first).await;
    }
    (id, consume(events))
}

/// A session to a device-mode SSH server called `r1`, at its prompt.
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
    let (id, shown) = connected(&manager, SessionTarget::Ssh(server.target()), &prompt).await;
    (server, manager, id, shown)
}

fn plan(steps: Steps) -> StepsPlan {
    steps.fill(&Variables::new(), None).unwrap()
}

/// Starts `plan` on `session`; its events arrive on the receiver.
fn start(
    runs: &StepRuns,
    manager: &SessionManager,
    session: SessionId,
    plan: StepsPlan,
) -> mpsc::UnboundedReceiver<RunEvent> {
    let permission = allowed(&plan);
    let (report, events) = mpsc::unbounded_channel();
    runs.start(manager, session, plan, &permission, move |event| {
        let _ = report.send(event);
    })
    .unwrap();
    events
}

/// What lets `plan` run: shown to the user as it is, and confirmed.
fn allowed(plan: &StepsPlan) -> Permission {
    Permission {
        safety: PasteSafety::default(),
        confirm_multi_line: true,
        previewed: plan.digest(),
        confirmed: true,
        in_group: false,
        guard: CommandGuard::everywhere(),
        guard_outside_production: false,
    }
}

/// Starting `plan` on `session` though it would be allowed: what the start
/// says.
fn start_refused(
    runs: &StepRuns,
    manager: &SessionManager,
    session: SessionId,
    plan: StepsPlan,
) -> Result<(), StartError> {
    let permission = allowed(&plan);
    runs.start(manager, session, plan, &permission, |_| {})
}

/// Every event up to the end, and the end.
async fn ended(events: &mut mpsc::UnboundedReceiver<RunEvent>) -> (Vec<RunEvent>, RunEnd) {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT * 2, async {
        while let Some(event) = events.recv().await {
            if let RunEvent::Ended { end, message } = event {
                assert_eq!(message, end.message());
                return (seen, end);
            }
            seen.push(event);
        }
        panic!("the run ended without saying how; it told {seen:?}");
    })
    .await
    .expect("the run did not end in time")
}

/// Where `needle` first shows in `haystack`, which must hold it.
fn at(haystack: &str, needle: &str) -> usize {
    haystack
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is not in {haystack:?}"))
}

#[tokio::test]
async fn each_line_waits_for_the_device_to_be_back_at_its_prompt() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // `drip` shows its lines 150 ms apart, then the prompt.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("drip 3 150"),
            Step::send("echo second"),
        ])),
    );
    let (told, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished);
    assert!(!runs.running(id));
    let steps: Vec<usize> = told
        .iter()
        .filter_map(|event| match event {
            RunEvent::Step {
                index, count: 2, ..
            } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(steps, [0, 1]);
    // Typed only after the last line and the prompt: a line sent at once
    // would have been echoed among them.
    let text = shown.text();
    assert!(at(&text, "line 3\r\nr1# echo second") > 0, "{text:?}");
    assert!(text.ends_with("second\r\nr1# "), "{text:?}");
}

#[tokio::test]
async fn a_question_is_answered_when_it_shows() {
    let (_server, manager, id, shown) = device(true).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(
            Steps::new(vec![
                Step::send("enable"),
                Step::send("show running-config"),
            ])
            .answering("Password:", ENABLE_SECRET)
            .stopping_at("% Invalid input"),
        ),
    );
    let (told, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    assert!(
        told.contains(&RunEvent::Answered {
            index: 0,
            question: "Password:".into(),
        }),
        "{told:?}"
    );
    // The secret got it to the privileged prompt, where the configuration
    // shows: no error to stop at.
    let text = shown.text();
    assert!(text.contains("hostname r1"), "{text:?}");
    assert!(!text.contains(INVALID_INPUT), "{text:?}");
}

/// The answer to a question about a password goes to the device that asks,
/// not to a line of output with the same words.
#[tokio::test]
async fn a_secret_is_only_given_to_the_question_now_shown() {
    let ports = VirtualSerialPorts::new();
    let console = ports.add("COM3", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let target = SessionTarget::Serial(SerialTarget {
        port: "COM3".into(),
        parameters: SerialParameters::default(),
    });
    let (id, _shown) = connected(&manager, target, b"").await;
    let steps = Steps::new(vec![Step::send("show neighbors"), Step::send("enable")])
        .answering("Password:", ENABLE_SECRET);
    let runs = StepRuns::new();
    let mut run = start(&runs, &manager, id, plan(steps));
    console.received_ending_with(b"show neighbors\r").await;
    console
        .send(b"show neighbors\r\nSystem Name: Password:\r\nPort: 1\r\nsw1>")
        .unwrap();
    // The next thing it gets is the next step.
    let received = console.received_ending_with(b"\r").await;
    assert_eq!(received, b"enable\r");
    console.send(b"enable\r\nPassword: ").unwrap();
    let received = console.received_ending_with(b"\r").await;
    assert_eq!(received, format!("{ENABLE_SECRET}\r").as_bytes());
    console.send(b"\r\nsw1#").unwrap();
    assert_eq!(ended(&mut run).await.1, RunEnd::Finished);
}

#[tokio::test]
async fn a_stop_pattern_stops_the_run_naming_the_step_and_line() {
    let (_server, manager, id, shown) = device(true).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(
            Steps::new(vec![
                Step::send("show running-config"),
                Step::send("echo never sent"),
            ])
            .stopping_at("% Invalid input"),
        ),
    );
    let (_, end) = ended(&mut events).await;
    assert_eq!(
        end,
        RunEnd::Stopped {
            step: 0,
            line: Some("show running-config".into()),
            pattern: "% Invalid input".into(),
            shown: INVALID_INPUT.into(),
        }
    );
    assert!(end.message().contains("at step 1"), "{}", end.message());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("never sent"), "{}", shown.text());
}

#[tokio::test]
async fn the_echo_of_the_line_sent_is_not_taken_for_the_device_s_answer() {
    let (_server, manager, id, _shown) = device(false).await;
    let runs = StepRuns::new();
    // The line holds the stop pattern; the device's answer (its hostname)
    // does not.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![Step::send("show hostname boom")]).stopping_at("boom")),
    );
    assert_eq!(ended(&mut events).await.1, RunEnd::Finished);
}

#[tokio::test]
async fn a_step_can_wait_for_a_pattern_of_its_own() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let started = Instant::now();
    // `later` gives the prompt at once and its text a second later.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("later 1 ready now").waiting(Wait::For("ready now".into())),
            Step::send("echo next"),
        ])),
    );
    assert_eq!(ended(&mut events).await.1, RunEnd::Finished);
    assert!(started.elapsed() >= Duration::from_secs(1));
    let text = shown.text();
    assert!(
        at(&text, "ready now\r\n") < at(&text, "echo next"),
        "{text:?}"
    );
}

#[tokio::test]
async fn a_wait_that_passes_its_timeout_stops_the_run() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let started = Instant::now();
    // `hang` never gives the prompt back.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("hang").within(1),
            Step::send("echo never sent"),
        ])),
    );
    let (_, end) = ended(&mut events).await;
    assert_eq!(
        end,
        RunEnd::TimedOut {
            step: 0,
            line: Some("hang".into()),
            waiting_for: "the prompt (up to 1 s)".into(),
        }
    );
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!shown.text().contains("never sent"));
}

#[tokio::test]
async fn the_user_s_input_stops_the_run_and_is_not_sent() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("drip 1 2000"),
            Step::send("echo never sent"),
        ])),
    );
    // Its first step is under way.
    assert!(matches!(
        events.recv().await,
        Some(RunEvent::Step { index: 0, .. })
    ));
    assert!(runs.running(id));
    // The terminal's replies to the device go on, and do not stop it.
    assert_eq!(runs.user_input(vec![id], InputOrigin::Reply), [id]);
    assert!(runs.running(id));
    // A second run on the same session is refused meanwhile.
    let refused = start_refused(&runs, &manager, id, plan(Steps::new(vec![Step::send("x")])));
    assert_eq!(refused.unwrap_err(), StartError::AlreadyRunning);
    // A key typed stops it, and goes nowhere; another session it was
    // typed to (multi-send) still gets it.
    let other = SessionId(id.0 + 1000);
    assert_eq!(
        runs.user_input(vec![id, other], InputOrigin::Typed),
        [other]
    );
    let (_, end) = ended(&mut events).await;
    assert_eq!(
        end,
        RunEnd::CalledOff {
            step: 0,
            line: Some("drip 1 2000".into()),
            by: CalledOff::Input,
        }
    );
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert!(!shown.text().contains("never sent"));
    // Once ended, the session takes steps again.
    let mut again = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![Step::send("echo again")])),
    );
    assert_eq!(ended(&mut again).await.1, RunEnd::Finished);
}

#[tokio::test]
async fn the_user_can_stop_the_run() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("drip 1 2000"),
            Step::send("echo never sent"),
        ])),
    );
    events.recv().await;
    assert!(runs.stop(id));
    assert!(!runs.stop(id), "nothing left to stop");
    let (_, end) = ended(&mut events).await;
    assert!(matches!(
        end,
        RunEnd::CalledOff {
            step: 0,
            by: CalledOff::User,
            ..
        }
    ));
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert!(!shown.text().contains("never sent"));
}

#[tokio::test]
async fn the_session_ending_ends_the_run() {
    let (_server, manager, id, _shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("pause 5000"),
            Step::send("echo x"),
        ])),
    );
    events.recv().await;
    manager.close(id).unwrap();
    let (_, end) = ended(&mut events).await;
    assert!(
        matches!(end, RunEnd::SessionEnded { step: 0, .. }),
        "{end:?}"
    );
    assert!(!runs.running(id));
    // A session that is not connected takes none.
    let refused = start_refused(&runs, &manager, id, plan(Steps::new(vec![Step::send("x")])));
    assert_eq!(refused.unwrap_err(), StartError::NotConnected);
}

/// The prompt `r1# ` ends with the line sent, but is not its echo (#614).
#[tokio::test]
async fn a_step_that_sends_only_the_prompts_last_character_goes_on() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let steps = ["#", "#", "echo after"].map(Step::send).to_vec();
    let mut run = start(&runs, &manager, id, plan(Steps::new(steps)));
    let end = ended(&mut run).await.1;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
}

/// A log message after the prompt (#513): Enter, once, shows the prompt
/// again. On a host with no platform any word that ends in `>` may be a
/// prompt, so output that only looks like one (`----->`) never gets Enter: it
/// would answer the question the device asks next.
#[tokio::test]
async fn enter_shows_a_prompt_behind_a_log_message_and_answers_no_question() {
    let server = TestTelnetServer::start().await;
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Telnet(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    let shown = consume(events);
    server.log_with(
        "write memory",
        "*Dec 23 10:00:00.123: %SYS-5-CONFIG_I: Configured from console by lab",
    );
    let steps = Steps::new(vec![
        Step::send(USERNAME).waiting(Wait::For("Password:".into())),
        Step::send(PASSWORD),
        Step::send("install"),
        Step::send("write memory"),
        Step::send("size"),
    ])
    .answering("[Y/n]", "n");
    let runs = StepRuns::new();
    let mut run = start(&runs, &manager, id, plan(steps));
    let end = ended(&mut run).await.1;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    assert_eq!(server.lines(), ["install", "n", "write memory", "", "size"]);
}

#[tokio::test]
async fn steps_run_on_a_telnet_session() {
    let server = TestTelnetServer::start().await;
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open(SessionTarget::Telnet(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    let shown = consume(events);
    let runs = StepRuns::new();
    // The login itself, as steps: wait for each question, answer it.
    let mut run = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send(USERNAME).waiting(Wait::For("Password:".into())),
            Step::send(PASSWORD),
            Step::send("size"),
        ])),
    );
    assert_eq!(
        ended(&mut run).await.1,
        RunEnd::Finished,
        "{}",
        shown.text()
    );
    let text = shown.text();
    let prompt = String::from_utf8_lossy(TELNET_PROMPT).into_owned();
    assert!(text.ends_with(&format!("80x24\r\n{prompt}")), "{text:?}");
    assert!(text.contains(std::str::from_utf8(PASSWORD_PROMPT).unwrap()));
}

#[tokio::test]
async fn steps_run_on_a_serial_session() {
    let ports = VirtualSerialPorts::new();
    let console = ports.add("COM3", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let (id, _shown) = connected(
        &manager,
        SessionTarget::Serial(SerialTarget {
            port: "COM3".into(),
            parameters: SerialParameters::default(),
        }),
        b"",
    )
    .await;
    let runs = StepRuns::new();
    let mut run = start(
        &runs,
        &manager,
        id,
        plan(
            Steps::new(vec![Step::send("write memory"), Step::send("show clock")])
                .answering("[confirm]", ""),
        ),
    );
    // The test is the device on the other end of the line.
    console.received_ending_with(b"write memory\r").await;
    console
        .send(b"write memory\r\nOverwrite? [confirm]")
        .unwrap();
    console.received_ending_with(b"\r").await;
    // Nothing more until the prompt is back.
    tokio::time::sleep(Duration::from_millis(500)).await;
    console.send(b"\r\n[OK]\r\nsw1#").unwrap();
    console.received_ending_with(b"show clock\r").await;
    console.send(b"show clock\r\n12:00:00 UTC\r\nsw1#").unwrap();
    let (told, end) = ended(&mut run).await;
    assert_eq!(end, RunEnd::Finished);
    assert!(
        told.contains(&RunEvent::Answered {
            index: 0,
            question: "Overwrite? [confirm]".into(),
        }),
        "{told:?}"
    );
}

/// Behind the log message that hides the prompt stands a line that someone
/// at the console's other end types: Enter would send it (#513).
#[tokio::test]
async fn no_enter_goes_behind_what_someone_else_types() {
    let ports = VirtualSerialPorts::new();
    let console = ports.add("COM3", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let (id, _shown) = connected(
        &manager,
        SessionTarget::Serial(SerialTarget {
            port: "COM3".into(),
            parameters: SerialParameters::default(),
        }),
        b"",
    )
    .await;
    let runs = StepRuns::new();
    let step = Step {
        timeout_secs: Some(6),
        ..Step::send("end")
    };
    let steps = Steps::new(vec![step, Step::send("write memory")]);
    let mut run = start(&runs, &manager, id, plan(steps));
    console.received_ending_with(b"end\r").await;
    console
        .send(b"end\r\nr1#\r\n*Dec 23 10:00:00: %SYS-5-CONFIG_I: Configured from console by lab")
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    console.send(b"reload").unwrap();
    let end = ended(&mut run).await.1;
    assert!(matches!(end, RunEnd::TimedOut { .. }), "{end:?}");
    manager.write(id, b"over".to_vec()).unwrap();
    let received = console.received_ending_with(b"over").await;
    assert_eq!(received, b"over");
}

#[tokio::test]
async fn a_run_starts_only_as_its_safety_allows() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let lab = PasteSafety {
        environment: Some(Environment::Lab),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    let production = PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    let refused = Steps::new(vec![Step::send("echo refused")]);
    let try_start = |safety: &PasteSafety, confirm_multi_line, confirmed, in_group| {
        let plan = plan(refused.clone());
        let permission = Permission {
            safety: *safety,
            confirm_multi_line,
            previewed: plan.digest(),
            confirmed,
            in_group,
            guard: CommandGuard::everywhere(),
            guard_outside_production: false,
        };
        let may = runs.may_start(&manager, id, &plan, &permission);
        let started = runs.start(&manager, id, plan, &permission, |_| {});
        assert_eq!(may, started);
        started
    };
    // Production asks, the preference off or not.
    assert_eq!(
        try_start(&production, false, false, false).unwrap_err(),
        StartError::NotConfirmed
    );
    // Elsewhere it asks as a paste of several lines does.
    assert_eq!(
        try_start(&lab, true, false, false).unwrap_err(),
        StartError::NotConfirmed
    );
    // A member of the multi-send group takes none, even confirmed.
    assert_eq!(
        try_start(&lab, true, true, true).unwrap_err(),
        StartError::InGroup
    );
    assert_eq!(
        try_start(&production, false, true, true).unwrap_err(),
        StartError::InGroup
    );
    assert!(!runs.running(id));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("refused"), "{:?}", shown.text());

    // Confirmed on production, it runs; so does an unconfirmed run where
    // the user turned the question off.
    for (safety, confirmed) in [(&production, true), (&lab, false)] {
        let plan = plan(Steps::new(vec![Step::send("echo allowed")]));
        let permission = Permission {
            safety: *safety,
            confirm_multi_line: false,
            previewed: plan.digest(),
            confirmed,
            in_group: false,
            guard: CommandGuard::everywhere(),
            guard_outside_production: false,
        };
        let (report, mut events) = mpsc::unbounded_channel();
        runs.start(&manager, id, plan, &permission, move |event| {
            let _ = report.send(event);
        })
        .unwrap();
        let (_, end) = ended(&mut events).await;
        assert_eq!(end, RunEnd::Finished);
    }
    assert!(shown.text().contains("echo allowed"), "{:?}", shown.text());
}

/// What the shell does with one line of input: the core decides who gets
/// it, then it is written.
fn input_line(
    runs: &StepRuns,
    manager: &SessionManager,
    id: SessionId,
    line: &str,
    origin: InputOrigin,
    paste: Option<u64>,
) {
    let targets = runs.user_input_of(vec![id], origin, paste);
    manager.write_to_each(&targets, format!("{line}\r").as_bytes());
}

#[tokio::test]
async fn a_paste_that_stops_the_run_is_refused_whole() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("drip 1 2000"),
            Step::send("echo never sent"),
        ])),
    );
    events.recv().await;
    for line in ["echo paste-one", "echo paste-two", "echo paste-three"] {
        input_line(&runs, &manager, id, line, InputOrigin::Pasted, Some(7));
    }
    let (_, end) = ended(&mut events).await;
    let message = end.message();
    assert_eq!(
        end,
        RunEnd::CalledOff {
            step: 0,
            line: Some("drip 1 2000".into()),
            by: CalledOff::Paste,
        }
    );
    assert!(message.contains("none of that paste was sent"), "{message}");
    // Typing after the stop goes through, and so does a later paste.
    input_line(
        &runs,
        &manager,
        id,
        "echo typed-ok",
        InputOrigin::Typed,
        None,
    );
    for line in ["echo second-one", "echo second-two"] {
        input_line(&runs, &manager, id, line, InputOrigin::Pasted, Some(8));
    }
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let text = shown.text();
    for sent in ["typed-ok", "second-one", "second-two"] {
        assert!(text.contains(sent), "{sent} missing: {text:?}");
    }
    for refused in ["paste-one", "paste-two", "paste-three", "never sent"] {
        assert!(!text.contains(refused), "{refused} was sent: {text:?}");
    }
}

/// What the window does with a mapped key's text (#101, #341): a text to
/// paste goes as the lines the core plans, all with one paste id; a text to
/// type, as its writes of typed input. The core decides who gets each.
fn mapped_key_sent(
    runs: &StepRuns,
    manager: &SessionManager,
    id: SessionId,
    key: &ResolvedKey,
    paste: u64,
) {
    match &key.paste {
        Some(text) => {
            let plan = plan_paste(text, &PasteSafety::default(), PasteRules::OFF);
            for line in plan.lines {
                let targets = runs.user_input_of(vec![id], InputOrigin::Pasted, Some(paste));
                // As the terminal pastes it: CR for each line break.
                manager.write_to_each(&targets, line.replace('\n', "\r").as_bytes());
            }
        }
        None => {
            for chunk in &key.chunks {
                let targets = runs.user_input(vec![id], InputOrigin::Typed);
                manager.write_to_each(&targets, chunk.as_bytes());
            }
        }
    }
}

// #341: a mapped text that stops a run is one input: none of it reaches the
// device. Its Enter used to go on after the text stopped the run, and
// answered the question the steps were waiting at.
#[tokio::test]
async fn a_mapped_line_that_stops_the_run_sends_nothing_not_even_its_enter() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("ask Proceed with reload?"),
            Step::send("echo never sent"),
        ])),
    );
    events.recv().await;
    shows(&shown, CONFIRM).await;
    let preferences = Preferences {
        keymap: [(
            "F5".to_string(),
            KeyAction::Send {
                text: "n\\r".into(),
            },
        )]
        .into_iter()
        .collect(),
        ..Preferences::default()
    }
    .normalized();

    mapped_key_sent(&runs, &manager, id, &preferences.keymap_resolved["F5"], 9);

    let (_, end) = ended(&mut events).await;
    assert!(matches!(end, RunEnd::CalledOff { step: 0, .. }), "{end:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let text = shown.text();
    assert!(
        !text.contains(CONFIRMED),
        "the question was answered: {text:?}"
    );
    assert!(!text.contains("never sent"), "{text:?}");
    // The device is still asking: the user's own Enter answers it.
    mapped_key_sent(
        &runs,
        &manager,
        id,
        &ResolvedKey {
            chunks: vec!["\r".into()],
            paste: None,
            bytes: 1,
            problem: None,
        },
        10,
    );
    shows(&shown, CONFIRMED).await;
}

/// Waits until the session has shown `text`.
async fn shows(shown: &Shown, text: &str) {
    tokio::time::timeout(WAIT, async {
        while !shown.text().contains(text) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{text:?} never showed: {:?}", shown.text()));
}

#[tokio::test]
async fn a_group_paste_line_is_refused_on_the_member_with_a_run_only() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![Step::send("drip 1 2000")])),
    );
    events.recv().await;
    let other = SessionId(id.0 + 1000);
    for _ in 0..3 {
        assert_eq!(
            runs.user_input_of(vec![id, other], InputOrigin::GroupPaste, Some(3)),
            [other]
        );
    }
    let (_, end) = ended(&mut events).await;
    assert!(matches!(
        end,
        RunEnd::CalledOff {
            by: CalledOff::Paste,
            ..
        }
    ));
    // The next paste is sent whole to both.
    assert_eq!(
        runs.user_input_of(vec![id, other], InputOrigin::GroupPaste, Some(4)),
        [id, other]
    );
    assert!(!shown.text().contains("never"));
}

/// #224: a line (or answer) with a character the session's encoding cannot
/// hold would go out as `?`, the help key, so the run is refused whole and
/// nothing is sent. The encoding is the open session's, not the safety's.
#[tokio::test]
async fn steps_with_a_character_the_encoding_cannot_hold_are_refused_and_nothing_is_sent() {
    use enodix_core::session::{Encoding, OpenOptions};
    let server = TestSshServer::start_device("r1").await;
    let manager = SessionManager::new(known_hosts());
    let (id, mut events) = manager.open_with(
        SessionTarget::Ssh(server.target()),
        SIZE,
        OpenOptions {
            encoding: Encoding::Windows1252,
            ..OpenOptions::default()
        },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &device_prompt("r1")).await;
    let shown = consume(events);
    let runs = StepRuns::new();

    // The safety says UTF-8 (a host edited meanwhile): the session decides.
    let in_line = plan(Steps::new(vec![
        Step::send("echo fine"),
        Step::send("echo \u{65e5}\u{3b1}\u{65e5}"),
    ]));
    assert_eq!(
        in_line.unencodable(Encoding::Windows1252),
        "\u{65e5}\u{3b1}"
    );
    assert_eq!(
        in_line.unencodable_shown(Encoding::Windows1252),
        "\u{65e5} (U+65E5) \u{3b1} (U+03B1)"
    );
    assert_eq!(in_line.unencodable(Encoding::Utf8), "");
    let error = start_refused(&runs, &manager, id, in_line).unwrap_err();
    assert_eq!(
        error,
        StartError::Unencodable("\u{65e5} (U+65E5) \u{3b1} (U+03B1)".into())
    );
    assert!(error.to_string().contains("nothing was sent"));

    // An answer is a line sent too; a pattern is not.
    let in_answer = plan(
        Steps::new(vec![
            Step::send("echo fine").waiting(Wait::For("\u{65e5}".into()))
        ])
        .answering("[confirm]", "\u{20ac}\u{3b1}"),
    );
    assert_eq!(in_answer.unencodable(Encoding::Windows1252), "\u{3b1}");
    assert!(matches!(
        start_refused(&runs, &manager, id, in_answer),
        Err(StartError::Unencodable(_))
    ));

    // A variable filled with such a character is a line with it, refused too.
    let answers: Variables = [("site", "\u{65e5}")].into_iter().collect();
    let filled = Steps::new(vec![Step::send("echo {{site}}")])
        .fill(&answers, None)
        .unwrap();
    assert_eq!(filled.unencodable(Encoding::Windows1252), "\u{65e5}");
    assert!(matches!(
        start_refused(&runs, &manager, id, filled),
        Err(StartError::Unencodable(_))
    ));

    assert!(!runs.running(id));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shown.text().contains("fine"), "{:?}", shown.text());

    // What the encoding holds runs as usual.
    let held = plan(Steps::new(vec![Step::send("echo caf\u{e9} \u{20ac}")]));
    let mut events = start(&runs, &manager, id, held);
    let (_, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished);
}

// --- Values kept and steps run if or unless (#162) ---

const KEEP: &str = r#"Check:
  steps:
    - send: show version
      capture:
        version: /Version (\S+)/
    - send: dir {{version}}
      if: /Version 15\./
    - send: echo old
      unless: "15."
Show version: show version
"#;

fn keep_steps() -> Steps {
    Steps::new(vec![
        Step::send("show version").capturing("version", r"/Version (\S+)/"),
        Step::send("dir {{version}}").only_if(r"/Version 15\./"),
        Step::send("echo old").unless("15."),
    ])
}

#[test]
fn kept_values_and_conditions_are_read_from_and_written_to_the_snippets_file() {
    let (temp, mut workspace) = workspace_with(KEEP, None);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let snippet = workspace.snippet("Check").unwrap().clone();
    assert_eq!(snippet.steps.as_ref(), Some(&keep_steps()));
    let steps = snippet.steps.as_ref().unwrap();
    assert_eq!(
        steps.steps[0].capture,
        [Capture {
            name: "version".into(),
            pattern: r"/Version (\S+)/".into()
        }]
    );
    assert_eq!(
        steps.steps[2].condition,
        Some(Condition::Unless("15.".into()))
    );
    // A value the steps keep is never asked for.
    assert!(snippet.variables().is_empty(), "{:?}", snippet.variables());

    // Written back and read again the same; over IPC too.
    let copy = Snippet {
        name: "Check again".into(),
        ..snippet.clone()
    };
    workspace.save_snippet(None, &copy).unwrap();
    let reopened = Workspace::open(temp.path()).unwrap();
    assert!(reopened.problems().is_empty(), "{:?}", reopened.problems());
    assert_eq!(reopened.snippet("Check again").unwrap(), &copy);
    let json = serde_json::to_value(&snippet).unwrap();
    assert_eq!(
        json["steps"]["steps"][1]["condition"],
        serde_json::json!({"kind": "if", "pattern": r"/Version 15\./"})
    );
    assert_eq!(
        json["steps"]["steps"][0]["capture"][0]["name"],
        serde_json::json!("version")
    );
    let back: Snippet = serde_json::from_value(json).unwrap();
    assert_eq!(back, snippet);
}

#[test]
fn kept_values_and_conditions_written_badly_are_problems() {
    let cases = [
        (
            "early: {steps: ['echo {{v}}', {send: x, capture: {v: /(y)/}}]}\n",
            "step 1: {{v}} is kept by step 2 only after this one",
        ),
        (
            "own line: {steps: [{send: 'echo {{v}}', capture: {v: /(y)/}}]}\n",
            "step 1: {{v}} is kept by step 1 only after this one",
        ),
        (
            "first if: {steps: [{send: a, if: x}]}\n",
            "no step ran before it",
        ),
        (
            "only none before: {steps: [{send: a, wait: none}, {send: b, if: x}]}\n",
            "no step before it waits for output",
        ),
        (
            "both: {steps: [a, {send: b, if: x, unless: y}]}\n",
            "not both",
        ),
        (
            "nothing to keep: {steps: [{send: a, wait: none, capture: {v: x}}, b]}\n",
            "waits for nothing",
        ),
        (
            "answer kept: {answer: {q: '{{v}}'}, steps: [{send: a, capture: {v: x}}]}\n",
            "an answer: {{v}} is a value a step keeps",
        ),
        (
            "bad name: {steps: [{send: a, capture: {'{x': y}}]}\n",
            "cannot be a variable",
        ),
        (
            "bad capture: {steps: [{send: a, capture: [x]}]}\n",
            "`capture` must map",
        ),
        (
            "bad if: {steps: [a, {send: b, if: /(/}]}\n",
            "cannot be used",
        ),
    ];
    for (file, expected) in cases {
        let (_temp, workspace) = workspace_with(file, None);
        assert!(workspace.snippets().is_empty(), "{file}");
        let problems = format!("{:?}", workspace.problems());
        assert!(problems.contains(expected), "{file}: {problems}");
    }
    // A pattern is bounded in length.
    let long = format!("/{}/", "a".repeat(2000));
    let steps = Steps::new(vec![Step::send("a").capturing("v", long)]);
    assert!(
        steps
            .problem()
            .unwrap_or_default()
            .contains("at most 1024 characters"),
        "{:?}",
        steps.problem()
    );
    // Steps that cannot run are not filled either.
    assert!(steps.fill(&Variables::new(), None).is_err());
}

#[test]
fn the_preview_shows_conditions_and_kept_values_and_the_digest_covers_them() {
    let shown = |snippets: &str| {
        let (_temp, workspace) = workspace_with(snippets, None);
        workspace
            .plan_snippet_steps("Check", Some(&r1()), &Variables::new())
            .unwrap()
    };
    let checked = shown(KEEP);
    assert_eq!(
        checked.preview(),
        [
            "1. Send \u{201c}show version\u{201d}, wait for the prompt (up to 30 s); then keep {{version}} from \u{201c}/Version (\\S+)/\u{201d}",
            "2. Only if the last output showed \u{201c}/Version 15\\./\u{201d}: send \u{201c}dir {{version}}\u{201d}, wait for the prompt (up to 30 s) ({{version}} kept from the device, filled as it runs)",
            "3. Unless the last output showed \u{201c}15.\u{201d}: send \u{201c}echo old\u{201d}, wait for the prompt (up to 30 s)",
        ]
    );
    // The line as previewed holds the name of the value it will get.
    assert_eq!(
        checked.lines(),
        ["show version", "dir {{version}}", "echo old"]
    );
    assert_eq!(shown(KEEP).digest(), checked.digest());
    // Each condition and each value kept is part of what was shown.
    for edited in [
        KEEP.replace(r"if: /Version 15\./", r"if: /Version 16\./"),
        KEEP.replace("unless: \"15.\"", "if: \"15.\""),
        KEEP.replace(r"version: /Version (\S+)/", r"version: /Version (\d+)/"),
        KEEP.replace("      if: /Version 15\\./\n", ""),
    ] {
        assert_ne!(shown(&edited).digest(), checked.digest(), "{edited}");
    }
    // A host's value written `{{version}}` is not the value kept, though
    // the line reads the same.
    let kept = Steps::new(vec![
        Step::send("show version").capturing("version", "/(x)/"),
        Step::send("dir {{version}}"),
    ])
    .fill(&Variables::new(), None)
    .unwrap();
    let typed = Steps::new(vec![
        Step::send("show version").capturing("version", "/(x)/"),
        Step::send("dir {{other}}"),
    ])
    .fill(&[("other", "{{version}}")].into_iter().collect(), None)
    .unwrap();
    assert_eq!(kept.lines(), typed.lines());
    assert_ne!(kept.digest(), typed.digest());
}

/// What a run told: the steps that ran and those skipped, by index, and
/// the values kept.
fn told_steps(told: &[RunEvent]) -> (Vec<usize>, Vec<usize>, Vec<(String, String)>) {
    let mut ran = Vec::new();
    let mut skipped = Vec::new();
    let mut kept = Vec::new();
    for event in told {
        match event {
            RunEvent::Step { index, .. } => ran.push(*index),
            RunEvent::Skipped { index, .. } => skipped.push(*index),
            RunEvent::Kept { name, value, .. } => kept.push((name.clone(), value.clone())),
            _ => {}
        }
    }
    (ran, skipped, kept)
}

#[tokio::test]
async fn a_value_kept_from_the_output_fills_a_later_line() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("echo Version 15.2.4-M3, RELEASE").capturing("version", r"/Version (\S+),/"),
            Step::send("echo running {{version}}"),
        ])),
    );
    let (told, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    let (_, _, kept) = told_steps(&told);
    assert_eq!(kept, [("version".to_string(), "15.2.4-M3".to_string())]);
    let text = shown.text();
    assert!(
        text.contains("r1# echo running 15.2.4-M3\r\nrunning 15.2.4-M3\r\n"),
        "{text:?}"
    );
}

#[tokio::test]
async fn a_step_runs_if_or_unless_a_pattern_showed_in_the_last_output() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("echo alpha"),
            Step::send("echo skipped-if").only_if("beta"),
            // The last output is still step 1's: a skipped step has none.
            Step::send("echo ran-unless").unless("beta"),
            Step::send("echo skipped-unless").unless("ran-unless"),
            Step::send("echo ran-if").only_if("/(?m)^ran-unless$/"),
        ])),
    );
    let (told, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    let (ran, skipped, _) = told_steps(&told);
    assert_eq!(ran, [0, 2, 4]);
    assert_eq!(skipped, [1, 3]);
    let text = shown.text();
    assert!(text.contains("\r\nran-unless\r\n"), "{text:?}");
    assert!(text.contains("\r\nran-if\r\n"), "{text:?}");
    assert!(!text.contains("skipped"), "{text:?}");
}

/// The run's end, which says nothing more was sent; and the device never
/// got `never`.
async fn ends_with_nothing_more_sent(
    shown: &Shown,
    events: &mut mpsc::UnboundedReceiver<RunEvent>,
    never: &str,
) -> RunEnd {
    let (_, end) = ended(events).await;
    assert!(
        end.message().ends_with("Nothing more was sent."),
        "{}",
        end.message()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let text = shown.text();
    assert!(!text.contains(never), "{text:?}");
    end
}

#[tokio::test]
async fn a_kept_value_with_a_line_break_is_refused_and_nothing_more_is_sent() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // The pattern spans two lines of output: the value would send a line
    // of its own.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("drip 2 0").capturing("lines", "/(?s)(line 1.*line 2)/"),
            Step::send("echo got {{lines}}"),
        ])),
    );
    let end = ends_with_nothing_more_sent(&shown, &mut events, "echo got").await;
    assert_eq!(
        end,
        RunEnd::Refused {
            step: 0,
            line: Some("drip 2 0".into()),
            reason: "the value kept for {{lines}} holds a line break".into(),
        }
    );
}

#[tokio::test]
async fn a_kept_value_never_turns_a_line_into_a_command_that_takes_a_device_down() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let checked = plan(Steps::new(vec![
        Step::send("echo reload").capturing("command", r"/(?m)^(rel\w+)$/"),
        Step::send("{{command}} in 5"),
    ]));
    // As previewed, no line runs a guarded command: nothing to ask.
    assert!(checked.guarded(&CommandGuard::everywhere()).is_empty());
    let mut events = start(&runs, &manager, id, checked);
    let end = ends_with_nothing_more_sent(&shown, &mut events, "# reload in 5").await;
    let RunEnd::Refused {
        step: 1, reason, ..
    } = &end
    else {
        panic!("expected a refusal at step 2, got {end:?}");
    };
    assert!(reason.contains("can take a device down"), "{reason}");
}

/// #541: a VLAN kept from the device is not known when the steps are
/// confirmed. The question comes then all the same, and the line is sent.
#[tokio::test]
async fn a_kept_vlan_number_is_asked_about_before_the_steps_run() {
    let (_server, manager, id, _shown) = device(false).await;
    let runs = StepRuns::new();
    let guard = CommandGuard::for_platform(Some("ios"), &built_in_platforms());
    let checked = plan(Steps::new(vec![
        Step::send("echo 10").capturing("vlan", r"/(?m)^(\d+)$/"),
        Step::send("switchport trunk allowed vlan {{vlan}}"),
        Step::send("switchport trunk allowed vlan add {{vlan}}"),
    ]));
    let hits = checked.guarded(&guard);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].line, "switchport trunk allowed vlan {{vlan}}");
    let permission = Permission {
        guard,
        ..allowed(&checked)
    };
    let (report, mut events) = mpsc::unbounded_channel();
    runs.start(&manager, id, checked, &permission, move |event| {
        let _ = report.send(event);
    })
    .unwrap();
    assert_eq!(ended(&mut events).await.1, RunEnd::Finished);
}

#[tokio::test]
async fn a_kept_value_never_drops_the_command_that_was_previewed_and_confirmed() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // The line previewed runs `reload` (and was confirmed as such); with
    // the value kept it would be `reload cancel`, which the guard leaves
    // alone: not the line the user said yes to.
    let checked = plan(Steps::new(vec![
        Step::send("echo cancel").capturing("when", r"/(?m)^(can\w+)$/"),
        Step::send("reload {{when}}"),
    ]));
    assert_eq!(checked.guarded(&CommandGuard::everywhere()).len(), 1);
    let mut events = start(&runs, &manager, id, checked);
    let end = ends_with_nothing_more_sent(&shown, &mut events, "# reload cancel").await;
    let RunEnd::Refused {
        step: 1, reason, ..
    } = &end
    else {
        panic!("expected a refusal at step 2, got {end:?}");
    };
    assert_eq!(
        reason,
        "with the values kept, \u{201c}reload cancel\u{201d} would no longer run \u{201c}rel[oad]\u{201d}, the command previewed and confirmed"
    );
}

#[tokio::test]
async fn a_value_that_does_not_show_stops_the_run() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("echo nothing here").capturing("version", r"/Version (\S+)/"),
            Step::send("echo never {{version}}"),
        ])),
    );
    let end = ends_with_nothing_more_sent(&shown, &mut events, "echo never").await;
    assert_eq!(
        end,
        RunEnd::NotKept {
            step: 0,
            line: Some("echo nothing here".into()),
            name: "version".into(),
            pattern: r"/Version (\S+)/".into(),
        }
    );
}

#[tokio::test]
async fn a_value_its_skipped_step_did_not_keep_stops_the_run() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("echo alpha"),
            Step::send("echo v1")
                .only_if("beta")
                .capturing("v", r"/(v\d)/"),
            Step::send("echo got {{v}}"),
        ])),
    );
    let end = ends_with_nothing_more_sent(&shown, &mut events, "echo got").await;
    let RunEnd::Refused {
        step: 2, reason, ..
    } = &end
    else {
        panic!("expected a refusal at step 3, got {end:?}");
    };
    assert!(reason.contains("no value was kept for {{v}}"), "{reason}");
}

#[test]
fn a_kept_value_is_refused_whole_when_it_could_act_on_the_device() {
    use enodix_core::session::Encoding;
    let utf8 = Encoding::Utf8;
    for fine in [
        "15.2.4-M3",
        "Gi0/1",
        "10.0.0.1",
        "user@host",
        "a+b,c=d-e_f:g",
    ] {
        assert_eq!(unsafe_value(fine, utf8), None, "{fine:?}");
    }
    assert_eq!(unsafe_value(&"x".repeat(MAX_KEPT_CHARS), utf8), None);
    let refused = |value: &str, encoding| unsafe_value(value, encoding).unwrap_or_default();
    assert!(refused("a\nb", utf8).contains("line break"));
    assert!(refused("a\rb", utf8).contains("line break"));
    // A tab completes a command; ESC and CSI start sequences.
    for control in ["a\tb", "a\u{1b}[2Jb", "a\u{9b}b", "a\u{7f}"] {
        assert!(
            refused(control, utf8).contains("control character"),
            "{control:?}"
        );
    }
    assert!(refused(&"x".repeat(MAX_KEPT_CHARS + 1), utf8).contains("more than 256"));
    // Anything that changes what the line does: a new word, a pipe, a
    // second command, a redirection, a substitution, quoting, the help
    // key; and anything outside ASCII (separators, format characters,
    // look-alikes).
    for c in [
        ' ', '|', ';', '&', '$', '(', ')', '`', '\'', '"', '\\', '<', '>', '!', '?', '#', '*', '~',
        '{', '}', '[', ']', '%', '^', '\u{a0}', '\u{2028}', '\u{2029}', '\u{200b}', '\u{202e}',
        '\u{e9}', '\u{430}',
    ] {
        let value = format!("x{c}y");
        assert!(
            refused(&value, utf8).contains("which a kept value may not"),
            "{value:?}: {:?}",
            unsafe_value(&value, utf8)
        );
    }
    assert!(refused("x | redirect tftp://1.2.3.4/c", utf8).contains("may not"));
    assert!(refused("$(reboot)", utf8).contains("may not"));
    // A leading `-` is an option to many commands; inside, it is not.
    assert!(refused("-oProxyCommand=/tmp/x", utf8).contains("as an option"));
    assert!(refused("-", utf8).contains("as an option"));
    assert_eq!(unsafe_value("gi0-1", utf8), None);
    // A character the session cannot send would go out as `?`.
    assert!(refused("\u{65e5}", Encoding::Windows1252).contains("U+65E5"));
    // Outside ASCII it is refused whatever the encoding.
    assert!(refused("\u{65e5}", utf8).contains("may not"));
}

// --- Control characters in the lines sent (#342) ---

/// The message of the problem `steps.check()` finds at `field`.
fn problem_at(steps: &Steps, field: &StepField) -> String {
    steps
        .check()
        .into_iter()
        .find(|problem| &problem.field == field)
        .unwrap_or_else(|| panic!("no problem at {field:?}: {:?}", steps.check()))
        .message
}

#[test]
fn a_control_character_in_a_step_s_line_or_an_answer_is_refused_and_named() {
    let send = StepField::Send { step: 0 };
    // `show clock`, Ctrl-U, `reload`: the device wipes the line at Ctrl-U
    // and runs `reload`, which the guard would not see in the text.
    let wiped = Steps::new(vec![Step::send("show clock\u{15}reload")]);
    let message = problem_at(&wiped, &send);
    assert!(
        message.contains("control character ^U (U+0015)"),
        "{message}"
    );
    assert!(message.contains("never sent"), "{message}");
    assert_eq!(
        wiped.problem().unwrap(),
        format!("step 1: {message}"),
        "the first problem names the step"
    );
    // Backspace and DEL rub out what the guard read; a tab completes a word.
    for (line, named) in [
        ("show clock\u{8}\u{8}\u{8}\u{8}\u{8}reload", "^H (U+0008)"),
        ("show clock\u{7f}", "^? (U+007F)"),
        ("rel\t in 5", "^I (U+0009)"),
        ("\u{1b}[2Ashow", "^[ (U+001B)"),
        ("show\u{200b}clock", "U+200B"),
    ] {
        let message = problem_at(&Steps::new(vec![Step::send(line)]), &send);
        assert!(message.contains(named), "{line:?}: {message}");
    }
    // Several, each once.
    let message = problem_at(&Steps::new(vec![Step::send("a\u{15}b\u{8}c\u{15}")]), &send);
    assert!(
        message.contains("control characters ^U (U+0015) ^H (U+0008):"),
        "{message}"
    );
    // An answer is a line sent too.
    let answer =
        Steps::new(vec![Step::send("copy run start")]).answering("[confirm]", "y\u{15}reload");
    let message = problem_at(&answer, &StepField::AnswerSend { index: 0 });
    assert!(message.contains("^U (U+0015)"), "{message}");
    assert!(answer.problem().unwrap().starts_with("an answer: "));
    // A line without one is fine, and so is a tab in a pattern (never sent).
    assert!(Steps::new(vec![
        Step::send("show clock").waiting(Wait::For("a\tb".into()))
    ])
    .check()
    .is_empty());
    // Never filled, never saved, never read from the snippets file.
    let filled = wiped.fill(&Variables::new(), None).unwrap_err();
    assert!(filled.to_string().contains("^U (U+0015)"), "{filled}");
    let (_temp, mut workspace) = workspace_with(
        "Wiped:\n  steps:\n    - \"show clock\\u0015reload\"\nShow version: show version\n",
        None,
    );
    assert!(workspace.snippet("Wiped").is_none());
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("^U (U+0015)")),
        "{problems:?}"
    );
    let error = workspace
        .save_snippet(None, &Snippet::with_steps("Wiped", wiped))
        .unwrap_err();
    assert!(error.to_string().contains("^U (U+0015)"), "{error}");
}

/// A workspace with the host `r1` whose custom field `x` is `value` (as
/// YAML), and the snippets `snippets`.
fn workspace_with_custom(snippets: &str, value: &str) -> (TempDir, Workspace) {
    let (temp, _) = workspace_with(snippets, None);
    fs::write(
        temp.path().join("r1.yaml"),
        format!("address: 10.0.0.1\ncustom:\n  x: {value}\n"),
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

/// The problem that keeps the steps of `name` from being planned on `r1`.
fn bad_steps(workspace: &Workspace, name: &str, answers: &Variables) -> String {
    match workspace.plan_snippet_steps(name, Some(&r1()), answers) {
        Err(ExpandError::BadSteps { problem, .. }) => problem,
        other => panic!("expected the steps refused, got {other:?}"),
    }
}

#[test]
fn a_control_character_in_a_value_filled_in_is_refused_naming_the_variable() {
    // A host variable that wipes the line: `show clock`, then `reload`.
    let snippets = "Show: {steps: ['show {{custom.x}}']}\n";
    let (_temp, workspace) = workspace_with_custom(snippets, "\"clock\\u0015reload\"");
    let problem = bad_steps(&workspace, "show", &Variables::new());
    assert!(problem.contains("{{custom.x}}"), "{problem}");
    assert!(problem.contains("^U (U+0015)"), "{problem}");
    // Named, never shown (a value may be a secret's).
    assert!(!problem.contains("reload"), "{problem}");
    // The same host without it plans.
    let (_temp, workspace) = workspace_with_custom(snippets, "clock");
    let plan = workspace
        .plan_snippet_steps("show", Some(&r1()), &Variables::new())
        .unwrap();
    assert_eq!(plan.lines(), ["show clock"]);

    // A value the user typed, for a line and for an answer.
    let (_temp, workspace) = workspace_with(
        "Ask: {steps: ['show {{what}}'], answer: {'[confirm]': '{{confirm}}'}}\n",
        None,
    );
    let answers: Variables = [
        ("what", "clock\u{8}\u{8}\u{8}\u{8}\u{8}reload"),
        ("confirm", "y"),
    ]
    .into_iter()
    .collect();
    let problem = bad_steps(&workspace, "ask", &answers);
    assert!(problem.contains("{{what}}"), "{problem}");
    assert!(problem.contains("^H (U+0008)"), "{problem}");
    let answers: Variables = [("what", "clock"), ("confirm", "y\u{15}reload")]
        .into_iter()
        .collect();
    let problem = bad_steps(&workspace, "ask", &answers);
    assert!(problem.contains("{{confirm}}"), "{problem}");
    assert!(problem.contains("^U (U+0015)"), "{problem}");
}

#[test]
fn a_control_character_from_a_csv_file_is_refused_in_a_step_s_line() {
    use enodix_core::import::csv::{ColumnTarget, CsvImport, CsvTable, HostField};
    let (temp, mut workspace) = workspace_with("Show: {steps: ['show {{custom.x}}']}\n", None);
    let csv = "name,address,x\nr2,10.0.0.2,clock\u{15}reload\n";
    CsvImport::new(
        CsvTable::parse(csv.as_bytes()).unwrap(),
        vec![
            ColumnTarget::Field {
                field: HostField::Name,
            },
            ColumnTarget::Field {
                field: HostField::Address,
            },
            ColumnTarget::Custom { key: "x".into() },
        ],
        "",
    )
    .run(&mut workspace, &[])
    .unwrap();
    assert!(
        fs::read_to_string(temp.path().join("r2.yaml"))
            .unwrap()
            .contains("x:"),
        "the value was imported"
    );
    let r2 = HostId::new("r2.yaml");
    let Err(ExpandError::BadSteps { problem, .. }) =
        workspace.plan_snippet_steps("show", Some(&r2), &Variables::new())
    else {
        panic!("expected the steps refused");
    };
    assert!(problem.contains("{{custom.x}}"), "{problem}");
    assert!(problem.contains("^U (U+0015)"), "{problem}");
}

#[tokio::test]
async fn the_echo_of_a_line_ending_like_a_prompt_does_not_end_its_wait() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // `retype` redraws the prompt and its own line, `r1# retype 800 #`,
    // ending in `#` as a prompt does, and stays quiet for 800 ms before
    // the prompt comes back. Taken for the prompt, the next line went
    // while the device was still busy with this one.
    let lines = ["retype 800 #", "retype 800 out>", "retype 800 $"];
    let mut steps = lines.map(Step::send).to_vec();
    steps.push(Step::send("echo next"));
    let mut events = start(&runs, &manager, id, plan(Steps::new(steps)));
    let (_, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    let text = shown.text();
    for (line, next) in lines.iter().zip([lines[1], lines[2], "echo next"]) {
        assert!(
            text.contains(&format!("r1# {line}\r\nr1# {next}")),
            "the echo of {line:?} was taken for the prompt: {text:?}"
        );
    }
}

#[tokio::test]
async fn a_progress_line_that_pauses_is_not_taken_for_the_prompt() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // `halt` shows its text, stays quiet for 800 ms, then ends the line
    // and shows the rest and the prompt: a copy that pauses at `50%`, then
    // one whose bar of `#` pauses. With no platform on the host, either
    // taken for the prompt sent the next line while the copy went on.
    let mut events = start(
        &runs,
        &manager,
        id,
        plan(Steps::new(vec![
            Step::send("halt 800 Copying... 50%"),
            Step::send("halt 800 Copying |#####"),
            Step::send("echo next"),
        ])),
    );
    let (_, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    let text = shown.text();
    assert!(
        text.contains(&format!(
            "Copying... 50%\r\n{HALT_REST}\r\nr1# halt 800 Copying |#####"
        )),
        "the progress figure was taken for the prompt: {text:?}"
    );
    assert!(
        text.contains(&format!("Copying |#####\r\n{HALT_REST}\r\nr1# echo next")),
        "the progress bar was taken for the prompt: {text:?}"
    );
}

#[tokio::test]
async fn a_prompt_of_any_usual_kind_still_ends_the_wait_with_no_platform() {
    let (_server, manager, id, shown) = device(false).await;
    let runs = StepRuns::new();
    // `prompt-as` makes the device show that prompt from then on: each
    // step waits for it, so a prompt not taken for one times the run out.
    let prompts = [
        "router1%",
        "user@host:~$",
        "#",
        "%",
        "r1(config-if)#",
        "Switch>",
        "[admin@edge]>",
    ];
    let mut steps: Vec<Step> = prompts
        .iter()
        .map(|prompt| Step::send(format!("prompt-as {prompt}")).within(5))
        .collect();
    steps.push(Step::send("prompt-as").within(5));
    steps.push(Step::send("echo done").within(5));
    let mut events = start(&runs, &manager, id, plan(Steps::new(steps)));
    let (_, end) = ended(&mut events).await;
    assert_eq!(end, RunEnd::Finished, "{}", shown.text());
    let text = shown.text();
    assert!(text.ends_with("done\r\nr1# "), "{text:?}");
}

// ---- A pager in the middle of a step (#686) ----

/// A session at the prompt of a device that pages, and `steps` planned for
/// the host on the platform `platform` of `platforms`, its pager answered as
/// `approvals` allow.
async fn paging(
    steps: &str,
    platforms: &str,
    platform: &str,
    approvals: &Approvals,
) -> (
    TestSshServer,
    SessionManager,
    SessionId,
    Shown,
    StepsPlan,
    TempDir,
) {
    let (server, manager, id, shown) = device(false).await;
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::write(
        root.join("r1.yaml"),
        format!("address: 10.0.0.1\nplatform: {platform}\n"),
    )
    .unwrap();
    fs::write(root.join("_platforms.yaml"), platforms).unwrap();
    fs::write(root.join(SNIPPETS_FILE), steps).unwrap();
    let workspace = Workspace::open(root).unwrap();
    let plan = workspace
        .plan_snippet_steps("Long", Some(&r1()), &Variables::new())
        .unwrap()
        .answering_pager_of(workspace.host_platform_listed(&r1()), approvals);
    (server, manager, id, shown, plan, temp)
}

/// The page after page of a long answer is one step: the next line is
/// typed at the prompt, and no space of an answer reaches it.
#[tokio::test]
async fn a_pager_is_answered_while_a_step_waits() {
    for quirk in [false, true] {
        let (server, manager, id, shown, plan, _temp) = paging(
            "Long:\n  steps:\n    - send: lines 60\n      capture:\n        first: /line (1)\\s/\n        last: /line (60)/\n    - echo {{first}}-{{last}}\n",
            "",
            "frr",
            &Approvals::in_memory(),
        )
        .await;
        if quirk {
            server.quirks().erase_like_ios();
        }
        assert!(
            plan.preview()[0].contains("--More--"),
            "{:?}",
            plan.preview()
        );
        let mut events = start(&StepRuns::new(), &manager, id, plan);
        let (told, end) = ended(&mut events).await;
        assert_eq!(end, RunEnd::Finished, "{}", shown.text());
        // A value of the first page and one of the last, both of one step.
        assert_eq!(
            told_steps(&told).2,
            [("first".into(), "1".into()), ("last".into(), "60".into())]
        );
        let text = shown.text();
        assert!(text.contains("r1# echo 1-60\r\n1-60\r\n"), "{text:?}");
    }
}

/// A definition the workspace brought answers nothing until it is approved
/// (it would make the app type by itself), and the digest tells the two
/// plans apart: what was previewed is what runs.
#[tokio::test]
async fn a_workspaces_pager_is_answered_only_once_it_is_approved() {
    let approvals = Approvals::in_memory();
    let platforms = "mine:\n  prompt: '[\\w.\\-]+#'\n  pager_pattern: ' *--More-- *'\n";
    let steps = "Long:\n  timeout: 2\n  steps: [lines 60]\n";
    let (_server, manager, id, _shown, plan, temp) =
        paging(steps, platforms, "mine", &approvals).await;
    assert!(!plan.preview().join("\n").contains("--More--"));
    let before = plan.digest();
    let mut events = start(&StepRuns::new(), &manager, id, plan);
    assert!(matches!(
        ended(&mut events).await.1,
        RunEnd::TimedOut { step: 0, .. }
    ));

    let workspace = Workspace::open(temp.path()).unwrap();
    approvals
        .approve_platform(workspace.host_platform(&r1()).unwrap())
        .unwrap();
    let (_server, manager, id, shown, plan, _temp) =
        paging(steps, platforms, "mine", &approvals).await;
    assert_ne!(plan.digest(), before);
    let mut events = start(&StepRuns::new(), &manager, id, plan);
    assert_eq!(
        ended(&mut events).await.1,
        RunEnd::Finished,
        "{}",
        shown.text()
    );
}

/// A pattern written so wide that it matches the prompt too sends nothing
/// there: a space must never be typed as input.
#[tokio::test]
async fn a_pager_pattern_that_matches_the_prompt_types_nothing_at_it() {
    let approvals = Approvals::in_memory();
    let platforms = "mine:\n  prompt: '#'\n  pager_pattern: '.*'\n";
    // The second step waits, at the prompt, for what never comes.
    let steps = "Long:\n  timeout: 2\n  steps:\n    - echo --More--\n    - wait: never\n";
    let (_server, _manager, _id, _shown, _plan, temp) =
        paging(steps, platforms, "mine", &approvals).await;
    let workspace = Workspace::open(temp.path()).unwrap();
    approvals
        .approve_platform(workspace.host_platform(&r1()).unwrap())
        .unwrap();
    let (_server, manager, id, shown, plan, _temp) =
        paging(steps, platforms, "mine", &approvals).await;
    let mut events = start(&StepRuns::new(), &manager, id, plan);
    assert!(matches!(
        ended(&mut events).await.1,
        RunEnd::TimedOut { step: 1, .. }
    ));
    let text = shown.text();
    assert!(text.ends_with("--More--\r\nr1# "), "{text:?}");
}

#[test]
fn the_steps_of_a_workspace_have_a_number_of_patterns() {
    let stops = |count: usize| {
        let stops: String = (0..count).map(|n| format!("    - stop {n}\n")).collect();
        format!("  stop:\n{stops}  steps: [show clock]\n")
    };
    let temp = TempDir::new().unwrap();
    let open = |text: String| {
        fs::write(temp.path().join(SNIPPETS_FILE), text).unwrap();
        let workspace = Workspace::open(temp.path()).unwrap();
        let problems: Vec<String> = workspace
            .problems()
            .iter()
            .map(|problem| format!("{problem:?}"))
            .collect();
        (workspace.snippets().len(), problems)
    };
    let (kept, problems) = open(format!("A:\n{}B:\n{}", stops(1000), stops(1001)));
    assert_eq!(kept, 1);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("at most 1000"), "{problems:?}");

    let many: String = (0..6).map(|n| format!("S{n}:\n{}", stops(1000))).collect();
    let (kept, problems) = open(many);
    assert_eq!(kept, 5);
    assert!(problems[0].contains("more than 5000"), "{problems:?}");
}
