//! The headless binary's `check`: the configuration checks of a workspace on
//! the backups of a data folder. The built binary is started as a process,
//! and its output and exit status are checked.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use enodix_core::configs::ConfigStore;
use enodix_core::workspace::HostId;
use serde_json::{json, Value};
use tempfile::TempDir;

struct Setup {
    temp: TempDir,
}

const CHECKS: &str = "\
NTP servers:
  why: Clocks must agree
  except: {Site/old.yaml: Goes in June}
  ios: {must_have: ntp server 10.0.0.1 *}
SNMP:
  ios: {must_not_have: snmp-server community * RW}
Later:
  enabled: false
  ios: {must_have: x}
";

impl Setup {
    fn new(checks: &str) -> Self {
        let setup = Self {
            temp: TempDir::new().unwrap(),
        };
        let host = "address: 10.0.0.1\nplatform: ios\n";
        for (file, text) in [
            ("_workspace.yaml", "id: ws\n"),
            ("_checks.yaml", checks),
            ("Site/r1.yaml", host),
            ("Site/r2.yaml", host),
            ("Site/old.yaml", host),
            ("Lab/new.yaml", host),
        ] {
            let path = setup.workspace().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let configs = ConfigStore::new(setup.data().join("configs"));
        for (host, text) in [
            ("Site/r1.yaml", "hostname r1\nntp server 10.0.0.1 prefer\n"),
            (
                "Site/r2.yaml",
                "hostname r2\nsnmp-server community S3cretWord RW\n",
            ),
            ("Site/old.yaml", "hostname old\n"),
        ] {
            configs.save("ws", &HostId::new(host), text, None).unwrap();
        }
        setup
    }

    fn workspace(&self) -> PathBuf {
        self.temp.path().join("workspace")
    }

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    /// Runs `check` with `args` after the workspace.
    fn check(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_enodix-cli"))
            .arg("check")
            .arg(self.workspace())
            .args(args)
            .env("ENODIX_DATA_DIR", self.data())
            .output()
            .expect("the binary starts")
    }
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn check_says_which_hosts_fail_and_what_was_not_checked() {
    let output = Setup::new(CHECKS).check(&[]);
    let text = out(&output);
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert!(err(&output).contains("2 checks failed"), "{}", err(&output));
    for expected in [
        "NTP servers: 1 failed, 1 passed, 1 not checked, 1 exception\n",
        "  not checked  Lab/new.yaml: it has no backup yet\n",
        "  exception    Site/old.yaml: Goes in June\n",
        "  failed       Site/r2.yaml (backup of 20",
        "missing `ntp server 10.0.0.1 *`\n",
        "line 2: must not have `snmp-server community <masked> RW`\n",
    ] {
        assert!(text.contains(expected), "{expected:?} in\n{text}");
    }
    assert!(!text.contains("S3cretWord") && !text.contains("Later"));
}

/// A workspace's own words cannot act on the terminal; the JSON has them as
/// they are.
#[test]
fn check_writes_out_hidden_characters() {
    let setup = Setup::new(
        "\"N\\e[2J\\u202Etp\":\n  except: {Site/old.yaml: \"Go\\u009Bes\"}\n  ios: {must_have: ntp server *}\n",
    );
    let text = out(&setup.check(&[]));
    assert!(text.contains(r"N\u{1b}[2J\u{202e}tp: "), "{text}");
    assert!(text.contains(r"Site/old.yaml: Go\u{9b}es"), "{text}");
    assert!(!text.contains(['\u{1b}', '\u{202e}', '\u{9b}']), "{text:?}");
    let json: serde_json::Value =
        serde_json::from_slice(&setup.check(&["--json"]).stdout).expect("JSON");
    assert!(json.to_string().contains('\u{202e}'), "{json}");
}

#[test]
fn check_prints_json_and_csv() {
    let setup = Setup::new(CHECKS);
    let output = setup.check(&["--json", "--rule", "ntp SERVERS", "--host", "Site/r2.yaml"]);
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    let mut json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let backup = json["rules"][0]["hosts"][0]["backup"].take();
    assert_eq!(backup["version"], backup["last_backup"]);
    assert_eq!(
        json,
        json!({
            "format": 1,
            "ok": false,
            "rules": [{
                "rule": "NTP servers",
                "why": "Clocks must agree",
                "problem": null,
                "hosts": [{
                    "host": "Site/r2.yaml",
                    "result": "failed",
                    "reason": null,
                    "new": false,
                    "findings": [{"message": "missing `ntp server 10.0.0.1 *`", "line": null}],
                    "more_findings": 0,
                    "backup": null,
                }],
            }],
        })
    );
    let csv = out(&setup.check(&["--csv", "--folder", "Site"]));
    assert!(csv.starts_with("\u{feff}rule,host,result,new,detail,line,backup\r\n"));
    assert_eq!(csv.lines().count(), 7, "{csv}");
}

#[test]
fn check_succeeds_when_no_host_fails() {
    let setup = Setup::new(CHECKS);
    let output = setup.check(&["--host", "Site/r1.yaml", "--host", "Lab/new.yaml"]);
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));

    // A check that names something gone was not made as it is written.
    let setup = Setup::new("Gone:\n  folder: Nowhere\n  ios: {must_have: x}\n");
    let output = setup.check(&[]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    assert!(out(&output).contains("Nowhere"), "{}", out(&output));
}

#[test]
fn check_refuses_what_it_cannot_do() {
    let setup = Setup::new(CHECKS);
    for (args, status, said) in [
        (&["--rule", "Nope"][..], 1, "no check called \"Nope\""),
        (&["--rule", "later"], 1, "turned off"),
        (&["--json", "--csv"], 2, "--json or --csv"),
        (&["--json=yes"], 2, "takes no value"),
        (&["--nope"], 2, "unknown option"),
        (&["--folder", "Nowhere"], 1, "Nowhere"),
    ] {
        let output = setup.check(args);
        assert_eq!(output.status.code(), Some(status), "{args:?}");
        assert!(err(&output).contains(said), "{args:?}: {}", err(&output));
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    let none = Setup::new("");
    assert!(err(&none.check(&[])).contains("no check turned on"));
}
