//! Snippet jobs and config backups on serial consoles (#134, part 2): the
//! job's session logs in by answering the console's own login questions
//! from the host's credential profile (#131), after waking it with Enter,
//! and then drives it as over SSH. One job's host at a time runs on a port;
//! a port a terminal has open fails the host; at the end of a host the job
//! logs out with its platform's logout command, since closing the port does
//! not. Every port here is virtual (`support::serial`): no test opens a
//! real one.

mod support;

use std::sync::Arc;
use std::time::Duration;

use enodix_core::configs::{ConfigStore, SaveOutcome};
use enodix_core::credentials::{CredentialProfile, ProfileAuth};
use enodix_core::job::{
    self, console_left_logged_in, HostState, JobOptions, JobStep, LineKind, SkipReason,
};
use enodix_core::session::{
    OutputOptions, SerialParameters, SerialTarget, SessionManager, SessionState, SessionTarget,
};
use enodix_core::workspace::{HostId, Protocol};
use support::console::{TestConsole, CLOCK, CONSOLE_CONFIG, ENABLE_SECRET, LOGGED_OUT};
use support::jobs::{approved, folder, follow, profile, run, snippet, Lab};
use support::serial::VirtualSerialPorts;
use support::{known_hosts, next_state, PASSWORD, USERNAME};

/// Long enough for any of these jobs.
const WITHIN: Duration = Duration::from_secs(60);

/// A host on the serial port `port`, on the built-in `ios` platform, that
/// answers its login from the profile `lab`.
fn console_host(port: &str, extra: &str) -> String {
    format!(
        "address: 192.0.2.10\nplatform: ios\nprotocol: serial\nserial:\n  port: {port}\nanswer_login: true\ncredential_profile: lab\n{extra}"
    )
}

/// The profile `lab` with the console's enable secret.
fn enabling() -> CredentialProfile {
    CredentialProfile {
        enable_secret: Some(ENABLE_SECRET.into()),
        ..profile("lab", USERNAME)
    }
}

fn serial_manager(ports: &VirtualSerialPorts) -> SessionManager {
    SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    )
}

/// A workspace of `files` with a `Show clock` snippet and the enabling
/// profile.
fn lab(files: &[(&str, String)]) -> Lab {
    let mut all: Vec<(&str, String)> = files.to_vec();
    all.push(("_snippets.yaml", "Show clock: show clock\n".into()));
    let lab = Lab::new(&all);
    lab.put(enabling());
    lab
}

#[tokio::test]
async fn a_snippet_job_runs_on_a_serial_console_and_logs_out() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[("Site/sw1.yaml", console_host("COM3", ""))]);

    let plan = lab.plan(&folder("Site"), &snippet("Show clock"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let planned = &plan.hosts[0];
    assert_eq!(
        planned.protocol,
        Some(Protocol::Serial),
        "pre-flight marks it"
    );
    assert_eq!(planned.serial_port.as_deref(), Some("COM3"));
    assert!(planned.host_keys.is_none(), "a console has no host key");
    let kinds: Vec<LineKind> = planned.lines.iter().map(|line| line.kind).collect();
    assert_eq!(
        kinds,
        [
            LineKind::Privilege,
            LineKind::EnableSecret,
            LineKind::Paging,
            LineKind::Line
        ]
    );

    let manager = serial_manager(&ports);
    let options = approved(&plan);
    let ran = run(&manager, plan, options, WITHIN).await;
    let result = ran.result("Site/sw1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(
        result
            .output
            .contains(&format!("Switch#show clock\n{CLOCK}\n")),
        "{}",
        result.output
    );
    assert_eq!(
        console.logins(),
        [(USERNAME.to_string(), PASSWORD.to_string())],
        "logged in once, with the profile's answers"
    );
    assert_eq!(console.enables(), [ENABLE_SECRET], "enable answered once");
    assert!(!result.output.contains(PASSWORD), "{}", result.output);
    assert!(!result.output.contains(ENABLE_SECRET), "{}", result.output);
    // Logged out at the end, and the output shows it.
    assert_eq!(console.logouts(), 1);
    assert!(!console.logged_in());
    assert!(result.output.contains("Switch#exit\n"), "{}", result.output);
    assert!(
        result.output.contains(LOGGED_OUT.lines().next().unwrap()),
        "{}",
        result.output
    );
    assert!(manager.serial_port_session("COM3").is_none(), "port let go");
}

#[tokio::test]
async fn a_config_backup_runs_on_a_serial_console() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[("Site/sw1.yaml", console_host("COM3", ""))]);
    let configs = ConfigStore::new(lab.folder("configs"));

    let plan = lab.plan(&folder("Site"), &JobStep::ConfigBackup);
    assert_eq!(plan.hosts[0].protocol, Some(Protocol::Serial));
    let options = JobOptions {
        configs: Some(configs.clone()),
        ..approved(&plan)
    };
    let ran = run(&serial_manager(&ports), plan, options, WITHIN).await;
    let result = ran.result("Site/sw1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    let Some(SaveOutcome::Saved { version }) = &result.backup else {
        panic!("nothing kept: {:?}", result.backup);
    };
    let kept = configs
        .read(&lab.id(), &HostId::new("Site/sw1.yaml"), version)
        .unwrap();
    assert_eq!(kept, CONSOLE_CONFIG.replace("\r\n", "\n"));
    assert_eq!(console.logouts(), 1, "logged out after the backup");
}

/// Two hosts on one console port in one job (two names for the same
/// device, or a port moved between devices): with ten hosts allowed at once
/// they still run one after the other, each on an open of its own, and
/// neither finds the port taken.
#[tokio::test]
async fn hosts_on_the_same_port_take_turns() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[
        ("Site/sw1.yaml", console_host("COM3", "")),
        ("Site/sw1-again.yaml", console_host("COM3", "")),
    ]);
    let plan = lab.plan(&folder("Site"), &snippet("Show clock"));
    assert_eq!(plan.hosts.len(), 2, "{:?}", plan.skipped);
    let options = approved(&plan);
    assert!(options.parallel > 1);

    let ran = run(&serial_manager(&ports), plan, options, WITHIN).await;
    for id in ["Site/sw1.yaml", "Site/sw1-again.yaml"] {
        let result = ran.result(id);
        assert_eq!(result.state, HostState::Done, "{id}: {}", result.output);
    }
    // Each open of the port carried one host's lines, whole.
    let lines = console.lines();
    let opens: Vec<usize> = lines.iter().map(|(open, _)| *open).collect();
    let mut sorted = opens.clone();
    sorted.sort_unstable();
    assert_eq!(opens, sorted, "never interleaved: {lines:?}");
    assert_eq!(opens.first(), Some(&1));
    assert_eq!(opens.last(), Some(&2));
    assert_eq!(
        console.logins().len(),
        2,
        "each logged in after the other's logout"
    );
    assert_eq!(console.logouts(), 2);
}

/// Two jobs started at once on the same console: the second waits for the
/// first to let go of the port, and both end done.
#[tokio::test]
async fn jobs_at_once_take_turns_on_a_port() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[("sw1.yaml", console_host("COM3", ""))]);
    let configs = ConfigStore::new(lab.folder("configs"));
    let manager = serial_manager(&ports);

    let snippet_plan = lab.plan(&folder(""), &snippet("Show clock"));
    let backup_plan = lab.plan(&folder(""), &JobStep::ConfigBackup);
    let first = job::start(&manager, snippet_plan.clone(), approved(&snippet_plan)).unwrap();
    let second = job::start(
        &manager,
        backup_plan.clone(),
        JobOptions {
            configs: Some(configs),
            ..approved(&backup_plan)
        },
    )
    .unwrap();
    let (first, second) = tokio::join!(
        follow(first, WITHIN, |_, _| {}),
        follow(second, WITHIN, |_, _| {})
    );
    let snippet = first.result("sw1.yaml");
    let backup = second.result("sw1.yaml");
    assert_eq!(snippet.state, HostState::Done, "{}", snippet.output);
    assert_eq!(backup.state, HostState::Done, "{}", backup.output);
    assert!(backup.backup.is_some());
    let opens: Vec<usize> = console.lines().iter().map(|(open, _)| *open).collect();
    let mut sorted = opens.clone();
    sorted.sort_unstable();
    assert_eq!(opens, sorted, "never interleaved");
    assert_eq!(console.logouts(), 2);
}

/// A port a terminal has open is never shared nor taken over: the host
/// fails before anything is sent, and the terminal stays connected.
#[tokio::test]
async fn a_port_open_in_a_terminal_fails_the_host() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[("sw1.yaml", console_host("COM3", ""))]);
    let manager = serial_manager(&ports);
    let (terminal, mut events) = manager.open(
        SessionTarget::Serial(SerialTarget {
            port: "COM3".into(),
            parameters: SerialParameters::default(),
        }),
        enodix_core::job::JOB_TERMINAL_SIZE,
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    assert_eq!(manager.serial_port_session("COM3"), Some(terminal));

    let plan = lab.plan(&folder(""), &snippet("Show clock"));
    let ran = run(&manager, plan.clone(), approved(&plan), WITHIN).await;
    let reason = ran.failure("sw1.yaml");
    assert!(
        reason.contains("COM3 is open in a terminal") && reason.contains("nothing was sent"),
        "{reason}"
    );
    assert!(ran.result("sw1.yaml").output.is_empty());
    assert!(
        manager.is_connected(terminal),
        "the terminal keeps its port"
    );
    assert!(console.logins().is_empty());
    assert!(console.lines().is_empty());
}

/// A platform without a logout command: the job says it left the console
/// logged in, and the next job finds it so (no second login).
#[tokio::test]
async fn without_a_logout_command_the_job_says_the_console_stays_logged_in() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[
        ("sw1.yaml", console_host("COM3", "")),
        ("_platforms.yaml", "ios:\n  logout_command: ''\n".into()),
    ]);
    let manager = serial_manager(&ports);

    let plan = lab.plan(&folder(""), &snippet("Show clock"));
    let ran = run(&manager, plan.clone(), approved(&plan), WITHIN).await;
    let result = ran.result("sw1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(
        result
            .output
            .ends_with(&console_left_logged_in("ios", "COM3")),
        "{}",
        result.output
    );
    assert!(console.logged_in());
    assert_eq!(console.logouts(), 0);

    let ran = run(&manager, plan.clone(), approved(&plan), WITHIN).await;
    let result = ran.result("sw1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(result.output.contains(CLOCK), "{}", result.output);
    assert_eq!(console.logins().len(), 1, "still logged in from the first");
}

/// A refused login: the host fails after its quiet time, and nothing is
/// sent to log out of a console that never logged in.
#[tokio::test]
async fn a_refused_console_login_fails_the_host_without_a_logout() {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let lab = lab(&[("sw1.yaml", console_host("COM3", ""))]);
    lab.put(CredentialProfile {
        auth: ProfileAuth::Password {
            password: "wrong".into(),
        },
        ..enabling()
    });
    let plan = lab.plan(&folder(""), &snippet("Show clock"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(2),
        ..approved(&plan)
    };
    let ran = run(&serial_manager(&ports), plan, options, WITHIN).await;
    let reason = ran.failure("sw1.yaml");
    assert!(
        reason.contains("no prompt after logging in") && reason.contains("Username:"),
        "{reason}"
    );
    assert_eq!(console.logins().len(), 1, "the wrong password went once");
    assert!(console.lines().is_empty(), "no logout typed at the login");
}

#[test]
fn pre_flight_leaves_out_consoles_a_job_cannot_log_in_to() {
    let lab = Lab::new(&[
        (
            "typed.yaml",
            "address: 192.0.2.10\nplatform: ios\nprotocol: serial\nserial:\n  port: COM3\ncredential_profile: lab\n"
                .into(),
        ),
        ("answered.yaml", console_host("COM4", "")),
        ("_snippets.yaml", "Show clock: show clock\n".into()),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Show clock"));
    assert_eq!(
        plan.skipped
            .iter()
            .map(|host| (host.id.as_str(), &host.reason))
            .collect::<Vec<_>>(),
        [(
            "typed.yaml",
            &SkipReason::NoLoginAnswers {
                protocol: Protocol::Serial
            }
        )]
    );
    let message = &plan.skipped[0].message;
    assert!(
        message.contains("on a serial console") && message.contains("cannot type a login"),
        "{message}"
    );
    assert_eq!(plan.hosts.len(), 1);
    assert_eq!(plan.hosts[0].serial_port.as_deref(), Some("COM4"));

    // A key or agent profile has no password to answer with.
    lab.put(CredentialProfile {
        auth: ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        ..profile("lab", USERNAME)
    });
    let plan = lab.plan(&folder(""), &snippet("Show clock"));
    assert!(plan.hosts.is_empty());
    assert!(plan.skipped.iter().any(|host| host.reason
        == SkipReason::NoLoginPassword {
            profile: "lab".into()
        }));
}
