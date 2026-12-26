//! The containerlab device suite: real sessions to network operating systems
//! (Nokia SR Linux, Arista cEOS, FRR, and whatever else the lab file lists)
//! on a containerlab server.
//!
//! Opt-in. The `lab_*` tests are `#[ignore]`d, so `cargo test` and
//! `npm run check` never run them; `npm run test:lab` does. They read the lab
//! from the file `ENODIX_LAB_CONFIG` names, or `lab/lab.yaml` (ignored by
//! git); with neither, or with a lab file that cannot be used (a missing
//! password, a typo), each fails. So does a check that ran on no device,
//! unless the lab file names it in `left_out` (#491): a run that passes has
//! reached a device in every check it does not name as left out. What each
//! check found goes into the run's record ([`lab::record`]).
//! See `docs/dev/containerlab.md`.
//!
//! The other tests here run on every `cargo test`: they check the lab file
//! parsing and those rules, and run the same checks against the
//! in-process SSH and telnet servers on the loopback address, so the
//! suite's own logic is tested even where no lab exists.

mod lab;
mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::credentials::ProfileAuth;
use lab::logins::LoginKind;
use lab::record::{self, Finding, Record};
use lab::Platform;
use lab::{Check, Lab, LabRun, Outcome, ALL_CHECKS};
use russh::keys::Algorithm;
use russh::{cipher, kex, mac, Preferred};
use support::algorithms::{FakeDevice, Offer};
use support::scp::ScpQuirk;
use support::telnet::TestTelnetServer;
use support::TestSshServer;

/// The lab `check` is to be made on, and the run's record with the check
/// begun in it; `None` when the lab file leaves the check out. No lab at all
/// is a failure: nothing was checked.
fn lab_for(check: &'static str) -> Option<(Lab, Record)> {
    let lab = match lab::from_environment() {
        Ok(Some(lab)) => lab,
        Ok(None) => panic!("{}", lab::NO_LAB_MESSAGE),
        Err(error) => panic!("{error}"),
    };
    let record = Record::from_environment(check, &lab);
    if let Some(why) = lab.left_out.get(check) {
        eprintln!("[lab] {check}: LEFT OUT by the lab file: {why}");
        record.left_out(why);
        return None;
    }
    Some((lab, record))
}

/// Records what a check found, and fails unless it passed on a device.
fn finish(check: &str, record: &Record, findings: &[Finding]) {
    record.findings(findings);
    if let Err(why) = record::verdict(check, findings) {
        panic!("{why}");
    }
}

async fn lab_check(check: Check) {
    let Some((lab, record)) = lab_for(check.name()) else {
        return;
    };
    let run = LabRun::new(lab).expect("the suite's workspace");
    let results = lab::run_checks(&run, &[check]).await;
    for (device, version) in run.versions() {
        record.version(&device, &version);
    }
    finish(check.name(), &record, &results.findings);
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_ssh_login_and_command() {
    lab_check(Check::LoginAndCommand).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_host_keys() {
    lab_check(Check::HostKeys).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_wrong_password() {
    lab_check(Check::WrongPassword).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_terminal_size() {
    lab_check(Check::Resize).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_large_output_with_flow_control() {
    lab_check(Check::LargeOutput).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_session_log() {
    lab_check(Check::SessionLog).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_telnet() {
    lab_check(Check::Telnet).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_telnet_login_answered() {
    lab_check(Check::TelnetLoginAnswered).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_telnet_enable_answered() {
    lab_check(Check::TelnetEnableAnswered).await;
}

/// A config backup job over telnet, logged in by the stored answers (#134).
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_telnet_job() {
    lab_check(Check::TelnetJob).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_paging() {
    lab_check(Check::Paging).await;
}

/// Paging turned back on, a long command: the job answers each pager and
/// keeps no pager line (#157).
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_pager() {
    lab_check(Check::Pager).await;
}

/// A snippet job with one line wrong on purpose stops the host at it with
/// the device's own error line, and sends nothing more (#156).
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_error_stop() {
    lab_check(Check::ErrorStop).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_config_backup() {
    lab_check(Check::ConfigBackup).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_privilege() {
    lab_check(Check::Privilege).await;
}

#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_second_channel() {
    lab_check(Check::SecondChannel).await;
}

/// The login banner: shown before the first prompt with the option, not at
/// all without it; the motd shown either way.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_login_banner() {
    lab_check(Check::LoginBanner).await;
}

/// Files: each device with what `docs/dev/containerlab.md` says it offers (SFTP:
/// list, upload, download and compare, rename, delete; SCP on the device
/// without SFTP: send, fetch and compare), through the jump host.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_files() {
    lab_check(Check::Files).await;
}

/// An upload checked on the device (#166): each device's checksum command
/// (`verify /md5` on IOS, `bash sha256sum` on EOS, `file checksum` on SR
/// Linux and Junos) prints the checksum of the file just sent, and it is the
/// file's. FRR has no command: not applicable.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_upload_checksum() {
    lab_check(Check::UploadChecksum).await;
}

/// Host enrichment: the shipped script fetches the facts of the devices
/// NAPALM has a driver for, and applying the preview fills them in.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_enrichment() {
    let Some((lab, record)) = lab_for(record::ENRICHMENT) else {
        return;
    };
    let findings = match lab::enrichment::check(&lab).await {
        Err(outcome) => vec![Finding::whole(outcome)],
        Ok(checked) => {
            for note in &checked.notes {
                eprintln!("[lab] enrichment: {note}");
            }
            eprintln!("[lab] enrichment: {} device(s) filled in", checked.filled);
            checked.findings()
        }
    };
    finish(record::ENRICHMENT, &record, &findings);
}

/// Tunnel ports: a script reaches NETCONF on the Junos device's port 830
/// (ncclient, the device key checked) and eAPI on the cEOS device's port
/// 443 (HTTPS) through the jump host.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_tunnel_ports() {
    let Some((lab, record)) = lab_for(record::TUNNEL_PORTS) else {
        return;
    };
    let findings = match lab::tunnel_ports::check(&lab).await {
        Err(outcome) => vec![Finding::whole(outcome)],
        Ok(reported) => {
            for r in &reported {
                eprintln!(
                    "[lab] tunnel ports: {} {}: {}: {}",
                    r.check,
                    r.host,
                    r.result.to_uppercase(),
                    r.detail
                );
            }
            reported.iter().map(|r| r.finding()).collect()
        }
    };
    finish(record::TUNNEL_PORTS, &record, &findings);
}

/// The legacy SSH nodes (#82, `lab/legacy/`): each refused with legacy
/// crypto off (the failure says the switch would help) and connected with
/// it on, the MD5-only node refused either way with the system ssh client
/// offered. A lab file with no `legacy_nodes` names the check in `left_out`.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_legacy_ssh() {
    let Some((lab, record)) = lab_for(record::LEGACY_SSH) else {
        return;
    };
    let run = LabRun::new(lab).expect("the suite's workspace");
    let findings = check_legacy_nodes(&run).await;
    finish(record::LEGACY_SSH, &record, &findings);
}

/// Checks every legacy node of the lab, printing each result.
async fn check_legacy_nodes(run: &LabRun) -> Vec<Finding> {
    if run.lab.legacy.is_empty() {
        return vec![Finding::whole(Outcome::NotApplicable(
            "the lab file lists no `legacy_nodes` \
             (lab/lab.example.yaml, docs/dev/containerlab.md)"
                .into(),
        ))];
    }
    let mut findings = Vec::new();
    for node in &run.lab.legacy {
        let outcome = lab::legacy::check(run, node).await;
        match &outcome {
            Outcome::Passed(note) => eprintln!("[lab] {} / legacy ssh: ok ({note})", node.name),
            Outcome::NotApplicable(why) => {
                eprintln!("[lab] {} / legacy ssh: not checked ({why})", node.name)
            }
            Outcome::Failed(why) => {
                eprintln!("[lab] {} / legacy ssh: FAILED: {why}", node.name)
            }
        }
        findings.push(Finding::on(&node.name, outcome));
    }
    findings
}

/// The logins that ask a question (#85, `lab/logins/`): a terminal login
/// shows each question, a wrong code fails once without a second attempt,
/// a job names the question, an expired password is shown and not answered.
/// A lab file with no `login_nodes` names the check in `left_out`.
#[tokio::test]
#[ignore = "containerlab suite: needs a lab (npm run test:lab, docs/dev/containerlab.md)"]
async fn lab_login_questions() {
    let Some((lab, record)) = lab_for(record::LOGIN_QUESTIONS) else {
        return;
    };
    let run = LabRun::new(lab).expect("the suite's workspace");
    let findings = check_login_nodes(&run).await;
    finish(record::LOGIN_QUESTIONS, &record, &findings);
}

/// Checks every login node of the lab, printing each result.
async fn check_login_nodes(run: &LabRun) -> Vec<Finding> {
    if run.lab.logins.is_empty() {
        return vec![Finding::whole(Outcome::NotApplicable(
            "the lab file lists no `login_nodes` \
             (lab/lab.example.yaml, docs/dev/containerlab.md)"
                .into(),
        ))];
    }
    let mut findings = Vec::new();
    for node in &run.lab.logins {
        let outcome = lab::logins::check(run, node).await;
        match &outcome {
            Outcome::Passed(note) => {
                eprintln!("[lab] {} / login questions: ok ({note})", node.name)
            }
            Outcome::NotApplicable(why) => {
                eprintln!("[lab] {} / login questions: not checked ({why})", node.name)
            }
            Outcome::Failed(why) => {
                eprintln!("[lab] {} / login questions: FAILED: {why}", node.name)
            }
        }
        findings.push(Finding::on(&node.name, outcome));
    }
    findings
}

// The suite's own tests (no lab needed).

fn env_with(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    }
}

#[test]
fn without_a_lab_file_there_is_no_lab() {
    let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-such-lab.yaml");
    assert_eq!(lab::locate(None, &missing), Ok(None));
    assert_eq!(lab::locate(Some("  "), &missing), Ok(None));
}

#[test]
fn a_lab_file_named_in_the_environment_must_exist() {
    let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-such-lab.yaml");
    let error = lab::locate(Some(missing.to_str().unwrap()), &missing).unwrap_err();
    assert!(error.contains(lab::CONFIG_ENV), "{error}");
}

/// One of the suite's own opt-in tests, run as `npm run test:lab` runs it,
/// with the lab file `lab` and a record: whether it passed, what it printed,
/// and the record's lines.
async fn run_lab_test(name: &'static str, lab: String) -> (bool, String, Vec<serde_json::Value>) {
    run_lab_test_with(name, lab, None).await
}

/// The same with `python` as the lab's Python.
async fn run_lab_test_with(
    name: &'static str,
    lab: String,
    python: Option<&Path>,
) -> (bool, String, Vec<serde_json::Value>) {
    let temp = tempfile::TempDir::new().unwrap();
    let file = temp.path().join("lab.yaml");
    std::fs::write(&file, lab).unwrap();
    let written = temp.path().join("record");
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([name, "--exact", "--ignored", "--nocapture"])
        .env(lab::CONFIG_ENV, &file)
        .env(record::RECORD_ENV, &written)
        // Any file will do: the script checks only ask that there is one.
        .env("ENODIX_CLI", std::env::current_exe().unwrap())
        .env_remove(lab::scripts::PYTHON_ENV);
    if let Some(python) = python {
        command.env(lab::scripts::PYTHON_ENV, python);
    }
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .unwrap()
        .unwrap();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let lines = std::fs::read_to_string(&written)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (output.status.success(), printed, lines)
}

/// A lab file of one device, the in-process SSH server.
fn one_device(port: u16) -> String {
    format!(
        "devices:
  - name: test-device
    platform: other
    address: 127.0.0.1
    port: {port}
    username: {}
    password: '{}'
    prompt: 'test-ssh\\$'
    command: size
    expect: '(?m)^\\d+x\\d+$'
    version: '(?m)^(\\d+)x\\d+$'
    exit: exit
",
        support::USERNAME,
        support::PASSWORD
    )
}

/// `npm run test:lab` with no lab must not pass (#491).
#[tokio::test]
async fn a_lab_test_without_a_lab_fails() {
    // On a computer with a lab this would run it.
    if lab::default_config_path().is_file() {
        return;
    }
    let temp = tempfile::TempDir::new().unwrap();
    let written = temp.path().join("record");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["lab_host_keys", "--exact", "--ignored", "--nocapture"])
        .env_remove(lab::CONFIG_ENV)
        .env(record::RECORD_ENV, &written)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let printed = String::from_utf8_lossy(&output.stderr);
    assert!(printed.contains("no lab configured"), "{printed}");
    assert!(!written.exists());
}

#[tokio::test]
async fn a_lab_test_records_what_passed_and_the_version_the_device_gave() {
    let ssh = TestSshServer::start().await;
    let (passed, printed, lines) =
        run_lab_test("lab_ssh_login_and_command", one_device(ssh.port())).await;
    assert!(passed, "{printed}");
    let name = Check::LoginAndCommand.name();
    assert_eq!(lines[0]["started"], name);
    assert_eq!(lines[0]["checks"], serde_json::json!(record::all_checks()));
    assert_eq!(lines[0]["devices"][0]["name"], "test-device");
    assert_eq!(
        lines[1..],
        [
            serde_json::json!({ "device": "test-device", "version": "120" }),
            serde_json::json!({
                "check": name,
                "findings": [{ "on": "test-device", "result": "passed", "why": null }],
            }),
        ]
    );
}

/// The device has no telnet: the check ran on no device, and fails, unless
/// the lab file leaves it out (#491).
#[tokio::test]
async fn a_check_that_ran_on_no_device_fails_unless_it_is_left_out() {
    let ssh = TestSshServer::start().await;
    let (passed, printed, lines) = run_lab_test("lab_telnet", one_device(ssh.port())).await;
    assert!(!passed, "{printed}");
    assert!(
        printed.contains("telnet: NOT CHECKED on any device"),
        "{printed}"
    );
    assert!(printed.contains("left_out"), "{printed}");
    assert_eq!(lines[1]["findings"][0]["result"], "not checked");

    let left_out = one_device(ssh.port()) + "left_out:\n  telnet: this lab has none\n";
    let (passed, printed, lines) = run_lab_test("lab_telnet", left_out).await;
    assert!(passed, "{printed}");
    assert_eq!(
        lines[1..],
        [serde_json::json!({ "left_out": "telnet", "why": "this lab has none" })]
    );
}

/// The checks that are not made per device follow the same rule.
#[tokio::test]
async fn a_lab_file_without_nodes_fails_their_checks() {
    let ssh = TestSshServer::start().await;
    for (test, check) in [
        ("lab_legacy_ssh", record::LEGACY_SSH),
        ("lab_login_questions", record::LOGIN_QUESTIONS),
    ] {
        let (passed, printed, _) = run_lab_test(test, one_device(ssh.port())).await;
        assert!(!passed, "{printed}");
        assert!(
            printed.contains(&format!("{check}: NOT CHECKED")),
            "{printed}"
        );
        let left_out = one_device(ssh.port()) + &format!("left_out:\n  {check}: no nodes\n");
        let (passed, printed, _) = run_lab_test(test, left_out).await;
        assert!(passed, "{printed}");
    }
}

/// A script check that broke off has failed, and what was said on the way is
/// not in the record: only a check never made is "not checked".
#[tokio::test]
async fn a_script_check_that_breaks_off_is_a_failure_and_quotes_nothing() {
    let ssh = TestSshServer::start().await;
    let lab =
        || one_device(ssh.port()).replace("platform: other", "platform: ceos\n    definition: eos");
    // A program that is no Python: it cannot run the script.
    let not_python = std::env::current_exe().unwrap();
    for (test, python, result) in [
        ("lab_tunnel_ports", Some(not_python.as_path()), "failed"),
        ("lab_enrichment", Some(not_python.as_path()), "failed"),
        ("lab_tunnel_ports", None, "not checked"),
        ("lab_enrichment", None, "not checked"),
    ] {
        let (passed, printed, lines) = run_lab_test_with(test, lab(), python).await;
        assert!(!passed, "{printed}");
        let finding = &lines[1]["findings"][0];
        assert_eq!(finding["result"], result, "{test}: {printed}");
        assert_eq!(finding["why"].is_null(), python.is_some(), "{finding}");
    }
}

#[test]
fn left_out_names_a_check_and_gives_a_reason() {
    let device = one_device(22);
    let parse = |left_out: &str| Lab::parse(&format!("{device}{left_out}"), &env_with(&[]));
    for check in record::all_checks() {
        let lab = parse(&format!("left_out:\n  {check}: why\n")).unwrap();
        assert_eq!(lab.left_out[check], "why");
    }
    let error = parse("left_out:\n  tunnel port: typo\n").unwrap_err();
    assert!(error.contains("tunnel ports"), "{error}");
    let error = parse("left_out:\n  tunnel ports: ''\n").unwrap_err();
    assert!(error.contains("no reason"), "{error}");
}

/// One failure fails the check whatever passed beside it, and one device
/// checked is enough for a check the others have nothing for.
#[test]
fn a_check_passes_when_a_device_passed_and_none_failed() {
    let passed = || Finding::on("r1", Outcome::Passed(String::new()));
    let not_checked = || Finding::on("r2", Outcome::NotApplicable("no telnet".into()));
    let failed = || Finding::on("r3", Outcome::Failed("timed out".into()));
    assert_eq!(
        record::verdict("telnet", &[passed(), not_checked()]),
        Ok(())
    );
    let error = record::verdict("telnet", &[passed(), failed()]).unwrap_err();
    assert!(error.contains("r3: timed out"), "{error}");
    let error = record::verdict("telnet", &[not_checked()]).unwrap_err();
    assert!(error.contains("r2: no telnet"), "{error}");
    assert!(record::verdict("telnet", &[]).is_err());
}

/// The result file goes on a public ticket: no address and no password of
/// the lab, and nothing of a failure, whose reason can quote the device.
#[test]
fn the_record_holds_nothing_private_of_the_lab() {
    let mut lab = loopback_lab(22, None, Some(22));
    lab.jump_host.as_mut().unwrap().address = "lab.example.net".into();
    let temp = tempfile::TempDir::new().unwrap();
    let written = temp.path().join("record");
    let record = Record::at(Some(written.clone()), "files", &lab);
    record.findings(&[
        Finding::on(
            "r1",
            Outcome::NotApplicable(format!(
                "lab.example.net refused {} at 127.0.0.1\nsecond line",
                support::PASSWORD
            )),
        ),
        Finding::on("r2", Outcome::Failed("snmp-server community s3cret".into())),
    ]);
    let text = std::fs::read_to_string(written).unwrap();
    assert!(
        text.contains("[private] refused [private] at [private]"),
        "{text}"
    );
    for private in [
        "lab.example.net",
        "127.0.0.1",
        support::PASSWORD,
        "s3cret",
        "second line",
    ] {
        assert!(!text.contains(private), "{private}: {text}");
    }
}

/// The version in what each platform's `show version` prints.
#[test]
fn the_version_is_read_from_show_version() {
    for (platform, output, version) in [
        (
            "srlinux",
            "Hostname             : srl1\nSoftware Version     : v24.10.1\nBuild Number         : 492-gf8858c5836\n",
            "24.10.1",
        ),
        (
            "ceos",
            "Arista cEOSLab\nHardware version: \nSoftware image version: 4.36.0.1F-1234.43601F (engineering build)\nKernel version: 5.15\n",
            "4.36.0.1F-1234.43601F",
        ),
        (
            "frr",
            "FRRouting 10.2.1_git (frr1) on Linux(6.8.12).\n",
            "10.2.1_git",
        ),
        (
            "ios",
            "Cisco IOS XE Software, Version 17.03.08\nCisco IOS Software [Amsterdam], Virtual XE Software, Version 17.3.8, RELEASE SOFTWARE (fc3)\n",
            "17.03.08",
        ),
        (
            "nxos",
            "Cisco Nexus Operating System (NX-OS) Software\nSoftware\n  BIOS: version\n  NXOS: version 10.3(1) [Feature Release]\n",
            "10.3(1)",
        ),
        (
            "junos",
            "Hostname: cjunos1\nModel: ptx10002-36qdd\nJunos: 25.4R1.13-EVO\n",
            "25.4R1.13-EVO",
        ),
    ] {
        let text =
            format!("devices:\n  - name: r1\n    platform: {platform}\n    address: 192.0.2.1\n");
        let lab = Lab::parse(&text, &env_with(&[("ENODIX_LAB_PASSWORD", "x")])).unwrap();
        let device = &lab.devices[0];
        assert_eq!(device.version_in(output).as_deref(), Some(version));
        // The line ends as a terminal sends them.
        let output = output.replace('\n', "\r\n");
        assert_eq!(device.version_in(&output).as_deref(), Some(version));
        assert_eq!(device.version_in("% Invalid input"), None);
    }
}

#[test]
fn the_default_lab_file_is_used_when_present() {
    let temp = tempfile::TempDir::new().unwrap();
    let file = temp.path().join("lab.yaml");
    std::fs::write(&file, "devices: []\n").unwrap();
    assert_eq!(lab::locate(None, &file), Ok(Some(file.clone())));
}

#[test]
fn the_example_lab_file_parses_with_the_passwords_in_the_environment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lab/lab.example.yaml");
    let text = std::fs::read_to_string(path).unwrap();
    let lab = Lab::parse(
        &text,
        &env_with(&[
            ("ENODIX_LAB_SRL_PASSWORD", "srl secret"),
            ("ENODIX_LAB_CEOS_PASSWORD", "ceos secret"),
            ("ENODIX_LAB_PASSWORD", "frr secret"),
            ("ENODIX_LAB_CSR_PASSWORD", "csr secret"),
            ("ENODIX_LAB_JUNOS_PASSWORD", "junos secret"),
        ]),
    )
    .unwrap();
    // The legacy nodes (#82) and the login nodes (#85) of
    // lab/enodix-test.clab.yml: the topology's names and addresses, every
    // set and kind, the lab's own login; no address is both.
    let topology = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lab/enodix-test.clab.yml"),
    )
    .unwrap();
    assert_eq!(lab.legacy.len(), 9);
    for node in &lab.legacy {
        assert!(
            topology.contains(&format!("    {}:\n", node.name)),
            "{node:?}"
        );
        assert!(topology.contains(&node.address), "{node:?}");
        assert_eq!(node.username, "enodix");
        assert_eq!(node.password, "frr secret");
    }
    for set in ["group1", "gex1024", "gex2048", "dss", "aes128-cbc", "md5"] {
        let set: lab::legacy::LegacySet = serde_norway::from_str(set).unwrap();
        assert!(lab.legacy.iter().any(|node| node.set == set), "{set:?}");
    }
    let kinds: Vec<_> = lab.logins.iter().map(|node| node.kind).collect();
    assert_eq!(
        kinds,
        [
            LoginKind::PamOtp,
            LoginKind::PamExpired,
            LoginKind::TacacsOtp,
            LoginKind::JumpOtp
        ]
    );
    for node in &lab.logins {
        if node.kind != LoginKind::JumpOtp {
            assert!(topology.contains(&node.address), "{node:?}");
        }
        assert_eq!(node.password, "frr secret");
    }
    for node in &lab.logins {
        assert!(
            lab.legacy
                .iter()
                .all(|legacy| legacy.address != node.address),
            "{node:?}"
        );
    }
    let devices: Vec<(&str, Option<&str>)> = lab
        .devices
        .iter()
        .map(|d| (d.name.as_str(), d.password.as_deref()))
        .collect();
    assert_eq!(
        devices,
        [
            ("srl1", "srl secret"),
            ("ceos1", "ceos secret"),
            ("frr1", "frr secret"),
            ("frr1-vtysh", "frr secret"),
            ("csr1", "csr secret"),
            ("cjunos1", "junos secret"),
            ("ceos1-enable", "labuser"),
            ("csr1-enable", "labuser"),
        ]
        .map(|(name, password)| (name, Some(password)))
    );
    // The two second logins are there for the job checks only, with the
    // enable secret their device asks for.
    for device in &lab.devices[6..] {
        assert_eq!(device.username, "labuser");
        assert_eq!(device.enable_secret.as_deref(), Some("enodix-enable"));
    }
    let job_checks = [
        Check::Privilege,
        Check::Paging,
        Check::ConfigBackup,
        Check::SecondChannel,
    ];
    assert_eq!(lab.devices[7].only.as_deref(), Some(&job_checks[..]));
    // Enable mode over telnet needs an entry with both: cEOS's.
    let with_telnet = [&job_checks[..], &[Check::TelnetEnableAnswered]].concat();
    assert_eq!(lab.devices[6].only, Some(with_telnet));
    assert!(lab.devices[6].telnet_port.is_some() && lab.devices[6].telnet_address.is_some());
    assert!(lab.left_out.is_empty());
    assert!(lab.devices[..6]
        .iter()
        .all(|d| d.only.is_none() && d.enable_secret.is_none()));
    // Each device is checked against its built-in platform definition,
    // except FRR's root (a shell).
    let definitions: Vec<Option<&str>> = lab
        .devices
        .iter()
        .map(|d| d.definition.as_deref())
        .collect();
    assert_eq!(
        definitions,
        [
            Some("srlinux"),
            Some("eos"),
            None,
            Some("frr"),
            Some("ios"),
            Some("junos"),
            Some("eos"),
            Some("ios")
        ]
    );
    // cEOS and the CSR have the lab's login banners (both logins), the CSR
    // a motd too; the banner texts are the lab configs' (six lines each).
    let banners: Vec<(Option<usize>, Option<usize>)> = lab
        .devices
        .iter()
        .map(|d| {
            (
                d.login_banner.as_ref().map(Vec::len),
                d.motd.as_ref().map(Vec::len),
            )
        })
        .collect();
    assert_eq!(
        banners,
        [
            (None, None),
            (Some(6), None),
            (None, None),
            (None, None),
            (Some(6), Some(5)),
            (None, None),
            (Some(6), None),
            (Some(6), Some(5)),
        ]
    );
    for (device, config) in [(1, "ceos1.cfg"), (4, "csr1-banner.cfg")] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../lab/configs")
            .join(config);
        let config = std::fs::read_to_string(path).unwrap();
        let config = lab::banner_lines(&config);
        let banner = lab.devices[device].login_banner.as_ref().unwrap();
        assert!(
            config
                .windows(banner.len())
                .any(|lines| lines == &banner[..]),
            "the example's banner of {} is not the one in its config",
            lab.devices[device].name
        );
    }
    // The server logs in with this computer's SSH agent.
    let jump = lab.jump_host.unwrap();
    assert!(matches!(jump.auth, ProfileAuth::Agent { .. }));
}

#[test]
fn a_device_without_a_password_names_the_variable_to_set() {
    let text = "devices:\n  - name: r1\n    platform: frr\n    address: 192.0.2.1\n";
    let error = Lab::parse(text, &env_with(&[])).unwrap_err();
    assert!(error.contains("ENODIX_LAB_PASSWORD"), "{error}");

    let text = format!("{text}    password_env: R1_PASSWORD\n");
    let error = Lab::parse(&text, &env_with(&[])).unwrap_err();
    assert!(error.contains("R1_PASSWORD"), "{error}");
    let lab = Lab::parse(&text, &env_with(&[("R1_PASSWORD", "x")])).unwrap();
    assert_eq!(lab.devices[0].password.as_deref(), Some("x"));
}

#[test]
fn logins_use_the_agent_unless_a_password_is_given() {
    let text = "jump_host:
  address: 192.0.2.10
  username: root
devices:
  - name: r1
    platform: frr
    address: 192.0.2.1
    agent: true
";
    let lab = Lab::parse(text, &env_with(&[])).unwrap();
    assert!(matches!(
        lab.jump_host.unwrap().auth,
        ProfileAuth::Agent { .. }
    ));
    assert_eq!(lab.devices[0].password, None);

    let text = "jump_host:
  address: 192.0.2.10
  username: root
  password_env: JUMP
devices:
  - name: r1
    platform: frr
    address: 192.0.2.1
    agent: true
";
    let error = Lab::parse(text, &env_with(&[])).unwrap_err();
    assert!(error.contains("JUMP"), "{error}");
    let lab = Lab::parse(text, &env_with(&[("JUMP", "pw")])).unwrap();
    assert!(matches!(
        &lab.jump_host.unwrap().auth,
        ProfileAuth::Password { password } if password == "pw"
    ));

    let text = "devices:
  - name: r1
    platform: frr
    address: 192.0.2.1
    agent: true
    password_env: X
";
    let error = Lab::parse(text, &env_with(&[])).unwrap_err();
    assert!(error.contains("not both"), "{error}");
}

#[test]
fn mistakes_in_a_lab_file_are_refused() {
    let env = env_with(&[("ENODIX_LAB_PASSWORD", "x")]);
    let device = "devices:\n  - name: r1\n    address: 192.0.2.1\n";
    for (text, says) in [
        (format!("{device}    platform: frr\n    pasword: x\n"), "pasword"),
        (format!("{device}    platform: vyos\n"), "vyos"),
        (format!("{device}    platform: other\n"), "set `username`"),
        (
            format!("{device}    platform: other\n    username: u\n"),
            "set `prompt`",
        ),
        (
            format!("{device}    platform: frr\n    size_command: stty size\n    size_output: null\n    size_command_typo: 1\n"),
            "size_command_typo",
        ),
        ("devices: []\n".to_owned(), "no devices"),
        (
            "devices:\n  - name: _folder\n    platform: frr\n    address: 192.0.2.1\n".to_owned(),
            "reserved",
        ),
        (
            "devices:\n  - name: clab-server\n    platform: frr\n    address: 192.0.2.1\n"
                .to_owned(),
            "reserved",
        ),
        (
            "devices:\n  - name: r1\n    platform: frr\n    address: 'a b'\n".to_owned(),
            "bad address",
        ),
        (
            "devices:\n  - name: ../r1\n    platform: frr\n    address: 192.0.2.1\n".to_owned(),
            "device name",
        ),
    ] {
        let error = Lab::parse(&text, &env).unwrap_err();
        assert!(error.contains(says), "{text:?}: {error}");
    }
}

/// A lab file for the in-process servers, as platform `other`. Both
/// scripted devices understand `size` (the SSH shell prints the pty size,
/// the telnet device the last window size it was sent).
fn loopback_lab(ssh_port: u16, telnet_port: Option<u16>, jump_port: Option<u16>) -> Lab {
    let mut text = String::from("timeout: 10\n");
    if let Some(port) = jump_port {
        text += &format!(
            "jump_host:\n  address: 127.0.0.1\n  port: {port}\n  username: {}\n  password_env: LAB_JUMP\n",
            support::USERNAME
        );
    }
    text += &format!(
        "devices:
  - name: test-device
    platform: other
    address: 127.0.0.1
    port: {ssh_port}
    username: {user}
    password_env: LAB_DEVICE
    prompt: 'test-(ssh\\$|telnet>)'
    command: size
    expect: '(?m)^\\d+x\\d+$'
    large_command: lines 50000
    large_min_bytes: 500000
    size_command: size
    size_output: '{{cols}}x{{rows}}'
    exit: exit
",
        user = support::USERNAME
    );
    if let Some(port) = telnet_port {
        text += &format!("    telnet: {port}\n");
    }
    Lab::parse(
        &text,
        &env_with(&[
            ("LAB_DEVICE", support::PASSWORD),
            ("LAB_JUMP", support::PASSWORD),
        ]),
    )
    .unwrap()
}

#[tokio::test]
async fn every_check_passes_against_the_in_process_servers() {
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.serve_sftp(files.path());
    let telnet = TestTelnetServer::start().await;
    let run = LabRun::new(loopback_lab(ssh.port(), Some(telnet.port()), None)).unwrap();
    let failures = lab::run_checks(&run, ALL_CHECKS).await.failures;
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn every_check_passes_through_a_jump_host() {
    let server = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    device.serve_sftp(files.path());
    // Telnet is asked for, but it is not tunnelled, so it is not checked.
    let telnet_port = support::closed_port().await;
    let run = LabRun::new(loopback_lab(
        device.port(),
        Some(telnet_port),
        Some(server.port()),
    ))
    .unwrap();
    let failures = lab::run_checks(&run, ALL_CHECKS).await.failures;
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(server.forwarded() > 0, "nothing went through the jump host");
    let device = &run.lab.devices[0];
    let outcome = Check::Telnet.run(&run, device).await;
    assert!(
        matches!(&outcome, Outcome::NotApplicable(why) if why.contains("not tunnelled")),
        "{outcome:?}"
    );
}

/// The telnet job check's own workspace and job (#134), against the
/// in-process telnet device on the built-in `ios` platform: the lab helper
/// plans, logs in with the stored answers, enters enable and keeps the
/// configuration, as it does against a real device.
#[tokio::test]
async fn the_telnet_job_check_runs_against_the_in_process_device() {
    let ssh = TestSshServer::start().await;
    let telnet = TestTelnetServer::start().await;
    let mut lab = loopback_lab(ssh.port(), Some(telnet.port()), None);
    let device = &mut lab.devices[0];
    device.definition = Some("ios".into());
    device.enable_secret = Some(support::telnet::ENABLE_SECRET.into());
    device.config_end = Some(regex::Regex::new("^end$").unwrap());
    let run = LabRun::new(lab).unwrap();
    let outcome = Check::TelnetJob.run(&run, &run.lab.devices[0]).await;
    assert!(matches!(outcome, Outcome::Passed(_)), "{outcome:?}");
    assert_eq!(telnet.logins().len(), 1);
    assert_eq!(telnet.enables(), [support::telnet::ENABLE_SECRET]);
}

/// The telnet job check's password test (#134) on output as a cEOS lab
/// gives it: the echoed username and the configuration's `username` line
/// do not count as the password, a password equal to the username passes
/// with a note, and a password really shown fails.
#[test]
fn the_telnet_job_check_tells_the_password_from_the_username() {
    let output = "ceos1 login: labuser\nPassword:\nceos1>enable\nceos1#show running-config\nusername labuser secret sha512 $6$x\nend\nceos1#\n";
    // As on the lab: the image's admin login, password = username.
    let same = lab::password_shown(output, "labuser", "labuser").unwrap();
    assert!(
        same.contains("password equals the username: its absence cannot be checked"),
        "{same}"
    );
    // A password inside the username is not shown by the username.
    assert_eq!(lab::password_shown(output, "lab", "labuser").unwrap(), "");
    assert_eq!(
        lab::password_shown(output, "s3cret", "labuser").unwrap(),
        ""
    );
    let leaked = format!("{output}Password: s3cret\n");
    assert!(lab::password_shown(&leaked, "s3cret", "labuser").is_err());
    // A password that holds the username still counts wherever it shows.
    let leaked = format!("{output}labuser1\n");
    assert!(lab::password_shown(&leaked, "labuser1", "labuser").is_err());
}

#[tokio::test]
async fn telnet_behind_a_jump_host_is_checked_at_its_own_address() {
    // A lab reached through its server, whose telnet is published on an
    // address of its own (containerlab's `ports:`): telnet goes there
    // directly while SSH still goes through the jump host.
    let server = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    let telnet = TestTelnetServer::start().await;
    let mut lab = loopback_lab(device.port(), Some(telnet.port()), Some(server.port()));
    let text = "devices:\n  - name: d\n    platform: frr\n    address: 10.9.9.9\n    password: p\n    telnet: 2323\n    telnet_address: 192.0.2.1\n";
    let parsed = Lab::parse(text, &env_with(&[])).unwrap();
    assert_eq!(
        parsed.devices[0].telnet_address.as_deref(),
        Some("192.0.2.1")
    );
    lab.devices[0].telnet_address = Some("127.0.0.1".into());
    let run = LabRun::new(lab).unwrap();
    let outcome = Check::Telnet.run(&run, &run.lab.devices[0]).await;
    assert!(matches!(outcome, Outcome::Passed(_)), "{outcome:?}");
}

#[tokio::test]
async fn a_device_that_does_not_answer_as_expected_fails_the_check() {
    let ssh = TestSshServer::start().await;
    let mut lab = loopback_lab(ssh.port(), None, None);
    lab.timeout = Duration::from_secs(2);
    lab.devices[0].expect = regex::Regex::new("no such output").unwrap();
    let run = LabRun::new(lab).unwrap();
    let device = &run.lab.devices[0];
    let outcome = Check::LoginAndCommand.run(&run, device).await;
    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains("no such output")),
        "{outcome:?}"
    );
    let outcome = Check::SessionLog.run(&run, device).await;
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
}

#[tokio::test]
async fn an_unreachable_lab_device_fails_rather_than_passing() {
    let port = support::closed_port().await;
    let mut lab = loopback_lab(port, None, None);
    lab.timeout = Duration::from_secs(5);
    let run = LabRun::new(lab).unwrap();
    let failures = lab::run_checks(&run, &[Check::LoginAndCommand, Check::WrongPassword])
        .await
        .failures;
    assert_eq!(failures.len(), 2, "{failures:#?}");
}

/// What a folder holds, by name.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn the_files_check_moves_a_file_over_sftp_and_leaves_nothing_behind() {
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    std::fs::write(files.path().join("startup-config"), "hostname r1\n").unwrap();
    // What an earlier run that failed half way left behind is cleared.
    std::fs::write(files.path().join(lab::files::NAME), "old").unwrap();
    ssh.serve_sftp(files.path());
    let run = LabRun::new(loopback_lab(ssh.port(), None, None)).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    let Outcome::Passed(note) = &outcome else {
        panic!("{outcome:?}");
    };
    for said in ["SFTP", "uploaded", "downloaded", "renamed", "deleted"] {
        assert!(note.contains(said), "{note}");
    }
    assert_eq!(names_in(files.path()), ["startup-config"]);
}

/// A lab of one device as the built-in definition `definition` drives it
/// (its file folder, its hints), checked as lab platform `platform`.
fn files_lab(port: u16, platform: Platform, definition: &str) -> Lab {
    let mut lab = loopback_lab(port, None, None);
    lab.devices[0].platform = platform;
    lab.devices[0].definition = Some(definition.into());
    lab
}

#[tokio::test]
async fn the_files_check_falls_back_to_scp_on_a_device_without_sftp() {
    // As IOS-XE: the SFTP subsystem is accepted, its channel closed and
    // the connection with it; SCP serves `flash:` (the built-in
    // definition's file folder).
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.close_sftp_and_hang_up();
    ssh.serve_scp(files.path());
    // SCP cannot list: the check reads the file sent from `dir` (#689).
    let size = lab::files::SIZE;
    let name = lab::files::NAME;
    ssh.answer_command(
        "dir flash:",
        &format!(
            "Directory of flash:/\r\n\r\n   12  -rw-  {size}   Dec 25 2026 21:40:59 +00:00  {name}\r\n\r\n7897796608 bytes total (6785331200 bytes free)\r\n"
        ),
    );
    let run = LabRun::new(files_lab(ssh.port(), Platform::Ios, "ios")).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    let Outcome::Passed(note) = &outcome else {
        panic!("{outcome:?}");
    };
    for said in [
        "no SFTP",
        "SCP",
        "flash:",
        "fetched",
        "dir lists 1 entries in flash:",
    ] {
        assert!(note.contains(said), "{note}");
    }
    // The test server reads the command as a shell does: the quoted name
    // with a space goes and comes back.
    assert!(
        note.contains("enodix lab check.bin (sent quoted) went and came back"),
        "{note}"
    );
    // SCP cannot delete: the small files stay, under fixed names.
    assert_eq!(
        names_in(files.path()),
        [lab::files::SPACED, lab::files::NAME]
    );
    let kept = std::fs::metadata(files.path().join(lab::files::NAME)).unwrap();
    assert_eq!(kept.len(), lab::files::SIZE as u64);
}

#[tokio::test]
async fn a_device_with_scp_turned_off_is_not_checked_and_names_what_to_paste() {
    // IOS before `ip scp server enable`.
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.close_sftp_and_hang_up();
    ssh.serve_scp(files.path());
    ssh.scp_quirk(ScpQuirk::AdministrativelyDisabled);
    let run = LabRun::new(files_lab(ssh.port(), Platform::Ios, "ios")).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    let Outcome::NotApplicable(why) = &outcome else {
        panic!("{outcome:?}");
    };
    for said in [
        "Administratively disabled",
        "ip scp server enable",
        "lab/configs/csr1-files.cfg",
    ] {
        assert!(why.contains(said), "{why}");
    }
    // The first line goes into the public result file: not the device's words.
    let public = why.lines().next().unwrap();
    assert!(!public.contains("Administratively disabled"), "{public}");
}

#[tokio::test]
async fn a_junos_device_without_its_sftp_server_is_not_checked_and_names_what_to_paste() {
    // A stock Junos: the SFTP subsystem is refused, SCP works.
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.refuse_sftp();
    ssh.serve_scp(files.path());
    let run = LabRun::new(files_lab(ssh.port(), Platform::Junos, "junos")).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    let Outcome::NotApplicable(why) = &outcome else {
        panic!("{outcome:?}");
    };
    for said in [
        "set system services ssh sftp-server",
        "lab/configs/cjunos1-files.set",
    ] {
        assert!(why.contains(said), "{why}");
    }
    assert_eq!(names_in(files.path()), [] as [&str; 0], "nothing was sent");
}

#[tokio::test]
async fn a_device_that_should_offer_sftp_and_offers_none_fails_the_files_check() {
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.close_sftp_at_once();
    ssh.serve_scp(files.path());
    let run = LabRun::new(files_lab(ssh.port(), Platform::Ceos, "eos")).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains("SFTP")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_device_that_refuses_scp_in_its_own_words_fails_the_files_check_with_them() {
    // cEOS below privilege 15: no SFTP for the account, and SCP answers a
    // plain line. Not a setting the lab's files turn on: a failure.
    let ssh = TestSshServer::start().await;
    let files = tempfile::TempDir::new().unwrap();
    ssh.close_sftp_at_once();
    ssh.serve_scp(files.path());
    ssh.scp_quirk(ScpQuirk::PlainText);
    let run = LabRun::new(files_lab(ssh.port(), Platform::Ios, "ios")).unwrap();

    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;

    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains(support::scp::PLAIN_TEXT_REFUSAL.trim())),
        "{outcome:?}"
    );
}

/// A lab of one device-mode server (`r1`, unprivileged until `enable`),
/// checked against the built-in EOS definition.
fn device_lab(port: u16) -> Lab {
    let text = format!(
        "timeout: 10
devices:
  - name: r1
    platform: other
    definition: eos
    address: 127.0.0.1
    port: {port}
    username: {user}
    password_env: LAB_DEVICE
    enable_secret_env: LAB_ENABLE
    prompt: 'r1[>#]'
    command: show hostname
    expect: r1
    exit: exit
    paging_command: lines 300
    paging_on: terminal length 24
    privilege_check: show hostname
    privilege_expect: '(?m)^r1# show hostname'
    config_end: '^end$'
",
        user = support::USERNAME
    );
    Lab::parse(
        &text,
        &env_with(&[
            ("LAB_DEVICE", support::PASSWORD),
            ("LAB_ENABLE", support::ENABLE_SECRET),
        ]),
    )
    .unwrap()
}

const PLATFORM_CHECKS: &[Check] = &[
    Check::Paging,
    Check::Pager,
    Check::ConfigBackup,
    Check::Privilege,
    Check::SecondChannel,
];

#[tokio::test]
async fn the_platform_checks_pass_against_a_device_mode_server() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    let run = LabRun::new(device_lab(device.port())).unwrap();
    let device_entry = &run.lab.devices[0];
    for check in PLATFORM_CHECKS {
        let outcome = check.run(&run, device_entry).await;
        assert!(
            matches!(outcome, Outcome::Passed(_)),
            "{check:?}: {outcome:?}"
        );
    }
    let outcome = Check::SecondChannel.run(&run, device_entry).await;
    assert!(
        matches!(&outcome, Outcome::Passed(note) if note.contains("second channel accepted")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_device_refusing_a_second_channel_is_reported_and_still_backed_up() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    device.refuse_second_channel();
    let run = LabRun::new(device_lab(device.port())).unwrap();
    let outcome = Check::SecondChannel.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::Passed(note) if note.contains("REFUSED")),
        "{outcome:?}"
    );
}

/// An entry with an enable secret is there to show the question answered:
/// the check says the device asked, and that a wrong secret fails the host.
#[tokio::test]
async fn the_privilege_check_shows_the_enable_secret_asked_for_and_a_wrong_one_refused() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    let run = LabRun::new(device_lab(device.port())).unwrap();
    let outcome = Check::Privilege.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::Passed(note)
            if note.contains("asked for the enable secret")
                && note.contains("a wrong one was refused")),
        "{outcome:?}"
    );
}

/// A login that is privileged already is never asked, so an enable secret
/// in its entry would prove nothing: the check fails rather than pass.
#[tokio::test]
async fn an_enable_secret_the_device_never_asks_for_fails_the_privilege_check() {
    let device = TestSshServer::start_device("r1").await;
    let run = LabRun::new(device_lab(device.port())).unwrap();
    let outcome = Check::Privilege.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains("asked for no password")),
        "{outcome:?}"
    );
}

#[test]
fn an_entry_can_name_the_checks_made_on_it() {
    let text = "devices:\n  - name: r1\n    platform: ceos\n    address: 192.0.2.1\n    password: p\n    checks: [privileged mode, config backup]\n";
    let lab = Lab::parse(text, &env_with(&[])).unwrap();
    assert_eq!(
        lab.devices[0].only.as_deref(),
        Some(&[Check::Privilege, Check::ConfigBackup][..])
    );
    let all = Lab::parse(
        &text.replace("    checks: [privileged mode, config backup]\n", ""),
        &env_with(&[]),
    )
    .unwrap();
    assert_eq!(all.devices[0].only, None);
    // A name the suite does not know is refused, with the names it does.
    let error = Lab::parse(
        &text.replace("config backup", "config backups"),
        &env_with(&[]),
    )
    .unwrap_err();
    assert!(
        error.contains("\"config backups\"") && error.contains("paging off"),
        "{error}"
    );
}

#[tokio::test]
async fn checks_an_entry_does_not_name_are_not_made_on_it() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    let mut lab = device_lab(device.port());
    lab.devices[0].only = Some(vec![Check::Privilege]);
    let run = LabRun::new(lab).unwrap();
    let results = lab::run_checks(&run, ALL_CHECKS).await;
    assert!(results.failures.is_empty(), "{:#?}", results.failures);
    assert_eq!(results.checked, 1);
    let outcome = Check::Files.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::NotApplicable(why) if why.contains("`checks`")),
        "{outcome:?}"
    );
}

/// A login banner as awkward as the lab's: several lines, one ending in
/// `#`, one in `>`, "Password:" inside a sentence.
const AWKWARD_BANNER: &str = "\
*******************************************
  LAB - authorised users only
  Questions go to the NOC queue #
  Contact: Network Operations <noc@example.net>
  Never type your Password: into a chat window.
*******************************************
";

/// A message of the day the shell shows before its prompt.
const MOTD: &str = "== notice ==\r\nQuote the change ticket as CHG#\r\n";

/// `lab` with the awkward banner and the motd expected of its device.
fn with_banners(mut lab: Lab, motd: bool) -> Lab {
    lab.devices[0].login_banner = Some(lab::banner_lines(AWKWARD_BANNER));
    if motd {
        lab.devices[0].motd = Some(lab::banner_lines(MOTD));
    }
    lab
}

#[test]
fn a_lab_entry_states_its_banners_as_text() {
    let text = "devices:
  - name: r1
    platform: ios
    address: 192.0.2.1
    password: p
    login_banner: |
      ****
        Ask the NOC #

      ****
    motd: \"notice\\n\"
";
    let lab = Lab::parse(text, &env_with(&[])).unwrap();
    assert_eq!(
        lab.devices[0].login_banner.as_deref(),
        Some(&["****".to_owned(), "Ask the NOC #".into(), "****".into()][..])
    );
    assert_eq!(
        lab.devices[0].motd.as_deref(),
        Some(&["notice".to_owned()][..])
    );
    let error = Lab::parse(
        &text.replace("motd: \"notice\\n\"", "motd: \"  \""),
        &env_with(&[]),
    )
    .unwrap_err();
    assert!(error.contains("`motd` has no text"), "{error}");
}

#[tokio::test]
async fn the_login_banner_check_sees_the_banner_only_with_the_option() {
    let ssh = TestSshServer::start().await;
    ssh.quirks().auth_banner(AWKWARD_BANNER);
    ssh.quirks().output_before_shell(MOTD.as_bytes());
    let run = LabRun::new(with_banners(loopback_lab(ssh.port(), None, None), true)).unwrap();

    let outcome = Check::LoginBanner.run(&run, &run.lab.devices[0]).await;

    let Outcome::Passed(note) = &outcome else {
        panic!("{outcome:?}");
    };
    for said in [
        "with login_banner: 6 banner lines shown, then the motd",
        "without login_banner: none of it shown, the motd shown",
    ] {
        assert!(note.contains(said), "{note}");
    }
}

#[tokio::test]
async fn the_login_banner_check_passes_through_a_jump_host() {
    let server = TestSshServer::start().await;
    let device = TestSshServer::start().await;
    device.quirks().auth_banner(AWKWARD_BANNER);
    let run = LabRun::new(with_banners(
        loopback_lab(device.port(), None, Some(server.port())),
        false,
    ))
    .unwrap();
    let outcome = Check::LoginBanner.run(&run, &run.lab.devices[0]).await;
    assert!(matches!(outcome, Outcome::Passed(_)), "{outcome:?}");
}

#[tokio::test]
async fn a_device_without_the_expected_banner_fails_the_login_banner_check() {
    let ssh = TestSshServer::start().await;
    let mut lab = with_banners(loopback_lab(ssh.port(), None, None), false);
    lab.timeout = Duration::from_secs(5);
    let run = LabRun::new(lab).unwrap();
    let outcome = Check::LoginBanner.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains("not shown whole")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_banner_shown_without_the_option_fails_the_login_banner_check() {
    // The banner's text in the shell's output, as a device printing it
    // there: a session without the option shows it, which the check is
    // there to catch.
    let ssh = TestSshServer::start().await;
    ssh.quirks().auth_banner(AWKWARD_BANNER);
    ssh.quirks()
        .output_before_shell(AWKWARD_BANNER.replace('\n', "\r\n").as_bytes());
    let run = LabRun::new(with_banners(loopback_lab(ssh.port(), None, None), false)).unwrap();
    let outcome = Check::LoginBanner.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::Failed(why) if why.contains("without login_banner")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn an_entry_without_banners_is_not_checked_for_one() {
    let ssh = TestSshServer::start().await;
    let run = LabRun::new(loopback_lab(ssh.port(), None, None)).unwrap();
    let outcome = Check::LoginBanner.run(&run, &run.lab.devices[0]).await;
    assert!(
        matches!(&outcome, Outcome::NotApplicable(why) if why.contains("login_banner")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn the_config_backup_check_passes_with_a_login_banner_and_keeps_none() {
    let device = TestSshServer::start_unprivileged_device("r1").await;
    device.quirks().auth_banner(AWKWARD_BANNER);
    let mut lab = device_lab(device.port());
    lab.devices[0].login_banner = Some(lab::banner_lines(AWKWARD_BANNER));
    let run = LabRun::new(lab).unwrap();
    let outcome = Check::ConfigBackup.run(&run, &run.lab.devices[0]).await;
    assert!(matches!(outcome, Outcome::Passed(_)), "{outcome:?}");
}

// The legacy SSH nodes' check (#82) against in-process servers limited to
// the same sets, so its logic is tested without a lab.

fn legacy_lab(port: u16, set: &str) -> Lab {
    let text = format!(
        "timeout: 10
legacy_nodes:
  - name: old-node
    set: {set}
    address: 127.0.0.1
    port: {port}
    username: {user}
    password_env: LAB_DEVICE
",
        user = support::USERNAME
    );
    Lab::parse(&text, &env_with(&[("LAB_DEVICE", support::PASSWORD)])).unwrap()
}

async fn legacy_outcome(port: u16, set: &str) -> Outcome {
    let run = LabRun::new(legacy_lab(port, set)).unwrap();
    lab::legacy::check(&run, &run.lab.legacy[0]).await
}

fn passed(outcome: Outcome) -> String {
    match outcome {
        Outcome::Passed(note) => note,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_legacy_check_passes_a_node_limited_to_group1_and_its_set() {
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: vec![kex::DH_G1_SHA1].into(),
        key: vec![Algorithm::Rsa { hash: None }].into(),
        cipher: vec![cipher::TRIPLE_DES_CBC].into(),
        mac: vec![mac::HMAC_SHA1].into(),
        ..Preferred::default()
    })
    .await;

    let note = passed(legacy_outcome(server.port(), "group1").await);

    for said in [
        "diffie-hellman-group1-sha1",
        "ssh-rsa",
        "3des-cbc",
        "hmac-sha1",
    ] {
        assert!(note.contains(said), "{note}");
    }
}

#[tokio::test]
async fn the_legacy_check_passes_a_node_with_only_a_dss_host_key() {
    let server = TestSshServer::start_with_algorithms(Preferred {
        key: vec![Algorithm::Dsa].into(),
        ..Preferred::default()
    })
    .await;

    let note = passed(legacy_outcome(server.port(), "dss").await);

    assert!(note.contains("legacy: ssh-dss"), "{note}");
}

#[tokio::test]
async fn the_legacy_check_passes_a_node_with_only_aes128_cbc() {
    let server = TestSshServer::start_with_algorithms(Preferred {
        cipher: vec![cipher::AES_128_CBC].into(),
        ..Preferred::default()
    })
    .await;

    let note = passed(legacy_outcome(server.port(), "aes128-cbc").await);

    assert!(note.contains("legacy: aes128-cbc"), "{note}");
}

#[tokio::test]
async fn the_legacy_check_fails_a_node_that_is_not_limited_to_its_set() {
    // A modern server is no `dss` node: it connects with the switch off.
    let server = TestSshServer::start().await;

    let Outcome::Failed(why) = legacy_outcome(server.port(), "dss").await else {
        panic!("a modern server passed as a dss node");
    };

    assert!(why.contains("connected with legacy crypto off"), "{why}");
}

#[tokio::test]
async fn the_legacy_check_fails_a_node_of_another_set() {
    // Only aes128-cbc, checked as a `dss` node: the failure is about the
    // cipher.
    let server = TestSshServer::start_with_algorithms(Preferred {
        cipher: vec![cipher::AES_128_CBC].into(),
        ..Preferred::default()
    })
    .await;

    let Outcome::Failed(why) = legacy_outcome(server.port(), "dss").await else {
        panic!("an aes128-cbc server passed as a dss node");
    };

    assert!(why.contains("is about cipher, expected host-key"), "{why}");
}

#[tokio::test]
async fn the_legacy_check_expects_the_md5_node_to_fail_either_way_and_offers_the_system_client() {
    let device = FakeDevice::start(Offer {
        kex: vec![
            "curve25519-sha256@libssh.org".into(),
            "ecdh-sha2-nistp256".into(),
        ],
        host_key: vec!["ssh-ed25519".into()],
        cipher: vec!["aes256-ctr".into()],
        mac: vec!["hmac-md5".into()],
    })
    .await;

    let note = passed(legacy_outcome(device.port(), "md5").await);

    assert!(note.contains("system ssh client"), "{note}");
}

#[tokio::test]
async fn the_legacy_check_fails_a_node_the_switch_would_help_as_md5() {
    // A SHA-1 MAC: the switch helps, so it is no md5 node.
    let server = TestSshServer::start_with_algorithms(Preferred {
        mac: vec![mac::HMAC_SHA1].into(),
        cipher: vec![cipher::AES_128_CTR].into(),
        ..Preferred::default()
    })
    .await;

    let Outcome::Failed(why) = legacy_outcome(server.port(), "md5").await else {
        panic!("a SHA-1 MAC server passed as an md5 node");
    };

    assert!(why.contains("hmac-md5"), "{why}");
}

#[test]
fn the_legacy_nodes_of_the_lab_file_are_read_and_checked_for_mistakes() {
    let env = env_with(&[("ENODIX_LAB_PASSWORD", "pw")]);
    let text = "legacy_nodes:
  - name: a
    set: gex2048
    address: 172.20.30.23
  - name: b
    set: aes128-cbc
    address: 172.20.30.25
    port: 2222
    username: someone
";
    let lab = Lab::parse(text, &env).unwrap();
    assert!(lab.devices.is_empty());
    assert_eq!(lab.legacy.len(), 2);
    assert_eq!(lab.legacy[0].username, "enodix");
    assert_eq!(lab.legacy[0].password, "pw");
    assert_eq!(lab.legacy[0].port, 22);
    assert_eq!(lab.legacy[1].port, 2222);
    assert_eq!(lab.legacy[1].username, "someone");

    let node = |name: &str, set: &str, extra: &str| {
        format!("legacy_nodes:\n  - name: {name}\n    set: {set}\n    address: x\n{extra}")
    };
    for (text, said) in [
        (node("a", "nope", ""), "nope"),
        (node("_a", "dss", ""), "reserved"),
        (
            format!(
                "{}{}",
                node("a", "dss", ""),
                "  - name: A\n    set: dss\n    address: y\n"
            ),
            "twice",
        ),
        (node("a", "dss", "    colour: red\n"), "colour"),
    ] {
        let error = Lab::parse(&text, &env).unwrap_err();
        assert!(error.contains(said), "{error}");
    }
    let error = Lab::parse(&node("a", "dss", ""), &env_with(&[])).unwrap_err();
    assert!(error.contains("ENODIX_LAB_PASSWORD"), "{error}");
}

#[test]
fn a_lab_file_with_nothing_to_check_is_refused() {
    let error = Lab::parse("timeout: 5\n", &env_with(&[])).unwrap_err();
    assert!(error.contains("no devices"), "{error}");
}

// The check of logins that ask a question (#85) against in-process servers
// that ask the same, so its logic is tested without a lab. The core's own
// behaviour (two questions, an expired password, a jump host that asks, a
// job naming the question) is in `ssh_login.rs`, `jump_hosts.rs` and
// `jobs.rs`; these test the lab check's own logic.

const FIXED_CODE: &str = support::ONE_TIME_CODE;

fn login_lab(nodes: &str) -> Lab {
    let text = format!("timeout: 10\nlogin_nodes:\n{nodes}");
    Lab::parse(&text, &env_with(&[("LAB_DEVICE", support::PASSWORD)])).unwrap()
}

fn login_node(name: &str, kind: &str, port: u16, user: &str, extra: &str) -> String {
    format!(
        "  - name: {name}
    kind: {kind}
    address: 127.0.0.1
    port: {port}
    username: {user}
    password_env: LAB_DEVICE
{extra}"
    )
}

fn fixed_code() -> String {
    format!("    code: \"{FIXED_CODE}\"\n")
}

async fn login_outcomes(nodes: &str) -> Vec<Outcome> {
    let run = LabRun::new(login_lab(nodes)).unwrap();
    let mut outcomes = Vec::new();
    for node in &run.lab.logins {
        outcomes.push(lab::logins::check(&run, node).await);
    }
    outcomes
}

fn passed_note(outcome: &Outcome) -> &str {
    match outcome {
        Outcome::Passed(note) => note,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_login_check_passes_a_node_asking_a_code_and_makes_one_attempt_per_login() {
    let server = TestSshServer::start().await;
    let nodes = login_node(
        "otp",
        "pam-otp",
        server.port(),
        support::OTP_USERNAME,
        &fixed_code(),
    );

    let outcomes = login_outcomes(&nodes).await;

    let note = passed_note(&outcomes[0]);
    assert!(note.contains("Verification code"), "{note}");
    assert!(note.contains("never answers"), "{note}");
    // The right code, the wrong one, the right one again, the job: one
    // question each, and no retry after the wrong code.
    assert_eq!(server.quirks().interactive_attempts(), 4, "{note}");
}

#[tokio::test]
async fn the_login_check_fails_a_node_that_asks_no_code() {
    let server = TestSshServer::start().await;
    let nodes = login_node(
        "plain",
        "pam-otp",
        server.port(),
        support::USERNAME,
        &fixed_code(),
    );

    let outcomes = login_outcomes(&nodes).await;

    let Outcome::Failed(why) = &outcomes[0] else {
        panic!("{:?}", outcomes[0]);
    };
    assert!(why.contains("without showing"), "{why}");
}

#[tokio::test]
async fn the_login_check_fails_when_the_code_is_wrong() {
    let server = TestSshServer::start().await;
    let nodes = login_node(
        "otp",
        "pam-otp",
        server.port(),
        support::OTP_USERNAME,
        "    code: \"111111\"\n",
    );

    let outcomes = login_outcomes(&nodes).await;

    let Outcome::Failed(why) = &outcomes[0] else {
        panic!("{:?}", outcomes[0]);
    };
    assert!(why.contains("did not log in"), "{why}");
}

#[tokio::test]
async fn the_login_check_shows_an_expired_password_and_answers_nothing() {
    let server = TestSshServer::start().await;
    let nodes = login_node(
        "old",
        "pam-expired",
        server.port(),
        support::EXPIRED_USERNAME,
        "",
    );

    let outcomes = login_outcomes(&nodes).await;

    let note = passed_note(&outcomes[0]);
    assert!(note.contains("New password"), "{note}");
    assert!(note.contains("never answers"), "{note}");
    // The request for a new password was left to the user: the check
    // answered nothing, so the server never saw a new password.
    assert!(server.quirks().interactive_attempts() >= 1);
}

#[tokio::test]
async fn the_login_check_fails_an_account_whose_password_has_not_expired() {
    let server = TestSshServer::start().await;
    let nodes = login_node("fine", "pam-expired", server.port(), support::USERNAME, "");

    let outcomes = login_outcomes(&nodes).await;

    assert!(matches!(&outcomes[0], Outcome::Failed(why) if why.contains("no word")));
}

#[tokio::test]
async fn the_login_check_passes_a_device_behind_a_jump_host_that_asks_a_code() {
    let gate = TestSshServer::start().await;
    let router = TestSshServer::start_device("edge1").await;
    let nodes = format!(
        "{}{}",
        login_node(
            "gate",
            "pam-otp",
            gate.port(),
            support::OTP_USERNAME,
            &fixed_code(),
        ),
        login_node(
            "inner",
            "jump-otp",
            router.port(),
            support::USERNAME,
            "    via: gate\n",
        )
    );

    let outcomes = login_outcomes(&nodes).await;

    passed_note(&outcomes[0]);
    let note = passed_note(&outcomes[1]);
    assert!(note.contains("Jump host gate.yaml"), "{note}");
    assert!(note.contains("never answers"), "{note}");
    assert!(gate.forwarded() >= 1, "{note}");
}

#[test]
fn the_login_nodes_of_the_lab_file_are_read_and_checked_for_mistakes() {
    let env = env_with(&[("ENODIX_LAB_PASSWORD", "pw")]);
    let text = "login_nodes:
  - name: a
    kind: pam-otp
    address: 172.20.30.31
  - name: b
    kind: tacacs-otp
    address: 172.20.30.41
    otp_secret: JBSWY3DPEHPK3PXP
  - name: c
    kind: jump-otp
    address: 172.20.30.13
    via: a
";
    let lab = Lab::parse(text, &env).unwrap();
    assert!(lab.devices.is_empty());
    assert_eq!(lab.logins.len(), 3);
    assert_eq!(lab.logins[0].username, "otp");
    assert_eq!(lab.logins[0].password, "pw");
    assert_eq!(lab.logins[0].port, 22);
    assert_eq!(lab.logins[1].username, "enodixtac");
    assert_eq!(lab.logins[1].platform, "eos");
    assert_eq!(
        lab.logins[0].code,
        lab::logins::Code::Totp(lab::logins::LAB_SECRET.into())
    );
    assert_eq!(
        lab.logins[1].code,
        lab::logins::Code::Totp("JBSWY3DPEHPK3PXP".into())
    );
    // Behind a login node, the same code, asked of the jump host.
    assert_eq!(lab.logins[2].code, lab.logins[0].code);
    assert_eq!(lab.logins[2].via.as_deref(), Some("a"));

    let node = |kind: &str, extra: &str| {
        format!("login_nodes:\n  - name: a\n    kind: {kind}\n    address: x\n{extra}")
    };
    for (text, said) in [
        (node("nope", ""), "nope"),
        (node("pam-otp", "    colour: red\n"), "colour"),
        (
            node(
                "pam-otp",
                "    code: \"1\"\n    otp_secret: AAAAAAAAAAAAAAAA\n",
            ),
            "`code` or `otp_secret`",
        ),
        (node("pam-otp", "    otp_secret: not-base32!\n"), "base32"),
        (node("pam-otp", "    via: b\n"), "only jump-otp"),
        (node("jump-otp", ""), "needs `via`"),
        (node("jump-otp", "    via: zz\n"), "no login node"),
        (
            format!(
                "{}{}",
                node("pam-otp", ""),
                "  - name: A\n    kind: pam-expired\n    address: y\n"
            ),
            "twice",
        ),
        (
            "login_nodes:\n  - name: _a\n    kind: pam-otp\n    address: x\n".into(),
            "reserved",
        ),
    ] {
        let error = Lab::parse(&text, &env).unwrap_err();
        assert!(error.contains(said), "{said}: {error}");
    }
    let error = Lab::parse(&node("pam-otp", ""), &env_with(&[])).unwrap_err();
    assert!(error.contains("ENODIX_LAB_PASSWORD"), "{error}");
}

#[test]
fn a_lab_file_with_login_nodes_only_is_accepted() {
    let lab = Lab::parse(
        "login_nodes:\n  - name: a\n    kind: pam-expired\n    address: x\n    password: pw\n",
        &env_with(&[]),
    )
    .unwrap();
    assert!(lab.devices.is_empty());
    assert_eq!(lab.logins[0].username, "expired");
}
