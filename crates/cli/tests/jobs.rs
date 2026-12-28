//! The headless binary's `run` and `backup` (#159): a saved job or a config
//! backup through the core's job engine, with nobody to ask. The built
//! binary runs against a temporary workspace and data folder; logins come
//! from the core's credential agent served in this test process, as the
//! running app serves them. A minimal device ([`Device`]: a password login,
//! a shell with the prompt `<hostname># `, `terminal length`,
//! `show running-config`, `echo` and a guarded `clear ip bgp *`) stands in
//! for the hosts; the hosts use the built-in `frr` platform.
//!
//! What is checked is what a user sees: the exit status, the summary, the
//! run and the config versions where the app would list them, the commands
//! the device received, and the known hosts left as they were.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use closed_port::closed_port;
use enodix_core::approvals::{Approvals, FileJobKey};
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::{
    vault_file, AgentAccess, AgentEndpoint, AgentServer, CredentialProfile, CredentialStore,
    KdfParams, MemoryStore, ProfileAuth, StoreContents, Vault,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::HostState;
use enodix_core::known_hosts::KnownHosts;
use enodix_core::preferences::Preferences;
use enodix_core::session::{
    remembers_key_passphrases, SessionEvent, SessionManager, SessionTarget, SshTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use serde_json::Value;
use syslog::{kinds, SyslogServer};
use tempfile::TempDir;

#[path = "support/closed_port.rs"]
mod closed_port;
/// Whether there is a keychain to test against, and the sweep of what
/// killed test processes left in Credential Manager.
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../core/tests/support/keychain.rs"]
mod keychain_support;
#[path = "../../core/tests/support/old_runs.rs"]
mod old_runs;
#[path = "../../core/tests/support/syslog.rs"]
mod syslog;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const SCOPE: &str = "cli-jobs-test";
/// The device's host key (the core's RSA test fixture's public key), as
/// the app would have trusted it.
const DEVICE_KEY: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQCZkcvfK8OMup2sAEnf8XDRIomHqI2xAUiqsv9r8XwTcQgtU4YYl/Y3tBJFjUpEciAeo/RWWi0xY0uSJsDR03BTm8hl9Xt6mEYc4WFIdM/iWRiq/Bvsctze/g0eDf72MSneiB8VS5VLn5fEoHofnjSsMgYaoFNlAea+fGHcPXvCoP104XhU6TCpUOGvlvUaNEDWmzkENTFlrgiofSEU+Esc7HzgpBtsfpRaURx1kjjzzcVx6dTT5wliue5Iaw1d/sKL57L2GcN/Z4V8K17U6jXlzp/m56/v95yZJpeGZ4Pk5dbaVN30wqXBLzpMsWFeR4KBBjB3yE3x6b4CFpUnTfSn";

/// The private half of [`DEVICE_KEY`], not encrypted.
const CLIENT_KEY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/tests/fixtures/keys/rsa_client"
);

struct Setup {
    _temp: TempDir,
    workspace: PathBuf,
    data: PathBuf,
}

impl Setup {
    /// A workspace with `files` (path, text) and an id, and an empty data
    /// folder.
    fn new(files: &[(&str, String)]) -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
        for (path, text) in files {
            let file = workspace.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        Self {
            _temp: temp,
            workspace,
            data,
        }
    }

    fn ws(&self) -> &str {
        self.workspace.to_str().unwrap()
    }

    /// Runs the binary with `args` after the command and the workspace.
    fn run(&self, command: &str, args: &[&str]) -> Output {
        let mut all = vec![command, self.ws()];
        all.extend_from_slice(args);
        self.command(&all).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BINARY);
        command
            .arg("--test-run")
            .args(args)
            .env("ENODIX_DATA_DIR", &self.data)
            .env("ENODIX_KEYCHAIN_PREFIX", "enodix-test-jobs-never-used")
            .env_remove("ENODIX_JOB_TARGETS");
        without_terminal(&mut command);
        command
    }

    /// Serves the profile `lab` (the device's login) as the running app
    /// would.
    fn serve(&self) -> AgentServer {
        self.serve_password("s3cret")
    }

    /// The same, with `password` in the profile.
    fn serve_password(&self, password: &str) -> AgentServer {
        let store = MemoryStore::new();
        store
            .put(
                SCOPE,
                &CredentialProfile {
                    name: "lab".into(),
                    username: "admin".into(),
                    auth: ProfileAuth::Password {
                        password: password.into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        self.serve_store(Arc::new(store))
    }

    /// Serves the profiles of `store` as the running app would.
    fn serve_store(&self, store: Arc<MemoryStore>) -> AgentServer {
        AgentServer::start(
            AgentEndpoint::for_data_folder(&self.data),
            store,
            approving(SCOPE),
        )
        .unwrap()
    }

    /// Trusts `key` for 127.0.0.1 at each of `ports`, as the app would.
    fn trust(&self, key: &str, ports: &[u16]) {
        let lines: String = ports
            .iter()
            .map(|port| format!("[127.0.0.1]:{port} {key}\n"))
            .collect();
        fs::write(self.known_hosts(), lines).unwrap();
    }

    fn known_hosts(&self) -> PathBuf {
        self.data.join("known_hosts")
    }

    /// The workspace's kept runs, newest first, as the app lists them.
    fn runs(&self) -> Vec<enodix_core::job::results::StoredRun> {
        RunStore::new(self.data.join("jobs"))
            .list(SCOPE)
            .unwrap()
            .runs
    }

    /// How many config versions the app's history has for `host`.
    fn versions(&self, host: &str) -> usize {
        ConfigStore::new(self.data.join("configs"))
            .versions(SCOPE, &HostId::new(host))
            .map(|versions| versions.len())
            .unwrap_or(0)
    }
}

/// A host file for `device`.
fn host(device: &Device, extra: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\n{extra}",
        device.port
    )
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("not JSON ({error}): {}\n{}", stdout(output), stderr(output))
    })
}

/// The JSON summary's entry for the host `id`.
fn entry<'a>(summary: &'a Value, list: &str, id: &str) -> &'a Value {
    summary[list]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("{id} not in {list}: {summary:#}"))
}

#[test]
fn a_backup_keeps_its_run_and_the_versions_where_the_app_lists_them() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&device, "")),
        ("Other/r3.yaml", host(&device, "")),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let known_hosts = fs::read(setup.known_hosts()).unwrap();
    let _app = setup.serve();

    let output = setup.run("backup", &["--folder", "site", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(summary["format"], 1);
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["job"], Value::Null);
    assert_eq!(summary["step"]["kind"], "configBackup");
    // The folder as the workspace writes it.
    assert_eq!(summary["target"]["path"], "Site");
    for id in ["Site/r1.yaml", "Site/r2.yaml"] {
        let host = entry(&summary, "hosts", id);
        assert_eq!(host["state"]["kind"], "done", "{summary:#}");
        assert_eq!(host["backup"]["kind"], "saved", "{summary:#}");
        assert_eq!(setup.versions(id), 1);
    }
    assert_eq!(summary["hosts"].as_array().unwrap().len(), 2);
    assert_eq!(setup.versions("Other/r3.yaml"), 0);

    // The run, as the app's Jobs view lists it.
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(summary["run"], runs[0].id.as_str());
    assert!(runs[0].ended.is_some());
    assert!(runs[0]
        .hosts
        .iter()
        .all(|host| host.state == HostState::Done));

    // Again, as text: the same configuration is unchanged.
    let output = setup.run("backup", &["--folder", "Site"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Ran the config backup on 2 hosts"), "{text}");
    assert!(text.contains("unchanged since"), "{text}");
    assert_eq!(setup.versions("Site/r1.yaml"), 1);
    assert_eq!(setup.runs().len(), 2);

    // Nothing was trusted on the way.
    assert_eq!(fs::read(setup.known_hosts()).unwrap(), known_hosts);
}

/// The hosts behind one jump host share a login to it (#125), unless the
/// app's preference is that each logs in for itself.
#[test]
fn a_run_logs_in_to_a_jump_host_once_unless_told_not_to_share() {
    for (share, logins) in [(true, 1), (false, 3)] {
        let bastion = Device::start("bastion");
        let device = Device::start("r1");
        let behind = host(&device, "jump_host: bastion.yaml\n");
        let setup = Setup::new(&[
            ("bastion.yaml", host(&bastion, "")),
            ("Site/r1.yaml", behind.clone()),
            ("Site/r2.yaml", behind.clone()),
            ("Site/r3.yaml", behind),
        ]);
        setup.trust(DEVICE_KEY, &[bastion.port, device.port]);
        let preferences = Preferences {
            share_jump_hosts: share,
            ..Default::default()
        };
        preferences.save(&setup.data).unwrap();
        let _app = setup.serve();
        let output = setup.run("backup", &["--folder", "Site"]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(device.logins(), 3);
        assert_eq!(bastion.logins(), logins);
    }
}

#[test]
fn a_saved_job_runs_on_its_target_or_within_the_limit() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&device, "")),
        ("Other/r3.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello from the job\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();

    let output = setup.run("run", &["greet", "--host", "Site/r2.yaml"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Ran the saved job \"Greet\" on 1 host"),
        "{text}"
    );
    assert!(text.contains("done      r2 (Site/r2.yaml)"), "{text}");
    assert_eq!(device.received("echo hello from the job"), 1);
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].hosts.len(), 1);
    assert_eq!(runs[0].hosts[0].id, HostId::new("Site/r2.yaml"));
    assert_eq!(runs[0].saved_job.as_deref(), Some("Greet"));

    // Without a limit: the job's own target.
    let output = setup.run("run", &["Greet", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(summary["job"], "Greet");
    assert_eq!(summary["hosts"].as_array().unwrap().len(), 2);
    assert_eq!(device.received("echo hello from the job"), 3);

    // A limit wider than the job: still only the job's hosts.
    let output = setup.run("run", &["Greet", "--folder", "", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["hosts"].as_array().unwrap().len(), 2);
    // A limit that leaves none of its hosts, or names one there is not.
    let output = setup.run("run", &["Greet", "--host", "Other/r3.yaml"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output)
            .contains("none of the hosts of the saved job \"Greet\" is within the limit"),
        "{}",
        stderr(&output)
    );
    let output = setup.run("run", &["Greet", "--host", "Elsewhere.yaml"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(device.received("echo hello from the job"), 5);
}

#[test]
fn a_host_that_fails_makes_the_exit_status_1_and_the_others_still_run() {
    let device = Device::start("r1");
    let broken = Device::start_broken("r2");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&broken, "")),
        (
            "_snippets.yaml",
            "Hello: echo hello
"
            .into(),
        ),
        (
            "_jobs.yaml",
            "Greet:
  snippet: Hello
  folder: Site
"
            .into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port, broken.port]);
    let _app = setup.serve();

    let output = setup.run("run", &["Greet", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("1 of 2 hosts did not finish"),
        "{}",
        stderr(&output)
    );
    let summary = json(&output);
    assert_eq!(summary["ok"], false);
    let failed = entry(&summary, "hosts", "Site/r2.yaml");
    assert_eq!(failed["state"]["kind"], "failed", "{summary:#}");
    assert!(
        failed["state"]["reason"]
            .as_str()
            .unwrap()
            .contains("Unknown command"),
        "{summary:#}"
    );
    assert_eq!(
        entry(&summary, "hosts", "Site/r1.yaml")["state"]["kind"],
        "done"
    );
    // Kept, failure and all.
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0]
        .hosts
        .iter()
        .any(|host| matches!(host.state, HostState::Failed { .. })));
}

/// A site of three hosts, all of them `device`, and the saved job `Greet`.
fn three_hosts(device: &Device) -> Setup {
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(device, "")),
        ("Site/r2.yaml", host(device, "")),
        ("Site/r3.yaml", host(device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    setup
}

/// How many hosts of the summary are in the state `kind`.
fn count(summary: &Value, kind: &str) -> usize {
    let hosts = summary["hosts"].as_array().unwrap();
    hosts
        .iter()
        .filter(|host| host["state"]["kind"] == kind)
        .count()
}

/// #488: a password one host refuses is not sent to the others, which are
/// shown as not tried; `--go-on-anyway` tries them all.
#[test]
fn a_password_one_host_refuses_is_not_sent_to_the_others() {
    let device = Device::start("r1");
    let setup = three_hosts(&device);
    let _app = setup.serve_password("last month's");

    let output = setup.run("run", &["Greet", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(device.refused(), 1);
    let summary = json(&output);
    assert_eq!(count(&summary, "failed"), 1, "{summary:#}");
    assert_eq!(count(&summary, "notTried"), 2, "{summary:#}");
    let hosts = summary["hosts"].as_array().unwrap();
    let name = |kind: &str| {
        let host = hosts.iter().find(|host| host["state"]["kind"] == kind);
        host.unwrap()
    };
    assert_eq!(
        name("notTried")["state"]["reason"],
        format!(
            "{} refused the password",
            name("failed")["name"].as_str().unwrap()
        )
    );

    let output = setup.run("run", &["Greet"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(device.refused(), 2);
    let text = stdout(&output);
    assert!(text.contains("not tried"), "{text}");
    assert!(text.contains("--go-on-anyway logs in to every"), "{text}");

    let output = setup.run("run", &["Greet", "--go-on-anyway", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(count(&json(&output), "failed"), 3);
    assert_eq!(device.refused(), 5);

    // Not for a schedule, which nobody watches.
    let refused = setup.run(
        "run",
        &[
            "Greet",
            "--go-on-anyway",
            "--scheduled",
            "Nightly",
            "--expect-digest",
            "0",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        stderr(&refused).contains("--go-on-anyway is for a run somebody watches"),
        "{}",
        stderr(&refused)
    );
}

#[test]
fn production_hosts_run_only_with_the_production_switch() {
    let device = Device::start("r1");
    let production = Device::start("p1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        (
            "Site/p1.yaml",
            host(&production, "environment: production\n"),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port, production.port]);
    let _app = setup.serve();

    // Hosts left out make a status of their own (#362): a scheduler never
    // reads a backup that missed hosts as a success.
    let output = setup.run("backup", &["--json"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("1 host was left out"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("--allow-skipped"));
    let summary = json(&output);
    assert_eq!(summary["ok"], true, "{summary:#}");
    let skipped = entry(&summary, "skipped", "Site/p1.yaml");
    assert_eq!(skipped["reason"]["kind"], "production");
    assert!(
        skipped["message"]
            .as_str()
            .unwrap()
            .contains("marked production"),
        "{summary:#}"
    );
    assert_eq!(summary["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(production.logins(), 0);
    assert_eq!(setup.versions("Site/p1.yaml"), 0);
    // Kept as skipped in the run.
    assert_eq!(setup.runs()[0].skipped.len(), 1);

    // Accepted: status 0, the same summary.
    let output = setup.run("backup", &["--allow-skipped", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["skipped"].as_array().unwrap().len(), 1);
    assert_eq!(production.logins(), 0);
    // A dry run is not a run: it shows the hosts left out, status 0.
    let output = setup.run("backup", &["--plan"]);
    assert!(output.status.success(), "{}", stderr(&output));
    // --allow-skipped does not cover a host that failed or nothing to run.
    let output = setup.run("backup", &["--allow-skipped", "--host", "Site/p1.yaml"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));

    // As text, with the way to run them.
    let output = setup.run("backup", &["--host", "Site/p1.yaml"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("--production runs them"));
    assert!(stderr(&output).contains("no host can run"));
    assert_eq!(production.logins(), 0);

    let output = setup.run("backup", &["--production", "--host", "Site/p1.yaml"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(setup.versions("Site/p1.yaml"), 1);
}

#[test]
fn guarded_lines_are_sent_only_with_their_switch() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Reset: clear ip bgp *\n".into()),
        (
            "_jobs.yaml",
            "Reset:\n  snippet: Reset\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();

    let output = setup.run("run", &["Reset", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    let skipped = entry(&summary, "skipped", "Site/r1.yaml");
    assert_eq!(skipped["reason"]["kind"], "guarded", "{summary:#}");
    assert_eq!(skipped["reason"]["lines"][0], "clear ip bgp *");
    assert_eq!(summary["run"], Value::Null);
    assert_eq!(summary["error"], "no host can run");
    assert_eq!(device.received("clear ip bgp *"), 0);
    assert!(setup.runs().is_empty());

    // The yes to guarded lines is only taken for a plan someone looked at.
    let output = setup.run("run", &["Reset", "--confirm-guarded"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("--expect-digest"),
        "{}",
        stderr(&output)
    );

    // The dry run: what would be sent, guarded lines marked, its digest;
    // nothing connected to, nothing kept.
    let output = setup.run("run", &["Reset", "--plan", "--confirm-guarded", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let plan = json(&output);
    assert_eq!(
        fields(&plan),
        [
            "digest",
            "format",
            "hosts",
            "job",
            "parallel",
            "skipped",
            "step",
            "target",
            "workspace"
        ]
    );
    assert_eq!(plan["parallel"], 10);
    let host = entry(&plan, "hosts", "Site/r1.yaml");
    assert_eq!(fields(host), ["address", "guarded", "id", "lines", "name"]);
    assert_eq!(host["guarded"][0], "clear ip bgp *");
    assert!(host["lines"]
        .as_array()
        .unwrap()
        .contains(&Value::from("clear ip bgp *")));
    let digest = plan["digest"].as_str().unwrap().to_string();
    assert_eq!(device.logins(), 0);
    assert!(setup.runs().is_empty());
    let text = stdout(&setup.run("run", &["Reset", "--plan", "--confirm-guarded"]));
    assert!(text.contains("> clear ip bgp *  (guarded)"), "{text}");
    assert!(text.contains(", 10 at a time (nothing"), "{text}");
    assert!(
        text.contains(&format!("--expect-digest {digest}")),
        "{text}"
    );

    let output = setup.run(
        "run",
        &["Reset", "--confirm-guarded", "--expect-digest", &digest],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(device.received("clear ip bgp *"), 1);

    // A teammate edits the snippet: the scheduled line no longer runs it.
    fs::write(
        setup.workspace.join("_snippets.yaml"),
        "Reset: reload
",
    )
    .unwrap();
    let output = setup.run(
        "run",
        &[
            "Reset",
            "--confirm-guarded",
            "--expect-digest",
            &digest,
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let said = stderr(&output);
    assert!(
        said.contains(&format!("expected digest {digest}, now ")),
        "{said}"
    );
    assert_eq!(fields(&json(&output)), ["error", "format"]);
    assert_eq!(device.received("reload"), 0);
    assert_eq!(setup.runs().len(), 1);
}

/// The names of a JSON object's fields, sorted.
fn fields(value: &Value) -> Vec<&str> {
    let mut fields: Vec<&str> = value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value:#}"))
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    fields
}

/// The JSON's field names and the core values in it are a contract (the
/// Python bridge and scripts read them): a rename in the core breaks this.
#[test]
fn the_json_summary_s_fields_are_a_contract() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        (
            "Site/p1.yaml",
            host(
                &device,
                "environment: production
",
            ),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();

    let output = setup.run("backup", &["--allow-skipped", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(
        fields(&summary),
        [
            "digest",
            "format",
            "hosts",
            "job",
            "ok",
            "run",
            "skipped",
            "step",
            "target",
            "workspace"
        ]
    );
    assert_eq!(fields(&summary["workspace"]), ["id", "root"]);
    assert_eq!(summary["step"], serde_json::json!({"kind": "configBackup"}));
    assert_eq!(
        summary["target"],
        serde_json::json!({"kind": "folder", "path": ""})
    );
    let host = entry(&summary, "hosts", "Site/r1.yaml");
    assert_eq!(fields(host), ["backup", "id", "name", "state"]);
    assert_eq!(host["state"], serde_json::json!({"kind": "done"}));
    assert_eq!(fields(&host["backup"]), ["kind", "version"]);
    assert_eq!(host["backup"]["kind"], "saved");
    let skipped = entry(&summary, "skipped", "Site/p1.yaml");
    assert_eq!(fields(skipped), ["id", "message", "name", "reason"]);
    assert_eq!(skipped["reason"], serde_json::json!({"kind": "production"}));

    // A failure before the summary is JSON too, with the same exit status.
    let output = setup.run("backup", &["--folder", "Nowhere", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let error = json(&output);
    assert_eq!(fields(&error), ["error", "format"]);
    assert!(error["error"].as_str().unwrap().contains("Nowhere"));
    let output = setup.run("backup", &["--json", "extra"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fields(&json(&output)), ["error", "format"]);
}

/// A git store that cannot be used fails the run's exit status, though
/// every configuration was kept; the kept run says so too (#532).
#[test]
fn a_git_store_that_fails_makes_the_exit_status_1() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("Site/r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    // A file where the repository should be: never a usable repository.
    let not_a_folder = setup.data.join("not-a-folder");
    fs::write(
        &not_a_folder,
        "a file
",
    )
    .unwrap();
    fs::write(
        setup.data.join("preferences.yaml"),
        format!(
            "config_git_repository: '{}'
",
            not_a_folder.display()
        ),
    )
    .unwrap();
    let _app = setup.serve();

    let output = setup.run("backup", &["--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(summary["ok"], false);
    assert_eq!(summary["git"]["kind"], "failed", "{summary:#}");
    assert_eq!(
        entry(&summary, "hosts", "Site/r1.yaml")["state"]["kind"],
        "done"
    );
    assert!(
        stderr(&output).contains("the git store failed"),
        "{}",
        stderr(&output)
    );
    let runs = setup.runs();
    assert_eq!(
        serde_json::to_value(&runs[0].git_store).unwrap(),
        summary["git"]
    );
    assert_eq!(setup.versions("Site/r1.yaml"), 1);
}

/// Nobody can be asked here whether a folder inside another git repository
/// is meant: the run says so, and commits once the app was told yes.
#[test]
fn a_git_store_inside_another_repository_is_refused_until_the_app_allowed_it() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("Site/r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let folder = setup.data.join("work").join("configs");
    fs::create_dir_all(&folder).unwrap();
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .arg("-C")
            .arg(setup.data.join("work"))
            .args(args)
            .output();
        done.is_ok_and(|done| done.status.success())
    };
    if !git(&["init", "-q"]) {
        eprintln!("skipped: git is not on the PATH");
        return;
    }
    for (key, value) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        assert!(git(&["config", key, value]));
    }
    fs::write(
        setup.data.join("preferences.yaml"),
        format!("config_git_repository: '{}'\n", folder.display()),
    )
    .unwrap();
    let _app = setup.serve();

    let output = setup.run("backup", &["--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    let reason = summary["git"]["reason"].as_str().unwrap();
    assert!(reason.contains("allow it in the app"), "{reason}");
    assert!(!folder.join("Site").exists());

    let store = ConfigStore::new(setup.data.join("configs"))
        .with_approvals(Approvals::in_data_folder(&setup.data));
    let shown = store.outer_repository(&folder).unwrap().unwrap();
    store
        .approve_outer_repository(&shown.folder, &shown.repository)
        .unwrap();
    let output = setup.run("backup", &["--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(json(&output)["git"]["kind"], "committed");
    assert!(folder.join("Site").join("r1.cfg").exists());
}

#[test]
fn an_untrusted_or_changed_host_key_fails_the_host_and_is_never_trusted() {
    let device = Device::start("r1");
    let stranger = Device::start("r9");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r9.yaml", host(&stranger, "")),
    ]);
    // r9's port is not trusted at all.
    setup.trust(DEVICE_KEY, &[device.port]);
    let known_hosts = fs::read(setup.known_hosts()).unwrap();
    let _app = setup.serve();

    let output = setup.run("backup", &["--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(
        entry(&summary, "hosts", "Site/r1.yaml")["state"]["kind"],
        "done"
    );
    let refused = entry(&summary, "hosts", "Site/r9.yaml");
    assert_eq!(refused["state"]["kind"], "failed");
    let reason = refused["state"]["reason"].as_str().unwrap();
    assert!(reason.contains("host key"), "{reason}");
    assert_eq!(stranger.logins(), 0);
    assert_eq!(fs::read(setup.known_hosts()).unwrap(), known_hosts);

    // A key that changed: the app trusted another one for the address.
    setup.trust(&other_key(), &[device.port]);
    let known_hosts = fs::read(setup.known_hosts()).unwrap();
    let output = setup.run("backup", &["--host", "Site/r1.yaml", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    let refused = entry(&summary, "hosts", "Site/r1.yaml");
    assert_eq!(refused["state"]["kind"], "failed");
    let reason = refused["state"]["reason"].as_str().unwrap();
    assert!(reason.contains("host key"), "{reason}");
    assert_eq!(device.logins(), 1, "only the first run logged in");
    assert_eq!(fs::read(setup.known_hosts()).unwrap(), known_hosts);
}

#[test]
fn a_snippet_with_steps_runs_its_steps_through_the_same_engine() {
    let device = Device::start("r1");
    let broken = Device::start_broken("r2");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&broken, "")),
        (
            "_snippets.yaml",
            "Save:\n  steps:\n    - send: echo saving now\n      capture:\n        word: /(saving)/\n    - send: echo {{word}} done\n"
                .into(),
        ),
        (
            "_jobs.yaml",
            "Save:\n  snippet: Save\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port, broken.port]);
    let _app = setup.serve();

    // The dry run shows each step, as the app's pre-flight does.
    let output = setup.run("run", &["Save", "--plan", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let plan = json(&output);
    let lines = entry(&plan, "hosts", "Site/r1.yaml")["lines"].clone();
    assert!(
        lines.as_array().unwrap().iter().any(|line| line
            .as_str()
            .unwrap()
            .starts_with("2. Send \u{201c}echo {{word}} done\u{201d}")),
        "{plan:#}"
    );
    assert_eq!(device.logins(), 0);

    // The run: the value kept on the device fills the next line; the host
    // whose device does not know the command fails at that step, the other
    // is done, and the run is kept.
    let output = setup.run("run", &["Save", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(
        entry(&summary, "hosts", "Site/r1.yaml")["state"]["kind"],
        "done",
        "{summary:#}"
    );
    let failed = entry(&summary, "hosts", "Site/r2.yaml");
    let reason = failed["state"]["reason"].as_str().unwrap();
    assert!(reason.starts_with("Stopped at step 1"), "{reason}");
    assert!(reason.contains("Unknown command"), "{reason}");
    assert_eq!(device.received("echo saving now"), 1);
    assert_eq!(device.received("echo saving done"), 1);
    assert_eq!(broken.received("echo saving now"), 1);
    assert_eq!(broken.received("echo saving done"), 0);
    assert_eq!(setup.runs().len(), 1);

    // The digest a scheduled run expects covers every step's wait: a
    // changed timeout, or a changed prompt pattern the steps wait for,
    // is refused before anything connects.
    let digest = plan["digest"].as_str().unwrap().to_string();
    let logins = device.logins();
    let refused = |setup: &Setup| {
        let output = setup.run("run", &["Save", "--expect-digest", &digest]);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("expected digest"),
            "{}",
            stderr(&output)
        );
    };
    fs::write(
        setup.workspace.join("_snippets.yaml"),
        "Save:\n  timeout: 7\n  steps:\n    - send: echo saving now\n      capture:\n        word: /(saving)/\n    - send: echo {{word}} done\n",
    )
    .unwrap();
    refused(&setup);
    fs::write(
        setup.workspace.join("_snippets.yaml"),
        "Save:\n  steps:\n    - send: echo saving now\n      capture:\n        word: /(saving)/\n    - send: echo {{word}} done\n",
    )
    .unwrap();
    fs::write(
        setup.workspace.join("_platforms.yaml"),
        "frr:\n  prompt: 'r1#'\n",
    )
    .unwrap();
    refused(&setup);
    assert_eq!(device.logins(), logins);
    assert_eq!(setup.runs().len(), 1);
}

/// What a workspace or a device says cannot act on the terminal: hidden
/// characters are written out. The JSON has them as they are.
#[test]
fn hidden_characters_are_written_out_for_a_person() {
    let device = Device::start("r1");
    let named = "name: \"r1\\u202E\\e[2J\"\n";
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, named)),
        (
            "_snippets.yaml",
            "Say: \"echo a\\u202Eb C:\\\\Temp\"\n".into(),
        ),
        (
            "_jobs.yaml",
            "Say:\n  snippet: Say\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let hidden = ['\u{1b}', '\u{202e}'];

    let text = stdout(&setup.run("run", &["Say", "--plan"]));
    assert!(text.contains(r"> echo a\u{202e}b C:\Temp"), "{text}");
    assert!(text.contains(r"r1\u{202e}"), "{text}");
    assert!(!text.contains(hidden), "{text:?}");
    let plan = json(&setup.run("run", &["Say", "--plan", "--json"]));
    let planned = entry(&plan, "hosts", "Site/r1.yaml");
    assert!(planned["lines"]
        .as_array()
        .unwrap()
        .contains(&Value::from("echo a\u{202e}b C:\\Temp")));

    let text = stdout(&setup.run("run", &["Say"]));
    assert!(!text.contains(hidden), "{text:?}");
    let refused = setup.run("run", &["No\u{202e}ne"]);
    assert!(!stderr(&refused).contains(hidden), "{}", stderr(&refused));
}

/// The dry run of a job that moves a file says what goes where.
#[test]
fn the_plan_of_a_fetch_says_from_where_and_into_which_folder() {
    let fetched = TempDir::new().unwrap();
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        (
            "_jobs.yaml",
            format!(
                "Get:\n  fetch_file: /etc/frr/frr.conf\n  into: '{}'\n  folder: Site\n",
                fetched.path().display()
            ),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let workspace = Workspace::open(&setup.workspace).unwrap();
    let key = FileJobKey::of(&workspace, workspace.saved_job("Get").unwrap()).unwrap();
    Approvals::in_data_folder(&setup.data)
        .approve_file_job(&workspace, "Get", &key.digest())
        .unwrap();
    let output = setup.run("run", &["Get", "--plan"]);
    let text = stdout(&output);
    assert!(
        text.contains("fetches /etc/frr/frr.conf into "),
        "{text}\n{}",
        stderr(&output)
    );
}

#[test]
fn a_step_s_line_with_a_control_character_is_never_sent_even_unattended() {
    // r1's value wipes the line at Ctrl-U and leaves the guarded `clear ip
    // bgp *`, which the guard would not see in the line as written (#342):
    // r1 is left out, with no `--confirm-guarded` that could let it run.
    let device = Device::start("r1");
    let fine = Device::start("r2");
    let setup = Setup::new(&[
        (
            "Site/r1.yaml",
            host(&device, "custom:\n  x: \"hi\\u0015clear ip bgp *\"\n"),
        ),
        ("Site/r2.yaml", host(&fine, "custom:\n  x: hello\n")),
        (
            "_snippets.yaml",
            "Say:\n  steps:\n    - send: echo {{custom.x}}\n".into(),
        ),
        (
            "_jobs.yaml",
            "Say:\n  snippet: Say\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port, fine.port]);
    let _app = setup.serve();

    let left_out = |summary: &Value| {
        let skipped = entry(summary, "skipped", "Site/r1.yaml");
        assert_eq!(skipped["reason"]["kind"], "steps", "{summary:#}");
        let error = skipped["reason"]["error"].as_str().unwrap();
        assert!(error.contains("{{custom.x}}"), "{error}");
        assert!(error.contains("^U (U+0015)"), "{error}");
        assert!(!error.contains("clear ip bgp"), "{error}");
    };
    // The dry run says so, and has nothing guarded to confirm.
    let output = setup.run("run", &["Say", "--plan", "--confirm-guarded", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let plan = json(&output);
    left_out(&plan);
    assert_eq!(
        entry(&plan, "hosts", "Site/r2.yaml")["guarded"],
        Value::Array(Vec::new()),
        "{plan:#}"
    );
    let digest = plan["digest"].as_str().unwrap().to_string();
    // Even with the yes to guarded lines, r1 is left out; r2 runs.
    let output = setup.run(
        "run",
        &[
            "Say",
            "--confirm-guarded",
            "--expect-digest",
            &digest,
            "--json",
        ],
    );
    // r1 left out: status 3 (#362), whatever r2 did.
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let summary = json(&output);
    left_out(&summary);
    assert_eq!(
        entry(&summary, "hosts", "Site/r2.yaml")["state"]["kind"],
        "done",
        "{summary:#}"
    );
    assert!(fine.received("echo hello") >= 1);
    assert_eq!(device.logins(), 0);
    assert_eq!(device.received("clear ip bgp *"), 0);
}

#[test]
fn a_vault_nobody_can_unlock_here_is_refused() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("Site/r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    drop(
        Vault::create_with(
            &vault_file(&setup.data),
            "password",
            KdfParams {
                memory_kib: 8 * 1024,
                iterations: 1,
                parallelism: 1,
            },
            StoreContents::default(),
        )
        .unwrap(),
    );
    // No app runs, and there is no terminal to ask on.
    let output = setup.run("backup", &[]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("vault"), "{}", stderr(&output));
    assert_eq!(device.logins(), 0);
    assert!(setup.runs().is_empty());
}

#[test]
fn what_it_refuses_before_running_anything() {
    let setup = Setup::new(&[
        ("Site/r1.yaml", "address: 127.0.0.1\nplatform: frr\n".into()),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    // Logins would come from the app (never the keychain here).
    let _app = setup.serve();
    let usage = |args: &[&str], message: &str| {
        let output = setup.command(args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains(message),
            "{args:?}: {}",
            stderr(&output)
        );
    };
    let ws = setup.ws();
    usage(&["run", ws], "no saved job given");
    usage(&["run"], "no workspace folder given");
    usage(&["backup", ws, "extra"], "unexpected argument");
    usage(&["backup", ws, "--json=yes"], "--json takes no value");
    usage(
        &["backup", ws, "--allow-skipped=yes"],
        "--allow-skipped takes no value",
    );
    usage(
        &["backup", ws, "--allow-skipped", "--allow-skipped"],
        "given twice",
    );
    usage(
        &["backup", ws, "--production", "--production"],
        "given twice",
    );
    usage(&["backup", ws, "--everything"], "unknown option");
    // A schedule pins the plan reviewed (#329).
    usage(
        &["backup", ws, "--scheduled", "Nightly"],
        "needs --expect-digest",
    );
    usage(
        &["backup", ws, "--scheduled", "Nightly", "--plan"],
        "not for --plan",
    );
    usage(
        &["backup", ws, "--scheduled", " ", "--expect-digest", "00"],
        "the schedule's name",
    );
    usage(&["backup", ws, "--scheduled"], "--scheduled");
    usage(
        &[
            "backup",
            ws,
            "--scheduled",
            "Nightly",
            "--scheduled=Hourly",
            "--expect-digest",
            "00",
        ],
        "--scheduled given twice",
    );
    usage(&["backup", ws, "--due", "02:00"], "needs --scheduled");
    usage(
        &[
            "backup",
            ws,
            "--scheduled=Nightly",
            "--expect-digest=00",
            "--due=two",
        ],
        "is not when a schedule is due",
    );
    let long = "x".repeat(101);
    for name in [
        "Night\u{7}ly",
        "Night\nly",
        "\u{1b}[31mNightly",
        long.as_str(),
    ] {
        usage(
            &["backup", ws, "--scheduled", name, "--expect-digest", "00"],
            "1 to 100 characters, none of them a control character",
        );
    }
    usage(
        &["run", ws, "Greet", "--folder", "Site", "--host", "x"],
        "only one of",
    );

    let error = |args: &[&str], message: &str| {
        let output = setup.command(args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains(message),
            "{args:?}: {}",
            stderr(&output)
        );
    };
    error(&["run", ws, "Nothing"], "Nothing");
    error(&["backup", ws, "--folder", "Nowhere"], "Nowhere");
    // From a script job: never.
    let output = setup
        .command(&["backup", ws])
        .env("ENODIX_JOB_TARGETS", setup.data.join("targets.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("a script job cannot run jobs"));

    // A workspace the app never opened has no id: nothing is written into
    // it to make one.
    fs::remove_file(setup.workspace.join("_workspace.yaml")).unwrap();
    error(&["backup", ws], "has no workspace id yet");
    assert!(!setup.workspace.join("_workspace.yaml").exists());
    assert!(!setup.data.join("jobs").exists());
}

/// A vault at `setup`'s data folder, locked (nobody types its password).
fn make_vault(setup: &Setup) {
    drop(
        Vault::create_with(
            &vault_file(&setup.data),
            "password",
            KdfParams {
                memory_kib: 8 * 1024,
                iterations: 1,
                parallelism: 1,
            },
            StoreContents::default(),
        )
        .unwrap(),
    );
}

/// A scheduled run (#329) never asks anyone: with its logins in the vault
/// it runs nothing, even with the app running and saying yes to every
/// question, and is kept as a run that did not run, naming its schedule
/// and why, with exit status 5.
#[test]
fn a_scheduled_run_whose_logins_are_in_the_vault_is_kept_as_not_run() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    make_vault(&setup);
    // The app runs (its vault unlocked) and would say yes: never asked.
    let _app = setup.serve();
    let digest = "0".repeat(64);

    let output = setup.run(
        "backup",
        &[
            "--folder",
            "site",
            "--scheduled",
            "Nightly backup",
            "--expect-digest",
            &digest,
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(summary["schedule"], "Nightly backup");
    assert_eq!(summary["digest"], Value::Null);
    assert_eq!(summary["ok"], false);
    assert_eq!(summary["hosts"], serde_json::json!([]));
    let reason = summary["not_run"].as_str().unwrap();
    assert!(reason.contains("vault"), "{reason}");
    assert!(
        stderr(&output).contains("did not run"),
        "{}",
        stderr(&output)
    );
    assert_eq!(device.logins(), 0);

    // Kept where the app lists its runs, ended, with what it would have run.
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(summary["run"], run.id.as_str());
    assert_eq!(run.schedule.as_deref(), Some("Nightly backup"));
    assert_eq!(run.not_run.as_deref(), Some(reason));
    assert!(run.ended.is_some());
    assert!(run.hosts.is_empty());
    assert_eq!(
        serde_json::to_value(&run.target).unwrap(),
        serde_json::json!({"kind": "folder", "path": "Site"})
    );

    // A saved job, as text: the job's own target and step.
    let output = setup.run(
        "run",
        &["Greet", "--scheduled", "Hourly", "--expect-digest", &digest],
    );
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Did not run the saved job \"Greet\" (schedule \"Hourly\")"),
        "{text}"
    );
    let runs = setup.runs();
    assert_eq!(runs.len(), 2);
    let run = runs
        .iter()
        .find(|run| run.schedule.as_deref() == Some("Hourly"))
        .unwrap();
    assert_eq!(run.saved_job.as_deref(), Some("Greet"));
    assert_eq!(
        serde_json::to_value(&run.step).unwrap()["kind"],
        "snippet",
        "{run:?}"
    );
    assert_eq!(device.logins(), 0);
}

/// A run that starts long after its schedule's time (a systemd timer whose
/// computer slept through it) runs nothing and is kept saying so (#543); one
/// in time goes on (here to the next reason not to run, the vault).
#[test]
fn a_scheduled_run_that_starts_long_after_its_time_is_kept_as_not_run() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    make_vault(&setup);
    let digest = "0".repeat(64);
    let not_run = |due: &str| {
        let due = format!("--due={due}");
        let output = setup.run(
            "run",
            &[
                "Greet",
                "--scheduled=Nightly",
                &due,
                "--expect-digest",
                &digest,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
        json(&output)["not_run"].as_str().unwrap().to_string()
    };

    // Three days ago, whatever this computer's time zone (1970-01-01 was a
    // Thursday).
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / (24 * 60 * 60);
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][((days - 3) % 7) as usize];
    let late = not_run(&format!("{weekday} 12:00"));
    assert!(late.contains("too late: it was due at"), "{late}");
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].schedule.as_deref(), Some("Nightly"));
    assert_eq!(runs[0].saved_job.as_deref(), Some("Greet"));
    assert_eq!(runs[0].not_run.as_deref(), Some(late.as_str()));

    // Every ten minutes: never more than ten late.
    let times: Vec<String> = (0..24 * 6)
        .map(|n| format!("{:02}:{:02}", n / 6, n % 6 * 10))
        .collect();
    let in_time = not_run(&times.join(","));
    assert!(in_time.contains("vault"), "{in_time}");
    assert_eq!(device.logins(), 0);
}

/// The runs older than the app's preference keeps go with a run started
/// here too, as schedules add them with the app closed (#510); a plan, which
/// changes nothing, deletes none.
#[test]
fn a_run_deletes_the_runs_older_than_the_preference_keeps() {
    use enodix_core::job::{JobStep, JobTarget};

    let setup = Setup::new(&[]);
    make_vault(&setup);
    let store = RunStore::new(setup.data.join("jobs")).with_schedule("Nightly");
    let target = JobTarget::Folder { path: "".into() };
    let old = store
        .keep_not_run(SCOPE, &target, &JobStep::ConfigBackup, None, "long ago")
        .unwrap();
    let run = store.run(SCOPE, &old).unwrap();
    let file = store.root().join(SCOPE).join(&old).join("run.yaml");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        text.replace(&run.started, "2020-01-02T03:04:05+00:00"),
    )
    .unwrap();
    let digest = "0".repeat(64);
    let nightly = ["--scheduled", "Nightly", "--expect-digest", digest.as_str()];
    let runs = || setup.runs().len();

    // Off as it starts.
    assert_eq!(setup.run("backup", &nightly).status.code(), Some(5));
    assert_eq!(runs(), 2);

    fs::write(setup.data.join("preferences.yaml"), "run_keep_days: 30\n").unwrap();
    setup.run("backup", &["--plan"]);
    assert_eq!(runs(), 2);
    assert_eq!(setup.run("backup", &nightly).status.code(), Some(5));
    assert_eq!(runs(), 2, "the old one went, the new one came");
    // Not by its id: the new run may have been given it.
    assert!(setup
        .runs()
        .iter()
        .all(|run| !run.started.starts_with("2020")));
}

/// A run is in the record of the app's logs (#495): a syslog server the user
/// chose gets a line for its start, each host's result and its end before the
/// program is done, and `logs check` names what was changed or is missing.
#[test]
fn a_run_is_recorded_with_the_logs_and_sent_to_the_syslog_server() {
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&device, "")),
        ("_snippets.yaml", "hello: echo said by the device\n".into()),
        (
            "_jobs.yaml",
            "Hello:\n  snippet: hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let server = SyslogServer::start();
    let preferences = Preferences {
        log_syslog: server.address(),
        ..Preferences::default()
    };
    preferences.save(&setup.data).unwrap();

    // What would run is not what was done.
    let plan = setup.run("run", &["Hello", "--plan"]);
    assert!(plan.status.success(), "{}", stderr(&plan));
    assert!(!setup.data.join("logs").exists());

    let output = setup.run("run", &["Hello"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    let run = setup.runs().remove(0);
    let name = format!("{SCOPE}/{}", run.id);
    let lines = server.until_a_job_ended(&["said by the device", "s3cret"]);
    assert_eq!(
        kinds(&lines),
        ["begin", "jobStarted", "jobHost", "jobHost", "jobEnded"]
    );
    assert!(lines[1..].iter().all(|line| line["run"] == name.as_str()));

    let check = |args: &[&str]| {
        let args = [&["logs", "check"], args].concat();
        setup.command(&args).output().unwrap()
    };
    let good = check(&[]);
    let said = stdout(&good);
    assert!(good.status.success(), "{said}{}", stderr(&good));
    assert!(said.contains("1 job run unchanged"), "{said}");
    let hash = json(&check(&["--json"]))["last"]["hash"].clone();
    let folder = setup.data.join("jobs").join(SCOPE).join(&run.id);
    let kept = folder.join("output/Site/r1.txt");
    let was = fs::read_to_string(&kept).unwrap();
    fs::write(&kept, was.replace("said by", "never said by")).unwrap();
    let bad = check(&[]);
    assert_eq!(bad.status.code(), Some(1));
    let changed = format!("changed    jobs/{name}/output/Site/r1.txt: ");
    let said = stdout(&bad);
    assert!(said.contains(&changed), "{said}");
    let bad = json(&check(&["--json"]));
    assert_eq!(bad["format"], 1);
    assert_eq!(bad["findings"].as_array().unwrap().len(), 1);

    fs::remove_dir_all(&folder).unwrap();
    let bad = check(&[]);
    assert_eq!(bad.status.code(), Some(1));
    let said = stdout(&bad);
    let missing = format!("missing    jobs/{name}: the job snippet hello on folder Site");
    assert!(said.contains(&missing), "{said}");

    // One that ran after a kept hash is told by it.
    assert!(setup.run("run", &["Hello"]).status.success());
    let said = stdout(&check(&["--expect", hash.as_str().unwrap()]));
    assert!(said.contains("1 job run started after the entry"), "{said}");
}

/// Where the policy says how logs are kept (#176), a run is recorded in its
/// folder and sent to its server, not to the user's, and `logs check` looks
/// there. If it cannot be recorded, nothing is sent to any device.
#[test]
fn a_run_is_recorded_where_the_policy_says_or_does_nothing() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let (mine, theirs) = (setup.data.join("mine"), setup.data.join("theirs"));
    let server = SyslogServer::start();
    let preferences = Preferences {
        log_folder: mine.display().to_string(),
        ..Preferences::default()
    };
    preferences.save(&setup.data).unwrap();
    let policy = setup.data.join("policy.yaml");
    let text = format!(
        "session_logs: required\nlog_folder: '{}'\nlog_syslog: {}\n",
        theirs.display(),
        server.address()
    );
    fs::write(&policy, text).unwrap();
    let cli = |args: &[&str]| {
        let mut command = setup.command(args);
        command.env("ENODIX_POLICY_FILE", &policy);
        command.output().unwrap()
    };

    let output = cli(&["backup", setup.ws()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    let lines = server.until_a_job_ended(&["s3cret"]);
    assert_eq!(
        kinds(&lines),
        ["begin", "jobStarted", "versionKept", "jobHost", "jobEnded"]
    );
    assert!(!mine.exists());
    let checked = cli(&["logs", "check"]);
    let said = stdout(&checked);
    assert!(checked.status.success(), "{said}{}", stderr(&checked));
    assert!(said.contains("1 job run unchanged"), "{said}");
    assert!(said.contains("1 config version unchanged"), "{said}");
    let folder = json(&cli(&["logs", "check", "--json"]))["folder"].clone();
    let folder = PathBuf::from(folder.as_str().unwrap());
    assert_eq!(folder.parent(), Some(theirs.as_path()), "one for each user");

    // As good as a disk that is full or away.
    let logins = device.logins();
    fs::rename(&theirs, setup.data.join("away")).unwrap();
    fs::write(&theirs, "").unwrap();
    let output = cli(&["backup", setup.ws(), "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let summary = json(&output);
    assert_eq!(summary["ok"], false);
    let host = entry(&summary, "hosts", "r1.yaml");
    assert_eq!(host["state"]["kind"], "failed");
    let reason = host["state"]["reason"].as_str().unwrap();
    let why = "nothing was sent: your organisation requires a record of every job";
    assert!(reason.starts_with(why), "{reason}");
    assert_eq!(device.logins(), logins);
    // The run is kept and says so.
    assert_eq!(setup.runs().len(), 2);
}

/// The version a backup keeps is in the record too (#617), so the check names
/// one that is not what was kept.
#[test]
fn a_version_that_a_backup_kept_is_checked_with_the_logs() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("Site/r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let output = setup.run("backup", &["--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let summary = json(&output);
    let version = summary["hosts"][0]["backup"]["version"].as_str().unwrap();
    let check = |args: &[&str]| {
        let args = [&["logs", "check"], args].concat();
        setup.command(&args).output().unwrap()
    };
    let good = check(&[]);
    let said = stdout(&good);
    assert!(good.status.success(), "{said}{}", stderr(&good));
    assert!(
        said.contains("1 config version unchanged since they were kept"),
        "{said}"
    );

    let name = format!("{SCOPE}/Site/r1/{version}.txt");
    let file = setup.data.join("configs").join(&name);
    fs::write(&file, fs::read_to_string(&file).unwrap() + "! added\n").unwrap();
    let bad = check(&[]);
    assert_eq!(bad.status.code(), Some(1));
    let said = stdout(&bad);
    assert!(
        said.contains(&format!("changed    configs/{name}: ")),
        "{said}"
    );
    let bad = json(&check(&["--json"]));
    assert_eq!(bad["format"], 1);
    assert_eq!(bad["configs"]["unchanged"], 0);
}

/// The log folder is on a share that is away while a run deletes an old one:
/// the old run is gone, and the record hears of it from the next run after the
/// share is back.
#[test]
fn a_run_deleted_while_the_log_folder_was_away_is_recorded_by_the_next() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let logs = setup.data.join("share");
    let preferences = Preferences {
        log_folder: logs.display().to_string(),
        run_keep_days: 30,
        ..Preferences::default()
    };
    preferences.save(&setup.data).unwrap();
    let backup = || {
        let output = setup.run("backup", &[]);
        assert!(output.status.success(), "{}", stderr(&output));
        stderr(&output)
    };
    let check = || setup.command(&["logs", "check"]).output().unwrap();
    assert!(!backup().contains("warning"));
    let runs = setup.data.join("jobs").join(SCOPE);
    let old = runs.join(&setup.runs()[0].id);
    // The newest one stays, whatever its age.
    assert!(!backup().contains("warning"));
    old_runs::make_old(&old, &logs);
    assert!(check().status.success(), "{}", stdout(&check()));

    let away = setup.data.join("away");
    fs::rename(&logs, &away).unwrap();
    // Nothing can be made there.
    fs::write(&logs, "").unwrap();
    assert!(backup().contains("could not be written to the record"));
    assert!(!old.exists());
    fs::remove_file(&logs).unwrap();
    fs::rename(&away, &logs).unwrap();
    let said = stdout(&check());
    assert!(said.contains("could not tell the record yet"), "{said}");

    assert!(!backup().contains("warning"));
    let output = check();
    assert!(output.status.success(), "{}", stdout(&output));
    let said = stdout(&output);
    assert!(said.contains("1 job run deleted by"), "{said}");
}

/// A syslog server nobody is behind takes nothing from the run: said on
/// stderr, with the same exit status.
#[test]
fn a_run_is_done_when_its_record_cannot_be_sent() {
    let device = Device::start("r1");
    let setup = Setup::new(&[("r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let address = format!("127.0.0.1:{}", closed_port());
    let preferences = Preferences {
        log_syslog: format!("tcp://{address}"),
        ..Preferences::default()
    };
    preferences.save(&setup.data).unwrap();
    let output = setup.run("backup", &["--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["ok"], true);
    let said = stderr(&output);
    assert!(said.contains(&address), "{said}");
    let check = setup.command(&["logs", "check"]).output().unwrap();
    assert!(check.status.success(), "{}", stdout(&check));
}

/// Ctrl+C while it waits, after the job, for a syslog server that does not
/// answer: the wait ends, and the job is done all the same.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_the_wait_for_the_record() {
    use std::process::Stdio;

    let device = Device::start("r1");
    let setup = Setup::new(&[("r1.yaml", host(&device, ""))]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let _app = setup.serve();
    let address = format!("127.0.0.1:{}", closed_port());
    let preferences = Preferences {
        log_syslog: format!("tcp://{address}"),
        ..Preferences::default()
    };
    preferences.save(&setup.data).unwrap();
    let mut command = setup.command(&["backup", setup.ws(), "--json"]);
    let mut program = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let ended = || setup.runs().iter().any(|run| run.ended.is_some());
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !ended() {
        assert!(std::time::Instant::now() < deadline, "the job never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
    let since = std::time::Instant::now();
    // More than once: the first ones may come before it waits.
    while program.try_wait().unwrap().is_none() {
        // SAFETY: a signal to the child, which is not waited for yet.
        unsafe { libc::kill(program.id() as i32, libc::SIGINT) };
        std::thread::sleep(Duration::from_millis(200));
    }
    // It would wait 10 seconds.
    assert!(since.elapsed() < Duration::from_secs(8));
    let output = program.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["ok"], true);
}

/// The arguments the app gives the system's scheduler for a schedule
/// (`ScheduledRun::arguments`) are taken by the binary as they are meant:
/// the schedule, the digest and the limit (here the run is kept as not
/// run, its logins being in the vault).
#[test]
fn the_arguments_a_schedule_registers_are_understood() {
    use enodix_core::inventory::Limit;
    use enodix_core::schedule::{ScheduledRun, ScheduledWork};

    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("Site/r2.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    make_vault(&setup);
    let scheduled = |work: ScheduledWork, limit: Limit| ScheduledRun {
        name: "Every night".into(),
        work,
        workspace: setup.workspace.clone(),
        limit,
        digest: "0".repeat(64),
        production: true,
        guarded: true,
        allow_skipped: true,
    };
    let runs = [
        scheduled(ScheduledWork::Backup, Limit::Folder("site".into())),
        scheduled(
            ScheduledWork::SavedJob {
                name: "Greet".into(),
            },
            Limit::Hosts(vec!["Site/r2.yaml".into()]),
        ),
    ];
    for run in &runs {
        let arguments = run.arguments().unwrap();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let output = setup.command(&arguments).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(5),
            "{arguments:?}: {}",
            stderr(&output)
        );
    }
    let kept = setup.runs();
    assert_eq!(kept.len(), 2);
    assert!(kept
        .iter()
        .all(|run| run.schedule.as_deref() == Some("Every night")));
    let targets: Vec<Value> = kept
        .iter()
        .map(|run| serde_json::to_value(&run.target).unwrap())
        .collect();
    assert!(targets.contains(&serde_json::json!({"kind": "folder", "path": "Site"})));
    assert!(targets.contains(&serde_json::json!({"kind": "hosts", "ids": ["Site/r2.yaml"]})));
    assert_eq!(device.logins(), 0);
}

/// With its logins in the keychain, a scheduled run runs the plan that was
/// reviewed and names its schedule in the kept run; once the plan is no
/// longer that one, it runs nothing and is kept as not run (#329). The
/// keychain entries are under this test's own prefix, removed afterwards.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_scheduled_run_runs_only_the_plan_reviewed() {
    use enodix_core::credentials::KeychainStore;

    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let random: u64 =
        std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), 1);
    let prefix = format!("enodix-test-{random:016x}");
    let keychain = Cleanup(KeychainStore::new(prefix.clone()));
    keychain
        .0
        .put(
            SCOPE,
            &CredentialProfile {
                name: "lab".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: "s3cret".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let run = |args: &[&str]| {
        let mut all = vec!["run", setup.ws(), "Greet"];
        all.extend_from_slice(args);
        setup
            .command(&all)
            .env("ENODIX_KEYCHAIN_PREFIX", &prefix)
            .output()
            .unwrap()
    };

    let plan = run(&["--plan", "--json"]);
    assert!(plan.status.success(), "{}", stderr(&plan));
    let digest = json(&plan)["digest"].as_str().unwrap().to_string();

    let output = run(&[
        "--scheduled",
        "Nightly",
        "--expect-digest",
        &digest,
        "--json",
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(summary["schedule"], "Nightly");
    assert_eq!(summary["digest"], digest.as_str());
    assert_eq!(
        entry(&summary, "hosts", "Site/r1.yaml")["state"]["kind"],
        "done"
    );
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].schedule.as_deref(), Some("Nightly"));
    assert_eq!(runs[0].not_run, None);
    assert_eq!(device.received("echo hello"), 1);

    // The snippet changes: the plan is no longer the one reviewed.
    fs::write(setup.workspace.join("_snippets.yaml"), "Hello: echo bye\n").unwrap();
    let logins = device.logins();
    let output = run(&[
        "--scheduled",
        "Nightly",
        "--expect-digest",
        &digest,
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let summary = json(&output);
    let reason = summary["not_run"].as_str().unwrap();
    assert!(reason.contains("not the one reviewed"), "{reason}");
    assert!(reason.contains(&digest), "{reason}");
    assert_ne!(summary["digest"], digest.as_str());
    assert_eq!(device.logins(), logins);
    let runs = setup.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs
        .iter()
        .any(|run| run.not_run.as_deref() == Some(reason) && run.hosts.is_empty()));
    assert_eq!(device.received("echo bye"), 0);
}

/// Opens a session to `target` in this process, as the app would, and gives
/// the passphrase of its key, to remember until the process ends.
fn remember_passphrase(setup: &Setup, target: SshTarget, passphrase: &str) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let manager = SessionManager::new(KnownHosts::in_data_folder(&setup.data));
        let size = TerminalSize { cols: 80, rows: 24 };
        let (id, mut events) = manager.open(SessionTarget::Ssh(target), size);
        while !remembers_key_passphrases() {
            let event = tokio::time::timeout(Duration::from_secs(20), events.next())
                .await
                .expect("the passphrase was not remembered in time")
                .expect("the session ended before the passphrase was remembered");
            if let SessionEvent::Prompt(prompt) = event {
                assert!(prompt.passphrase.is_some(), "{prompt:?}");
                let answers = vec![passphrase.into(), "session".into()];
                manager.answer_prompt(id, prompt.id, answers).unwrap();
            }
        }
    });
}

/// A key passphrase typed in the app and remembered until it closes is not
/// there for a schedule's run: the review leaves the host out as the run
/// will, saying what to do, and has the digest the binary makes (#532).
#[test]
fn a_passphrase_typed_in_the_app_does_not_change_the_plan_reviewed_for_a_schedule() {
    use enodix_core::approvals::Approvals;
    use enodix_core::credentials::{LoginPlaces, Profiles};
    use enodix_core::inventory::Limit;
    use enodix_core::job::{self, JobStep, JobTarget, Unattended};
    use enodix_core::schedule::{self, ScheduledWork};
    use enodix_core::workspace::Workspace;

    let device = Device::start("r1");
    let keyed = host(&device, "").replace("profile: lab", "profile: keyed");
    let setup = Setup::new(&[("Site/r1.yaml", host(&device, "")), ("Site/r2.yaml", keyed)]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let key_file = setup.data.join("id_rsa");
    let key = russh::keys::load_secret_key(CLIENT_KEY, None).unwrap();
    let encrypted = key
        .encrypt(&mut russh::keys::key::safe_rng(), "open sesame")
        .unwrap();
    let text = encrypted
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .unwrap();
    fs::write(&key_file, text.as_bytes()).unwrap();
    let store = Arc::new(MemoryStore::new());
    for (name, auth) in [
        (
            "lab",
            ProfileAuth::Password {
                password: "s3cret".into(),
            },
        ),
        (
            "keyed",
            ProfileAuth::PrivateKey {
                key_file: key_file.clone(),
                passphrase: None,
            },
        ),
    ] {
        let profile = CredentialProfile {
            name: name.into(),
            username: "admin".into(),
            auth,
            enable_secret: None,
        };
        store.put(SCOPE, &profile).unwrap();
    }

    let workspace = Workspace::open(&setup.workspace).unwrap();
    let profiles = Profiles::new(&*store, &workspace)
        .with_places(LoginPlaces::in_data_folder(&setup.data))
        .with_approvals(Approvals::in_data_folder(&setup.data));
    let review = || {
        let allowed = Unattended::default();
        let work = ScheduledWork::Backup;
        let (_, plan) =
            schedule::plan(&workspace, &profiles, &work, &Limit::All, &allowed).unwrap();
        plan
    };
    let before = review();
    let target = profiles
        .profile_target(&HostId::new("Site/r2.yaml"))
        .unwrap();
    remember_passphrase(&setup, target, "open sesame");

    // A job run in the app counts on it.
    let everything = JobTarget::Folder {
        path: String::new(),
    };
    let in_app = job::plan(&workspace, &profiles, &everything, &JobStep::ConfigBackup).unwrap();
    assert_eq!(in_app.hosts.len(), 2, "{:?}", in_app.skipped);

    let reviewed = review();
    assert_eq!(reviewed.hosts.len(), 1);
    let [skipped] = reviewed.skipped.as_slice() else {
        panic!("{:?}", reviewed.skipped)
    };
    assert_eq!(skipped.name, "r2");
    assert!(
        skipped
            .message
            .contains("not saved in its credential profile: save it there"),
        "{}",
        skipped.message
    );
    assert_eq!(reviewed.review_digest(), before.review_digest());

    let _app = setup.serve_store(store.clone());
    let output = setup.run("backup", &["--plan", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let shown = json(&output);
    assert_eq!(shown["digest"], reviewed.review_digest());
    let reason = &entry(&shown, "skipped", "Site/r2.yaml")["reason"];
    assert_eq!(fields(reason), ["key_file", "kind"]);
}

/// The plan the app shows when a schedule is set (`schedule::plan`, with
/// the profiles the app reads) has the digest the binary's `--plan` shows,
/// and the arguments the schedule registers run it (#329). The keychain
/// entries are under this test's own prefix, removed afterwards.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn the_plan_reviewed_for_a_schedule_is_the_one_its_run_expects() {
    use enodix_core::approvals::Approvals;
    use enodix_core::credentials::{KeychainStore, LoginPlaces, Profiles};
    use enodix_core::inventory::Limit;
    use enodix_core::job::Unattended;
    use enodix_core::schedule::{self, ScheduledRun, ScheduledWork};
    use enodix_core::workspace::Workspace;

    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let random: u64 =
        std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), 2);
    let prefix = format!("enodix-test-{random:016x}");
    let keychain = Cleanup(KeychainStore::new(prefix.clone()));
    keychain
        .0
        .put(
            SCOPE,
            &CredentialProfile {
                name: "lab".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: "s3cret".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();

    for (work, command) in [
        (
            ScheduledWork::SavedJob {
                name: "Greet".into(),
            },
            vec!["run", setup.ws(), "Greet"],
        ),
        (ScheduledWork::Backup, vec!["backup", setup.ws()]),
    ] {
        let mut shown = command.clone();
        shown.extend(["--plan", "--json"]);
        let output = setup
            .command(&shown)
            .env("ENODIX_KEYCHAIN_PREFIX", &prefix)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let digest = json(&output)["digest"].as_str().unwrap().to_string();

        let workspace = Workspace::open(&setup.workspace).unwrap();
        let profiles = Profiles::new(&keychain.0, &workspace)
            .with_places(LoginPlaces::in_data_folder(&setup.data))
            .with_approvals(Approvals::in_data_folder(&setup.data));
        let (_, plan) = schedule::plan(
            &workspace,
            &profiles,
            &work,
            &Limit::All,
            &Unattended::default(),
        )
        .unwrap();
        assert_eq!(plan.review_digest(), digest, "{work:?}");

        let scheduled = ScheduledRun {
            name: "Nightly".into(),
            work: work.clone(),
            workspace: setup.workspace.clone(),
            limit: Limit::All,
            digest,
            production: false,
            guarded: false,
            allow_skipped: false,
        };
        let arguments = scheduled.arguments().unwrap();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let output = setup
            .command(&arguments)
            .env("ENODIX_KEYCHAIN_PREFIX", &prefix)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{work:?}: {}",
            stderr(&output)
        );
    }
    let runs = setup.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs
        .iter()
        .all(|run| run.schedule.as_deref() == Some("Nightly") && run.not_run.is_none()));
}

/// `unregister-schedules` removes nothing it was not asked to, and with
/// nothing registered says so; with --yes it removes every task in the
/// product's own place, set from this data folder or another, and nothing
/// named otherwise. A test run (`--test-run`, as every run here) never
/// reaches the system's scheduler: its tasks are files in the data
/// folder's `test-scheduled-tasks`.
#[test]
fn unregister_schedules_says_what_it_would_remove() {
    let setup = Setup::new(&[]);
    let output = setup.command(&["unregister-schedules"]).output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let said = stdout(&output);
    assert!(said.contains("registered no scheduled task"), "{said}");
    assert!(stderr(&output).contains("test-scheduled-tasks"));
    let output = setup
        .command(&["unregister-schedules", "--yes"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("removed 0 scheduled tasks"));

    // Tasks set from another data folder (this one records none of them),
    // beside files that are not a schedule's.
    let tasks = setup.data.join("test-scheduled-tasks");
    fs::create_dir_all(&tasks).unwrap();
    let others = ["0123456789abcdef.xml", "fedcba9876543210.service"];
    let decoys = ["not-a-schedule.xml", "ABCDEF0123456789.xml", "notes.txt"];
    for name in others.iter().chain(&decoys) {
        fs::write(
            tasks.join(name),
            "# schedule-fingerprint 0011223344556677\n",
        )
        .unwrap();
    }
    let output = setup.command(&["unregister-schedules"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
    assert!(
        stderr(&output).contains("would remove 2 scheduled tasks"),
        "{}",
        stderr(&output)
    );
    let output = setup
        .command(&["unregister-schedules", "--yes"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("removed 2 scheduled tasks"));
    let mut left: Vec<String> = fs::read_dir(&tasks)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut expected: Vec<String> = decoys.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(left, expected);

    for wrong in [
        &["unregister-schedules", "--yes", "x"][..],
        &["unregister-schedules", "--no"],
    ] {
        assert_eq!(
            setup.command(wrong).output().unwrap().status.code(),
            Some(2)
        );
    }
}

/// The keychain under a random `enodix-test-*` prefix of a test's own,
/// everything under it removed when dropped; `None` when there is no
/// keychain here.
#[cfg(any(windows, target_os = "linux"))]
struct TestKeychain {
    prefix: String,
    store: enodix_core::credentials::KeychainStore,
}

#[cfg(any(windows, target_os = "linux"))]
impl TestKeychain {
    fn new() -> Option<Self> {
        if !keychain_support::keychain_here() {
            return None;
        }
        keychain_support::sweep_leftovers();
        let random: u64 =
            std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), 1);
        let prefix = format!("enodix-test-{random:016x}");
        Some(Self {
            store: enodix_core::credentials::KeychainStore::new(prefix.clone()),
            prefix,
        })
    }

    /// Keeps the profile `lab` (the device's login).
    fn with_lab(self) -> Self {
        self.with_password("s3cret")
    }

    /// The same, with `password`.
    fn with_password(self, password: &str) -> Self {
        self.store
            .put(
                SCOPE,
                &CredentialProfile {
                    name: "lab".into(),
                    username: "admin".into(),
                    auth: ProfileAuth::Password {
                        password: password.into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        self
    }

    /// The binary with `args`, reading this keychain.
    fn command(&self, setup: &Setup, args: &[&str]) -> Command {
        let mut command = setup.command(args);
        command.env("ENODIX_KEYCHAIN_PREFIX", &self.prefix);
        command
    }

    fn run(&self, setup: &Setup, args: &[&str]) -> Output {
        self.command(setup, args).output().unwrap()
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl Drop for TestKeychain {
    fn drop(&mut self) {
        let _ = self.store.remove_all();
    }
}

/// #488: once a host refused the password, the schedule's next runs log in
/// to no host with it, until the profile is changed.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_schedule_does_not_send_a_refused_password_again() {
    use enodix_core::credentials::{AuthDraft, LoginPlaces, ProfileDraft, Profiles};

    let Some(keychain) = TestKeychain::new() else {
        return;
    };
    let keychain = keychain.with_password("last month's");
    let device = Device::start("r1");
    let setup = three_hosts(&device);
    let ws = setup.ws();
    let plan = keychain.run(&setup, &["run", ws, "Greet", "--plan", "--json"]);
    assert!(plan.status.success(), "{}", stderr(&plan));
    let digest = json(&plan)["digest"].as_str().unwrap().to_string();
    let night = || {
        let args = ["--scheduled", "Nightly", "--expect-digest", &digest];
        let output = keychain.run(
            &setup,
            &[&["run", ws, "Greet", "--json"][..], &args[..]].concat(),
        );
        (output.status.code(), json(&output))
    };

    let (status, first) = night();
    assert_eq!(status, Some(1), "{first:#}");
    assert_eq!(count(&first, "notTried"), 2, "{first:#}");
    assert_eq!(device.refused(), 1);

    let (status, second) = night();
    assert_eq!(status, Some(1), "{second:#}");
    assert_eq!(count(&second, "notTried"), 3, "{second:#}");
    let reason = &entry(&second, "hosts", "Site/r1.yaml")["state"]["reason"];
    assert!(
        reason
            .as_str()
            .unwrap()
            .contains("the profile lab was not changed since"),
        "{second:#}"
    );
    assert_eq!(device.refused(), 1, "nothing was sent");
    assert_eq!(setup.runs().len(), 2);

    // The profile is changed, as in the app.
    let workspace = enodix_core::workspace::Workspace::open(&setup.workspace).unwrap();
    Profiles::new(&keychain.store, &workspace)
        .with_places(LoginPlaces::in_data_folder(&setup.data))
        .save(
            Some("lab"),
            &ProfileDraft {
                name: "lab".into(),
                username: "admin".into(),
                auth: AuthDraft::Password {
                    password: Some("s3cret".into()),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let (status, third) = night();
    assert_eq!(count(&third, "done"), 3, "{third:#}");
    assert_eq!(status, Some(0));
}

/// A scheduled run whose start is refused (#329) is kept as not run,
/// saying why, with the hosts left out: none can run, or a variable has
/// no value and nobody is there to give one. Exit status 5.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_scheduled_run_whose_start_is_refused_is_kept_saying_why() {
    let Some(keychain) = TestKeychain::new() else {
        return;
    };
    let keychain = keychain.with_lab();
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        // No credential profile: never runs in a job.
        (
            "Other/r2.yaml",
            "address: 127.0.0.1\nport: 1\nplatform: frr\n".into(),
        ),
        (
            "_snippets.yaml",
            "Say: echo {{word}}\nHello: echo hello\n".into(),
        ),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Other\nTalk:\n  snippet: Say\n  folder: Site\n"
                .into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let ws = setup.ws();

    for (job, why) in [("Greet", "no host can run"), ("Talk", "no value for word")] {
        let plan = keychain.run(&setup, &["run", ws, job, "--plan", "--json"]);
        assert!(plan.status.success(), "{job}: {}", stderr(&plan));
        let digest = json(&plan)["digest"].as_str().unwrap().to_string();
        let output = keychain.run(
            &setup,
            &[
                "run",
                ws,
                job,
                "--scheduled",
                job,
                "--expect-digest",
                &digest,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(5), "{job}: {}", stderr(&output));
        let summary = json(&output);
        let reason = summary["not_run"].as_str().unwrap();
        assert!(reason.contains(why), "{job}: {reason}");
        assert_eq!(summary["digest"], digest.as_str());
        let run = setup
            .runs()
            .into_iter()
            .find(|run| run.schedule.as_deref() == Some(job))
            .unwrap_or_else(|| panic!("{job}: no run kept"));
        assert_eq!(summary["run"], run.id.as_str());
        assert_eq!(run.not_run.as_deref(), Some(reason));
        assert!(run.hosts.is_empty());
    }
    // The host left out, and why, are in the reason the app shows.
    let greet = setup
        .runs()
        .into_iter()
        .find(|run| run.schedule.as_deref() == Some("Greet"))
        .unwrap();
    assert!(
        greet.not_run.as_deref().unwrap().contains("r2"),
        "{greet:?}"
    );
    assert_eq!(device.logins(), 0);
}

/// A scheduled run that cannot be planned (#329) is kept as not run when
/// what it would have run is still known: a saved job whose folder is gone
/// (its own step and target), a backup of a folder that is gone (the
/// folder as given). Of a saved job that is gone itself, its name and the
/// limit are kept (#532).
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_scheduled_run_that_cannot_be_planned_is_kept_when_it_can_say_what_it_was() {
    let Some(keychain) = TestKeychain::new() else {
        return;
    };
    let setup = Setup::new(&[
        ("Site/r1.yaml", "address: 127.0.0.1\nplatform: frr\n".into()),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Gone\n".into(),
        ),
    ]);
    let ws = setup.ws();
    let digest = "0".repeat(64);
    let scheduled = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend_from_slice(&["--scheduled", "Nightly", "--expect-digest", &digest]);
        keychain.run(&setup, &all)
    };

    let output = scheduled(&["run", ws, "Greet"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let output = scheduled(&["backup", ws, "--folder", "Nowhere"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let runs = setup.runs();
    assert_eq!(runs.len(), 2);
    for (kind, path) in [("snippet", "Gone"), ("configBackup", "Nowhere")] {
        let run = runs
            .iter()
            .find(|run| serde_json::to_value(&run.step).unwrap()["kind"] == kind)
            .unwrap_or_else(|| panic!("no {kind} run: {runs:?}"));
        assert_eq!(
            serde_json::to_value(&run.target).unwrap(),
            serde_json::json!({"kind": "folder", "path": path})
        );
        let reason = run.not_run.as_deref().unwrap();
        assert!(reason.contains("could not be planned"), "{reason}");
        assert!(reason.contains(path), "{reason}");
        assert_eq!(run.schedule.as_deref(), Some("Nightly"));
    }

    // Renamed or deleted by a colleague since the schedule was set.
    let known: Vec<String> = runs.into_iter().map(|run| run.id).collect();
    let output = scheduled(&["run", ws, "Nothing"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let output = scheduled(&["run", ws, "Nothing", "--folder", "Site"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let gone: Vec<_> = setup
        .runs()
        .into_iter()
        .filter(|run| !known.contains(&run.id))
        .collect();
    assert_eq!(gone.len(), 2);
    for run in &gone {
        assert_eq!(
            serde_json::to_value(&run.step).unwrap(),
            serde_json::json!({"kind": "goneJob", "name": "Nothing"})
        );
        let reason = run.not_run.as_deref().unwrap();
        assert!(reason.contains("no saved job \"Nothing\""), "{reason}");
        assert_eq!(run.schedule.as_deref(), Some("Nightly"));
    }
    for target in [
        serde_json::json!({"kind": "hosts", "ids": []}),
        serde_json::json!({"kind": "folder", "path": "Site"}),
    ] {
        assert!(
            gone.iter()
                .any(|run| serde_json::to_value(&run.target).unwrap() == target),
            "{target}: {gone:?}"
        );
    }

    // Not from a schedule: refused as before, and nothing is kept.
    let output = keychain.run(&setup, &["run", ws, "Nothing"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(setup.runs().len(), 4);
}

/// A keychain that is there but cannot be read (Windows: locked to this
/// account in a task that runs whether it is logged on or not; Linux: a
/// keyring locked under a timer with nobody logged in) leaves its hosts
/// out, so the plan is not the one reviewed; the scheduled run says the
/// logins could not be read, not that the plan needs reviewing again
/// (#329).
///
/// Here every enodix program's turn at Credential Manager is held by this
/// test, so the binary's read fails after its 30 s wait, as a store that
/// cannot be read fails: no entry outside this test's prefix is touched,
/// but the app and other tests cannot reach Credential Manager meanwhile.
/// So it is ignored: run it alone, with the app closed
/// (`cargo nextest run -p enodix-cli --test jobs --run-ignored only
/// a_scheduled_run_whose_logins_cannot_be_read_says_so`).
#[cfg(windows)]
#[test]
#[ignore = "holds every enodix program's turn at Credential Manager for over 30 s"]
fn a_scheduled_run_whose_logins_cannot_be_read_says_so() {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
    let Some(keychain) = TestKeychain::new() else {
        return;
    };
    let keychain = keychain.with_lab();
    let device = Device::start("r1");
    let setup = Setup::new(&[
        ("Site/r1.yaml", host(&device, "")),
        ("_snippets.yaml", "Hello: echo hello\n".into()),
        (
            "_jobs.yaml",
            "Greet:\n  snippet: Hello\n  folder: Site\n".into(),
        ),
    ]);
    setup.trust(DEVICE_KEY, &[device.port]);
    let ws = setup.ws();
    let plan = keychain.run(&setup, &["run", ws, "Greet", "--plan", "--json"]);
    assert!(plan.status.success(), "{}", stderr(&plan));
    let digest = json(&plan)["digest"].as_str().unwrap().to_string();

    // The name the keychain takes turns by (keychain.rs, `TURN`).
    let name: Vec<u16> = r"Local\enodix-credential-manager"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: a NUL-terminated name, default security; owned on creation
    // by this thread unless it already exists (then waited for below);
    // released and closed below.
    let (turn, existed) = unsafe {
        let turn = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        (turn, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    assert!(!turn.is_null(), "the keychain's turn cannot be created");
    if existed {
        // Opened, not owned: another enodix program has it open. Wait for
        // its turn to end rather than run without holding it.
        // SAFETY: a handle to a mutex, open until closed below.
        let waited = unsafe { WaitForSingleObject(turn, 60_000) };
        if waited != WAIT_OBJECT_0 && waited != WAIT_ABANDONED {
            // SAFETY: open, and not owned by this thread.
            unsafe { CloseHandle(turn) };
            panic!(
                "another enodix program kept its turn at Credential Manager for 60 s \
                 (waited: {waited:#x}); close the app and run this test alone"
            );
        }
    }
    let output = keychain
        .command(
            &setup,
            &[
                "run",
                ws,
                "Greet",
                "--scheduled",
                "Nightly",
                "--expect-digest",
                &digest,
                "--json",
            ],
        )
        .output()
        .unwrap();
    // SAFETY: held by this thread since it was created or waited for.
    unsafe {
        ReleaseMutex(turn);
        CloseHandle(turn);
    }
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let summary = json(&output);
    let reason = summary["not_run"].as_str().unwrap();
    assert!(
        reason.contains("the credential store could not read the logins of r1"),
        "{reason}"
    );
    assert!(!reason.contains("not the one reviewed"), "{reason}");
    assert_eq!(
        entry(&summary, "skipped", "Site/r1.yaml")["reason"]["kind"],
        "credentials"
    );
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].not_run.as_deref(), Some(reason));
    assert_eq!(device.logins(), 0);
}

/// The vault was on and its file is gone (#98): a scheduled run reads no
/// keychain in its place, and is kept as not run saying so (#329). Only a
/// temporary data folder is used: no vault or keychain of the user's.
#[test]
fn a_scheduled_run_whose_vault_file_is_gone_is_kept_saying_so() {
    use enodix_core::credentials::{vault_record_file, ActiveStore};

    let setup = Setup::new(&[("Site/r1.yaml", "address: 127.0.0.1\nplatform: frr\n".into())]);
    let record = vault_record_file(&setup.data);
    let store = ActiveStore::new(Box::new(MemoryStore::new()), vault_file(&setup.data))
        .with_record(&record);
    store.turn_on("password", "password").unwrap();
    drop(store);
    fs::remove_file(vault_file(&setup.data)).unwrap();

    let output = setup.run(
        "backup",
        &[
            "--scheduled",
            "Nightly",
            "--expect-digest",
            &"0".repeat(64),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let reason = json(&output)["not_run"].as_str().unwrap().to_string();
    assert!(reason.contains("the vault file is missing"), "{reason}");
    let runs = setup.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].not_run.as_deref(), Some(reason.as_str()));
}

#[test]
fn the_help_lists_the_commands() {
    let output = Command::new(BINARY).arg("--help").output().unwrap();
    let help = stdout(&output);
    assert!(
        help.contains("run <workspace folder> <saved job>"),
        "{help}"
    );
    assert!(help.contains("backup <workspace folder>"), "{help}");
    assert!(help.contains("--production"), "{help}");
    // The exit statuses scripts and schedulers tell apart (#362).
    assert!(help.contains("--allow-skipped"), "{help}");
    // #488: what a refused password holds, and the way past it.
    assert!(help.contains("--go-on-anyway"), "{help}");
    assert!(help.contains("unregister-schedules --yes"), "{help}");
    for status in [
        "0  every host",
        "1  a host failed",
        "3  every host",
        "4  every host",
        "5  with --scheduled",
    ] {
        assert!(help.contains(status), "{status}: {help}");
    }
}

/// An Ed25519 key that no server here has.
fn other_key() -> String {
    use russh::keys::ssh_key::public::{Ed25519PublicKey, KeyData};
    let key = russh::keys::PublicKey::from(KeyData::Ed25519(Ed25519PublicKey([7; 32])));
    key.to_openssh().unwrap()
}

/// What the app answers for every request to its credential agent: yes.
fn approving(scope: &str) -> Arc<AgentAccess> {
    let access = AgentAccess::open_to(scope);
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    access
}

#[cfg(windows)]
fn without_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: the process gets no console at all.
    command.creation_flags(0x0800_0000);
}

#[cfg(unix)]
fn without_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// A network device over SSH, as small as a job needs: the login
/// `admin`/`s3cret`, a shell that echoes what is typed and shows
/// `<hostname># ` after each line. It knows `terminal length <n>`
/// (nothing), `show running-config`, `echo <text>` and `clear ip bgp *`;
/// anything else prints `% Unknown command: <line>`. Its host key is
/// [`DEVICE_KEY`]. Stops when dropped.
struct Device {
    port: u16,
    seen: Seen,
    _runtime: tokio::runtime::Runtime,
}

/// What the device saw: the logins, the passwords it refused and every line
/// typed.
#[derive(Clone, Default)]
struct Seen {
    logins: Arc<Mutex<usize>>,
    refused: Arc<Mutex<usize>>,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Device {
    fn start(hostname: &str) -> Self {
        Self::started(hostname, false)
    }

    /// A device that knows no command but `terminal length`.
    fn start_broken(hostname: &str) -> Self {
        Self::started(hostname, true)
    }

    fn started(hostname: &str, broken: bool) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let key = russh::keys::load_secret_key(CLIENT_KEY, None).unwrap();
        let config = Arc::new(russh::server::Config {
            auth_rejection_time: Duration::ZERO,
            keys: vec![key],
            ..Default::default()
        });
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Seen::default();
        let shared = seen.clone();
        let hostname = hostname.to_string();
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let config = config.clone();
                let shell = Shell {
                    hostname: hostname.clone(),
                    broken,
                    seen: shared.clone(),
                    typed: Vec::new(),
                    after_cr: false,
                    passed_on: Vec::new(),
                };
                tokio::spawn(async move {
                    if let Ok(session) = russh::server::run_stream(config, socket, shell).await {
                        let _ = session.await;
                    }
                });
            }
        });
        Self {
            port,
            seen,
            _runtime: runtime,
        }
    }

    fn logins(&self) -> usize {
        *self.seen.logins.lock().unwrap()
    }

    fn refused(&self) -> usize {
        *self.seen.refused.lock().unwrap()
    }

    /// How many times `line` was typed.
    fn received(&self, line: &str) -> usize {
        self.seen
            .lines
            .lock()
            .unwrap()
            .iter()
            .filter(|typed| typed.as_str() == line)
            .count()
    }
}

struct Shell {
    hostname: String,
    broken: bool,
    seen: Seen,
    typed: Vec<u8>,
    after_cr: bool,
    /// Channels it passes on, as a jump host.
    passed_on: Vec<russh::ChannelId>,
}

impl Shell {
    fn prompt(&self) -> Vec<u8> {
        format!("{}# ", self.hostname).into_bytes()
    }

    /// What the device answers to `line`, then its prompt.
    fn answer(&self, line: &str) -> Vec<u8> {
        let mut out = String::new();
        let line = line.trim();
        if line.is_empty() || line.starts_with("terminal length") {
        } else if self.broken {
            out.push_str(&format!("% Unknown command: {line}\r\n"));
        } else if line == "show running-config" {
            out.push_str(&format!(
                "Building configuration...\r\n\r\nhostname {}\r\ninterface lo\r\nend\r\n",
                self.hostname
            ));
        } else if let Some(text) = line.strip_prefix("echo ") {
            out.push_str(text);
            out.push_str("\r\n");
        } else if line == "clear ip bgp *" {
            out.push_str("cleared\r\n");
        } else {
            out.push_str(&format!("% Unknown command: {line}\r\n"));
        }
        let mut bytes = out.into_bytes();
        bytes.extend(self.prompt());
        bytes
    }
}

impl russh::server::Handler for Shell {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<russh::server::Auth, Self::Error> {
        Ok(if user == "admin" && password == "s3cret" {
            *self.seen.logins.lock().unwrap() += 1;
            russh::server::Auth::Accept
        } else {
            *self.seen.refused.lock().unwrap() += 1;
            russh::server::Auth::reject()
        })
    }

    /// It is a jump host as well.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: russh::Channel<russh::server::Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        let address = (host_to_connect.to_owned(), port_to_connect as u16);
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        self.passed_on.push(channel.id());
        reply.accept().await;
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut socket).await;
        });
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        _channel: russh::Channel<russh::server::Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: russh::ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: russh::ChannelId,
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, self.prompt())
    }

    async fn data(
        &mut self,
        channel: russh::ChannelId,
        data: &[u8],
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        if self.passed_on.contains(&channel) {
            return Ok(());
        }
        let mut out = Vec::new();
        for &byte in data {
            let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    let line = String::from_utf8_lossy(&self.typed).into_owned();
                    self.typed.clear();
                    out.extend_from_slice(b"\r\n");
                    if !line.trim().is_empty() {
                        self.seen
                            .lines
                            .lock()
                            .unwrap()
                            .push(line.trim().to_string());
                    }
                    out.extend(self.answer(&line));
                }
                byte => {
                    self.typed.push(byte);
                    out.push(byte);
                }
            }
        }
        if !out.is_empty() {
            session.data(channel, out)?;
        }
        Ok(())
    }
}

/// More of the JSON contract: a snippet step, a failed host's state and a
/// guarded host's reason, as scripts read them.
#[test]
fn the_json_shapes_of_a_snippet_a_failure_and_guarded_lines_are_a_contract() {
    let broken = Device::start_broken("r2");
    let setup = Setup::new(&[
        ("Site/r2.yaml", host(&broken, "")),
        ("Site/r3.yaml", host(&broken, "")),
        ("_snippets.yaml", "Mixed: \"{{line}}\"\n".into()),
        (
            "_jobs.yaml",
            "Mixed:\n  snippet: Mixed\n  folder: Site\n".into(),
        ),
    ]);
    fs::write(
        setup.workspace.join("Site/r2.yaml"),
        host(&broken, "custom:\n  line: echo hello\n"),
    )
    .unwrap();
    fs::write(
        setup.workspace.join("Site/r3.yaml"),
        host(&broken, "custom:\n  line: clear ip bgp *\n"),
    )
    .unwrap();
    setup.trust(DEVICE_KEY, &[broken.port]);
    let _app = setup.serve();

    let output = setup.run("run", &["Mixed", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    assert_eq!(
        summary["step"],
        serde_json::json!({"kind": "snippet", "name": "Mixed", "answers": {}, "carryOn": false})
    );
    let failed = entry(&summary, "hosts", "Site/r2.yaml");
    assert_eq!(fields(&failed["state"]), ["kind", "reason"]);
    assert_eq!(failed["state"]["kind"], "failed");
    assert!(failed["state"]["reason"].is_string());
    let guarded = entry(&summary, "skipped", "Site/r3.yaml");
    assert_eq!(
        guarded["reason"],
        serde_json::json!({"kind": "guarded", "lines": ["clear ip bgp *"]})
    );
}
