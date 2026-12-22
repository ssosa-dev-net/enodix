//! Edge testing of snippet jobs (#119): hosts failing in every way at once,
//! cancelling at every stage, slow and changing prompts, two runs at once
//! on the same hosts, secrets, and what the review of #112 found untested
//! (#127: the connect timeout, legacy crypto, an open terminal left alone).
//! Hosts are in-process device-mode SSH servers (`support`); timeouts are
//! short, so the bounds below are what the run may take at most on a
//! loaded machine, never a sleep.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::job::results::{OutputRef, RunStore};
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobStep, JobTarget, SkipReason, HIDDEN_SECRET,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{SessionManager, SessionState, SessionTarget, TerminalSize};
use enodix_core::workspace::HostId;
use support::jobs::{approving, closes, folder, follow, host, host_at, profile, run, snippet, Lab};
use support::{
    next_state, output_ending_with, SilentServer, TestSshServer, ENABLE_SECRET, HALT_REST,
    OTP_USERNAME, PASSWORD, STALLING_USERNAME, USERNAME, WAIT,
};

/// Short timeouts, so that every way of failing ends quickly.
fn quick() -> JobOptions {
    JobOptions {
        parallel: job::MAX_PARALLEL,
        command_timeout: Duration::from_secs(1),
        command_limit: Duration::from_secs(2),
        ..JobOptions::default()
    }
}

/// A platform with no disable-paging command, and one whose privilege
/// command never gives the prompt back (to cancel during that step).
const PLATFORMS: &str =
    "pager:\n  prompt: '[\\w.\\-]+#'\nstuck:\n  prompt: '[\\w.\\-]+#'\n  privilege_command: hang\n";

/// The snippet every host runs: its own command.
const SNIPPETS: &str = "Run: \"{{command}}\"\n";

fn command(text: &str) -> String {
    format!("custom:\n  command: \"{text}\"\n")
}

/// One run in which every host fails in a way of its own, beside one that
/// works: each ends with its own reason, none holds the run open past its
/// timeout, and the counts add up.
#[tokio::test]
async fn hosts_failing_in_every_way_at_once_each_end_with_their_own_reason() {
    let device = TestSshServer::start_device("r1").await;
    let unknown = TestSshServer::start_device("unknown").await;
    let changed = TestSshServer::start_device("changed").await;
    let unprivileged = TestSshServer::start_unprivileged_device("u1").await;
    let silent = SilentServer::start().await;
    let no_shell = TestSshServer::start_device("noshell").await;
    no_shell
        .quirks()
        .misbehave_at(support::Stage::ShellRequest, support::Misbehaviour::Stall);
    let closed = support::closed_port().await;
    let down_jump = support::closed_port().await;

    let at_device = |extra: &str| host(&device, "frr", extra);
    let mut lab = Lab::new(&[
        ("_platforms.yaml", PLATFORMS.into()),
        ("_snippets.yaml", SNIPPETS.into()),
        ("ok.yaml", at_device(&command("show hostname"))),
        (
            "no-profile.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\nplatform: frr\n",
                device.port()
            ),
        ),
        (
            "wrong-password.yaml",
            at_device("credential_profile: wrong\n"),
        ),
        ("unknown-key.yaml", host(&unknown, "frr", "")),
        ("changed-key.yaml", host(&changed, "frr", "")),
        ("question.yaml", at_device("credential_profile: otp\n")),
        ("refused.yaml", host_at(closed, "frr", "")),
        (
            "silent.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\nconnect_timeout: 1\n",
                silent.port()
            ),
        ),
        (
            "stalled-login.yaml",
            at_device("credential_profile: stalled\nconnect_timeout: 1\n"),
        ),
        ("no-shell.yaml", host(&no_shell, "frr", "connect_timeout: 1\n")),
        (
            "unresolvable.yaml",
            "address: no-such-device.invalid\nplatform: frr\ncredential_profile: lab\n".into(),
        ),
        ("jump-down.yaml", host_at(down_jump, "frr", "")),
        ("behind.yaml", at_device("jump_host: jump-down.yaml\n")),
        ("dropped.yaml", at_device(&command("drop"))),
        ("never.yaml", at_device(&command("hang"))),
        ("pager.yaml", host(&device, "pager", &command("lines 60"))),
        (
            "wrong-enable.yaml",
            host(&unprivileged, "eos", "credential_profile: wrong-enable\n"),
        ),
        ("endless.yaml", at_device(&command("flood"))),
        ("unknown-command.yaml", at_device(&command("frobnicate"))),
    ]);
    lab.put(profile("wrong", USERNAME).with_auth(
        enodix_core::credentials::ProfileAuth::Password {
            password: "not the password".into(),
        },
    ));
    lab.put(profile("otp", OTP_USERNAME));
    lab.put(profile("stalled", STALLING_USERNAME));
    lab.put(profile("wrong-enable", USERNAME).with_enable_secret("not the secret"));
    lab.reload();

    // Every server but `unknown` is trusted; `changed` with another's key.
    let known_hosts = KnownHosts::in_memory();
    for server in [&device, &changed, &unprivileged, &no_shell] {
        known_hosts
            .remember("127.0.0.1", server.port(), server.host_key())
            .unwrap();
    }
    known_hosts
        .remember("127.0.0.1", changed.port(), device.host_key())
        .unwrap();

    // Hosts with no command of their own show their hostname.
    let step = JobStep::Snippet {
        name: "Run".into(),
        answers: [("command".to_string(), "show hostname".to_string())].into(),
        carry_on: false,
    };
    let plan = lab.plan(&folder(""), &step);
    let skipped: Vec<(&str, &SkipReason)> = plan
        .skipped
        .iter()
        .map(|host| (host.id.as_str(), &host.reason))
        .collect();
    assert_eq!(skipped, [("no-profile.yaml", &SkipReason::NoProfile)]);
    // The jump host itself is a host of the folder too.
    let hosts = plan.hosts.len();
    assert_eq!(hosts + plan.skipped.len(), 19, "every host is counted once");

    let manager = SessionManager::new(known_hosts);
    let options = JobOptions {
        approvals: approving(&plan),
        ..quick()
    };
    let ran = run(&manager, plan, options, Duration::from_secs(60)).await;

    let reason = |id: &str| ran.failure(id);
    assert_eq!(*ran.state("ok.yaml"), HostState::Done);
    assert!(ran.result("ok.yaml").output.contains("\nr1\n"));
    // A line the device does not know got its prompt back, and an error
    // line: the host stops there (#156).
    let refused = reason("unknown-command.yaml");
    assert!(refused.contains("the device refused"), "{refused}");
    assert!(refused.contains("% Unknown command: "), "{refused}");
    let expect = [
        ("wrong-password.yaml", "authentication failed"),
        ("unknown-key.yaml", "is not trusted yet"),
        ("changed-key.yaml", "has changed since it was trusted"),
        ("question.yaml", "a job never answers login questions"),
        ("refused.yaml", "refused"),
        ("silent.yaml", "1 s"),
        ("stalled-login.yaml", "1 s"),
        ("no-shell.yaml", "1 s"),
        ("unresolvable.yaml", "could not be resolved"),
        ("jump-down.yaml", "refused"),
        ("behind.yaml", "jump-down.yaml"),
        ("dropped.yaml", "the session ended after \"drop\""),
        (
            "never.yaml",
            "no prompt after \"hang\": the device showed nothing more for 1 s",
        ),
        (
            "pager.yaml",
            "no prompt after \"lines 60\": the device showed nothing more for 1 s",
        ),
        (
            "wrong-enable.yaml",
            "refused the enable secret of the credential profile wrong-enable",
        ),
        (
            "endless.yaml",
            "no prompt after \"flood\": it was still showing output after 2 s",
        ),
    ];
    for (id, words) in expect {
        let why = reason(id);
        assert!(why.contains(words), "{id}: {why}");
    }
    // The three a connect timeout ends (no banner, a login never answered,
    // a shell never given) carry the session's words for the stage that
    // went silent (#140).
    let timeouts = [
        (
            "silent.yaml",
            "connected, but no SSH identification line came within 1 s",
        ),
        (
            "stalled-login.yaml",
            "the key exchange finished, but the login got no answer within 1 s",
        ),
        (
            "no-shell.yaml",
            "logged in, but the shell did not start within 1 s",
        ),
    ];
    for (id, words) in timeouts {
        assert_eq!(reason(id), words, "{id}");
    }
    // Each its own reason: no two failures read the same.
    let mut reasons: Vec<String> = expect.iter().map(|(id, _)| reason(id)).collect();
    reasons.sort();
    let all = reasons.len();
    reasons.dedup();
    assert_eq!(reasons.len(), all, "{reasons:#?}");

    // The counts add up.
    let done = ran
        .report
        .hosts
        .iter()
        .filter(|host| host.state == HostState::Done)
        .count();
    let failed = ran
        .report
        .hosts
        .iter()
        .filter(|host| matches!(host.state, HostState::Failed { .. }))
        .count();
    assert_eq!((done, failed), (1, hosts - 1), "{:#?}", ran.report.hosts);

    // Nobody held the run open past its own timeout: 1 s of quiet, 2 s of
    // output, 1 s to connect, plus closing (2 s at most) and a busy machine.
    for host in &ran.report.hosts {
        let at = ran.ended_at(host.id.as_str());
        assert!(
            at < Duration::from_secs(15),
            "{} ended after {at:?}",
            host.id
        );
    }
    assert!(ran.took < Duration::from_secs(20), "{:?}", ran.took);

    // No password and no secret in anything the run said.
    let said =
        serde_json::to_string(&ran.report).unwrap() + &serde_json::to_string(&ran.events).unwrap();
    for secret in [PASSWORD, "not the password", "not the secret"] {
        assert!(!said.contains(secret), "{secret:?} was shown");
    }
    // (`no_shell` is stalled inside the shell request: its side stays.)
    for server in [&device, &unprivileged] {
        closes(server, WAIT).await;
    }
}

/// Cancelling with a host at each stage: done, connecting, in the
/// privilege step, in the middle of output, waiting for a prompt, waiting
/// for room. Cancelled
/// twice. Every session closes, the kept run says which hosts were
/// cancelled, and the run can be planned and started again.
#[tokio::test]
async fn cancelling_with_hosts_at_every_stage_ends_them_all_and_can_be_run_again() {
    let device = TestSshServer::start_device("r1").await;
    let silent = SilentServer::start().await;
    let lab = Lab::new(&[
        ("_platforms.yaml", PLATFORMS.into()),
        ("_snippets.yaml", SNIPPETS.into()),
        ("a-done.yaml", host(&device, "frr", &command("echo done"))),
        (
            "b-connecting.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\nconnect_timeout: 60\ncustom:\n  command: x\n",
                silent.port()
            ),
        ),
        (
            "c-privilege.yaml",
            host(&device, "stuck", &command("echo never")),
        ),
        ("d-output.yaml", host(&device, "frr", &command("flood"))),
        // Takes the room the done host leaves.
        ("e-hanging.yaml", host(&device, "frr", &command("hang"))),
        ("f-waiting.yaml", host(&device, "frr", &command("echo never"))),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Run"));
    assert_eq!(plan.hosts.len(), 6);
    let store = RunStore::new(lab.folder("data/jobs"));
    let ws = lab.id();
    let mut recorder = store.begin(&ws, &folder(""), &plan).unwrap();
    let run_id = recorder.id().to_string();

    let manager = support::manager();
    let options = JobOptions {
        parallel: 4,
        approvals: approving(&plan),
        ..JobOptions::default()
    };
    let job = job::start(&manager, plan, options).unwrap();
    let mut done = false;
    let mut privileged = false;
    let mut flooding = false;
    let mut cancelled_at = None;
    let ran = follow(job, Duration::from_secs(60), |job, event| {
        recorder.record(event).unwrap();
        match event {
            JobEvent::State { host, state } if host.as_str() == "a-done.yaml" => {
                done |= *state == HostState::Done
            }
            JobEvent::Output { host, text } if host.as_str() == "c-privilege.yaml" => {
                privileged |= text.contains("r1# hang")
            }
            JobEvent::Output { host, text } if host.as_str() == "d-output.yaml" => {
                flooding |= text.contains("flood flood")
            }
            _ => {}
        }
        if done && privileged && flooding && cancelled_at.is_none() {
            cancelled_at = Some(std::time::Instant::now());
            job.cancel();
            job.cancel();
            job.canceller().cancel();
        }
    })
    .await;
    let cancelled_at = cancelled_at.expect("every stage was reached");
    let ending = cancelled_at.elapsed();
    assert!(ending < Duration::from_secs(10), "cancel took {ending:?}");

    assert_eq!(*ran.state("a-done.yaml"), HostState::Done);
    for id in [
        "b-connecting.yaml",
        "c-privilege.yaml",
        "d-output.yaml",
        "e-hanging.yaml",
        "f-waiting.yaml",
    ] {
        assert_eq!(*ran.state(id), HostState::Cancelled, "{id}");
    }
    let states = ran.states();
    assert_eq!(
        states[&HostId::new("b-connecting.yaml")],
        [
            HostState::Waiting,
            HostState::Connecting,
            HostState::Cancelled
        ]
    );
    assert_eq!(
        states[&HostId::new("f-waiting.yaml")],
        [HostState::Waiting, HostState::Cancelled],
        "a host waiting for room never connects"
    );
    assert!(ran
        .result("d-output.yaml")
        .output
        .contains("r1# flood\nflood flood"));
    assert!(ran.result("c-privilege.yaml").output.contains("r1# hang"));
    closes(&device, WAIT).await;

    // The kept run: ended, each host as the report says, no reason given
    // (the user cancelled), and it can be planned again and started.
    let kept = store.run(&ws, &run_id).unwrap();
    assert!(kept.ended());
    assert_eq!(kept.cancel_reason, None);
    let kept_states: Vec<(&str, &HostState)> = kept
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), &host.state))
        .collect();
    assert_eq!(
        kept_states,
        [
            ("a-done.yaml", &HostState::Done),
            ("b-connecting.yaml", &HostState::Cancelled),
            ("c-privilege.yaml", &HostState::Cancelled),
            ("d-output.yaml", &HostState::Cancelled),
            ("e-hanging.yaml", &HostState::Cancelled),
            ("f-waiting.yaml", &HostState::Cancelled),
        ]
    );
    let output = store
        .output(
            &ws,
            &OutputRef {
                run: run_id.clone(),
                host: HostId::new("d-output.yaml"),
            },
        )
        .unwrap();
    assert_eq!(output, ran.result("d-output.yaml").output);
    let again = job::plan_again(
        &lab.workspace,
        &enodix_core::credentials::Profiles::new(&lab.store, &lab.workspace),
        &kept,
    )
    .unwrap();
    assert_eq!(again.hosts.len(), 6);
    let options = JobOptions {
        approvals: approving(&again),
        ..JobOptions::default()
    };
    let job = job::start(&manager, again, options).unwrap();
    job.cancel();
    let ran = follow(job, Duration::from_secs(30), |_, _| {}).await;
    assert!(ran
        .report
        .hosts
        .iter()
        .all(|host| host.state == HostState::Cancelled));
}

/// A cancel that comes as the last host finishes, after its final state but
/// before the report, changes nothing: every host is done and the kept run
/// says nothing was cancelled. A cancel after the end is ignored.
#[tokio::test]
async fn a_cancel_as_the_last_host_finishes_changes_nothing() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", SNIPPETS.into()),
        ("a.yaml", host(&device, "frr", &command("echo a"))),
        ("b.yaml", host(&device, "frr", &command("pause 200"))),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Run"));
    let store = RunStore::new(lab.folder("data/jobs"));
    let ws = lab.id();
    let mut recorder = store.begin(&ws, &folder(""), &plan).unwrap();
    let id = recorder.id().to_string();
    let manager = support::manager();
    let job = job::start(&manager, plan, JobOptions::default()).unwrap();
    let canceller = job.canceller();
    let mut finished = 0;
    let ran = follow(job, WAIT * 3, |job, event| {
        recorder.record(event).unwrap();
        if let JobEvent::State { state, .. } = event {
            if state.is_final() {
                finished += 1;
                if finished == 2 {
                    job.cancel();
                }
            }
        }
    })
    .await;
    canceller.cancel();
    assert!(ran
        .report
        .hosts
        .iter()
        .all(|host| host.state == HostState::Done));
    let kept = store.run(&ws, &id).unwrap();
    assert!(kept.ended());
    assert!(kept.hosts.iter().all(|host| host.state == HostState::Done));
    assert_eq!(kept.cancel_reason, None);
}

/// Two runs at once on the same hosts, kept in one store: each its own run
/// id and output files, neither seeing the other's output.
#[tokio::test]
async fn two_runs_at_once_on_the_same_hosts_keep_their_own_output() {
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "First: echo first {{name}}\nSecond: \"drip 3 100\\necho second {{name}}\"\n".into(),
        ),
        ("r1.yaml", host(&r1, "frr", "")),
        ("r2.yaml", host(&r2, "frr", "")),
    ]);
    let store = RunStore::new(lab.folder("data/jobs"));
    let ws = lab.id();
    let manager = support::manager();
    let mut runs = Vec::new();
    let mut tasks = Vec::new();
    for name in ["First", "Second"] {
        let plan = lab.plan(&folder(""), &snippet(name));
        let mut recorder = store.begin(&ws, &folder(""), &plan).unwrap();
        runs.push((name, recorder.id().to_string()));
        let mut job = job::start(&manager, plan, JobOptions::default()).unwrap();
        tasks.push(tokio::spawn(async move {
            while let Some(event) = job.next().await {
                recorder.record(&event).unwrap();
            }
        }));
    }
    for task in tasks {
        tokio::time::timeout(WAIT * 3, task)
            .await
            .expect("both runs end")
            .unwrap();
    }
    assert_ne!(runs[0].1, runs[1].1);
    let listed = store.list(&ws).unwrap();
    assert_eq!(listed.runs.len(), 2);
    assert!(listed.damaged.is_empty());
    for (name, run) in &runs {
        let kept = store.run(&ws, run).unwrap();
        assert!(kept.ended());
        for host in ["r1", "r2"] {
            let output = store
                .output(
                    &ws,
                    &OutputRef {
                        run: run.clone(),
                        host: HostId::new(format!("{host}.yaml")),
                    },
                )
                .unwrap();
            let word = name.to_lowercase();
            let other = if word == "first" { "second" } else { "first" };
            assert!(
                output.contains(&format!("\n{word} {host}\n")),
                "{run} {host}: {output}"
            );
            assert!(!output.contains(other), "{run} {host}: {output}");
        }
    }
}

/// Two hosts whose files differ only in their extension (`r1.yaml`,
/// `r1.yml`) keep an output file each in a kept run (#127: they shared
/// one, the second's output written over the first's).
#[tokio::test]
async fn hosts_with_the_same_file_stem_keep_an_output_file_each() {
    let a = TestSshServer::start_device("alpha").await;
    let b = TestSshServer::start_device("bravo").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("Site/r1.yaml", host(&a, "frr", "")),
        ("Site/r1.yml", host(&b, "frr", "")),
    ]);
    let plan = lab.plan(&folder("Site"), &snippet("Show"));
    assert_eq!(plan.hosts.len(), 2);
    let store = RunStore::new(lab.folder("data/jobs"));
    let ws = lab.id();
    let mut recorder = store.begin(&ws, &folder("Site"), &plan).unwrap();
    let id = recorder.id().to_string();
    let manager = support::manager();
    let mut job = job::start(&manager, plan, JobOptions::default()).unwrap();
    while let Some(event) = job.next().await {
        recorder.record(&event).unwrap();
    }
    let kept = store.run(&ws, &id).unwrap();
    assert_ne!(kept.hosts[0].file, kept.hosts[1].file, "{:?}", kept.hosts);
    for (host, name) in [("Site/r1.yaml", "alpha"), ("Site/r1.yml", "bravo")] {
        let output = store
            .output(
                &ws,
                &OutputRef {
                    run: id.clone(),
                    host: HostId::new(host),
                },
            )
            .unwrap();
        assert!(output.contains(&format!("\n{name}\n")), "{host}: {output}");
    }
}

/// A prompt that changes (into config mode and out, or to another name) is
/// followed: the definition's pattern decides, not the first prompt seen.
#[tokio::test]
async fn a_prompt_that_changes_is_followed() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Modes: \"prompt r1(config)\\necho in config\\nprompt core-2\\necho renamed\\nprompt\\necho back\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Modes"));
    let ran = run(&support::manager(), plan, quick(), WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        "r1# terminal length 0\nr1# prompt r1(config)\nr1(config)# echo in config\nin config\nr1(config)# prompt core-2\ncore-2# echo renamed\nrenamed\ncore-2# prompt\nr1# echo back\nback\nr1#\n"
    );
}

/// A console that answers a byte at a time, faster or slower than the
/// prompt must stay quiet to count (300 ms), and one that answers only
/// after seconds: each line is answered whole before the next is typed.
#[tokio::test]
async fn slow_consoles_are_waited_for() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Crawl: \"crawl 40 a slow answer\\necho after crawl\"\nCreep: \"crawl 450 tick\\necho after creep\"\nLate: \"stall 2500 late answer\\necho after pause\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    for (name, answer, after) in [
        ("Crawl", "a slow answer", "after crawl"),
        ("Creep", "tick", "after creep"),
        ("Late", "lateanswer", "after pause"),
    ] {
        let plan = lab.plan(&folder(""), &snippet(name));
        let ran = run(&support::manager(), plan, options.clone(), WAIT * 3).await;
        let r1 = ran.result("r1.yaml");
        assert_eq!(r1.state, HostState::Done, "{name}: {}", r1.output);
        let answered = r1.output.find(&format!("\n{answer}")).unwrap_or(0);
        let next = r1
            .output
            .find(&format!("echo {after}"))
            .unwrap_or_else(|| panic!("{name}: {}", r1.output));
        assert!(answered < next, "{name}: {}", r1.output);
        assert!(
            r1.output.contains(&format!("\n{after}\n")),
            "{name}: {}",
            r1.output
        );
    }
    // Answering after the command timeout fails, saying how long it waited.
    let plan = lab.plan(&folder(""), &snippet("Late"));
    let ran = run(&support::manager(), plan, quick(), WAIT * 3).await;
    assert_eq!(
        ran.failure("r1.yaml"),
        "no prompt after \"stall 2500 late answer\": the device showed nothing more for 1 s"
    );
}

/// A device that pauses half way through a line that ends like a prompt
/// (`total#`), longer than the prompt must stay quiet to count, then goes
/// on. Found by #119: the job took the pause for the prompt, typed the next
/// line into the answer and closed the session after it. Since #136 only
/// the prompt the line was typed at (`r1#`) ends it quickly.
#[tokio::test]
async fn a_pause_after_text_like_the_prompt_does_not_end_the_command() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Stall: \"stall 1500 total# 42 routes\\necho after\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Stall"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert!(
        r1.output.contains("total#42 routes\nr1# echo after\n"),
        "{}",
        r1.output
    );
}

/// A table line that ends like a prompt (a description ending in `#`) and
/// a pause there, in a snippet: the answer is read whole before the next
/// line is typed (#136).
#[tokio::test]
async fn a_table_line_ending_like_the_prompt_and_a_pause_do_not_end_the_command() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Table: \"halt 1500 Gi1 up up uplink to core-2#\\necho after\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Table"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        format!(
            "r1# terminal length 0\nr1# halt 1500 Gi1 up up uplink to core-2#\nGi1 up up uplink to core-2#\n{HALT_REST}\nr1# echo after\nafter\nr1#\n"
        )
    );
}

/// How much later than the job the test may see an output on a busy machine:
/// a wait measured here can look that much shorter than it was. Far below the
/// difference between any two of the settles.
const SEEN_LATE: Duration = Duration::from_millis(100);

/// When the first output event holding `first` came, and the time from it
/// to the first holding `then` (after it).
fn gap(ran: &support::jobs::Ran, first: &str, then: &str) -> Duration {
    let at = |text: &str, from: usize| {
        ran.events
            .iter()
            .zip(&ran.times)
            .enumerate()
            .skip(from)
            .find_map(|(index, (event, time))| match event {
                JobEvent::Output { text: shown, .. } if shown.contains(text) => {
                    Some((index, *time))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no output holds {text:?}"))
    };
    let (index, before) = at(first, 0);
    let (_, after) = at(then, index + 1);
    after - before
}

/// A prompt changed on purpose (configuration mode entered and left, the
/// name changed by the snippet) counts once it has been quiet for longer
/// than a prompt that stayed the same (#136); one changed by a command a
/// job does not know to change it counts later still, but still ends it.
#[tokio::test]
async fn a_changed_prompt_counts_only_after_a_longer_settle() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Modes: \"prompt r1(config)\\necho in config\\nprompt core-2\\necho renamed\\nprompt\\necho back\\nrename edge-9\\necho unknown\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Modes"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(10),
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 4).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        "r1# terminal length 0\nr1# prompt r1(config)\nr1(config)# echo in config\nin config\nr1(config)# prompt core-2\ncore-2# echo renamed\nrenamed\ncore-2# prompt\nr1# echo back\nback\nr1# rename edge-9\nedge-9# echo unknown\nunknown\nedge-9#\n"
    );
    for (typed, next, settle) in [
        (
            "prompt r1(config)",
            "echo in config",
            job::PROMPT_CHANGE_SETTLE,
        ),
        ("prompt core-2", "echo renamed", job::PROMPT_CHANGE_SETTLE),
        ("core-2# prompt\n", "echo back", job::PROMPT_CHANGE_SETTLE),
        ("rename edge-9", "echo unknown", job::PROMPT_DOUBT_SETTLE),
    ] {
        let waited = gap(&ran, typed, next);
        assert!(
            waited + SEEN_LATE >= settle,
            "{typed:?}: {next:?} after {waited:?}"
        );
    }
}

/// The privilege command changes the prompt (`r1>` to `r1#`): the new one
/// counts after the longer settle too (#136).
#[tokio::test]
async fn the_privileged_prompt_counts_after_the_longer_settle() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        (
            "r1.yaml",
            host(&device, "eos", "credential_profile: enable\n"),
        ),
    ]);
    lab.put(profile("enable", USERNAME).with_enable_secret(ENABLE_SECRET));
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        "r1> enable\nPassword:\nr1# terminal length 0\nr1# show hostname\nr1\nr1#\n"
    );
    let waited = gap(&ran, "Password:", "terminal length 0");
    assert!(
        waited + SEEN_LATE >= job::PROMPT_CHANGE_SETTLE,
        "{waited:?}"
    );
}

/// A two-line prompt (SR Linux's: `--{ running }--[  ]--`, then
/// `A:srl1#`) is the same prompt again after each line, and a pause after a
/// line ending like a prompt of that platform does not end the command
/// (#136).
#[tokio::test]
async fn a_two_line_prompt_is_followed_and_a_pause_in_an_answer_is_not_taken_for_it() {
    let device = TestSshServer::start_device("A:srl1").await;
    device.set_prompt_banner("--{ running }--[  ]--");
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Show: \"show hostname\\nhalt 1500 B:leaf2#\\necho after\"\n".into(),
        ),
        ("srl1.yaml", host(&device, "srlinux", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    let srl1 = ran.result("srl1.yaml");
    assert_eq!(srl1.state, HostState::Done, "{}", srl1.output);
    let prompt = "\n--{ running }--[  ]--\nA:srl1#";
    assert_eq!(
        srl1.output,
        format!(
            "{prompt} show hostname\nA:srl1\n{prompt} halt 1500 B:leaf2#\nB:leaf2#\n{HALT_REST}\n{prompt} echo after\nafter\n{prompt}\n"
        )
    );
}

/// A login banner whose last line ends like a prompt, with a pause before
/// the device's real prompt, is not taken for the prompt: the first line
/// is typed at the real one (#136).
#[tokio::test]
async fn a_login_banner_ending_like_a_prompt_is_not_taken_for_it() {
    let device = TestSshServer::start_device("r1").await;
    device.set_shell_start(vec![
        (
            Duration::ZERO,
            b"Authorized users only. Report misuse to noc@core-1#".to_vec(),
        ),
        (
            Duration::from_millis(600),
            [b"\r\n".as_slice(), &device.prompt()].concat(),
        ),
    ]);
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        "Authorized users only. Report misuse to noc@core-1#\nr1# terminal length 0\nr1# show hostname\nr1\nr1#\n"
    );
}

/// A banner line that is all prompt-like (`core-1#`), with a pause before
/// the real prompt, is taken for the first prompt (it matches the pattern
/// whole, as a prompt does): the first line is typed early. That costs
/// time, never output: the device answers it at its real prompt, which the
/// job then waits for as a changed one, and every line is answered whole.
#[tokio::test]
async fn a_banner_taken_for_the_first_prompt_costs_time_not_output() {
    let device = TestSshServer::start_device("r1").await;
    device.set_shell_start(vec![
        (Duration::ZERO, b"Welcome\r\ncore-1#".to_vec()),
        (
            Duration::from_millis(600),
            [b"\r\n".as_slice(), &device.prompt()].concat(),
        ),
    ]);
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Show: \"show hostname\\necho after\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    for answered in [
        "terminal length 0\n",
        "r1# show hostname\nr1\nr1# echo after\nafter\nr1#\n",
    ] {
        assert!(r1.output.contains(answered), "{}", r1.output);
    }
}

/// A device that shows its prompt, then a log message, then its prompt
/// again (after a line, and after logging in): the prompt shown again is
/// the same line, and the next line is typed after it (#136).
#[tokio::test]
async fn a_log_message_between_two_prompts_is_kept_and_waited_for() {
    let device = TestSshServer::start_device("r1").await;
    let log = "%LINK-3-UPDOWN: Interface Gi1, changed state to up";
    device.set_shell_start(vec![
        (Duration::ZERO, device.prompt()),
        (
            Duration::from_millis(100),
            [format!("\r\n{log}\r\n").as_bytes(), &device.prompt()].concat(),
        ),
    ]);
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            format!("Log: \"log 100 {log}\\necho after\"\n"),
        ),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Log"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(
        r1.output,
        format!("r1#\n{log}\nr1# terminal length 0\nr1# log 100 {log}\nr1#\n{log}\nr1# echo after\nafter\nr1#\n")
    );
}

/// The connect timeout a host has is the one its job uses (#127): a device
/// that never speaks fails after it, not after the default 15 s.
#[tokio::test]
async fn a_job_uses_the_hosts_connect_timeout() {
    let silent = SilentServer::start().await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        (
            "silent.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\nconnect_timeout: 2\n",
                silent.port()
            ),
        ),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let reason = ran.failure("silent.yaml");
    assert!(reason.contains("2 s"), "{reason}");
    let at = ran.ended_at("silent.yaml");
    assert!(
        at >= Duration::from_secs(2) && at < Duration::from_secs(10),
        "{at:?}"
    );
}

/// A host set to allow legacy crypto reaches an old device in a job (#127);
/// without it, the job fails it with the negotiation's advice.
#[tokio::test]
async fn a_job_uses_the_hosts_legacy_crypto_setting() {
    let old =
        TestSshServer::start_device_with_algorithms("old1", support::algorithms::old_device())
            .await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("legacy.yaml", host(&old, "frr", "legacy_crypto: true\n")),
        ("modern.yaml", host(&old, "frr", "")),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, JobOptions::default(), WAIT * 3).await;
    let legacy = ran.result("legacy.yaml");
    assert_eq!(legacy.state, HostState::Done, "{}", legacy.output);
    assert!(legacy.output.contains("\nold1\n"), "{}", legacy.output);
    let reason = ran.failure("modern.yaml");
    assert!(reason.to_lowercase().contains("legacy"), "{reason}");
}

/// A job on a host that has a terminal open leaves that terminal alone
/// (#127): the job connects on its own, the terminal sees none of its
/// output and still answers afterwards.
#[tokio::test]
async fn a_job_leaves_an_open_terminal_to_the_same_host_untouched() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Mark: echo from the job\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let manager = support::manager();
    let size = TerminalSize { cols: 80, rows: 24 };
    let (terminal, mut events) = manager.open(SessionTarget::Ssh(device.target()), size);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, &device.prompt()).await;

    let plan = lab.plan(&folder(""), &snippet("Mark"));
    let ran = run(&manager, plan, JobOptions::default(), WAIT * 3).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done);
    assert_eq!(
        device.connections(),
        2,
        "the job had a connection of its own"
    );

    // Nothing of the job reached the terminal; it still answers.
    manager
        .write(terminal, b"echo still here\r".to_vec())
        .unwrap();
    let seen = output_ending_with(&mut events, &device.prompt()).await;
    let seen = String::from_utf8_lossy(&seen);
    assert!(seen.contains("still here"), "{seen}");
    assert!(!seen.contains("from the job"), "{seen}");
    assert!(!seen.contains("terminal length"), "{seen}");
}

/// A device that echoes what is typed at the enable question would show
/// the secret: the job hides it in the output, the events and the kept
/// run. The plan, its pre-flight as the interface gets it, and every
/// reason never show it nor the password.
#[tokio::test]
async fn the_enable_secret_and_the_password_are_never_shown() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    device.echo_enable_secret();
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        (
            "r1.yaml",
            host(&device, "eos", "credential_profile: enable\n"),
        ),
    ]);
    lab.put(profile("enable", USERNAME).with_enable_secret(ENABLE_SECRET));
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let shown = serde_json::to_string(&plan).unwrap() + &format!("{plan:?}");
    for secret in [ENABLE_SECRET, PASSWORD] {
        assert!(!shown.contains(secret), "the plan shows {secret:?}");
    }
    let store = RunStore::new(lab.folder("data/jobs"));
    let ws = lab.id();
    let mut recorder = store.begin(&ws, &folder(""), &plan).unwrap();
    let id = recorder.id().to_string();
    let job = job::start(&support::manager(), plan, JobOptions::default()).unwrap();
    let ran = follow(job, WAIT * 3, |_, event| recorder.record(event).unwrap()).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert!(
        r1.output
            .starts_with(&format!("r1> enable\nPassword: {HIDDEN_SECRET}\nr1# ")),
        "{}",
        r1.output
    );
    let said = serde_json::to_string(&ran.events).unwrap();
    let kept = fs::read_to_string(
        store
            .root()
            .join(&ws)
            .join(&id)
            .join(&store.run(&ws, &id).unwrap().hosts[0].file),
    )
    .unwrap();
    for text in [&r1.output, &said, &kept] {
        assert!(!text.contains(ENABLE_SECRET), "{text}");
        assert!(!text.contains(PASSWORD), "{text}");
    }
}

/// Only the answer to the enable question is hidden. Text the device shows
/// afterwards that happens to equal the secret (a word of a configuration,
/// with a secret such as `cisco`) is the user's output and is kept as it
/// is: a config backup must never have part of its text replaced.
#[tokio::test]
async fn text_equal_to_the_enable_secret_shown_later_is_kept_as_it_is() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    device.echo_enable_secret();
    let lab = Lab::new(&[
        (
            "_snippets.yaml",
            format!("Say: echo description {ENABLE_SECRET} uplink\n"),
        ),
        (
            "r1.yaml",
            host(&device, "eos", "credential_profile: enable\n"),
        ),
    ]);
    lab.put(profile("enable", USERNAME).with_enable_secret(ENABLE_SECRET));
    let plan = lab.plan(&folder(""), &snippet("Say"));
    let job = job::start(&support::manager(), plan, JobOptions::default()).unwrap();
    let ran = follow(job, WAIT * 3, |_, _| {}).await;
    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    // The echo of the answer is hidden...
    assert!(
        r1.output
            .starts_with(&format!("r1> enable\nPassword: {HIDDEN_SECRET}\nr1# ")),
        "{}",
        r1.output
    );
    // ...and the same words in what the device showed later are not.
    assert!(
        r1.output
            .contains(&format!("\ndescription {ENABLE_SECRET} uplink\n")),
        "{}",
        r1.output
    );
}

/// Planning connects to nothing and returns at once, so there is nothing
/// to cancel while it runs; a plan for a target that is gone is refused
/// rather than run (the hosts of a removed folder).
#[test]
fn a_plan_for_a_target_that_is_gone_is_refused() {
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("Site/r1.yaml", host_at(22, "frr", "")),
    ]);
    let gone = job::plan(
        &lab.workspace,
        &enodix_core::credentials::Profiles::new(&lab.store, &lab.workspace),
        &folder("Elsewhere"),
        &snippet("Show"),
    );
    assert!(gone.is_err(), "{gone:?}");
    let ids = JobTarget::Hosts {
        ids: vec![HostId::new("Site/gone.yaml")],
    };
    let plan = lab.plan(&ids, &snippet("Show"));
    assert!(plan.hosts.is_empty());
    assert_eq!(plan.skipped[0].reason, SkipReason::Gone);
    assert!(matches!(
        job::check(&plan, &JobOptions::default()),
        Err(job::StartError::NothingToRun)
    ));
}

// ---- Timeouts you can set, and a pager that gets answered (#157) ----

use enodix_core::job::{JobPlan, JobSettings, TimeoutSource};

/// `quick`, with room for a long wait.
fn patient() -> JobOptions {
    JobOptions {
        command_limit: Duration::from_secs(20),
        ..quick()
    }
}

fn set(plan: JobPlan, settings: JobSettings) -> JobPlan {
    plan.with_settings(&settings).unwrap()
}

fn one(id: &str) -> JobTarget {
    JobTarget::Hosts {
        ids: vec![HostId::new(id)],
    }
}

/// A device that stays quiet longer than the app's quiet time but less than
/// the job's passes; the same job without the setting fails. Precedence is
/// the job's, then the platform's, then the app's, and pre-flight says which
/// applies. (`quick`'s 1 s stands for the app's 60.)
#[tokio::test]
async fn a_job_can_set_how_long_a_host_may_stay_quiet() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_platforms.yaml",
            "patient:\n  prompt: '[\\w.\\-]+#'\n  quiet_timeout: 4\n".into(),
        ),
        (
            "_snippets.yaml",
            "Late: \"stall 2500 late answer\\necho after\"\n".into(),
        ),
        ("default.yaml", host(&device, "frr", "")),
        ("platform.yaml", host(&device, "patient", "")),
    ]);
    let step = snippet("Late");
    let too_quiet = "the device showed nothing more for 1 s";

    let plan = lab.plan(&one("default.yaml"), &step);
    let quiet = plan.hosts[0].timeouts.unwrap().quiet;
    assert_eq!((quiet.seconds, quiet.source), (60, TimeoutSource::Default));
    let ran = run(&support::manager(), plan.clone(), patient(), WAIT * 3).await;
    assert!(ran.failure("default.yaml").contains(too_quiet));

    let own = set(
        plan,
        JobSettings {
            quiet_timeout: Some(4),
            ..Default::default()
        },
    );
    let quiet = own.hosts[0].timeouts.unwrap().quiet;
    assert_eq!((quiet.seconds, quiet.source), (4, TimeoutSource::Job));
    let ran = run(&support::manager(), own, patient(), WAIT * 3).await;
    assert_eq!(
        ran.state("default.yaml"),
        &HostState::Done,
        "{}",
        ran.result("default.yaml").output
    );

    // The platform's own default, with the job setting nothing.
    let plan = lab.plan(&one("platform.yaml"), &step);
    let timeouts = plan.hosts[0].timeouts.unwrap();
    assert_eq!(
        (timeouts.quiet.seconds, timeouts.quiet.source),
        (4, TimeoutSource::Platform)
    );
    assert_eq!(timeouts.longest.source, TimeoutSource::Default);
    let approved = JobOptions {
        approvals: approving(&plan),
        ..patient()
    };
    let ran = run(
        &support::manager(),
        plan.clone(),
        approved.clone(),
        WAIT * 3,
    )
    .await;
    assert_eq!(
        ran.state("platform.yaml"),
        &HostState::Done,
        "{}",
        ran.result("platform.yaml").output
    );

    // The job's setting wins over the platform's.
    let strict = set(
        plan,
        JobSettings {
            quiet_timeout: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(
        strict.hosts[0].timeouts.unwrap().quiet.source,
        TimeoutSource::Job
    );
    let ran = run(&support::manager(), strict, approved, WAIT * 3).await;
    assert!(ran.failure("platform.yaml").contains(too_quiet));
}

/// A command that goes on past the job's longest command time fails its
/// host with that time, though the app's allows more.
#[tokio::test]
async fn a_command_over_the_jobs_longest_time_fails() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Flood: flood\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let options = JobOptions {
        command_timeout: Duration::from_secs(5),
        command_limit: Duration::from_secs(60),
        ..JobOptions::default()
    };
    let plan = set(
        lab.plan(&folder(""), &snippet("Flood")),
        JobSettings {
            command_timeout: Some(1),
            ..Default::default()
        },
    );
    let longest = plan.hosts[0].timeouts.unwrap().longest;
    assert_eq!((longest.seconds, longest.source), (1, TimeoutSource::Job));
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    assert_eq!(
        ran.failure("r1.yaml"),
        "no prompt after \"flood\": it was still showing output after 1 s, the most one command may take"
    );
}

/// The most hosts of a run that were between connecting and their end at
/// once.
fn most_at_once(events: &[JobEvent]) -> usize {
    let mut active = std::collections::BTreeSet::new();
    let mut most = 0;
    for event in events {
        if let JobEvent::State { host, state } = event {
            if matches!(state, HostState::Connecting | HostState::Running) {
                active.insert(host.clone());
            } else {
                active.remove(host);
            }
            most = most.max(active.len());
        }
    }
    most
}

/// The job's hosts at once is the plan's default, and the run keeps to it;
/// settings out of range are refused.
#[tokio::test]
async fn a_jobs_hosts_at_once_is_honoured() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Wait: pause 400\n".into()),
        ("a.yaml", host(&device, "frr", "")),
        ("b.yaml", host(&device, "frr", "")),
        ("c.yaml", host(&device, "frr", "")),
        ("d.yaml", host(&device, "frr", "")),
    ]);

    let plan = lab.plan(&folder(""), &snippet("Wait"));
    assert_eq!(plan.default_parallel, 10);
    let two = set(
        plan.clone(),
        JobSettings {
            parallel: Some(2),
            ..Default::default()
        },
    );
    assert_eq!(two.default_parallel, 2);
    let options = JobOptions {
        parallel: two.default_parallel,
        command_timeout: Duration::from_secs(5),
        ..JobOptions::default()
    };
    let ran = run(&support::manager(), two, options, WAIT * 3).await;
    assert!(ran.report.hosts.iter().all(|h| h.state == HostState::Done));
    assert_eq!(most_at_once(&ran.events), 2);

    for bad in [
        JobSettings {
            parallel: Some(0),
            ..Default::default()
        },
        JobSettings {
            parallel: Some(job::MAX_PARALLEL + 1),
            ..Default::default()
        },
        JobSettings {
            quiet_timeout: Some(0),
            ..Default::default()
        },
        JobSettings {
            command_timeout: Some(86_401),
            ..Default::default()
        },
    ] {
        assert!(plan.clone().with_settings(&bad).is_err(), "{bad:?}");
    }
}

/// A platform of the workspace that sets a time out of range is refused as
/// a definition; a saved job's settings load from the file, and a job saved
/// before settings existed still loads.
#[test]
fn settings_are_checked_and_old_saved_jobs_load() {
    let mut lab = Lab::new(&[
        (
            "_snippets.yaml",
            "Show: show version
"
            .into(),
        ),
        (
            "_jobs.yaml",
            "Old:
  snippet: Show
  folder: ''
New:
  snippet: Show
  folder: ''
  quiet_timeout: 90
  command_timeout: 600
  parallel: 4
"
            .into(),
        ),
    ]);
    let root = lab.root().to_path_buf();
    fs::write(
        root.join("_platforms.yaml"),
        "slow:
  prompt: '#'
  quiet_timeout: 0
odd:
  prompt: '#'
  command_timeout: soon
",
    )
    .unwrap();
    let mut jobs = fs::read_to_string(root.join("_jobs.yaml")).unwrap();
    jobs.push_str(
        "Bad:
  snippet: Show
  folder: ''
  parallel: 0
",
    );
    fs::write(root.join("_jobs.yaml"), jobs).unwrap();
    lab.reload();
    let problems: Vec<String> = lab
        .workspace
        .problems()
        .iter()
        .map(|p| p.to_string())
        .collect();
    let problems = problems.join("\n");
    assert!(problems.contains("`quiet_timeout`"), "{problems}");
    assert!(problems.contains("`command_timeout`"), "{problems}");
    assert!(problems.contains("saved job `Bad`"), "{problems}");
    assert!(lab.workspace.saved_job("Old").unwrap().settings.is_empty());
    let new = lab.workspace.saved_job("New").unwrap();
    assert_eq!(
        (
            new.settings.quiet_timeout,
            new.settings.command_timeout,
            new.settings.parallel
        ),
        (Some(90), Some(600), Some(4))
    );
    // Planned from the saved job, the plan carries them.
    let planned = job::plan_saved(
        &lab.workspace,
        &enodix_core::credentials::Profiles::new(&lab.store, &lab.workspace),
        "New",
    )
    .unwrap()
    .1;
    assert_eq!(planned.default_parallel, 4);
    assert_eq!(planned.settings, new.settings);
    // A job kept before settings existed, as the interface sends it.
    let old: enodix_core::workspace::SavedJob = serde_json::from_str(
        r#"{"name":"x","step":{"kind":"snippet","name":"Show","answers":{}},"target":{"kind":"folder","path":""}}"#,
    )
    .unwrap();
    assert!(old.settings.is_empty());
}

/// The pager forms the built-in platforms answer, and lines they do not.
#[test]
fn the_built_in_pager_pattern_matches_pager_lines_only() {
    use enodix_core::platform::BUILT_IN_PLATFORMS;
    for platform in BUILT_IN_PLATFORMS {
        let pattern = regex::Regex::new(&format!(
            r"\A[ \t]*(?:{})[ \t]*\z",
            platform
                .pager_pattern
                .unwrap_or_else(|| panic!("{} has none", platform.name))
        ))
        .unwrap();
        for line in [
            "--More--",
            " --More-- ",
            "---(more)---",
            "---(more 34%)---",
            "--More--(34%)",
            " --More--(5%) ",
            "-- More --",
            "<--- More --->",
        ] {
            assert!(pattern.is_match(line), "{}: {line:?}", platform.name);
        }
        for line in [
            "r1# show more",
            "r1# --More--",
            "more",
            "-- Moreover --",
            "1 --More-- 2",
            "--More--(x%)",
        ] {
            assert!(!pattern.is_match(line), "{}: {line:?}", platform.name);
        }
    }
}

/// A device that pages gets the key it waits for: the host is done, the
/// kept output is the whole answer and holds no pager line. A platform
/// that clears the pattern is not answered, and the pager text as input
/// (the output of `echo --More--`) is never taken for a pager.
#[tokio::test]
async fn a_pager_is_answered_and_taken_out_of_the_output() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        // Paging stays on: no disable-paging command.
        (
            "_platforms.yaml",
            "frr:\n  disable_paging: ''\nquiet:\n  prompt: '[\\w.\\-]+#'\n  pager_pattern: ''\n"
                .into(),
        ),
        (
            "_snippets.yaml",
            "Long: lines 60\nEcho: \"echo --More--\\nlines 30\"\n".into(),
        ),
        ("r1.yaml", host(&device, "frr", "")),
        ("quiet.yaml", host(&device, "quiet", "")),
    ]);

    let plan = lab.plan(&one("r1.yaml"), &snippet("Long"));
    let options = JobOptions {
        approvals: approving(&plan),
        ..quick()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    let host = ran.result("r1.yaml");
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    let all: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    assert_eq!(host.output, format!("r1# lines 60\n{all}r1#\n"));
    assert!(!host.output.to_lowercase().contains("more"));

    let plan = lab.plan(&one("r1.yaml"), &snippet("Echo"));
    let options = JobOptions {
        approvals: approving(&plan),
        ..quick()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    let host = ran.result("r1.yaml");
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    assert!(host.output.contains("\n--More--\n"), "{}", host.output);
    assert!(host.output.contains("line 30\n"), "{}", host.output);

    // With no pager pattern, the device waits and the host fails.
    let plan = lab.plan(&one("quiet.yaml"), &snippet("Long"));
    let options = JobOptions {
        approvals: approving(&plan),
        ..quick()
    };
    let ran = run(&support::manager(), plan, options, WAIT * 3).await;
    assert!(ran
        .failure("quiet.yaml")
        .contains("the device showed nothing more for 1 s"));
}

/// Runs the snippet `name` on `r1.yaml` of `lab` with paging on, approving
/// what the plan needs.
async fn run_paged(lab: &Lab, name: &str) -> support::jobs::Ran {
    let plan = lab.plan(&one("r1.yaml"), &snippet(name));
    let options = JobOptions {
        approvals: approving(&plan),
        ..quick()
    };
    run(&support::manager(), plan, options, WAIT * 3).await
}

/// The platforms file of the tests below: paging stays on.
const PAGING_ON: &str = "frr:\n  disable_paging: ''\n";

/// An unfinished line that is the text just sent (a device that redraws
/// the line and stays quiet) is never taken for a pager, even when the
/// pattern matches the whole line, prompt and text.
#[tokio::test]
async fn a_pager_pattern_is_not_answered_in_the_echo_of_the_line_sent() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_platforms.yaml",
            "frr:\n  disable_paging: ''\n  pager_pattern: '.*--More--'\n".into(),
        ),
        // Quiet for longer than the settle time after the redraw.
        ("_snippets.yaml", "Echo: \"retype 700 --More--\"\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let ran = run_paged(&lab, "Echo").await;
    let host = ran.result("r1.yaml");
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    // Nothing was answered or cleared: the redrawn line is kept.
    assert_eq!(
        host.output,
        "r1# retype 700 --More--\nr1# retype 700 --More--\nr1#\n"
    );
}

/// IOS wipes its `--More--` with backspaces, blanks and backspaces: the
/// pager is answered and nothing of it is kept.
#[tokio::test]
async fn a_pager_wiped_as_ios_does_is_answered_and_not_kept() {
    let device = TestSshServer::start_device("r1").await;
    device.quirks().erase_like_ios();
    let lab = Lab::new(&[
        ("_platforms.yaml", PAGING_ON.into()),
        ("_snippets.yaml", "Long: lines 60\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let ran = run_paged(&lab, "Long").await;
    let host = ran.result("r1.yaml");
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    let all: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    assert_eq!(host.output, format!("r1# lines 60\n{all}r1#\n"));
}

/// A pager line that arrives in two reads is answered once it is whole.
#[tokio::test]
async fn a_pager_split_across_two_reads_is_answered() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_platforms.yaml", PAGING_ON.into()),
        ("_snippets.yaml", "Split: splitmore 60 100\n".into()),
        ("r1.yaml", host(&device, "frr", "")),
    ]);
    let ran = run_paged(&lab, "Split").await;
    let host = ran.result("r1.yaml");
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    let all: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    assert_eq!(host.output, format!("r1# splitmore 60 100\n{all}r1#\n"));
}
