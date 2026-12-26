//! The administrator's policy (#176) as the window learns of it: `policy_get`
//! and `policy-changed`, what the update commands answer under it, the
//! failure of a session that needs what it forbids, and that sessions, jobs
//! and Preferences go by its log folder. What a policy does is
//! the core's (`crates/core/tests/policy.rs`, `policy_enforcement.rs`).
//!
//! The policy is the process's, so each test runs in one of its own, under a
//! test run's policy file ([`alone`]).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use enodix_core::launch::Launch;
use enodix_core::policy::{start_test_run, Place, Reading};
use russh::{kex, Preferred};
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::{Heard, TestApp, COLS, ROWS};
use super::support::http::TestHttpServer;
use super::support::{TestSshServer, PASSWORD, USERNAME};
use super::{job_records, jumps};
use crate::policy::POLICY_CHANGED_EVENT;

/// Set in the process a test runs in alone.
const ALONE: &str = "ENODIX_TEST_ALONE";

/// The file is read every second, and a rule that is gone is looked for
/// twice.
const SOON: Duration = Duration::from_secs(30);

const NO_UPDATES: &str = "Your organisation installs updates of this program.";

/// Runs `test` (this module's, by name) in a process of its own, where
/// `body` runs.
fn alone(test: &str, body: impl FnOnce(&TestPolicy)) {
    if std::env::var(ALONE).as_deref() == Ok(test) {
        return body(&TestPolicy::none_yet());
    }
    let run = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("tests::policy::{test}"), "--nocapture"])
        .env(ALONE, test)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

/// The file that stands for this computer's policy.
struct TestPolicy {
    _folder: TempDir,
    file: PathBuf,
}

impl TestPolicy {
    /// Read from now on; there is no file yet.
    fn none_yet() -> Self {
        let own = Place::of_this_computer().unwrap().read();
        assert!(
            matches!(own, Reading::Absent { .. }),
            "this computer has a policy: the tests need one without"
        );
        let folder = TempDir::new().unwrap();
        let file = folder.path().join("policy.yaml");
        start_test_run(file.clone());
        Self {
            _folder: folder,
            file,
        }
    }

    /// The file says `text`, and the app has told its windows.
    fn becomes(&self, text: &str, told: &Heard<()>) {
        fs::write(&self.file, text).unwrap();
        told.recv_timeout(SOON).expect("the windows are told");
    }
}

#[test]
fn the_window_is_told_what_the_policy_decides() {
    alone(
        "the_window_is_told_what_the_policy_decides",
        |policy: &TestPolicy| {
            let server = block_on(TestHttpServer::serving(r#"{"version": "99.0.0"}"#));
            let endpoint = server.url("/latest.json");
            let app = TestApp::with_launch(|launch: &mut Launch| {
                launch.update_endpoint = Some(endpoint);
            });
            let told = app.hears(POLICY_CHANGED_EVENT);
            let get = || app.call("policy_get", json!({}));
            let legacy =
                |settings: Value| app.call("policy_held_settings", json!({ "settings": settings }));

            // None: nothing is locked, and the update is offered.
            let none = get();
            assert_eq!(none["report"]["set"], false);
            assert_eq!(
                (&none["preferences"], &none["settings"]),
                (&json!([]), &json!([]))
            );
            assert_eq!(legacy(json!({ "legacy_crypto": true })), json!([]));
            let offered = app.call("update_check_now", json!({}));
            assert_eq!(offered["kind"], "available");
            let asked = server.requests().len();

            policy.becomes("legacy_crypto: forbidden\nupdate_check: forbidden\n", &told);
            let view = get();
            assert_eq!(view["report"]["set"], true);
            assert_eq!(view["report"]["settings"][0]["setting"], "legacy_crypto");
            assert!(view["report"]["readAtMs"].is_u64());
            let locked = &view["preferences"][0];
            assert_eq!(locked["field"], "checkForUpdates");
            assert_eq!(
                (&locked["value"], &locked["overrides"]),
                (&json!(false), &json!(true))
            );
            assert_eq!(view["settings"][0]["field"], "legacy_crypto");
            assert_eq!(view["settings"][0]["note"], "Set by your organisation");
            // The one that is on says who turns it on.
            let on = legacy(json!({ "legacy_crypto": true }));
            assert_eq!(on[0]["overrides"], true);
            assert_ne!(on[0]["note"], view["settings"][0]["note"]);

            // The offer from before is not installed, and nobody is asked.
            assert_eq!(
                app.invoke("update_install", json!({})),
                Err(Value::String(NO_UPDATES.into()))
            );
            for check in ["update_check_now", "update_check_automatic"] {
                let answer = app.call(check, json!({}));
                assert_eq!(answer, json!({ "kind": "forbidden", "reason": NO_UPDATES }));
            }
            assert_eq!(server.requests().len(), asked);

            // The user's own choice is kept.
            assert_eq!(
                app.call("preferences_get", json!({}))["checkForUpdates"],
                true
            );

            policy.becomes("", &told);
            assert_eq!(get()["preferences"], json!([]));
        },
    );
}

#[test]
fn a_device_that_needs_outdated_algorithms_says_they_are_not_allowed() {
    alone(
        "a_device_that_needs_outdated_algorithms_says_they_are_not_allowed",
        |policy: &TestPolicy| {
            let device = block_on(TestSshServer::start_with_algorithms(Preferred {
                kex: vec![kex::DH_G14_SHA1].into(),
                ..Preferred::default()
            }));
            let app = TestApp::start();
            let told = app.hears(POLICY_CHANGED_EVENT);
            let fails = || {
                let session = app.open_session(json!({
                    "kind": "quick",
                    "host": "127.0.0.1",
                    "port": device.port(),
                    "username": USERNAME,
                    "login": { "kind": "password", "password": PASSWORD },
                    "jumpHost": null,
                    "legacyCrypto": false,
                    "terminalType": "xterm-256color",
                }));
                session.closed()["negotiation"].clone()
            };
            let failure = fails();
            assert_eq!(failure["legacyCryptoWouldHelp"], true);
            assert_eq!(failure["notAllowed"], false);
            let version = failure["version"].as_str().unwrap();
            assert!(version.starts_with("SSH-2.0-"), "{version}");

            policy.becomes("legacy_crypto: forbidden\n", &told);
            let failure = fails();
            assert_eq!(failure["legacyCryptoWouldHelp"], false);
            assert_eq!(failure["notAllowed"], true);
            assert_eq!(failure["needsOutdated"], true);
        },
    );
}

/// The user's own folder is another one, and comes back with their choice.
/// Under the policy sessions and jobs both go to its folder, and nothing
/// reaches a device while that cannot be written.
#[test]
fn logs_go_where_the_policy_says_or_nothing_is_opened() {
    alone(
        "logs_go_where_the_policy_says_or_nothing_is_opened",
        |policy: &TestPolicy| {
            let device = block_on(TestSshServer::start());
            let temp = TempDir::new().unwrap();
            let (app, mut preferences) = job_records::started(&temp.path().join("workspace"));
            let told = app.hears(POLICY_CHANGED_EVENT);
            let (mine, theirs) = (temp.path().join("mine"), temp.path().join("theirs"));
            preferences["logFolder"] = json!(mine);
            app.call("preferences_save", json!({ "preferences": preferences }));
            let root = || app.call("log_settings", json!({}))["root"].clone();
            assert_eq!(
                (&root()["source"], &root()["folder"]),
                (&json!("preference"), &json!(mine))
            );

            policy.becomes(
                &format!(
                    "session_logs: required\nlog_folder: '{}'\n",
                    theirs.display()
                ),
                &told,
            );
            let view = app.call("policy_get", json!({}));
            let locked = &view["preferences"][0];
            assert_eq!(
                (&locked["field"], &locked["value"], &locked["overrides"]),
                (&json!("logFolder"), &json!(theirs), &json!(true))
            );
            let off = json!({ "settings": { "logging": false } });
            let off = app.call("policy_held_settings", off);
            assert_eq!(
                (&off[0]["field"], &off[0]["value"], &off[0]["overrides"]),
                (&json!("logging"), &json!(true), &json!(true))
            );
            assert_eq!(root()["source"], "policy");
            let folder = PathBuf::from(root()["folder"].as_str().unwrap());
            assert_eq!(folder.parent(), Some(theirs.as_path()));

            let open = || {
                app.open_session(json!({
                    "kind": "quick",
                    "host": "127.0.0.1",
                    "port": device.port(),
                    "username": USERNAME,
                    "login": { "kind": "password", "password": PASSWORD },
                    "jumpHost": null,
                    "legacyCrypto": false,
                    "terminalType": "xterm-256color",
                }))
            };
            let mut session = open();
            let question = session.host_key_question();
            app.call(
                "session_decide_host_key",
                json!({
                    "id": session.id, "question": question["id"], "decision": "trustOnce",
                }),
            );
            session.connected();
            session.type_text("size\r");
            session.output_showing(&format!("{COLS}x{ROWS}"));
            session.close();
            session.closed();
            let id = job_records::run(&app);
            let started = |line: &Value| line["kind"] == "jobStarted";
            let lines = job_records::lines_with(&folder, started);
            assert!(
                lines.iter().any(|line| line["run"] == format!("ws-1/{id}")),
                "{lines:?}"
            );
            let check = app.call("logs_check", json!({}));
            assert_eq!(
                (&check["folder"], &check["unchanged"]),
                (&json!(folder), &json!(1)),
                "{check}"
            );
            assert!(!mine.exists());

            // As good as a disk that is full or away.
            let connections = device.connections();
            fs::rename(&theirs, temp.path().join("away")).unwrap();
            fs::write(&theirs, "").unwrap();
            let closed = open().closed();
            let reason = closed["reason"].as_str().unwrap();
            assert!(
                reason.starts_with("your organisation requires a log of every session"),
                "{reason}"
            );
            assert!(closed["advice"].as_str().unwrap().contains("Session logs"));
            assert_eq!(device.connections(), connections);

            // The user's own choice is as it was.
            let kept = app.call("preferences_get", json!({}));
            assert_eq!(kept["logFolder"], json!(mine));
            policy.becomes("", &told);
            assert_eq!(root()["source"], "preference");
        },
    );
}

/// The logins of before stay in the keychain, listed and unused, until the
/// vault is turned on; every window is told of that, and nobody turns it off.
#[test]
fn a_vault_that_is_required_is_asked_for_until_it_is_on() {
    alone(
        "a_vault_that_is_required_is_asked_for_until_it_is_on",
        |policy: &TestPolicy| {
            let device = block_on(TestSshServer::start());
            let temp = TempDir::new().unwrap();
            let root = temp.path().join("workspace");
            fs::create_dir_all(&root).unwrap();
            let host = format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
                device.port()
            );
            fs::write(root.join("r1.yaml"), host).unwrap();
            fs::write(root.join("_snippets.yaml"), "Show: show\n").unwrap();
            let (app, _saver) = TestApp::owning_saver();
            let told = app.hears(POLICY_CHANGED_EVENT);
            app.open_workspace(&root);
            let save = |name: &str| {
                app.invoke(
                    "profile_save",
                    json!({
                        "previous": null,
                        "draft": {
                            "name": name,
                            "username": USERNAME,
                            "auth": { "kind": "password", "password": PASSWORD },
                        },
                    }),
                )
            };
            save("lab").unwrap();
            let needs = || app.call("profiles_list", json!({}))["needs_vault"].clone();
            let schedules = || app.call("schedules_list", json!({}))["vault"].clone();
            assert_eq!((needs(), schedules()), (json!(false), json!(false)));
            let plan = app.call(
                "job_plan",
                json!({
                    "target": { "kind": "folder", "path": "" },
                    "step": { "kind": "snippet", "name": "Show", "answers": {}, "carryOn": false },
                }),
            );

            policy.becomes(
                "vault: required\nvault_lock_minutes: 15\nvault_lock_with_computer: required\n",
                &told,
            );
            let list = app.call("profiles_list", json!({}));
            assert_eq!(list["profiles"][0]["name"], "lab");
            assert_eq!((needs(), schedules()), (json!(true), json!(true)));
            assert_eq!(app.call("vault_offered", json!({})), false);
            let why = "your organisation requires the vault, and it is off";
            for refused in [
                save("other").unwrap_err(),
                app.try_open_session_in(json!({ "kind": "host", "id": "r1.yaml" }), app.open_tab())
                    .unwrap_err(),
            ] {
                assert!(refused.to_string().contains(why), "{refused}");
            }
            // Nor with what was read from the keychain before.
            let start = json!({ "plan": plan["id"], "confirmedProduction": [], "label": "all" });
            let refused = app.invoke("job_start", start).unwrap_err();
            assert!(
                refused.to_string().contains("plan the job again"),
                "{refused}"
            );
            assert_eq!(device.connections(), 0);
            // Who types the login gets in, and every tab is told to ask.
            let login = app.call("host_login", json!({ "id": "r1.yaml", "protocol": "ssh" }));
            assert_eq!(login["kind"], "withheld", "{login}");
            assert_eq!(login["profile"], "lab");
            assert!(login["why"].as_str().unwrap().contains(why), "{login}");
            let typed = json!({ "username": USERNAME, "password": PASSWORD });
            let session = app.open_session(json!({
                "kind": "host",
                "id": "r1.yaml",
                "credentials": typed,
            }));
            session.host_key_question();
            session.close();
            let held = &app.call("policy_get", json!({}))["preferences"];
            assert_eq!(
                (&held[0]["field"], &held[0]["value"], &held[0]["atMost"]),
                (&json!("vaultLockMinutes"), &json!(15), &json!(15))
            );
            assert_eq!(held[1]["field"], "vaultLockWithComputer");
            assert!(held[1].get("atMost").is_none());

            let changed = app.hears("vault-changed");
            let password = "correct horse battery staple";
            let master = json!({ "password": password, "repeated": password });
            assert_eq!(app.call("vault_turn_on", master), "unlocked");
            changed.recv_timeout(SOON).expect("the windows are told");
            assert_eq!((needs(), schedules()), (json!(false), json!(true)));
            save("other").unwrap();
            let session = app.open_session(json!({ "kind": "host", "id": "r1.yaml" }));
            session.host_key_question();
            session.close();
            let off = json!({ "password": password });
            let refused = app.invoke("vault_turn_off", off.clone()).unwrap_err();
            assert!(refused.to_string().contains("so it stays on"), "{refused}");

            policy.becomes("", &told);
            assert_eq!(app.call("vault_turn_off", off), "off");
            changed.recv_timeout(SOON).expect("the windows are told");
            assert_eq!((needs(), schedules()), (json!(false), json!(false)));
        },
    );
}

/// The controls of what goes around the network's own rules, a server that
/// runs and one that is started, and the shared connections to jump hosts,
/// which the app itself lets go of.
#[test]
fn the_ways_around_are_closed_while_the_app_runs() {
    alone(
        "the_ways_around_are_closed_while_the_app_runs",
        |policy: &TestPolicy| {
            let temp = TempDir::new().unwrap();
            let site = jumps::site();
            let app = &site.app;
            let told = app.hears(POLICY_CHANGED_EVENT);
            let session = site.logged_in();
            session.close();
            session.closed();
            let kept = || site.shared().as_array().unwrap().len();
            assert_eq!(kept(), 1, "for the next session");
            let start = || {
                let start = json!({
                    "folder": temp.path(), "address": "127.0.0.1", "port": 0,
                    "minutes": 5, "allowWrite": false, "anyAddress": true,
                });
                app.invoke("tftp_start", start)
            };
            assert_eq!(start().unwrap()["ended"], Value::Null);

            policy.becomes(
                "agent_forwarding: forbidden\nx11_forwarding: forbidden\n\
                 port_forwards: forbidden\n\
                 temporary_servers: forbidden\nshared_jump_logins: forbidden\n",
                &told,
            );
            let view = app.call("policy_get", json!({}));
            assert_eq!(view["preferences"][0]["field"], "shareJumpHosts");
            let settings = view["settings"].as_array().unwrap();
            let held: Vec<_> = settings.iter().map(|held| &held["field"]).collect();
            assert_eq!(held, ["agent_forwarding", "x11_forwarding", "forwards"]);

            jumps::eventually("the shared connection closed", || kept() == 0);
            jumps::eventually("the server stopped", || {
                app.call("tftp_status", json!({}))["ended"] == "notAllowed"
            });
            assert_eq!(
                start().unwrap_err(),
                "Your organisation does not allow the temporary servers."
            );
        },
    );
}

/// Workspaces are opened from the policy's folders only, in every way the
/// window has; the one that is open stays, and is read again as before.
#[test]
fn workspaces_are_opened_from_the_policys_folders_only() {
    alone(
        "workspaces_are_opened_from_the_policys_folders_only",
        |policy: &TestPolicy| {
            let temp = TempDir::new().unwrap();
            let folder = |name: &str| {
                let folder = temp.path().join(name);
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("r1.yaml"), "address: 192.0.2.1\n").unwrap();
                folder
            };
            let (ours, mine) = (folder("ours"), folder("mine"));
            let app = TestApp::start();
            let told = app.hears(POLICY_CHANGED_EVENT);
            app.open_workspace(&mine);
            policy.becomes(
                &format!("workspace_folders: ['{}']\n", ours.display()),
                &told,
            );

            std::fs::write(mine.join("r2.yaml"), "address: 192.0.2.2\n").unwrap();
            app.reload_workspace();
            let open = app.call("workspace_current", json!({}));
            assert_eq!(open["tree"]["hosts"].as_array().unwrap().len(), 2);
            assert_eq!(open["unavailable"], Value::Null);

            let new = temp.path().join("new");
            for (command, args) in [
                ("workspace_open", json!({ "path": mine, "confirmed": true })),
                ("workspace_create", json!({ "path": new })),
                ("workspace_restore", json!({})),
            ] {
                let error = app.invoke(command, args).unwrap_err();
                let said = error.as_str().unwrap();
                assert!(
                    said.contains("your organisation allows workspaces in these folders only: "),
                    "{command}: {said}"
                );
            }
            assert!(!new.exists());
            app.open_workspace(&ours);
        },
    );
}
