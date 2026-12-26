//! A job runs a snippet's steps on each host (#162): through the core's
//! step runner, each host with its own values and its own kept values,
//! under the job's own gates (the digest covers the steps, the command
//! guard checks the lines they send, production hosts are named). A stop
//! pattern, a platform error line, a timeout or an unanswered question
//! fails that host with the step it reached; the others carry on. Hosts are
//! in-process device-mode SSH servers (`support`) on the built-in `frr`
//! platform.

mod support;

use std::collections::BTreeMap;
use std::fs;

use enodix_core::job::results::{OutputRef, RunStore};
use enodix_core::job::{self, HostState, JobOptions, JobStep, LineKind, StartError, HIDDEN_SECRET};
use enodix_core::workspace::{Environment, HostId, SNIPPETS_FILE};
use support::jobs::{approved, folder, host, run, Lab};
use support::{TestSshServer, WAIT};

fn snippet_with(name: &str, answers: &[(&str, &str)], carry_on: bool) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: answers
            .iter()
            .map(|(name, answer)| (name.to_string(), answer.to_string()))
            .collect::<BTreeMap<_, _>>(),
        carry_on,
    }
}

const VERSION: &str = r#"Check version:
  stop:
    - boom
  steps:
    - send: echo Version {{name}}-7.1, RELEASE
      capture:
        version: /Version (\S+),/
    - send: echo running {{version}}
    - send: echo never-shown
      if: not in the output
    - send: echo {{greeting}}
"#;

#[tokio::test]
async fn a_job_runs_a_snippet_s_steps_on_each_host_with_its_own_kept_values() {
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let lab = Lab::new(&[
        ("Site/r1.yaml", host(&r1, "frr", "")),
        ("Site/r2.yaml", host(&r2, "frr", "")),
        (SNIPPETS_FILE, VERSION.to_string()),
    ]);

    // A variable no host fills is asked once; a value the steps keep never.
    let asking = lab.plan(&folder("Site"), &snippet_with("Check version", &[], false));
    assert_eq!(asking.missing_variables, ["greeting"]);
    assert!(!asking.ready());
    assert!(asking.hosts.iter().all(|host| host.lines.is_empty()));

    let planned = lab.plan(
        &folder("Site"),
        &snippet_with("Check version", &[("greeting", "hello")], false),
    );
    assert!(planned.ready(), "{planned:?}");
    assert!(planned.skipped.is_empty());
    // Pre-flight shows each host its own steps: the paging command, then
    // the stop and each step, a kept value as its {{name}}.
    let r1_plan = &planned.hosts[0];
    let kinds: Vec<LineKind> = r1_plan.lines.iter().map(|line| line.kind).collect();
    assert_eq!(
        kinds,
        [
            LineKind::Paging,
            LineKind::Step,
            LineKind::Step,
            LineKind::Step,
            LineKind::Step,
            LineKind::Step
        ]
    );
    let texts: Vec<&str> = r1_plan
        .lines
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(texts[0], "terminal length 0");
    assert_eq!(texts[1], "Whenever \u{201c}boom\u{201d} shows: stop");
    assert!(
        texts[2].starts_with("1. Send \u{201c}echo Version r1-7.1, RELEASE\u{201d}"),
        "{texts:?}"
    );
    assert!(texts[2].contains("then keep {{version}}"), "{texts:?}");
    assert!(
        texts[3].starts_with("2. Send \u{201c}echo running {{version}}\u{201d}"),
        "{texts:?}"
    );
    assert!(
        texts[4].starts_with("3. Only if the last output showed"),
        "{texts:?}"
    );
    assert!(planned.hosts[1].lines[2].text.contains("r2-7.1"));
    assert!(planned.hosts[1].differs);

    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    for name in ["r1", "r2"] {
        let id = format!("Site/{name}.yaml");
        let result = ran.result(&id);
        assert_eq!(result.state, HostState::Done, "{id}: {}", result.output);
        let output = &result.output;
        // Each line sent once the device was back at its prompt, the value
        // it kept filled in, the skipped step never sent.
        assert!(
            output.contains(&format!(
                "{name}# echo Version {name}-7.1, RELEASE\nVersion {name}-7.1, RELEASE\n{name}# echo running {name}-7.1\nrunning {name}-7.1\n{name}# echo hello\nhello\n"
            )),
            "{output:?}"
        );
        assert!(!output.contains("never-shown"), "{output:?}");
    }
}

const RISKY: &str = r#"Risky:
  timeout: 1
  stop:
    - boom
  steps:
    - send: "{{cmd}}"
    - send: echo after
"#;

#[tokio::test]
async fn a_stop_an_error_a_timeout_or_an_unanswered_question_fails_that_host_only() {
    let stops = TestSshServer::start_device("stops").await;
    let errs = TestSshServer::start_device("errs").await;
    let asks = TestSshServer::start_device("asks").await;
    let hangs = TestSshServer::start_device("hangs").await;
    let fine = TestSshServer::start_device("fine").await;
    let lab = Lab::new(&[
        (
            "Site/stops.yaml",
            host(&stops, "frr", "custom:\n  cmd: echo boom\n"),
        ),
        (
            "Site/errs.yaml",
            host(&errs, "frr", "custom:\n  cmd: bogus\n"),
        ),
        (
            "Site/asks.yaml",
            host(
                &asks,
                "frr",
                "custom:\n  cmd: \"stall 60000 Proceed?[confirm] y\"\n",
            ),
        ),
        (
            "Site/hangs.yaml",
            host(&hangs, "frr", "custom:\n  cmd: hang\n"),
        ),
        (
            "Site/fine.yaml",
            host(&fine, "frr", "custom:\n  cmd: echo fine\n"),
        ),
        (SNIPPETS_FILE, RISKY.to_string()),
    ]);
    let planned = lab.plan(&folder("Site"), &snippet_with("Risky", &[], false));
    assert!(planned.ready(), "{planned:?}");

    let runs = RunStore::new(lab.folder("data").join("jobs"));
    let workspace = lab.id();
    let mut recorder = runs.begin(&workspace, &folder("Site"), &planned).unwrap();
    let run_id = recorder.id().to_string();
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    for event in &ran.events {
        recorder.record(event).unwrap();
    }
    recorder
        .record(&job::JobEvent::Finished(ran.report.clone()))
        .unwrap();

    let reason = ran.failure("Site/stops.yaml");
    assert!(
        reason.starts_with("Stopped at step 1 (after \u{201c}echo boom\u{201d}): \u{201c}boom\u{201d} showed (boom)."),
        "{reason}"
    );
    let reason = ran.failure("Site/errs.yaml");
    assert!(
        reason.starts_with("Stopped at step 1 (after \u{201c}bogus\u{201d})"),
        "{reason}"
    );
    assert!(reason.contains("% Unknown command: bogus"), "{reason}");
    let reason = ran.failure("Site/asks.yaml");
    assert!(
        reason.contains("waited for the prompt (up to 1 s), in vain"),
        "{reason}"
    );
    assert!(ran
        .result("Site/asks.yaml")
        .output
        .contains("Proceed?[confirm]"));
    let reason = ran.failure("Site/hangs.yaml");
    assert!(
        reason.starts_with("Stopped at step 1 (after \u{201c}hang\u{201d})"),
        "{reason}"
    );
    // Nothing more was sent to a host that failed; the others carried on.
    for id in [
        "Site/stops.yaml",
        "Site/errs.yaml",
        "Site/asks.yaml",
        "Site/hangs.yaml",
    ] {
        let output = &ran.result(id).output;
        assert!(!output.contains("echo after"), "{id}: {output:?}");
    }
    assert_eq!(ran.state("Site/fine.yaml"), &HostState::Done);
    assert!(ran
        .result("Site/fine.yaml")
        .output
        .contains("fine# echo after\nafter\n"));

    // The kept run holds each host's output and the step it reached.
    let kept = runs.run(&workspace, &run_id).unwrap();
    assert!(kept.ended());
    let stopped = kept.host(&HostId::new("Site/stops.yaml")).unwrap();
    assert!(
        matches!(&stopped.state, HostState::Failed { reason } if reason.contains("at step 1")),
        "{:?}",
        stopped.state
    );
    let output = runs
        .output(
            &workspace,
            &OutputRef {
                run: run_id.clone(),
                host: HostId::new("Site/fine.yaml"),
            },
        )
        .unwrap();
    assert_eq!(output, ran.result("Site/fine.yaml").output);

    // Carrying on after errors leaves the platform's error lines alone; a
    // stop pattern of the steps still stops.
    let carry_on = lab.plan(
        &job::JobTarget::Hosts {
            ids: vec![
                HostId::new("Site/errs.yaml"),
                HostId::new("Site/stops.yaml"),
            ],
        },
        &snippet_with("Risky", &[], true),
    );
    let ran = run(
        &support::manager(),
        carry_on.clone(),
        approved(&carry_on),
        WAIT * 3,
    )
    .await;
    assert_eq!(ran.state("Site/errs.yaml"), &HostState::Done);
    assert!(ran
        .failure("Site/stops.yaml")
        .contains("\u{201c}boom\u{201d} showed"));
}

const RELOAD: &str = r#"Reload:
  answer:
    "Password:": "{{password}}"
  steps:
    - send: echo token {{password}}
    - send: reload in {{minutes}}
      wait: none
"#;

#[test]
fn the_digest_covers_the_steps_and_the_guard_and_production_gates_hold() {
    let lab = Lab::new(&[
        (
            "r1.yaml",
            support::jobs::host_at(22, "frr", "environment: production\n"),
        ),
        (SNIPPETS_FILE, RELOAD.to_string()),
    ]);
    let step = snippet_with(
        "Reload",
        &[("password", "hunter2"), ("minutes", "5")],
        false,
    );
    let planned = lab.plan(&folder(""), &step);
    assert!(planned.ready(), "{planned:?}");
    // Production hosts are confirmed as for any job.
    assert_eq!(planned.production, [HostId::new("r1.yaml")]);
    assert_eq!(planned.hosts[0].environment, Some(Environment::Production));
    // The guard names the line a step sends, at that step's line.
    let host = &planned.hosts[0];
    assert_eq!(host.guarded.len(), 1, "{:?}", host.guarded);
    let hit = &host.guarded[0];
    assert_eq!(hit.line, "reload in 5");
    let at = &host.lines[hit.number - 1];
    assert_eq!(at.kind, LineKind::Step);
    assert!(
        at.text.contains("\u{201c}reload in 5\u{201d}"),
        "{}",
        at.text
    );
    assert!(planned.guard_asks(false));
    // A secret-looking answer never shows.
    let shown: String = host.lines.iter().map(|line| line.text.clone()).collect();
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(
        shown.contains(&format!("echo token {HIDDEN_SECRET}")),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("answer \u{201c}{HIDDEN_SECRET}\u{201d}")),
        "{shown}"
    );
    // Unattended, the production host and the guarded line are left out.
    let unattended = planned.clone().unattended(&job::Unattended::default());
    assert!(unattended.hosts.is_empty());

    // A plan of other steps is another plan: a wait's timeout alone
    // changes the digest, and a start on the old one is refused.
    let digest = planned.digest();
    let review = planned.review_digest();
    assert_eq!(lab.plan(&folder(""), &step).digest(), digest);
    let mut lab = lab;
    fs::write(
        lab.root().join(SNIPPETS_FILE),
        RELOAD.replace("      wait: none\n", "      wait: none\n  timeout: 5\n"),
    )
    .unwrap();
    lab.reload();
    let changed = lab.plan(&folder(""), &step);
    assert_eq!(changed.hosts[0].lines.len(), planned.hosts[0].lines.len());
    assert_ne!(changed.digest(), digest);
    assert_ne!(changed.review_digest(), review);
    let options = JobOptions {
        previewed: Some(digest),
        ..approved(&changed)
    };
    assert!(matches!(
        job::check(&changed, &options),
        Err(StartError::Changed)
    ));
    // An answer that changed, though hidden in pre-flight, changes it too.
    let other = lab.plan(
        &folder(""),
        &snippet_with("Reload", &[("password", "other"), ("minutes", "5")], false),
    );
    assert_eq!(
        other.hosts[0].lines, changed.hosts[0].lines,
        "the answer is hidden"
    );
    assert_ne!(other.digest(), changed.digest());
}

const ECHOED: &str = r#"Token:
  steps:
    - send: echo token {{password}}
"#;

#[tokio::test]
async fn an_answer_to_a_secret_looking_variable_never_shows_in_the_output() {
    let r1 = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("r1.yaml", host(&r1, "frr", "")),
        (SNIPPETS_FILE, ECHOED.to_string()),
    ]);
    let planned = lab.plan(
        &folder(""),
        &snippet_with("Token", &[("password", "hunter2")], false),
    );
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let result = ran.result("r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(!result.output.contains("hunter2"), "{}", result.output);
    assert!(
        result.output.contains(&format!("token {HIDDEN_SECRET}")),
        "{}",
        result.output
    );
}

const LOG_OUT: &str = r#"Bye:
  steps:
    - send: echo bye
    - send: exit
Too soon:
  steps:
    - send: exit
    - send: echo never sent
Bye unless:
  steps:
    - send: echo bye
    - send: exit
    - send: echo still here
      if: never shown
    - send: echo not logged out
      unless: Connection closed
"#;

#[tokio::test]
async fn steps_that_log_out_at_the_end_are_done_and_earlier_fail() {
    let r1 = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("r1.yaml", host(&r1, "frr", "")),
        (SNIPPETS_FILE, LOG_OUT.to_string()),
    ]);
    let planned = lab.plan(&folder(""), &snippet_with("Bye", &[], false));
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let result = ran.result("r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(
        result.output.contains("r1# echo bye\nbye\n"),
        "{}",
        result.output
    );

    let planned = lab.plan(&folder(""), &snippet_with("Too soon", &[], false));
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let reason = ran.failure("r1.yaml");
    assert_eq!(
        reason,
        "Stopped at step 1 (after \u{201c}exit\u{201d}): the session ended."
    );
    assert!(!ran.result("r1.yaml").output.contains("never sent"));
}

#[tokio::test]
async fn a_log_out_followed_only_by_steps_that_would_be_skipped_is_done() {
    let r1 = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("r1.yaml", host(&r1, "frr", "")),
        (SNIPPETS_FILE, LOG_OUT.to_string()),
    ]);
    // After `exit`, step 3 (only if "never shown" showed) would be
    // skipped, but step 4 (unless "Connection closed" showed) would run:
    // the session ended too soon...
    let planned = lab.plan(&folder(""), &snippet_with("Bye unless", &[], false));
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.contains("at step 2"), "{reason}");

    // ...and without step 4, the log out is the end: done.
    let mut lab = lab;
    fs::write(
        lab.root().join(SNIPPETS_FILE),
        LOG_OUT.replace(
            "    - send: echo not logged out\n      unless: Connection closed\n",
            "",
        ),
    )
    .unwrap();
    lab.reload();
    let planned = lab.plan(&folder(""), &snippet_with("Bye unless", &[], false));
    assert_eq!(
        planned.hosts[0].lines.len(),
        4,
        "{:?}",
        planned.hosts[0].lines
    );
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let result = ran.result("r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(!result.output.contains("still here"), "{}", result.output);
}

const KEEP_RELOAD: &str = r#"Kept reload:
  steps:
    - send: echo reload
      capture:
        verb: /(rel\w+)/
    - send: "{{verb}} in 5"
"#;

#[tokio::test]
async fn a_kept_value_that_turns_a_line_into_a_guarded_command_fails_the_host() {
    let r1 = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("r1.yaml", host(&r1, "frr", "")),
        (SNIPPETS_FILE, KEEP_RELOAD.to_string()),
    ]);
    let planned = lab.plan(&folder(""), &snippet_with("Kept reload", &[], false));
    // Pre-flight sees `{{verb}} in 5`, which the guard does not ask about.
    assert!(planned.hosts[0].guarded.is_empty());
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.starts_with("Stopped at step 2"), "{reason}");
    assert!(reason.contains("can take a device down"), "{reason}");
    assert!(
        !ran.result("r1.yaml").output.contains("reload in 5"),
        "{}",
        ran.result("r1.yaml").output
    );
}

const PLAIN_WAIT: &str = r#"Clock:
  steps:
    - send: show clock
"#;

#[test]
fn the_review_digest_covers_the_prompt_the_steps_wait_for() {
    let mut lab = Lab::new(&[
        ("r1.yaml", support::jobs::host_at(22, "frr", "")),
        (SNIPPETS_FILE, PLAIN_WAIT.to_string()),
    ]);
    let step = snippet_with("Clock", &[], false);
    let before = lab.plan(&folder(""), &step);
    // The platform's prompt pattern changes; what pre-flight shows does
    // not, but what the steps wait for does.
    fs::write(
        lab.root().join("_platforms.yaml"),
        "frr:\n  prompt: 'r1#'\n",
    )
    .unwrap();
    lab.reload();
    let after = lab.plan(&folder(""), &step);
    assert_eq!(after.hosts[0].lines, before.hosts[0].lines);
    assert_ne!(after.review_digest(), before.review_digest());
    assert_ne!(after.digest(), before.digest());
}

const SHOW_X: &str = r#"Show x:
  steps:
    - send: echo {{custom.x}}
"#;

#[tokio::test]
async fn a_host_whose_value_holds_a_control_character_is_skipped_and_never_sent_to() {
    // r1's value wipes the line at Ctrl-U (or rubs it out with backspaces)
    // and leaves a guarded command, which the guard would not see in the
    // line as written (#342). r2's is fine and runs.
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let r3 = TestSshServer::start_device("r3").await;
    let lab = Lab::new(&[
        (
            "r1.yaml",
            host(&r1, "frr", "custom:\n  x: \"hi\\u0015clear ip bgp *\"\n"),
        ),
        ("r2.yaml", host(&r2, "frr", "custom:\n  x: hello\n")),
        (
            "r3.yaml",
            host(&r3, "frr", "custom:\n  x: \"hi\\b\\bclear ip bgp *\"\n"),
        ),
        (SNIPPETS_FILE, SHOW_X.to_string()),
    ]);
    let planned = lab.plan(&folder(""), &snippet_with("Show x", &[], false));
    let skipped: Vec<(&str, &str)> = planned
        .skipped
        .iter()
        .map(|host| (host.id.as_str(), host.message.as_str()))
        .collect();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    for ((id, message), named) in skipped.iter().zip(["^U (U+0015)", "^H (U+0008)"]) {
        assert!(["r1.yaml", "r3.yaml"].contains(id), "{skipped:?}");
        assert!(message.contains("{{custom.x}}"), "{message}");
        assert!(message.contains(named), "{message}");
        assert!(!message.contains("clear ip bgp"), "{message}");
    }
    assert_eq!(planned.hosts.len(), 1);
    // Nothing guarded is left to confirm: the lines were refused instead.
    assert!(planned.hosts[0].guarded.is_empty());
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    assert!(matches!(ran.state("r2.yaml"), HostState::Done));
    assert!(ran.result("r2.yaml").output.contains("hello"));
    assert_eq!(r1.logins(), 0);
    assert_eq!(r3.logins(), 0);
}

/// A device that pages does not stop a job's steps (#686): the pager is
/// answered as for the job's plain lines, and nothing of it is kept.
#[tokio::test]
async fn a_pager_does_not_stop_a_job_s_steps_and_is_not_kept() {
    let plain = TestSshServer::start_device("r1").await;
    let ios = TestSshServer::start_device("r1").await;
    ios.quirks().erase_like_ios();
    let lab = Lab::new(&[
        // Paging stays on: no disable-paging command.
        ("_platforms.yaml", "frr:\n  disable_paging: ''\n".into()),
        ("plain.yaml", host(&plain, "frr", "")),
        ("ios.yaml", host(&ios, "frr", "")),
        (
            SNIPPETS_FILE,
            "Long:\n  steps: [lines 60, echo after]\n".into(),
        ),
    ]);
    let planned = lab.plan(&folder(""), &snippet_with("Long", &[], false));
    let ran = run(
        &support::manager(),
        planned.clone(),
        approved(&planned),
        WAIT * 3,
    )
    .await;
    let all: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    for id in ["plain.yaml", "ios.yaml"] {
        let host = ran.result(id);
        assert_eq!(host.state, HostState::Done, "{id}: {}", host.output);
        assert_eq!(
            host.output,
            format!("r1# lines 60\n{all}r1# echo after\nafter\nr1#\n"),
            "{id}"
        );
    }
}
