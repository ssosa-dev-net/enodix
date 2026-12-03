//! Snippet jobs and config backups over telnet (#134): the job's session
//! logs in by answering the device's own login questions from the host's
//! credential profile (#131), directly or through an SSH jump host, and
//! then drives the device as over SSH (privileged mode with the enable
//! secret, paging off, the prompt after each line). Pre-flight marks such
//! hosts, and leaves out those a job cannot log in to.

mod support;

use std::time::Duration;

use enodix_core::configs::{ConfigStore, SaveOutcome};
use enodix_core::credentials::{CredentialProfile, ProfileAuth};
use enodix_core::job::{
    HostState, JobOptions, JobStep, JobTarget, LineKind, SkipReason, HIDDEN_SECRET,
};
use enodix_core::workspace::{HostId, Protocol};
use support::jobs::{approved, folder, host_at, profile, run, snippet, Lab};
use support::telnet::{EchoMode, TestTelnetServer, ENABLE_SECRET, TELNET_CONFIG};
use support::{TestSshServer, PASSWORD, USERNAME};

/// Long enough for any of these jobs.
const WITHIN: Duration = Duration::from_secs(60);

/// A telnet host on the built-in `ios` platform that answers its login
/// from the profile `lab`.
fn telnet_host(port: u16, extra: &str) -> String {
    host_at(
        port,
        "ios",
        &format!("protocol: telnet\nanswer_login: true\n{extra}"),
    )
}

/// The profile `lab` with the device's enable secret.
fn enabling() -> CredentialProfile {
    CredentialProfile {
        enable_secret: Some(ENABLE_SECRET.into()),
        ..profile("lab", USERNAME)
    }
}

fn hosts(ids: &[&str]) -> JobTarget {
    JobTarget::Hosts {
        ids: ids.iter().map(|id| HostId::new(*id)).collect(),
    }
}

#[tokio::test]
async fn a_snippet_job_logs_in_over_telnet_with_the_stored_answers() {
    let device = TestTelnetServer::start().await;
    // `enter_enable` on as well: the job enters privileged mode itself,
    // and the session must not send `enable` a second time.
    let lab = Lab::new(&[
        (
            "Site/r1.yaml",
            telnet_host(device.port(), "enter_enable: true\n"),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(enabling());

    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let planned = &plan.hosts[0];
    assert_eq!(
        planned.protocol,
        Some(Protocol::Telnet),
        "pre-flight marks it"
    );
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
    assert!(planned.host_keys.is_none(), "a telnet device has no key");

    let manager = support::manager();
    let options = approved(&plan);
    let ran = run(&manager, plan, options, WITHIN).await;
    let result = ran.result("Site/r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(
        result.output.contains("test-telnet# size\n400x100\n"),
        "{}",
        result.output
    );
    assert_eq!(
        device.logins(),
        [(USERNAME.to_string(), PASSWORD.to_string())],
        "logged in once, with the profile's answers"
    );
    assert_eq!(device.enables(), [ENABLE_SECRET], "enable answered once");
    assert!(!result.output.contains(PASSWORD), "{}", result.output);
    assert!(!result.output.contains(ENABLE_SECRET), "{}", result.output);
}

#[tokio::test]
async fn a_config_backup_runs_over_telnet() {
    let device = TestTelnetServer::start().await;
    let lab = Lab::new(&[("Site/r1.yaml", telnet_host(device.port(), ""))]);
    lab.put(enabling());
    let configs = ConfigStore::new(lab.folder("configs"));

    let plan = lab.plan(&folder("Site"), &JobStep::ConfigBackup);
    assert_eq!(plan.hosts[0].protocol, Some(Protocol::Telnet));
    let options = JobOptions {
        configs: Some(configs.clone()),
        ..approved(&plan)
    };
    let ran = run(&support::manager(), plan, options, WITHIN).await;
    let result = ran.result("Site/r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    let Some(SaveOutcome::Saved { version }) = &result.backup else {
        panic!("nothing kept: {:?}", result.backup);
    };
    let kept = configs
        .read(&lab.id(), &HostId::new("Site/r1.yaml"), version)
        .unwrap();
    assert_eq!(kept, TELNET_CONFIG.replace("\r\n", "\n"));
}

#[tokio::test]
async fn a_telnet_host_behind_a_jump_host_runs_through_it() {
    let bastion = TestSshServer::start().await;
    let device = TestTelnetServer::start().await;
    let lab = Lab::new(&[
        ("Site/_folder.yaml", "jump_host: Site/bastion.yaml\n".into()),
        (
            "Site/bastion.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
                bastion.port()
            ),
        ),
        ("Site/r1.yaml", telnet_host(device.port(), "")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(enabling());

    let plan = lab.plan(&hosts(&["Site/r1.yaml"]), &snippet("Size"));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let ran = run(&support::manager(), plan.clone(), approved(&plan), WITHIN).await;
    let result = ran.result("Site/r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(result.output.contains("400x100"), "{}", result.output);
    assert_eq!(bastion.forwarded(), 1, "through the jump host");
    assert_eq!(device.logins().len(), 1);
}

#[tokio::test]
async fn a_refused_telnet_login_fails_the_host_without_trying_again() {
    let device = TestTelnetServer::start().await;
    let lab = Lab::new(&[
        ("Site/r1.yaml", telnet_host(device.port(), "")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(CredentialProfile {
        auth: ProfileAuth::Password {
            password: "wrong".into(),
        },
        ..profile("lab", USERNAME)
    });

    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let options = JobOptions {
        command_timeout: Duration::from_secs(2),
        ..approved(&plan)
    };
    let ran = run(&support::manager(), plan, options, WITHIN).await;
    let reason = ran.failure("Site/r1.yaml");
    assert!(
        reason.contains("no prompt after logging in") && reason.contains("Username:"),
        "{reason}"
    );
    assert_eq!(device.logins().len(), 1, "the wrong password went once");
    assert!(!ran.result("Site/r1.yaml").output.contains("400x100"));
}

#[tokio::test]
async fn pre_flight_leaves_out_what_a_job_cannot_log_in_to() {
    let lab = Lab::new(&[
        ("typed.yaml", host_at(23, "ios", "protocol: telnet\n")),
        (
            "no-profile.yaml",
            "address: 127.0.0.1\nplatform: ios\nprotocol: telnet\nanswer_login: true\n".into(),
        ),
        (
            "not-set-up.yaml",
            telnet_host(23, "credential_profile: elsewhere\n"),
        ),
        ("answered.yaml", telnet_host(23, "")),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Size"));
    let skipped: Vec<(&str, &SkipReason)> = plan
        .skipped
        .iter()
        .map(|host| (host.id.as_str(), &host.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            ("no-profile.yaml", &SkipReason::NoProfile),
            (
                "not-set-up.yaml",
                &SkipReason::ProfileNotSetUp {
                    profile: "elsewhere".into()
                }
            ),
            (
                "typed.yaml",
                &SkipReason::NoLoginAnswers {
                    protocol: Protocol::Telnet
                }
            ),
        ]
    );
    let typed = &plan.skipped[2].message;
    assert!(
        typed.contains("telnet") && typed.contains("cannot type a login"),
        "{typed}"
    );
    let ran: Vec<(&str, Option<Protocol>)> = plan
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), host.protocol))
        .collect();
    assert_eq!(ran, [("answered.yaml", Some(Protocol::Telnet))]);
}

/// A raw TCP port has no login a job could answer (#133): the host is left
/// out, and the reason says why.
#[tokio::test]
async fn pre_flight_leaves_out_a_raw_host_with_the_reason() {
    let lab = Lab::new(&[
        (
            "port.yaml",
            "address: 127.0.0.1
port: 7001
platform: ios
protocol: raw
answer_login: true
credential_profile: lab
"
            .into(),
        ),
        (
            "_snippets.yaml",
            "Size: size
"
            .into(),
        ),
    ]);
    let plan = lab.plan(&folder(""), &snippet("Size"));

    assert!(plan.hosts.is_empty());
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].reason, SkipReason::RawTcp);
    assert!(
        plan.skipped[0].message.contains("raw TCP"),
        "{}",
        plan.skipped[0].message
    );
}

/// A key or agent profile has no password to answer the device's password
/// question: the host is left out at plan time, not left to time out.
#[tokio::test]
async fn a_telnet_host_whose_profile_has_no_password_is_left_out() {
    let lab = Lab::new(&[
        ("r1.yaml", telnet_host(23, "")),
        (
            "_snippets.yaml",
            "Size: size
"
            .into(),
        ),
    ]);
    lab.put(CredentialProfile {
        auth: ProfileAuth::Agent {
            key: None,
            only_this_key: false,
        },
        ..profile("lab", USERNAME)
    });
    let plan = lab.plan(&folder(""), &snippet("Size"));
    assert!(plan.hosts.is_empty());
    assert_eq!(
        plan.skipped[0].reason,
        SkipReason::NoLoginPassword {
            profile: "lab".into()
        }
    );
    assert!(
        plan.skipped[0].message.contains("has no password"),
        "{}",
        plan.skipped[0].message
    );
}

/// A device that echoes the login password and the enable secret: the
/// job's output shows neither.
#[tokio::test]
async fn an_echoed_login_password_is_hidden_in_the_job_output() {
    let device = TestTelnetServer::start_with(EchoMode::Careless).await;
    let lab = Lab::new(&[
        ("r1.yaml", telnet_host(device.port(), "")),
        (
            "_snippets.yaml",
            "Size: size
"
            .into(),
        ),
    ]);
    lab.put(enabling());
    let plan = lab.plan(&folder(""), &snippet("Size"));
    let ran = run(&support::manager(), plan.clone(), approved(&plan), WITHIN).await;
    let result = ran.result("r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
    assert!(!result.output.contains(PASSWORD), "{}", result.output);
    assert!(!result.output.contains(ENABLE_SECRET), "{}", result.output);
    assert!(
        result
            .output
            .contains(&format!("Password: {HIDDEN_SECRET}")),
        "{}",
        result.output
    );
}

/// A script job picks its own way to a host: pre-flight does not mark it.
#[test]
fn a_script_jobs_hosts_are_not_marked() {
    let lab = Lab::new(&[
        ("r1.yaml", telnet_host(23, "")),
        (
            "check.py",
            "print('hi')
"
            .into(),
        ),
    ]);
    let plan = lab.plan(
        &folder(""),
        &JobStep::Script {
            path: "check.py".into(),
        },
    );
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
    assert_eq!(plan.hosts[0].protocol, None);
}
