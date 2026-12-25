//! Jobs on a device that writes past its prompt (#513): a console shows a
//! log message after the prompt, and IOS without `logging synchronous` does
//! not show the prompt again, nor sends a line end after the message (seen on
//! IOS-XE 17.3; `ended` is a device that does). The job presses Enter, once, to see it, over
//! telnet and on a serial line alike; a device that is only slow gets none.

mod support;

use std::sync::Arc;
use std::time::Duration;

use enodix_core::configs::{ConfigStore, SaveOutcome};
use enodix_core::job::{
    self, console_may_be_logged_in, HostState, JobEvent, JobOptions, JobPlan, JobStep,
};
use enodix_core::session::{OutputOptions, SessionManager};
use enodix_core::workspace::HostId;
use support::console::{self, TestConsole, CONSOLE_CONFIG};
use support::jobs::{approved, folder, host_at, profile, run, snippet, Lab, Ran};
use support::serial::VirtualSerialPorts;
use support::telnet::{self, TestTelnetServer, AFTER_LOGIN, TELNET_CONFIG};
use support::{known_hosts, USERNAME};

/// Long enough for any of these jobs.
const WITHIN: Duration = Duration::from_secs(60);

/// What IOS shows on its console at every `end`.
const CONFIGURED: &str = "*Dec 23 10:00:00.123: %SYS-5-CONFIG_I: Configured from console by lab";

/// The message `text` of a device that ends its line.
fn ended(text: &str) -> String {
    format!("{text}\r\n")
}

const SNIPPETS: &str = r#"Change: "configure terminal\nend\nwrite memory"
Change with steps:
  steps:
    - send: configure terminal
    - send: end
    - send: write memory
Change and wait for the end:
  steps:
    - send: configure terminal
    - send: end
      wait: /\S+# *$/
    - send: write memory
Save: write memory
Configure: configure terminal
End: "configure terminal\nend"
Slow: "pause 4500\nwrite memory"
Slow with steps:
  steps:
    - send: pause 4500
    - send: write memory
Install: install
Install with steps:
  answer:
    "[Y/n]": "n"
  steps:
    - send: install
"#;

/// A device reached over telnet.
async fn telnet_lab() -> (TestTelnetServer, Lab) {
    let device = TestTelnetServer::start().await;
    let host = host_at(
        device.port(),
        "ios",
        "protocol: telnet\nanswer_login: true\n",
    );
    let lab = Lab::new(&[("r1.yaml", host), ("_snippets.yaml", SNIPPETS.into())]);
    lab.put(profile("lab", USERNAME).with_enable_secret(telnet::ENABLE_SECRET));
    (device, lab)
}

/// A console on a serial port, and the manager that has the port. `files`
/// are the workspace's others.
fn serial_lab(files: &[(&str, String)]) -> (TestConsole, SessionManager, Lab) {
    let ports = VirtualSerialPorts::new();
    let console = TestConsole::start(ports.add("COM3", "USB Serial Port"));
    let manager =
        SessionManager::with_serial_ports(known_hosts(), OutputOptions::default(), Arc::new(ports));
    let host = "address: 192.0.2.10\nplatform: ios\nprotocol: serial\nserial:\n  port: COM3\nanswer_login: true\ncredential_profile: lab\n";
    let mut all = files.to_vec();
    all.push(("r1.yaml", host.into()));
    all.push(("_snippets.yaml", SNIPPETS.into()));
    let lab = Lab::new(&all);
    lab.put(profile("lab", USERNAME).with_enable_secret(console::ENABLE_SECRET));
    (console, manager, lab)
}

/// The job's options: a wait that would never end fails soon.
fn options(plan: &JobPlan) -> JobOptions {
    JobOptions {
        command_timeout: Duration::from_secs(8),
        ..approved(plan)
    }
}

async fn run_snippet(manager: &SessionManager, lab: &Lab, name: &str) -> Ran {
    let plan = lab.plan(&folder(""), &snippet(name));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    let options = options(&plan);
    run(manager, plan, options, WITHIN).await
}

fn assert_done(ran: &Ran) {
    let result = ran.result("r1.yaml");
    assert_eq!(result.state, HostState::Done, "{}", result.output);
}

/// `Change` in one of its forms on `device`: done, with Enter pressed once,
/// after `end`.
async fn assert_change_saved(device: &TestTelnetServer, lab: &Lab, name: &str) {
    let ran = run_snippet(&support::manager(), lab, name).await;
    assert_done(&ran);
    let output = &ran.result("r1.yaml").output;
    assert!(
        output.contains(&format!("test-telnet#\n{CONFIGURED}\n")),
        "{output}"
    );
    assert!(output.contains("[OK]"), "{output}");
    assert_eq!(
        device.lines(),
        [
            "terminal length 0",
            "configure terminal",
            "end",
            "",
            "write memory"
        ]
    );
}

#[tokio::test]
async fn a_change_is_saved_over_telnet_though_a_log_line_follows_the_prompt() {
    let (device, lab) = telnet_lab().await;
    device.log_after("end", CONFIGURED);
    assert_change_saved(&device, &lab, "Change").await;
}

#[tokio::test]
async fn a_change_is_saved_though_the_log_line_is_ended_or_another_follows() {
    let message = "%SEC_LOGIN-5-LOGIN_SUCCESS: Login Success [user: lab] at 20:24:22 UTC";
    for name in ["Change", "Change with steps"] {
        let (ending, one) = telnet_lab().await;
        ending.log_after("end", &ended(CONFIGURED));
        let (twice, two) = telnet_lab().await;
        twice.log_after("end", message);
        twice.log_after("end", CONFIGURED);
        for (device, lab) in [(ending, one), (twice, two)] {
            let ran = run_snippet(&support::manager(), &lab, name).await;
            assert_done(&ran);
            let lines = device.lines();
            assert_eq!(
                lines[1..],
                ["configure terminal", "end", "", "write memory"]
            );
        }
    }
}

#[tokio::test]
async fn the_steps_of_a_change_go_on_though_a_log_line_follows_the_prompt() {
    let (device, lab) = telnet_lab().await;
    device.log_after("end", CONFIGURED);
    assert_change_saved(&device, &lab, "Change with steps").await;
}

/// A step that waits for a pattern of its own, which the prompt matches.
#[tokio::test]
async fn a_step_waiting_for_the_prompt_in_its_own_words_goes_on_too() {
    let (device, lab) = telnet_lab().await;
    device.log_with("end", CONFIGURED);
    assert_change_saved(&device, &lab, "Change and wait for the end").await;
}

#[tokio::test]
async fn a_change_is_saved_on_a_serial_line_though_a_log_line_follows_the_prompt() {
    let (console, manager, lab) = serial_lab(&[]);
    console.log_after("end", CONFIGURED);
    for (runs, name) in ["Change", "Change with steps"].into_iter().enumerate() {
        let ran = run_snippet(&manager, &lab, name).await;
        assert_done(&ran);
        assert_eq!(console.enters(), runs + 1, "{name}");
        assert_eq!(console.logouts(), runs + 1, "{name}");
        let lines: Vec<String> = console.lines().into_iter().map(|(_, line)| line).collect();
        assert!(
            lines.ends_with(&["end", "write memory", "exit"].map(String::from)),
            "{name}: {lines:?}"
        );
    }
}

/// `login on-success log`: the message comes right after the first prompt.
#[tokio::test]
async fn a_log_line_right_after_the_login_does_not_stop_a_job() {
    let message = "%SEC_LOGIN-5-LOGIN_SUCCESS: Login Success [user: lab]";
    let (device, lab) = telnet_lab().await;
    device.log_with(AFTER_LOGIN, message);
    let ran = run_snippet(&support::manager(), &lab, "Save").await;
    assert_done(&ran);
    assert_eq!(device.lines()[..2], ["", "terminal length 0"]);

    let (console, manager, lab) = serial_lab(&[]);
    console.log_with(AFTER_LOGIN, message);
    let ran = run_snippet(&manager, &lab, "Save").await;
    assert_done(&ran);
    assert_eq!(console.enters(), 1);
    assert_eq!(console.logouts(), 1);
}

/// A device that takes its time, with no prompt shown since the line was
/// sent, gets no Enter: it would answer whatever comes next.
#[tokio::test]
async fn a_slow_device_gets_no_enter() {
    let (device, lab) = telnet_lab().await;
    let (console, manager, serial) = serial_lab(&[]);
    for name in ["Slow", "Slow with steps"] {
        let telnet_manager = support::manager();
        let (over_telnet, on_serial) = tokio::join!(
            run_snippet(&telnet_manager, &lab, name),
            run_snippet(&manager, &serial, name),
        );
        assert_done(&over_telnet);
        assert_done(&on_serial);
    }
    assert!(
        !device.lines().contains(&String::new()),
        "{:?}",
        device.lines()
    );
    assert_eq!(console.enters(), 0);
}

/// Output that only looks like a prompt (`----->`), then a pause: Enter would
/// answer the question the device asks next.
#[tokio::test]
async fn a_question_after_a_line_like_a_prompt_is_not_answered_with_enter() {
    let (device, lab) = telnet_lab().await;
    let ran = run_snippet(&support::manager(), &lab, "Install").await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.contains("no prompt after"), "{reason}");
    assert_eq!(device.lines(), ["terminal length 0", "install"]);

    let (device, lab) = telnet_lab().await;
    let ran = run_snippet(&support::manager(), &lab, "Install with steps").await;
    assert_done(&ran);
    assert_eq!(device.lines(), ["terminal length 0", "install", "n"]);
}

/// Neither the log line nor either prompt becomes part of a backup.
#[tokio::test]
async fn a_backup_holds_the_configuration_alone() {
    let (device, telnet) = telnet_lab().await;
    device.log_with("show running-config", CONFIGURED);
    let (console, manager, serial) = serial_lab(&[]);
    console.log_with("show running-config", CONFIGURED);
    for (manager, lab, config) in [
        (support::manager(), telnet, TELNET_CONFIG),
        (manager, serial, CONSOLE_CONFIG),
    ] {
        let configs = ConfigStore::new(lab.folder("configs"));
        let plan = lab.plan(&folder(""), &JobStep::ConfigBackup);
        let options = JobOptions {
            configs: Some(configs.clone()),
            ..options(&plan)
        };
        let ran = run(&manager, plan, options, WITHIN).await;
        assert_done(&ran);
        let Some(SaveOutcome::Saved { version, .. }) = &ran.result("r1.yaml").backup else {
            panic!("nothing kept: {:?}", ran.result("r1.yaml").backup);
        };
        let kept = configs
            .read(&lab.id(), &HostId::new("r1.yaml"), version)
            .unwrap();
        assert_eq!(kept, config.replace("\r\n", "\n"));
    }
    assert_eq!(console.enters(), 1);
}

/// What follows the prompt is no log message the job knows: it may be the
/// rest of the configuration, so nothing is kept, cut short or not.
#[tokio::test]
async fn a_backup_with_more_after_the_prompt_keeps_nothing() {
    let (device, lab) = telnet_lab().await;
    device.log_with("show running-config", "interface Loopback0\r\nend\r\n");
    let plan = lab.plan(&folder(""), &JobStep::ConfigBackup);
    let options = JobOptions {
        configs: Some(ConfigStore::new(lab.folder("configs"))),
        ..options(&plan)
    };
    let ran = run(&support::manager(), plan, options, WITHIN).await;
    let reason = ran.failure("r1.yaml");
    assert!(
        reason.contains("where the configuration ends is not known; nothing was backed up"),
        "{reason}"
    );
}

/// A job stopped while a log line hides the console's prompt still logs
/// out.
#[tokio::test]
async fn a_console_with_a_log_line_after_its_prompt_is_logged_out() {
    let (console, manager, lab) = serial_lab(&[]);
    console.log_after("end", CONFIGURED);
    let plan = lab.plan(&folder(""), &snippet("End"));
    let options = options(&plan);
    let mut job = job::start(&manager, plan, options).unwrap();
    let ended = tokio::time::timeout(WITHIN, async {
        while let Some(event) = job.next().await {
            match event {
                JobEvent::Output { text, .. } if text.contains("%SYS-5-CONFIG_I") => job.cancel(),
                JobEvent::Finished(report) => return report,
                _ => {}
            }
        }
        panic!("the job ended without a report");
    })
    .await
    .unwrap();
    assert_eq!(ended.hosts[0].state, HostState::Cancelled);
    assert_eq!(console.enters(), 1);
    assert_eq!(console.logouts(), 1, "{}", ended.hosts[0].output);
}

/// Every prompt is hidden by a message, the first one already: the job
/// fails, and says that the console may still be logged in.
#[tokio::test]
async fn a_console_whose_first_prompt_never_stays_is_said_to_be_logged_in() {
    let (console, manager, lab) = serial_lab(&[]);
    console.log_with(AFTER_LOGIN, CONFIGURED);
    console.log_with("", CONFIGURED);
    let ran = run_snippet(&manager, &lab, "Save").await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.contains("no prompt after logging in"), "{reason}");
    let output = &ran.result("r1.yaml").output;
    let note = console_may_be_logged_in(
        "COM3",
        &format!("the console was not at its prompt (its last line is {CONFIGURED:?}), so \"exit\" was not sent"),
    );
    assert!(output.ends_with(&note), "{output}");
}

/// `exit` that only leaves the configuration mode, with the log line that
/// follows: the job does not take the console for logged out.
#[tokio::test]
async fn a_log_line_after_the_logout_does_not_hide_that_it_only_left_a_mode() {
    let (console, manager, lab) = serial_lab(&[]);
    console.log_after("exit", CONFIGURED);
    let ran = run_snippet(&manager, &lab, "Configure").await;
    assert_done(&ran);
    let output = &ran.result("r1.yaml").output;
    let note = console_may_be_logged_in("COM3", "after \"exit\" it showed \"Switch#\"");
    assert!(output.ends_with(&note), "{output}");
    assert!(console.logged_in());
}

/// `enable` on a console that is privileged already says nothing: a log
/// line after its prompt is no refusal.
#[tokio::test]
async fn a_log_line_after_enable_is_no_refusal() {
    let keep_logged_in = ("_platforms.yaml", "ios:\n  logout_command: ''\n".into());
    let (console, manager, lab) = serial_lab(&[keep_logged_in]);
    assert_done(&run_snippet(&manager, &lab, "Save").await);
    assert!(console.logged_in());
    console.log_with("enable", CONFIGURED);
    assert_done(&run_snippet(&manager, &lab, "Save").await);
    assert_eq!(console.enters(), 2, "the job's own at the start, then one");
}
