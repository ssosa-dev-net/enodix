//! The headless binary's `policy` and `policy check` (#176), and what every
//! other command says of a policy that is not in order: the built binary is
//! started as a process. A policy file of a temporary folder stands for the
//! computer's (`ENODIX_POLICY_FILE` with `--test-run`), so these tests need a
//! computer that has none of its own, and say so on one that has.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use enodix_core::policy::{Place, Reading};
use serde_json::{json, Value};
use tempfile::TempDir;

/// The binary with `--test-run`, the policy file `policy` standing for the
/// computer's.
fn run_under(policy: &Path, args: &[&str]) -> Output {
    let mut all = vec!["--test-run"];
    all.extend_from_slice(args);
    run(Some(policy), &all)
}

fn run(policy: Option<&Path>, args: &[&str]) -> Output {
    let no_data = std::env::temp_dir().join("enodix-test-policy-no-data");
    run_in(&no_data, policy, args)
}

/// [`run`] with the data folder `data`.
fn run_in(data: &Path, policy: Option<&Path>, args: &[&str]) -> Output {
    let own = Place::of_this_computer().unwrap();
    assert!(
        matches!(own.read(), Reading::Absent { .. }),
        "this computer has a policy ({}): the tests need one without",
        own.file().display()
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_enodix-cli"));
    command
        .args(args)
        .env("ENODIX_DATA_DIR", data)
        .env_remove("ENODIX_KEYCHAIN_PREFIX")
        .env_remove("ENODIX_POLICY_FILE");
    if let Some(file) = policy {
        command.env("ENODIX_POLICY_FILE", file);
    }
    command.output().expect("the binary starts")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn status(output: &Output) -> i32 {
    output.status.code().expect("it ended by itself")
}

/// A policy file with `text`, in a folder of its own.
fn file(text: &str) -> (TempDir, PathBuf) {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("policy.yaml");
    fs::write(&file, text).unwrap();
    (folder, file)
}

fn workspace() -> TempDir {
    let folder = TempDir::new().unwrap();
    fs::write(
        folder.path().join("r1.yaml"),
        "address: 192.0.2.1\nlegacy_crypto: true\n",
    )
    .unwrap();
    folder
}

#[test]
fn without_a_policy_it_says_so_and_no_command_says_anything() {
    let shown = run(None, &["policy"]);
    assert_eq!(status(&shown), 0, "{}", stderr(&shown));
    let said = stdout(&shown);
    assert!(said.starts_with("This computer has no policy."), "{said}");
    assert!(said.contains("policy.yaml"), "where one would be: {said}");
    assert_eq!(stderr(&shown), "");

    let shown = run(None, &["policy", "--json"]);
    let answer: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(answer["set"], false);
    assert_eq!(answer["fully_applied"], true);
    assert_eq!(answer["file"], Value::Null);

    let workspace = workspace();
    let listed = run(None, &["inventory", workspace.path().to_str().unwrap()]);
    assert_eq!((status(&listed), stderr(&listed)), (0, String::new()));
}

#[test]
fn a_policy_is_shown_in_words_and_as_json() {
    let (_folder, policy) =
        file("legacy_crypto: forbidden\nupdate_check: required\nlog_colour: blue\n");
    let shown = run_under(&policy, &["policy"]);
    // A setting of a later version is named and is no failure.
    assert_eq!(status(&shown), 0, "{}", stderr(&shown));
    assert_eq!(
        stdout(&shown),
        format!(
            "Policy of this computer: {}\n  \
             Outdated algorithms   forbidden\n  \
             Update check          required\n\
             Not applied as written\n  \
             log_colour   unknown setting (line 3)\n",
            policy.display()
        )
    );

    let shown = run_under(&policy, &["policy", "--json"]);
    assert_eq!(status(&shown), 0, "{}", stderr(&shown));
    let answer: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(
        answer,
        json!({
            "format": 1,
            "set": true,
            "file": policy.display().to_string(),
            "group_policy": null,
            "fully_applied": true,
            "settings": [
                {
                    "setting": "legacy_crypto", "title": "Outdated algorithms",
                    "rule": "forbidden", "source": "file",
                },
                {
                    "setting": "update_check", "title": "Update check", "rule": "required",
                    "source": "file",
                },
            ],
            "not_applied": [{
                "kind": "unknown_setting", "setting": "log_colour", "line": 3,
                "what": "unknown setting", "source": "file",
            }],
            "notices": [],
            "also_changeable_by": [],
        })
    );
}

/// A setting that takes a value is shown with it, in words and as JSON, and
/// the rule beside it stays a word of its own.
#[test]
fn a_value_is_shown_with_its_setting() {
    let folder = if cfg!(windows) {
        r"D:\Session logs"
    } else {
        "/srv/session-logs"
    };
    let (_folder, policy) = file(&format!(
        "session_logs: required\nlog_folder: {folder}\nlog_syslog: tls://logs.example.com\n"
    ));
    let shown = run_under(&policy, &["policy"]);
    assert_eq!(status(&shown), 0, "{}", stderr(&shown));
    let words = format!(
        "  Session logs    required\n  \
           Log folder      {folder}\n  \
           Syslog server   tls://logs.example.com:6514\n"
    );
    assert!(stdout(&shown).contains(&words), "{}", stdout(&shown));
    let checked = run(None, &["policy", "check", policy.to_str().unwrap()]);
    assert_eq!(status(&checked), 0, "{}", stderr(&checked));
    assert!(stdout(&checked).contains(&words), "{}", stdout(&checked));

    let shown = run_under(&policy, &["policy", "--json"]);
    let answer: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(
        answer["settings"],
        json!([
            {
                "setting": "session_logs", "title": "Session logs", "rule": "required",
                "source": "file",
            },
            {
                "setting": "log_folder", "title": "Log folder", "rule": "set",
                "value": folder, "source": "file",
            },
            {
                "setting": "log_syslog", "title": "Syslog server", "rule": "set",
                "value": "tls://logs.example.com:6514", "source": "file",
            },
        ])
    );
}

/// The inventory tells the Python package what to have a script's libraries
/// leave out (#496), only where the policy says so.
#[test]
fn the_inventory_names_the_algorithms_a_policy_forbids() {
    let workspace = workspace();
    let list = |policy: Option<&Path>| {
        let folder = workspace.path().to_str().unwrap();
        let listed = match policy {
            Some(policy) => run_under(policy, &["inventory", folder]),
            None => run(None, &["inventory", folder]),
        };
        assert_eq!(status(&listed), 0, "{}", stderr(&listed));
        serde_json::from_slice::<Value>(&listed.stdout).unwrap()
    };
    assert_eq!(list(None).get("forbidden_algorithms"), None);
    let (_folder, allowed) = file("legacy_crypto: allowed\nupdate_check: forbidden\n");
    assert_eq!(list(Some(&allowed)).get("forbidden_algorithms"), None);

    let (_folder, policy) = file("legacy_crypto: forbidden\n");
    let forbidden = &list(Some(&policy))["forbidden_algorithms"];
    for (kind, name) in [
        ("key_exchange", "diffie-hellman-group14-sha1"),
        ("host_key", "ssh-rsa"),
        ("cipher", "aes128-cbc"),
        ("mac", "hmac-md5"),
    ] {
        let names = forbidden[kind].as_array().unwrap();
        assert!(names.contains(&json!(name)), "{kind}: {names:?}");
    }
}

/// A mistake makes `policy` fail, and every other command says it on
/// standard error, does its work and keeps its exit status.
#[test]
fn a_mistake_in_the_policy_is_said_by_every_command() {
    let (_folder, policy) = file("legacy_crypto: forbiden\n");
    let shown = run_under(&policy, &["policy"]);
    assert_eq!(status(&shown), 1);
    let said = stdout(&shown);
    assert!(said.contains("legacy_crypto   cannot be"), "{said}");
    assert!(said.contains("only partly applied"), "{said}");
    assert!(
        stderr(&shown).contains("is not applied as it should be"),
        "{}",
        stderr(&shown)
    );
    // Once, where it is read.
    assert!(!stderr(&shown).contains("only partly applied"));

    let workspace = workspace();
    let folder = workspace.path().to_str().unwrap();
    let listed = run_under(&policy, &["inventory", folder]);
    assert_eq!(status(&listed), 0, "{}", stderr(&listed));
    let notice = stderr(&listed);
    assert!(
        notice.contains("warning: Your organisation's policy has a mistake"),
        "{notice}"
    );
    // The workspace is shown as it is written.
    let hosts: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(hosts["hosts"][0]["settings"]["legacy_crypto"], true);

    for nothing_done in ["--help", "--version"] {
        let output = run_under(&policy, &[nothing_done]);
        assert!(!stderr(&output).contains("Your organisation's policy"));
    }
}

/// The variable alone sets no policy: whoever starts the binary controls
/// it.
#[test]
fn the_test_file_counts_in_a_test_run_only() {
    let (_folder, policy) = file("legacy_crypto: forbidden\n");
    let shown = run(Some(&policy), &["policy"]);
    assert!(stdout(&shown).starts_with("This computer has no policy."));
    let said = stderr(&shown);
    assert!(
        said.contains("warning: ENODIX_POLICY_FILE is set but ignored"),
        "{said}"
    );
    assert!(stderr(&run_under(&policy, &["policy"])).contains("test run (--test-run): the policy"));
}

#[test]
fn a_file_is_checked_before_it_is_rolled_out() {
    let check = |text: &str| {
        let (_folder, file) = file(text);
        // No test run: a file is checked wherever it is.
        run(None, &["policy", "check", file.to_str().unwrap()])
    };

    let good = check("legacy_crypto: forbidden\n");
    assert_eq!(status(&good), 0, "{}", stderr(&good));
    let said = stdout(&good);
    assert!(said.contains("Outdated algorithms   forbidden"), "{said}");
    assert!(said.contains("The file is in order."), "{said}");
    assert!(
        said.contains("Who can change the file was not checked"),
        "{said}"
    );

    // Stricter than the program: an unknown setting fails.
    for (text, mistake) in [
        (
            "legacy_cripto: forbidden\n",
            "legacy_cripto   unknown setting (line 1)",
        ),
        (
            "update_check: maybe\n",
            "update_check   cannot be \"maybe\"",
        ),
        ("legacy_crypto: forbidden\n\tx: y\n", "a tab (line 2)"),
    ] {
        let bad = check(text);
        assert_eq!(status(&bad), 1, "{text}");
        assert!(stdout(&bad).contains(mistake), "{}", stdout(&bad));
        assert!(!stdout(&bad).contains("is in order."), "{text}");
        assert!(stderr(&bad).contains("is not in order"), "{text}");
    }

    let missing = run(None, &["policy", "check", "no-such-policy.yaml"]);
    assert_eq!(status(&missing), 1);
    assert!(stderr(&missing).contains("no-such-policy.yaml"));
    assert!(missing.stdout.is_empty());
}

#[test]
fn a_command_line_it_does_not_understand_is_refused() {
    for args in [
        &["policy", "set"][..],
        &["policy", "--yaml"],
        &["policy", "--json", "--json"],
        &["policy", "check"],
        &["policy", "check", "--json", "a"],
        &["policy", "check", "a", "b"],
    ] {
        let output = run(None, args);
        assert_eq!(status(&output), 2, "{args:?}: {}", stderr(&output));
        assert!(output.stdout.is_empty(), "{args:?}");
    }
}

/// With the vault off, a policy that requires it leaves nothing to log in
/// with: neither the keychain nor anybody is asked, and a scheduled run is
/// kept as one that did not run.
#[test]
fn a_vault_that_is_required_and_off_leaves_no_saved_login() {
    let (folder, policy) = file("vault: required\n");
    let workspace = folder.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(
        workspace.join("r1.yaml"),
        "address: 192.0.2.1\nplatform: frr\ncredential_profile: lab\n",
    )
    .unwrap();
    fs::write(workspace.join("_workspace.yaml"), "id: ws-1\n").unwrap();
    let data = folder.path().join("data");
    let run = |args: &[&str]| {
        let mut all = vec!["--test-run"];
        all.extend_from_slice(args);
        run_in(&data, Some(&policy), &all)
    };
    let why = "no saved login can be used: your organisation requires the vault, and it is off";
    let ws = workspace.to_str().unwrap();
    let refused = run(&["credentials", ws, "r1.yaml"]);
    assert_eq!(status(&refused), 1, "{}", stderr(&refused));
    assert!(stderr(&refused).contains(why), "{}", stderr(&refused));
    assert!(refused.stdout.is_empty());

    let nightly = [
        "backup",
        ws,
        "--scheduled",
        "Nightly",
        "--expect-digest",
        "00",
    ];
    let not_run = run(&nightly);
    assert_eq!(status(&not_run), 5, "{}", stderr(&not_run));
    assert!(stderr(&not_run).contains(why), "{}", stderr(&not_run));
    // Which the policy says to an administrator, too.
    let shown = stdout(&run(&["policy"]));
    assert!(shown.contains("Vault"), "{shown}");
}

/// The folders a workspace may be opened from hold for every command, and
/// are listed for a program as a list.
#[test]
fn a_workspace_from_another_folder_is_refused() {
    let ours = workspace();
    let theirs = workspace();
    let below = ours.path().join("region");
    fs::create_dir(&below).unwrap();
    let ours = ours.path().display();
    let (_folder, policy) = file(&format!("workspace_folders: ['{ours}']\n"));

    let listed = run_under(&policy, &["inventory", below.to_str().unwrap()]);
    assert_eq!(status(&listed), 0, "{}", stderr(&listed));
    for command in ["inventory", "tunnel", "backup"] {
        let refused = run_under(&policy, &[command, theirs.path().to_str().unwrap()]);
        let said = stderr(&refused);
        assert_eq!(status(&refused), 1, "{command}: {said}");
        assert!(
            said.contains(&format!(
                "your organisation allows workspaces in these folders only: {ours}"
            )),
            "{command}: {said}"
        );
    }

    let shown = run_under(&policy, &["policy", "--json"]);
    let answer: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(
        answer["settings"],
        json!([{
            "setting": "workspace_folders", "title": "Workspace folders", "rule": "set",
            "values": [ours.to_string()], "source": "file",
        }])
    );
}

/// The files Windows reads, where it looks for them; a second time replaces
/// them.
#[test]
fn the_template_for_group_policy_is_written_to_a_folder() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("PolicyDefinitions");
    for _ in 0..2 {
        let written = run(None, &["policy", "template", folder.to_str().unwrap()]);
        assert_eq!(status(&written), 0, "{}", stderr(&written));
        let files = [
            folder.join("enodix.admx"),
            folder.join("en-US").join("enodix.adml"),
        ];
        assert_eq!(
            stdout(&written),
            files
                .each_ref()
                .map(|file| format!("{}\n", file.display()))
                .concat()
        );
        let [settings, text] = files.map(|file| fs::read_to_string(file).unwrap());
        assert!(settings.contains("<policy name=\"legacy_crypto\" class=\"Machine\""));
        assert!(text.contains(">Outdated algorithms: forbidden</string>"));
    }
    let nowhere = run(None, &["policy", "template"]);
    assert_eq!(status(&nowhere), 2, "{}", stderr(&nowhere));
}
