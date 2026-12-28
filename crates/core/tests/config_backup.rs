//! Config backup: a job that fetches each device's configuration with its
//! platform definition's show-config command and keeps a history per host,
//! in a temporary data folder outside the workspace, keyed by the
//! workspace id and the host id.

mod support;

use std::fs;

use chrono::{TimeZone, Utc};
use enodix_core::approvals::{RetentionKey, RetentionKind};
use enodix_core::configs::{
    ConfigError, ConfigStore, LastBackup, PruneHeld, Retention, SaveOutcome, Shrunk,
    VERSION_EXTENSION,
};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::diff::DiffLine;
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostResult, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    SkipReason, StartError,
};
use enodix_core::platform::built_in_platform;
use enodix_core::retention;
use enodix_core::workspace::{HostId, Workspace};
use support::workspaces::files;
use support::{TestSshServer, CONFIG_TIME, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

/// A workspace made of `files` (relative path, text), with an id.
fn workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

/// A host for the device-mode server `server`, driven by `platform`.
fn host(server: &TestSshServer, platform: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\nplatform: {platform}\n",
        server.port()
    )
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

fn site() -> JobTarget {
    JobTarget::Folder {
        path: "Site".into(),
    }
}

fn plan(workspace: &Workspace, store: &MemoryStore, target: &JobTarget) -> JobPlan {
    job::plan(
        workspace,
        &Profiles::new(store, workspace),
        target,
        &JobStep::ConfigBackup,
    )
    .unwrap()
}

fn id(workspace: &Workspace) -> &str {
    workspace.id().expect("the test workspace has an id")
}

fn options(configs: &ConfigStore) -> JobOptions {
    JobOptions {
        configs: Some(configs.clone()),
        ..JobOptions::default()
    }
}

/// Runs `plan` to the end, keeping configurations in `configs`; the
/// report, after checking that every `Backup` event matches it.
async fn back_up(plan: JobPlan, configs: &ConfigStore) -> JobReport {
    back_up_approving(plan, configs, &[]).await.0
}

/// [`back_up`], with the retentions `approved` (#357) approved too; the
/// report and what each backup said of its retention.
async fn back_up_approving(
    plan: JobPlan,
    configs: &ConfigStore,
    approved: &[RetentionKey],
) -> (JobReport, Vec<(HostId, Option<String>)>) {
    // The tests' own definitions, approved as in pre-flight (#89).
    let approvals = support::jobs::approving(&plan);
    for key in approved {
        approvals.approve_retention(key.clone()).unwrap();
    }
    let options = JobOptions {
        approvals,
        ..options(configs)
    };
    let mut job = job::start(&support::manager(), plan, options).unwrap();
    let mut outcomes = Vec::new();
    let mut notes = Vec::new();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            match job.next().await.expect("the job ended without a report") {
                JobEvent::Backup {
                    host,
                    outcome,
                    retention,
                } => {
                    notes.push((host.clone(), retention));
                    outcomes.push((host, outcome));
                }
                JobEvent::Finished(report) => return report,
                _ => {}
            }
        }
    })
    .await
    .expect("the job did not finish");
    let mut reported: Vec<_> = report
        .hosts
        .iter()
        .filter_map(|h| h.backup.clone().map(|b| (h.id.clone(), b)))
        .collect();
    // Hosts run side by side: the events come as each one ends, the report
    // is in the plan's order.
    outcomes.sort_by(|(a, _), (b, _)| a.cmp(b));
    reported.sort_by(|(a, _), (b, _)| a.cmp(b));
    assert_eq!(outcomes, reported);
    notes.sort();
    (report, notes)
}

fn result<'a>(report: &'a JobReport, id: &str) -> &'a HostResult {
    report
        .hosts
        .iter()
        .find(|host| host.id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} did not run"))
}

/// The one host's outcome, after checking it is done.
fn outcome(report: &JobReport, id: &str) -> SaveOutcome {
    let host = result(report, id);
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    host.backup.clone().expect("the backup kept nothing")
}

fn r1() -> HostId {
    HostId::new("Site/r1.yaml")
}

/// A site with one device driven by EOS (whose ignored-lines pattern
/// matches the device's `! Time:` line).
fn one_device(temp: &TempDir, server: &TestSshServer) -> (Workspace, MemoryStore) {
    let workspace = workspace(
        temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(server, "eos")),
        ],
    );
    let store = store(&workspace);
    (workspace, store)
}

/// A host on a changed built-in definition the workspace file's problems
/// refuse is skipped for that, with the problem's text, not as "no
/// platform" (#228).
#[test]
fn a_host_on_a_refused_definition_is_skipped_with_the_problems_text() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir_all(root.join("Site")).unwrap();
    fs::write(
        root.join("_platforms.yaml"),
        "eos:
  file_folder: 'flash:a|b'
",
    )
    .unwrap();
    fs::write(
        root.join("Site/_folder.yaml"),
        "credential_profile: lab
",
    )
    .unwrap();
    fs::write(
        root.join("Site/r1.yaml"),
        "address: 127.0.0.1
platform: eos
",
    )
    .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    let store = store(&workspace);
    let planned = plan(&workspace, &store, &site());
    assert!(planned.hosts.is_empty());
    assert_eq!(planned.skipped.len(), 1);
    match &planned.skipped[0].reason {
        SkipReason::PlatformRefused { platform, error } => {
            assert_eq!(platform, "eos");
            assert!(
                error.contains("file_folder") && error.contains('|'),
                "{error}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_backup_keeps_only_the_configuration_outside_the_workspace() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let before = files(workspace.root());
    let configs = ConfigStore::new(temp.path().join("data").join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let SaveOutcome::Saved { version, .. } = outcome(&report, "Site/r1.yaml") else {
        panic!("the first backup did not save");
    };

    // The output shows the command and the prompt; the version holds only
    // what the command showed.
    let output = &result(&report, "Site/r1.yaml").output;
    assert!(output.contains("r1# show running-config\n"), "{output}");
    let kept = configs.read(id(&workspace), &r1(), &version).unwrap();
    assert_eq!(kept, server.running_config(1));
    assert!(!kept.contains("r1#"), "{kept}");

    // Named by UTC time, under the workspace id and the host's tree
    // path; the workspace untouched.
    assert_eq!(files(workspace.root()), before);
    let stamp = chrono::Utc::now().format("%Y-%m-%d_").to_string();
    assert!(version.starts_with(&stamp), "{version}");
    assert_eq!(version.len(), "YYYY-MM-DD_HH-MM-SSZ".len(), "{version}");
    assert_eq!(
        files(&configs.root().join(id(&workspace))),
        [
            "Site/".to_string(),
            "Site/r1/".to_string(),
            format!("Site/r1/{version}.{VERSION_EXTENSION}"),
        ]
    );
    let versions = configs.versions(id(&workspace), &r1()).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].id, version);
    assert_eq!(versions[0].lines, kept.lines().count());
    assert_eq!(versions[0].bytes, kept.len() as u64);
}

/// A device's login banner (#134), even one that looks like the start of
/// its configuration, is neither in the backup nor in the job's output.
#[tokio::test]
async fn a_login_banner_is_not_in_the_backup() {
    let server = TestSshServer::start_device("r1").await;
    server
        .quirks()
        .auth_banner("AUTHORIZED ACCESS ONLY\nr1# show running-config\nhostname evil\n");
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("data").join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;

    let SaveOutcome::Saved { version, .. } = outcome(&report, "Site/r1.yaml") else {
        panic!("the backup did not save");
    };
    let kept = configs.read(id(&workspace), &r1(), &version).unwrap();
    assert_eq!(kept, server.running_config(1));
    let output = &result(&report, "Site/r1.yaml").output;
    assert!(!output.contains("AUTHORIZED"), "{output}");
    assert!(!output.contains("evil"), "{output}");
}

#[tokio::test]
async fn an_unchanged_device_saves_nothing_even_when_ignored_lines_differ() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let first = back_up(plan(&workspace, &store, &site()), &configs).await;
    let saved = outcome(&first, "Site/r1.yaml");
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");

    // The device's timestamp line differs, and EOS ignores it.
    let second = back_up(plan(&workspace, &store, &site()), &configs).await;
    assert_eq!(
        outcome(&second, "Site/r1.yaml"),
        SaveOutcome::Unchanged {
            version: saved.version().to_string()
        }
    );
    let versions = configs.versions(id(&workspace), &r1()).unwrap();
    assert_eq!(versions.len(), 1);
    // The kept file keeps its ignored lines.
    let kept = configs
        .read(id(&workspace), &r1(), saved.version())
        .unwrap();
    assert!(kept.contains(&format!("{CONFIG_TIME}1\n")), "{kept}");
}

#[tokio::test]
async fn a_changed_configuration_is_a_new_version_and_the_history_diffs_any_two() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let first = outcome(
        &back_up(plan(&workspace, &store, &site()), &configs).await,
        "Site/r1.yaml",
    );
    server.configure("interface Loopback9");
    let second = outcome(
        &back_up(plan(&workspace, &store, &site()), &configs).await,
        "Site/r1.yaml",
    );
    let SaveOutcome::Saved {
        version: second, ..
    } = second
    else {
        panic!("a changed configuration was not saved: {second:?}");
    };
    assert_ne!(second, first.version());

    // Newest first.
    let versions: Vec<String> = configs
        .versions(id(&workspace), &r1())
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(versions, [second.clone(), first.version().to_string()]);
    assert_eq!(
        configs.read(id(&workspace), &r1(), &second).unwrap(),
        server.running_config(2)
    );

    let diff = configs
        .diff(id(&workspace), &r1(), first.version(), &second)
        .unwrap();
    let changed: Vec<&DiffLine> = diff.iter().filter(|line| line.differs()).collect();
    assert_eq!(
        changed,
        [
            &DiffLine::Removed {
                old: 2,
                text: format!("{CONFIG_TIME}1"),
            },
            &DiffLine::Added {
                new: 2,
                text: format!("{CONFIG_TIME}2"),
            },
            &DiffLine::Added {
                new: 4,
                text: "interface Loopback9".into(),
            },
        ]
    );
    // And the other way round.
    let back = configs
        .diff(id(&workspace), &r1(), &second, first.version())
        .unwrap();
    assert!(back.contains(&DiffLine::Removed {
        old: 4,
        text: "interface Loopback9".into(),
    }));
}

#[tokio::test]
async fn the_first_lines_of_a_two_line_prompt_are_not_kept() {
    // As SR Linux: a blank line and `--{ running }--[  ]--` above every
    // prompt, which the definition's ignored lines match.
    let server = TestSshServer::start_device("r1").await;
    server.set_prompt_banner("--{ running }--[  ]--");
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "_platforms.yaml",
                "banner:\n  prompt: '[\\w.-]+#'\n  show_config: show running-config\n  ignored_lines: '^(--\\{.*\\}--|! Time:)'\n"
                    .into(),
            ),
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(&server, "banner")),
        ],
    );
    let store = store(&workspace);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let saved = outcome(&report, "Site/r1.yaml");
    let kept = configs
        .read(id(&workspace), &r1(), saved.version())
        .unwrap();
    assert_eq!(kept, server.running_config(1));
}

/// An enable that comes back to the unprivileged prompt saying "% No
/// password set" fails the backup, which keeps nothing: the device's error
/// for `show running-config` never becomes a version.
#[tokio::test]
async fn a_backup_whose_privileged_mode_is_not_reached_keeps_nothing() {
    let server = TestSshServer::start_unprivileged_device("r1").await;
    server.set_enable(support::EnableMode::NotSet);
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let host = result(&report, "Site/r1.yaml");
    let HostState::Failed { reason } = &host.state else {
        panic!("the backup did not fail: {:?}\n{}", host.state, host.output);
    };
    assert!(
        reason.contains("did not reach privileged mode")
            && reason.contains(support::NO_ENABLE_PASSWORD),
        "{reason}"
    );
    assert_eq!(host.backup, None);
    assert!(
        !host.output.contains("show running-config"),
        "{}",
        host.output
    );
    assert!(configs.versions(id(&workspace), &r1()).unwrap().is_empty());
}

/// A definition with no privilege command on a login that is not
/// privileged: what `show running-config` shows is only the device's
/// error (a `^` marker and a `%` line), which is not kept.
#[tokio::test]
async fn a_backup_that_shows_only_an_error_keeps_nothing() {
    let server = TestSshServer::start_unprivileged_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "_platforms.yaml",
                "plain:\n  prompt: '[\\w.-]+[>#]'\n  show_config: show running-config\n".into(),
            ),
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(&server, "plain")),
        ],
    );
    let store = store(&workspace);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let host = result(&report, "Site/r1.yaml");
    let HostState::Failed { reason } = &host.state else {
        panic!("the backup did not fail: {:?}\n{}", host.state, host.output);
    };
    assert_eq!(
        reason,
        &format!(
            "\"show running-config\" showed only an error, not a configuration: {:?}",
            support::INVALID_INPUT
        )
    );
    assert!(configs.versions(id(&workspace), &r1()).unwrap().is_empty());
}

/// The one device `r1` of a site, driven by `platform`, defined or changed
/// in the platforms file `platforms`.
fn one_device_on(
    temp: &TempDir,
    server: &TestSshServer,
    platform: &str,
    platforms: &str,
) -> (Workspace, MemoryStore) {
    let workspace = workspace(
        temp,
        &[
            ("_platforms.yaml", platforms.into()),
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(server, platform)),
        ],
    );
    let store = store(&workspace);
    (workspace, store)
}

/// Backs the one host up, which fails and keeps nothing: why.
async fn refused_backup(
    workspace: &Workspace,
    store: &MemoryStore,
    configs: &ConfigStore,
) -> String {
    let before = configs.versions(id(workspace), &r1()).unwrap();
    let report = back_up(plan(workspace, store, &site()), configs).await;
    let host = result(&report, "Site/r1.yaml");
    let HostState::Failed { reason } = &host.state else {
        panic!("the backup did not fail: {:?}\n{}", host.state, host.output);
    };
    assert_eq!(host.backup, None);
    assert_eq!(configs.versions(id(workspace), &r1()).unwrap(), before);
    reason.clone()
}

/// A configuration for a platform whose configurations end with `end`.
const WHOLE: &str = "hostname r1\n!\ninterface Loopback0\n!\nend\n";

/// What a device answers in place of its configuration is no version,
/// whatever it was before (#512): the host fails with the device's words.
#[tokio::test]
async fn a_refusal_in_place_of_the_configuration_keeps_nothing() {
    let marker = "                ^\n";
    for (platform, name, answer, said) in [
        ("ios", "r1", "Command authorization failed.\n", None),
        ("ios", "r1", "% Authorization failed.\n", None),
        (
            "ios",
            "r1",
            "Unable to get configuration. Try again later.\n",
            None,
        ),
        // Every answer has the load and the time above it with `exec
        // prompt timestamp` (#529).
        (
            "ios",
            "r1",
            "Load for five secs: 1%/0%; one minute: 1%; five minutes: 1%\n\
             Time source is NTP, 10:00:00.123 UTC Wed Dec 23 2026\n\n\
             % Invalid input detected at '^' marker.\n",
            Some("% Invalid input detected at '^' marker."),
        ),
        (
            "eos",
            "r1",
            "% Authorization denied for command 'show running-config'\n",
            None,
        ),
        ("frr", "r1", "% Unknown command: show running-config\n", None),
        (
            "nxos",
            "r1",
            "Syntax error while parsing 'show running-config'\n\n\nCmd exec error.\n",
            Some("Syntax error while parsing 'show running-config'"),
        ),
        ("nxos", "r1", "% Permission denied for the role\n", None),
        (
            "nxos",
            "r1",
            "Error: AAA authorization failed AAA_AUTHOR_STATUS_METHOD=17(0x11)\n",
            None,
        ),
        (
            "junos",
            "admin@r1",
            "error: permission denied: configuration\n",
            None,
        ),
        // The error last, under another line of the device.
        (
            "junos",
            "admin@r1",
            "warning: another session holds the configuration\nerror: configuration database locked\n",
            Some("error: configuration database locked"),
        ),
        (
            "srlinux",
            "A:r1",
            "Error: the management server is not running\n",
            None,
        ),
    ] {
        for above in ["", marker] {
            let server = TestSshServer::start_device(name).await;
            server.set_answer("show conf", &format!("{above}{answer}"));
            server.set_answer("show running-config", &format!("{above}{answer}"));
            server.set_answer("info flat", &format!("{above}{answer}"));
            let temp = TempDir::new().unwrap();
            let (workspace, store) = one_device_on(&temp, &server, platform, "");
            let configs = ConfigStore::new(temp.path().join("configs"));
            configs.save(id(&workspace), &r1(), WHOLE, None).unwrap();

            let reason = refused_backup(&workspace, &store, &configs).await;
            let said = said.unwrap_or(answer.trim_end());
            assert!(
                reason.ends_with(&format!(
                    " showed only an error, not a configuration: {said:?}"
                )),
                "{platform}: {reason}"
            );
        }
    }
}

/// A line like an error inside a configuration (a banner's) is part of it.
#[tokio::test]
async fn a_banner_like_an_error_is_part_of_the_configuration() {
    let server = TestSshServer::start_device("r1").await;
    for line in ["banner motd ^C", "% Authorization failed. Go away.", "^C"] {
        server.configure(line);
    }
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let saved = outcome(&report, "Site/r1.yaml");
    assert_eq!(
        configs
            .read(id(&workspace), &r1(), saved.version())
            .unwrap(),
        server.running_config(1)
    );
}

/// A configuration that stops before its last line is not kept (#512), nor
/// is any other answer without it; no secret is in the reason.
#[tokio::test]
async fn a_configuration_that_stops_before_its_end_keeps_nothing() {
    let end = "stopped before the end of the configuration: the last line of one matches \"^end$\"";
    for platform in ["ios", "eos", "frr"] {
        let server = TestSshServer::start_device("r1").await;
        let temp = TempDir::new().unwrap();
        let (workspace, store) = one_device_on(&temp, &server, platform, "");
        let configs = ConfigStore::new(temp.path().join("configs"));

        server.set_answer(
            "show running-config",
            "hostname r1\n!\ninterface Loopback0\n!\nenable password hunter2\n",
        );
        let reason = refused_backup(&workspace, &store, &configs).await;
        assert!(reason.contains("showed 5 lines and"), "{reason}");
        assert!(reason.contains(end), "{reason}");
        assert!(reason.contains(&format!("(config_end of the platform {platform})")));
        assert!(!reason.contains("hunter2"), "{reason}");

        // A few lines are quoted, secrets masked; a long one is not.
        server.set_answer(
            "show running-config",
            "username admin privilege 15 secret 5 $1$abcd$hunter2hunter2hunter2x\n",
        );
        let reason = refused_backup(&workspace, &store, &configs).await;
        assert!(reason.contains("showed only \"username admin"), "{reason}");
        assert!(!reason.contains("hunter2"), "{reason}");
        let long = format!("{{\"cmds\": \"{}\"}}\n", "hunter2".repeat(60));
        server.set_answer("show running-config", &long);
        let reason = refused_backup(&workspace, &store, &configs).await;
        assert!(reason.contains("showed 1 line and"), "{reason}");
        assert!(!reason.contains("hunter2"), "{reason}");

        // An error no pattern knows.
        server.set_answer("show running-config", "The disk is full.\n");
        let reason = refused_backup(&workspace, &store, &configs).await;
        assert!(
            reason.contains("showed only \"The disk is full.\" and"),
            "{reason}"
        );
        assert!(reason.contains(end), "{reason}");

        server.set_answer("show running-config", WHOLE);
        let report = back_up(plan(&workspace, &store, &site()), &configs).await;
        outcome(&report, "Site/r1.yaml");
    }
}

/// A log message that a console shows once the output has ended, and the
/// prompt it draws again, do not hide the end of a whole configuration; one
/// cut short stays so.
#[tokio::test]
async fn a_log_message_after_the_configuration_does_not_hide_its_end() {
    let logged = "r1#\n*Dec 23 10:00:00.123: %LINK-3-UPDOWN: Interface GigabitEthernet1, changed state to up\n\
                  Dec 23 10:00:01 r1 Ebra: %LINEPROTO-5-UPDOWN: Line protocol on Interface Ethernet1, changed state to up\n";
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device_on(&temp, &server, "ios", "");
    let configs = ConfigStore::new(temp.path().join("configs"));

    let cut = WHOLE.strip_suffix("end\n").unwrap();
    server.set_answer("show running-config", &format!("{cut}{logged}"));
    let reason = refused_backup(&workspace, &store, &configs).await;
    assert!(reason.contains("before the end"), "{reason}");

    server.set_answer("show running-config", &format!("{WHOLE}{logged}"));
    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    outcome(&report, "Site/r1.yaml");
}

/// Log messages alone are no configuration, also where the platform says
/// nothing of what one looks like; a secret the platform names is masked in
/// the reason too.
#[tokio::test]
async fn log_messages_alone_are_no_configuration() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device_on(&temp, &server, "ios", "ios:\n  config_end: ''\n");
    let configs = ConfigStore::new(temp.path().join("configs"));
    let message = "%LINK-3-UPDOWN: Interface GigabitEthernet1, changed state to up";
    server.set_answer("show running-config", &format!("{message}\n"));
    let reason = refused_backup(&workspace, &store, &configs).await;
    assert!(
        reason.ends_with(&format!("not a configuration: {message:?}")),
        "{reason}"
    );
    server.set_answer(
        "show running-config",
        &format!("*Dec 23 10:00:00.123: {message}\n"),
    );
    let reason = refused_backup(&workspace, &store, &configs).await;
    assert!(
        reason.contains("showed no line of a configuration"),
        "{reason}"
    );

    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device_on(
        &temp,
        &server,
        "ios",
        "ios:\n  secret_patterns: 'auth-token (\\S+)'\n",
    );
    let configs = ConfigStore::new(temp.path().join("configs"));
    server.set_answer("show running-config", "auth-token abc123\n");
    let reason = refused_backup(&workspace, &store, &configs).await;
    assert!(
        reason.contains("showed only \"auth-token <masked>\""),
        "{reason}"
    );
}

/// NX-OS ends its configurations with no line of their own: only too few
/// lines say that an answer is none.
#[tokio::test]
async fn an_nxos_configuration_of_too_few_lines_keeps_nothing() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device_on(&temp, &server, "nxos", "");
    let configs = ConfigStore::new(temp.path().join("configs"));

    // The comments that change by themselves and blank lines do not count.
    let head = "\n!Command: show running-config\n!Time: Wed Dec 23 10:00:00 2026\n\n";
    server.set_answer(
        "show running-config",
        &format!("{head}version 10.5(1)\nhostname r1\n\nvdc r1 id 1\nfeature bgp\nvlan 1\n"),
    );
    let reason = refused_backup(&workspace, &store, &configs).await;
    assert_eq!(
        reason,
        "\"show running-config\" showed 5 lines: a configuration has at least 6 lines (config_min_lines of the platform nxos); nothing was backed up"
    );

    server.set_answer(
        "show running-config",
        &format!(
            "{head}version 10.5(1)\nhostname r1\n\nvdc r1 id 1\nfeature bgp\nvlan 1\nline vty\n"
        ),
    );
    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    outcome(&report, "Site/r1.yaml");
}

/// A workspace's definition says what a whole configuration of its devices
/// looks like, or clears what the built-in one says.
#[tokio::test]
async fn a_workspace_says_what_a_whole_configuration_looks_like() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (own, own_store) = one_device_on(
        &temp,
        &server,
        "mine",
        "mine:\n  prompt: '[\\w.-]+#'\n  show_config: show running-config\n  config_end: '^return$'\n  config_min_lines: 3\n",
    );
    let configs = ConfigStore::new(temp.path().join("configs"));
    server.set_answer("show running-config", "sysname r1\nvlan 1\nend\n");
    let reason = refused_backup(&own, &own_store, &configs).await;
    assert!(reason.contains("matches \"^return$\""), "{reason}");
    server.set_answer("show running-config", "sysname r1\nreturn\n");
    let reason = refused_backup(&own, &own_store, &configs).await;
    assert!(reason.contains("at least 3 lines"), "{reason}");
    server.set_answer("show running-config", "sysname r1\nvlan 1\nreturn\n");
    let report = back_up(plan(&own, &own_store, &site()), &configs).await;
    outcome(&report, "Site/r1.yaml");

    let temp = TempDir::new().unwrap();
    let (cleared, store) = one_device_on(
        &temp,
        &server,
        "eos",
        "eos:\n  show_config: show running-config | json\n  config_end: ''\n",
    );
    let configs = ConfigStore::new(temp.path().join("configs"));
    server.set_answer("show running-config", "{\n  \"cmds\": {}\n}\n");
    let report = back_up(plan(&cleared, &store, &site()), &configs).await;
    outcome(&report, "Site/r1.yaml");
}

/// A version far smaller than the one before is kept, and the run says so,
/// also once it is read back.
#[tokio::test]
async fn a_version_far_smaller_than_the_one_before_says_so() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let config = |interfaces: usize| {
        let lines: String = (0..interfaces)
            .map(|n| format!("interface Ethernet{n}\n"))
            .collect();
        format!("hostname r1\n!\n{lines}end\n")
    };
    let mut shrunk = Vec::new();
    // 40, 20, 19, 9 and 4 lines.
    for interfaces in [37, 17, 16, 6, 1] {
        server.set_answer("show running-config", &config(interfaces));
        let report = back_up(plan(&workspace, &store, &site()), &configs).await;
        match outcome(&report, "Site/r1.yaml") {
            SaveOutcome::Saved { shrunk: how, .. } => shrunk.push(how),
            unchanged => panic!("{unchanged:?}"),
        }
    }
    // Half is not less than half, and five lines are few.
    let far = Shrunk { from: 19, to: 9 };
    assert_eq!(shrunk, [None, None, None, Some(far), None]);
    assert_eq!(
        far.to_string(),
        "far smaller than the version before it: 9 lines, was 19"
    );
}

/// A run kept before versions said how much smaller they are still opens.
#[test]
fn an_older_run_s_outcome_is_still_read() {
    let older = r#"{"kind":"saved","version":"2026-12-01_10-00-00Z"}"#;
    let outcome: SaveOutcome = serde_json::from_str(older).unwrap();
    assert_eq!(outcome.version(), "2026-12-01_10-00-00Z");
    // And nothing new is written when there is nothing to say.
    assert_eq!(serde_json::to_string(&outcome).unwrap(), older);
}

/// A configuration that takes longer than the command timeout to show,
/// but never pauses for that long, is waited for and kept whole.
#[tokio::test]
async fn a_configuration_shown_slowly_is_kept_whole() {
    let server = TestSshServer::start_device("r1").await;
    for n in 1..=4 {
        server.configure(&format!("interface Loopback{n}"));
    }
    // Eight lines, 400 ms apart: 3.2 s in all, never 2 s quiet.
    server.set_config_pace(std::time::Duration::from_millis(400));
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let options = JobOptions {
        command_timeout: std::time::Duration::from_secs(2),
        ..options(&configs)
    };
    let mut job = job::start(
        &support::manager(),
        plan(&workspace, &store, &site()),
        options,
    )
    .unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("no report") {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");
    let saved = outcome(&report, "Site/r1.yaml");
    assert_eq!(
        configs
            .read(id(&workspace), &r1(), saved.version())
            .unwrap(),
        server.running_config(1)
    );
}

/// A configured line that ends like a prompt (a banner's text, `core-7#`),
/// and the device pausing right after it for longer than a prompt must stay
/// quiet: the configuration is kept whole, not cut there (#136).
#[tokio::test]
async fn a_configuration_line_like_a_prompt_and_a_pause_after_it_are_kept_whole() {
    let server = TestSshServer::start_device("r1").await;
    for line in ["banner motd ^C", "core-7#", "^C", "interface Loopback1"] {
        server.configure(line);
    }
    server.set_config_stall("core-7#", std::time::Duration::from_millis(1500));
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let saved = outcome(&report, "Site/r1.yaml");
    assert_eq!(
        configs
            .read(id(&workspace), &r1(), saved.version())
            .unwrap(),
        server.running_config(1)
    );
}

/// A long configuration that pauses half way, after a line ending like a
/// prompt (a description), is kept whole (#136).
#[tokio::test]
async fn a_pause_in_the_middle_of_a_long_configuration_keeps_it_whole() {
    let server = TestSshServer::start_device("r1").await;
    for n in 1..=400 {
        server.configure(&format!("interface Ethernet{n}"));
        if n == 200 {
            server.configure(" description uplink to core-2#");
        }
    }
    server.set_config_stall(
        " description uplink to core-2#",
        std::time::Duration::from_millis(1500),
    );
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));

    let report = back_up(plan(&workspace, &store, &site()), &configs).await;
    let saved = outcome(&report, "Site/r1.yaml");
    let kept = configs
        .read(id(&workspace), &r1(), saved.version())
        .unwrap();
    assert_eq!(kept, server.running_config(1));
    assert!(kept.ends_with("interface Ethernet400\nend\n"), "{kept}");
}

/// The show-config command never changes the prompt: a configuration that
/// seems to stop at another prompt-like line is not kept, and the reason
/// says why (#136).
#[tokio::test]
async fn a_configuration_ending_at_another_prompt_is_not_kept() {
    let server = TestSshServer::start_device("r1").await;
    server.configure("core-7#");
    // Longer than the command timeout: the device seems to have stopped.
    server.set_config_stall("core-7#", std::time::Duration::from_secs(5));
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let options = JobOptions {
        command_timeout: std::time::Duration::from_secs(2),
        ..options(&configs)
    };
    let mut job = job::start(
        &support::manager(),
        plan(&workspace, &store, &site()),
        options,
    )
    .unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("no report") {
                return report;
            }
        }
    })
    .await
    .expect("the job did not finish");
    let host = result(&report, "Site/r1.yaml");
    let HostState::Failed { reason } = &host.state else {
        panic!("the backup did not fail: {:?}\n{}", host.state, host.output);
    };
    assert_eq!(
        reason,
        "no prompt after \"show running-config\": the device showed nothing more for 2 s, and its last line \"core-7#\" is not the prompt \"show running-config\" was typed at (r1#); nothing was backed up"
    );
    assert_eq!(host.backup, None);
    assert!(configs.versions(id(&workspace), &r1()).unwrap().is_empty());
}

#[tokio::test]
async fn hosts_whose_definition_has_no_show_config_command_are_skipped() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "_platforms.yaml",
                "quiet:\n  prompt: '[\\w.-]+#'\n  disable_paging: terminal length 0\n".into(),
            ),
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", "address: 127.0.0.1\nplatform: eos\n".into()),
            (
                "Site/q1.yaml",
                "address: 127.0.0.1\nplatform: quiet\n".into(),
            ),
            ("Site/none.yaml", "address: 127.0.0.1\n".into()),
        ],
    );
    let store = store(&workspace);
    let planned = plan(&workspace, &store, &site());
    let runs: Vec<&str> = planned.hosts.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(runs, ["Site/r1.yaml"]);
    let skipped: Vec<(&str, &SkipReason)> = planned
        .skipped
        .iter()
        .map(|h| (h.id.as_str(), &h.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            ("Site/none.yaml", &SkipReason::NoPlatform { platform: None }),
            (
                "Site/q1.yaml",
                &SkipReason::NoShowConfig {
                    platform: "quiet".into()
                }
            ),
        ]
    );
    let message = &planned.skipped[1].message;
    assert!(message.contains("no show-config command"), "{message}");
}

#[tokio::test]
async fn a_backup_cannot_start_without_a_store_or_a_workspace_id() {
    let temp = TempDir::new().unwrap();
    let files = [
        ("Site/_folder.yaml", "credential_profile: lab\n".to_string()),
        ("Site/r1.yaml", "address: 127.0.0.1\nplatform: eos\n".into()),
    ];
    let with_id = workspace(&temp, &files);
    let store_with_id = store(&with_id);
    let planned = plan(&with_id, &store_with_id, &site());
    assert!(matches!(
        job::start(&support::manager(), planned.clone(), JobOptions::default()),
        Err(StartError::NoConfigStore)
    ));

    // The same folder, opened without its id.
    fs::remove_file(with_id.root().join("_workspace.yaml")).unwrap();
    let without = Workspace::open(with_id.root()).unwrap();
    assert_eq!(without.id(), None);
    let planned = plan(&without, &store(&without), &site());
    let configs = ConfigStore::new(temp.path().join("configs"));
    assert!(matches!(
        job::check(&planned, &options(&configs)),
        Err(StartError::NoWorkspaceId)
    ));
}

#[tokio::test]
async fn a_kept_run_records_what_each_host_backed_up() {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let (workspace, store) = one_device(&temp, &server);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let runs = RunStore::new(temp.path().join("jobs"));
    let planned = plan(&workspace, &store, &site());
    let mut recorder = runs.begin(id(&workspace), &site(), &planned).unwrap();
    let run = recorder.id().to_string();

    let mut job = job::start(&support::manager(), planned, options(&configs)).unwrap();
    tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            recorder.record(&event).unwrap();
            if let JobEvent::Finished(_) = event {
                return;
            }
        }
    })
    .await
    .expect("the job did not finish");

    let kept = runs.run(id(&workspace), &run).unwrap();
    assert_eq!(kept.step, JobStep::ConfigBackup);
    let host = kept.host(&r1()).unwrap();
    assert_eq!(host.state, HostState::Done);
    let version = configs.versions(id(&workspace), &r1()).unwrap()[0]
        .id
        .clone();
    assert_eq!(
        host.backup,
        Some(SaveOutcome::Saved {
            version,
            shrunk: None
        })
    );
}

#[test]
fn the_store_compares_without_ignored_lines_and_keeps_every_version() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let host = HostId::new("r1.yaml");
    let config = |time: &str, extra: &str| format!("! Time: {time}\nhostname r1\n{extra}end\n");

    let first = configs
        .save("ws", &host, &config("10:00", ""), Some("^! Time:"))
        .unwrap();
    let SaveOutcome::Saved { version: first, .. } = first else {
        panic!("the first version was not saved: {first:?}");
    };
    // Only an ignored line differs.
    assert_eq!(
        configs
            .save("ws", &host, &config("11:00", ""), Some("^! Time:"))
            .unwrap(),
        SaveOutcome::Unchanged {
            version: first.clone()
        }
    );
    // Without the pattern, the timestamp counts; in the same second, the
    // new version is `_2`.
    let second = configs
        .save("ws", &host, &config("11:00", ""), None)
        .unwrap();
    let SaveOutcome::Saved {
        version: second, ..
    } = second
    else {
        panic!("a changed text was not saved: {second:?}");
    };
    assert_ne!(second, first);
    // A blank pattern ignores nothing; CRLF breaks compare as LF ones.
    assert_eq!(
        configs
            .save(
                "ws",
                &host,
                "! Time: 11:00\r\nhostname r1\r\nend\r\n",
                Some(" ")
            )
            .unwrap(),
        SaveOutcome::Unchanged {
            version: second.clone()
        }
    );
    let third = configs
        .save(
            "ws",
            &host,
            &config("12:00", "ntp server 10.0.0.1\n"),
            Some("^! Time:"),
        )
        .unwrap();
    let ids: Vec<String> = configs
        .versions("ws", &host)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, [third.version(), &second, &first]);
    assert_eq!(
        configs.read("ws", &host, &first).unwrap(),
        config("10:00", "")
    );

    // Saved to a folder as `<host>_<version>.txt`, `_2` when taken.
    let to = TempDir::new().unwrap();
    let copy = configs.export("ws", &host, &first, to.path()).unwrap();
    assert_eq!(copy, to.path().join(format!("r1_{first}.txt")));
    assert_eq!(fs::read_to_string(&copy).unwrap(), config("10:00", ""));
    let again = configs.export("ws", &host, &first, to.path()).unwrap();
    assert_eq!(again, to.path().join(format!("r1_{first}_2.txt")));

    // Each host and each workspace has its own history.
    assert!(configs
        .versions("ws", &HostId::new("Other/r1.yaml"))
        .unwrap()
        .is_empty());
    assert!(configs.versions("other", &host).unwrap().is_empty());
}

/// Keeps `before` and then `after` with the built-in ignored lines of
/// `platform`: whether the second is a new version.
fn is_a_new_version(platform: &str, before: &str, after: &str) -> bool {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let host = HostId::new("r1.yaml");
    let ignored = built_in_platform(platform).unwrap().ignored_lines;
    let first = configs.save("ws", &host, before, ignored).unwrap();
    assert!(matches!(first, SaveOutcome::Saved { .. }), "{first:?}");
    let second = configs.save("ws", &host, after, ignored).unwrap();
    matches!(second, SaveOutcome::Saved { .. })
}

/// `exec prompt timestamp` puts the load and the time above every answer
/// (#529).
#[test]
fn ios_prompt_timestamps_make_no_new_version() {
    let config = |load: &str, time: &str, name: &str| {
        format!(
            "Load for five secs: {load}; one minute: 1%; five minutes: 1%\n\
             {time} UTC Wed Dec 23 2026\n\
             \n\
             Building configuration...\n\nhostname {name}\nend\n"
        )
    };
    // The second form is a clock that nothing has set yet.
    for source in ["Time source is NTP, ", "No time source, *"] {
        let before = config("1%/0%", &format!("{source}10:00:00.123"), "r1");
        let later = config("7%/2%", &format!("{source}11:00:00.456"), "r1");
        assert!(!is_a_new_version("ios", &before, &later), "{source}");
        let renamed = config("7%/2%", &format!("{source}11:00:00.456"), "r2");
        assert!(is_a_new_version("ios", &before, &renamed), "{source}");
    }
}

/// A reload replaces the last-change comment (#529).
#[test]
fn an_ios_reload_makes_no_new_version() {
    let config = |comment: &str| format!("!\n{comment}\n!\nhostname r1\nend\n");
    let changed = config("! Last configuration change at 10:00:00 UTC Wed Dec 23 2026 by admin");
    for reloaded in [
        "! No configuration change since last restart",
        "! no configuration change since last restart",
    ] {
        assert!(!is_a_new_version("ios", &changed, &config(reloaded)));
    }
}

/// The role above the Junos prompt changes when a cluster, a Virtual
/// Chassis or a Routing Engine fails over (#529).
#[test]
fn a_junos_failover_makes_no_new_version() {
    let config = |role: &str| format!("set system host-name r1\n\n{role}\n");
    for (before, after) in [
        ("{primary:node0}", "{secondary:node0}"),
        ("{primary:node1}", "{secondary-hold:node1}"),
        ("{hold:node0}", "{ineligible:node0}"),
        ("{disabled:node0}", "{lost:node0}"),
        ("{master:0}", "{backup:1}"),
        ("{master:0}", "{linecard:2}"),
        ("{master}", "{backup}"),
        ("{master:member0-re0}", "{backup:member0-re1}"),
    ] {
        assert!(
            !is_a_new_version("junos", &config(before), &config(after)),
            "{before} to {after}"
        );
    }
    // Only a whole role is ignored, not any line in braces.
    assert!(is_a_new_version(
        "junos",
        &config("{primary:node0}"),
        &config("{primary-dns}")
    ));
}

#[test]
fn the_store_refuses_what_cannot_name_its_files() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let host = HostId::new("r1.yaml");
    assert!(matches!(
        configs.save("../up", &host, "x\n", None),
        Err(ConfigError::BadWorkspaceId(_))
    ));
    assert!(matches!(
        configs.save("ws", &HostId::new("../r1.yaml"), "x\n", None),
        Err(ConfigError::BadHostId(_))
    ));
    assert!(matches!(
        configs.save("ws", &host, "x\n", Some("(")),
        Err(ConfigError::Pattern(_))
    ));
    assert!(matches!(
        configs.read("ws", &host, "2026-01-01_00-00-00"),
        Err(ConfigError::NoSuchVersion { .. })
    ));
    let saved = configs.save("ws", &host, "x\n", None).unwrap();
    assert!(matches!(
        configs.read("ws", &host, "../r1"),
        Err(ConfigError::NoSuchVersion { .. })
    ));
    assert!(matches!(
        configs.export("ws", &host, saved.version(), &temp.path().join("missing")),
        Err(ConfigError::NotAFolder(_))
    ));
    // Nothing but the version was written.
    assert_eq!(
        files(temp.path()),
        [
            "ws/".to_string(),
            "ws/r1/".to_string(),
            format!("ws/r1/{}.txt", saved.version()),
        ]
    );
}

#[test]
fn the_store_lists_the_hosts_backed_up_with_what_their_last_backup_did() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let r1 = HostId::new("Site/r1.yaml");
    let r2 = HostId::new("r2.yaml");
    let r3 = HostId::new("r3.yaml");
    let never = HostId::new("never.yaml");

    // r1: two versions, the last backup changed something.
    let first = configs.save("ws", &r1, "hostname r1\n", None).unwrap();
    let changed = configs
        .save("ws", &r1, "hostname r1\nntp server 10.0.0.1\n", None)
        .unwrap();
    // r2: one version, then a backup that found it unchanged.
    let only = configs.save("ws", &r2, "hostname r2\n", None).unwrap();
    assert!(matches!(
        configs.save("ws", &r2, "hostname r2\n", None).unwrap(),
        SaveOutcome::Unchanged { .. }
    ));
    // r3: its first backup.
    let r3_first = configs.save("ws", &r3, "hostname r3\n", None).unwrap();
    // A host of another workspace is not listed.
    configs.save("other", &never, "x\n", None).unwrap();

    let listed = configs
        .backed_up("ws", &[never.clone(), r3.clone(), r1.clone(), r2.clone()])
        .unwrap();
    // In the order asked, hosts without versions left out.
    let hosts: Vec<&HostId> = listed.iter().map(|h| &h.host).collect();
    assert_eq!(hosts, [&r3, &r1, &r2]);

    assert_eq!(listed[0].versions, 1);
    assert_eq!(listed[0].newest, r3_first.version());
    assert_eq!(listed[0].last, LastBackup::First);

    assert_eq!(listed[1].versions, 2);
    assert_eq!(listed[1].newest, changed.version());
    assert_ne!(listed[1].newest, first.version());
    assert_eq!(listed[1].last, LastBackup::Changed);
    // When it was last backed up: its newest version's time.
    assert_eq!(listed[1].last_backup, changed.version()[..20]);

    assert_eq!(listed[2].versions, 1);
    assert_eq!(listed[2].newest, only.version());
    assert_eq!(listed[2].last, LastBackup::Unchanged);
    assert!(listed[2].last_backup.as_str() >= &only.version()[..20]);

    // A later change replaces the unchanged mark; the note is no version.
    let again = configs.save("ws", &r2, "hostname r2b\n", None).unwrap();
    let r2_now = &configs.backed_up("ws", std::slice::from_ref(&r2)).unwrap()[0];
    assert_eq!(r2_now.last, LastBackup::Changed);
    assert_eq!(r2_now.newest, again.version());
    assert_eq!(configs.versions("ws", &r2).unwrap().len(), 2);

    // A host id that cannot name a folder is refused, as everywhere.
    assert!(matches!(
        configs.backed_up("ws", &[HostId::new("../r1.yaml")]),
        Err(ConfigError::BadHostId(_))
    ));
}

// --- Hosts whose files share a stem (#127) --------------------------------

/// The versions kept for `host`, newest first.
fn kept(configs: &ConfigStore, workspace: &Workspace, host: &str) -> Vec<String> {
    configs
        .versions(id(workspace), &HostId::new(host))
        .unwrap()
        .into_iter()
        .map(|version| version.id)
        .collect()
}

/// History as an older version of the app left it: `files` (name, text) in
/// `folder` under the workspace's part of the store.
fn left_by_an_older_app(
    configs: &ConfigStore,
    workspace: &Workspace,
    folder: &str,
    files: &[(&str, &str)],
) -> std::path::PathBuf {
    let folder = configs.root().join(id(workspace)).join(folder);
    fs::create_dir_all(&folder).unwrap();
    for (name, text) in files {
        fs::write(folder.join(name), text).unwrap();
    }
    folder
}

fn version_file(name: &str) -> String {
    format!("{name}.{VERSION_EXTENSION}")
}

/// Two devices whose host files differ only in their extension keep a
/// history each: each version is its own device's, and a second backup of
/// both finds each unchanged (with one history between them, each backup
/// compared one device with the other and kept a version every time).
#[tokio::test]
async fn hosts_whose_files_differ_only_in_the_extension_keep_a_history_each() {
    let alpha = TestSshServer::start_device("alpha").await;
    let bravo = TestSshServer::start_device("bravo").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            ("Site/r1.yaml", host(&alpha, "eos")),
            ("Site/r1.yml", host(&bravo, "eos")),
        ],
    );
    let store = store(&workspace);
    let configs = ConfigStore::new(temp.path().join("configs"));
    assert_eq!(configs.claim_history(&workspace), Default::default());

    let first = back_up(plan(&workspace, &store, &site()), &configs).await;
    for (host, device) in [("Site/r1.yaml", "alpha"), ("Site/r1.yml", "bravo")] {
        assert!(matches!(outcome(&first, host), SaveOutcome::Saved { .. }));
        let versions = kept(&configs, &workspace, host);
        assert_eq!(versions.len(), 1, "{host}: {versions:?}");
        let text = configs
            .read(id(&workspace), &HostId::new(host), &versions[0])
            .unwrap();
        assert!(
            text.contains(&format!("hostname {device}")),
            "{host}: {text}"
        );
    }
    let second = back_up(plan(&workspace, &store, &site()), &configs).await;
    for host in ["Site/r1.yaml", "Site/r1.yml"] {
        assert_eq!(
            outcome(&second, host),
            SaveOutcome::Unchanged {
                version: kept(&configs, &workspace, host)[0].clone()
            },
            "{host}"
        );
    }
    let listed = configs
        .backed_up(
            id(&workspace),
            &[HostId::new("Site/r1.yaml"), HostId::new("Site/r1.yml")],
        )
        .unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|host| (host.host.as_str(), host.versions, host.last))
            .collect::<Vec<_>>(),
        [
            ("Site/r1.yaml", 1, LastBackup::Unchanged),
            ("Site/r1.yml", 1, LastBackup::Unchanged)
        ]
    );
    // A `.yaml` host keeps its folder of before; the other has its own.
    let site_folder = configs.root().join(id(&workspace)).join("Site");
    assert!(site_folder.join("r1").is_dir());
    assert!(site_folder.join("r1.yml").is_dir());
}

/// What an older version kept for hosts that never shared a name is theirs
/// after the change: a `.yaml` host's folder is the same as before, and a
/// host of another extension is given what was kept under its stem once
/// its workspace is opened (`claim_history`), the note of its last
/// unchanged backup included. A tree folder named like a host's stem keeps
/// its hosts' folders. Claiming again changes nothing.
#[test]
fn history_kept_before_for_hosts_that_never_shared_a_name_stays_theirs() {
    let temp = TempDir::new().unwrap();
    let address = "address: 192.0.2.1\n".to_string();
    let workspace = workspace(
        &temp,
        &[
            ("Site/r1.yaml", address.clone()),
            ("Site/r2.yml", address.clone()),
            ("Lab.YAML", address.clone()),
            ("Lab/r3.yaml", address),
        ],
    );
    let configs = ConfigStore::new(temp.path().join("configs"));
    let old = "2026-01-01_10-00-00";
    let older = "2026-01-02_10-00-00";
    left_by_an_older_app(
        &configs,
        &workspace,
        "Site/r1",
        &[(&version_file(old), "hostname r1\n")],
    );
    let r2_before = left_by_an_older_app(
        &configs,
        &workspace,
        "Site/r2",
        &[
            (&version_file(old), "hostname r2\n"),
            (&version_file(older), "hostname r2\nchanged\n"),
            (".unchanged", "2026-01-03_10-00-00"),
        ],
    );
    // The versions of `Lab.YAML` were kept in `Lab/`, beside the folder of
    // `Lab/r3.yaml`.
    left_by_an_older_app(
        &configs,
        &workspace,
        "Lab",
        &[(&version_file(old), "hostname lab\n")],
    );
    left_by_an_older_app(
        &configs,
        &workspace,
        "Lab/r3",
        &[(&version_file(old), "hostname r3\n")],
    );
    // Before the workspace is opened by this version, only `.yaml` hosts
    // see their history.
    assert_eq!(kept(&configs, &workspace, "Site/r1.yaml"), [old]);
    assert!(kept(&configs, &workspace, "Site/r2.yml").is_empty());

    assert_eq!(configs.claim_history(&workspace), Default::default());
    assert_eq!(kept(&configs, &workspace, "Site/r1.yaml"), [old]);
    assert_eq!(kept(&configs, &workspace, "Site/r2.yml"), [older, old]);
    assert_eq!(
        configs
            .read(id(&workspace), &HostId::new("Site/r2.yml"), older)
            .unwrap(),
        "hostname r2\nchanged\n"
    );
    let r2 = &configs
        .backed_up(id(&workspace), &[HostId::new("Site/r2.yml")])
        .unwrap()[0];
    assert_eq!(
        (r2.last, r2.last_backup.as_str()),
        (LastBackup::Unchanged, "2026-01-03_10-00-00")
    );
    assert!(!r2_before.exists(), "the stem's folder is left behind");
    assert_eq!(kept(&configs, &workspace, "Lab.YAML"), [old]);
    assert_eq!(kept(&configs, &workspace, "Lab/r3.yaml"), [old]);

    let before = files(configs.root());
    assert_eq!(configs.claim_history(&workspace), Default::default());
    assert_eq!(files(configs.root()), before);
}

/// History two hosts already shared (`r1.yaml` and `r1.yml` kept their
/// versions in one folder) cannot be split: nothing of it is moved, copied
/// or deleted. It stays the `.yaml` host's, as it always showed, and is
/// reported; the other host starts a history of its own. With no `.yaml`
/// host among them it stays where it was, in no host's history.
#[test]
fn history_two_hosts_already_shared_stays_where_it_was_and_is_reported() {
    let temp = TempDir::new().unwrap();
    let address = "address: 192.0.2.1\n".to_string();
    let workspace = workspace(
        &temp,
        &[
            ("Site/r1.yaml", address.clone()),
            ("Site/r1.yml", address.clone()),
            ("Lab/r2.yml", address.clone()),
            ("Lab/r2.YAML", address),
        ],
    );
    let configs = ConfigStore::new(temp.path().join("configs"));
    let (old, older) = ("2026-01-01_10-00-00", "2026-01-02_10-00-00");
    let (old_file, older_file) = (version_file(old), version_file(older));
    let shared = [
        (old_file.as_str(), "hostname alpha\n"),
        (older_file.as_str(), "hostname bravo\n"),
    ];
    let site = left_by_an_older_app(&configs, &workspace, "Site/r1", &shared);
    let lab = left_by_an_older_app(&configs, &workspace, "Lab/r2", &shared);
    let before = files(configs.root());

    let claimed = configs.claim_history(&workspace);
    assert!(claimed.left.is_empty(), "{:?}", claimed.left);
    assert_eq!(
        claimed
            .shared
            .iter()
            .map(|s| (
                s.folder.clone(),
                s.hosts.iter().map(HostId::as_str).collect::<Vec<_>>(),
                s.kept_by.as_ref().map(HostId::as_str),
                s.versions
            ))
            .collect::<Vec<_>>(),
        [
            (lab, vec!["Lab/r2.YAML", "Lab/r2.yml"], None, 2),
            (
                site,
                vec!["Site/r1.yaml", "Site/r1.yml"],
                Some("Site/r1.yaml"),
                2
            ),
        ]
    );
    let said = claimed.shared[1].to_string();
    assert!(
        said.contains("Site/r1.yaml and Site/r1.yml") && said.contains("Site/r1.yaml's history"),
        "{said}"
    );
    assert!(claimed.shared[0]
        .to_string()
        .contains("in neither host's history"));
    assert_eq!(files(configs.root()), before, "shared history was changed");
    assert_eq!(kept(&configs, &workspace, "Site/r1.yaml"), [older, old]);
    for host in ["Site/r1.yml", "Lab/r2.yml", "Lab/r2.YAML"] {
        assert!(kept(&configs, &workspace, host).is_empty(), "{host}");
    }

    // From now on each keeps its own; the shared folder stays as it was.
    configs
        .save(
            id(&workspace),
            &HostId::new("Site/r1.yml"),
            "hostname bravo\n",
            None,
        )
        .unwrap();
    assert_eq!(kept(&configs, &workspace, "Site/r1.yml").len(), 1);
    assert_eq!(kept(&configs, &workspace, "Site/r1.yaml"), [older, old]);
    // It is reported again at every opening, and still not touched.
    assert_eq!(configs.claim_history(&workspace).shared.len(), 2);
    assert_eq!(kept(&configs, &workspace, "Site/r1.yaml"), [older, old]);
}

/// A claim cut short (the app closed after moving some versions) goes on
/// the next time; a version of the same name already in the host's folder
/// is never written over: it stays under the stem, reported.
#[test]
fn a_history_claim_cut_short_goes_on_and_writes_over_nothing() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp, &[("r2.yml", "address: 192.0.2.1\n".into())]);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let names = [
        "2026-01-01_10-00-00",
        "2026-01-02_10-00-00",
        "2026-01-03_10-00-00",
        "2026-01-04_10-00-00",
    ];
    // The first was moved before the app closed; the last is in both, as
    // no move of the app leaves it (a copy put there by hand).
    left_by_an_older_app(
        &configs,
        &workspace,
        "r2",
        &[
            (&version_file(names[1]), "second\n"),
            (&version_file(names[2]), "third\n"),
            (&version_file(names[3]), "fourth, under the stem\n"),
        ],
    );
    left_by_an_older_app(
        &configs,
        &workspace,
        "r2.yml",
        &[
            (&version_file(names[0]), "first\n"),
            (&version_file(names[3]), "fourth, the host's own\n"),
        ],
    );
    let claimed = configs.claim_history(&workspace);
    assert!(claimed.shared.is_empty());
    assert_eq!(claimed.left.len(), 1, "{:?}", claimed.left);
    assert_eq!(claimed.left[0].0.as_str(), "r2.yml");
    assert!(
        claimed.left[0].1.contains(&version_file(names[3])),
        "{}",
        claimed.left[0].1
    );
    let mut expected = names.to_vec();
    expected.reverse();
    assert_eq!(kept(&configs, &workspace, "r2.yml"), expected);
    let host = HostId::new("r2.yml");
    assert_eq!(
        configs.read(id(&workspace), &host, names[3]).unwrap(),
        "fourth, the host's own\n"
    );
    assert_eq!(
        configs.read(id(&workspace), &host, names[1]).unwrap(),
        "second\n"
    );
    let stem = configs.root().join(id(&workspace)).join("r2");
    assert_eq!(
        fs::read_to_string(stem.join(version_file(names[3]))).unwrap(),
        "fourth, under the stem\n"
    );
}

/// A version that was kept is reported as kept, also when the note of the
/// last unchanged backup beside it cannot be removed.
#[test]
fn a_version_is_kept_even_if_the_unchanged_note_cannot_be_removed() {
    let temp = TempDir::new().unwrap();
    let configs = ConfigStore::new(temp.path());
    let host = HostId::new("r1.yaml");
    configs.save("ws", &host, "hostname r1\n", None).unwrap();
    // A folder in its place: no file to remove.
    fs::create_dir(configs.host_folder("ws", &host).unwrap().join(".unchanged")).unwrap();
    let saved = configs.save("ws", &host, "hostname r1\nend\n", None);
    assert!(matches!(saved, Ok(SaveOutcome::Saved { .. })), "{saved:?}");
    assert_eq!(configs.versions("ws", &host).unwrap().len(), 2);
}

// --- Version names do not depend on the local clock (#163) ----------------

/// A store whose clock is `at()` (a value the test moves).
fn clocked(
    root: &std::path::Path,
    at: &std::sync::Arc<std::sync::Mutex<chrono::DateTime<Utc>>>,
) -> ConfigStore {
    let at = at.clone();
    ConfigStore::new(root).with_clock(move || *at.lock().unwrap())
}

#[test]
fn the_hour_a_local_clock_repeats_does_not_confuse_the_latest_version() {
    // 2026-11-01 in New York: 01:30 happens twice (05:30Z and 06:30Z).
    let temp = TempDir::new().unwrap();
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0).unwrap(),
    ));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");

    let first = configs.save("ws", &host, "hostname a\n", None).unwrap();
    *at.lock().unwrap() = Utc.with_ymd_and_hms(2026, 11, 1, 6, 30, 0).unwrap();
    let second = configs.save("ws", &host, "hostname b\n", None).unwrap();
    let (
        SaveOutcome::Saved { version: first, .. },
        SaveOutcome::Saved {
            version: second, ..
        },
    ) = (first, second)
    else {
        panic!("both were saved");
    };
    assert_ne!(first, second);
    assert!(
        first.ends_with('Z') && second.ends_with('Z'),
        "{first} {second}"
    );

    let ids: Vec<String> = configs
        .versions("ws", &host)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, [second.clone(), first.clone()]);
    // The latest is the second one: the same text is unchanged since it,
    // and the first text is a change.
    assert_eq!(
        configs.save("ws", &host, "hostname b\n", None).unwrap(),
        SaveOutcome::Unchanged {
            version: second.clone()
        }
    );
    assert_eq!(configs.diff("ws", &host, &first, &second).unwrap().len(), 2);
}

#[test]
fn a_clock_set_back_never_puts_a_new_version_before_the_newest() {
    let temp = TempDir::new().unwrap();
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 1, 6, 30, 0).unwrap(),
    ));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");
    configs.save("ws", &host, "a\n", None).unwrap();
    *at.lock().unwrap() = Utc.with_ymd_and_hms(2026, 11, 1, 5, 0, 0).unwrap();
    let later = configs.save("ws", &host, "b\n", None).unwrap();
    assert_eq!(
        configs.versions("ws", &host).unwrap()[0].id,
        later.version()
    );
}

#[test]
fn versions_named_in_local_time_before_utc_names_are_still_read_and_ordered() {
    let temp = TempDir::new().unwrap();
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap(),
    ));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");
    let folder = configs.host_folder("ws", &host).unwrap();
    fs::create_dir_all(&folder).unwrap();
    // Left by an older app: local times, far from now in either direction.
    for (name, text) in [
        ("2020-01-01_00-00-00", "old\n"),
        ("2020-01-01_00-00-00_2", "older but second\n"),
        ("2020-01-01_00-00-00_10", "tenth\n"),
    ] {
        fs::write(folder.join(format!("{name}.txt")), text).unwrap();
    }
    // Unchanged against the newest old one (the tenth), not renamed.
    assert_eq!(
        configs.save("ws", &host, "tenth\n", None).unwrap(),
        SaveOutcome::Unchanged {
            version: "2020-01-01_00-00-00_10".into()
        }
    );
    let saved = configs.save("ws", &host, "new\n", None).unwrap();
    let ids: Vec<String> = configs
        .versions("ws", &host)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(
        ids,
        [
            saved.version(),
            "2020-01-01_00-00-00_10",
            "2020-01-01_00-00-00_2",
            "2020-01-01_00-00-00"
        ]
    );
    assert_eq!(
        configs.read("ws", &host, "2020-01-01_00-00-00").unwrap(),
        "old\n"
    );
    let listed = configs
        .backed_up("ws", std::slice::from_ref(&host))
        .unwrap();
    assert_eq!(listed[0].newest, saved.version());
}

// --- Retention (#163) -----------------------------------------------------

/// Four versions saved a day apart from 2026-06-01, newest first, the
/// clock left at 2026-06-04 12:00Z.
fn four_days(temp: &TempDir) -> (ConfigStore, HostId, Vec<String>) {
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap(),
    ));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");
    for day in 1..=4 {
        *at.lock().unwrap() = Utc.with_ymd_and_hms(2026, 6, day, 12, 0, 0).unwrap();
        configs
            .save("ws", &host, &format!("hostname r{day}\n"), None)
            .unwrap();
    }
    let ids = kept_ids(&configs, &host);
    (configs, host, ids)
}

fn kept_ids(configs: &ConfigStore, host: &HostId) -> Vec<String> {
    configs
        .versions("ws", host)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect()
}

#[test]
fn nothing_is_pruned_unless_a_retention_is_set() {
    let temp = TempDir::new().unwrap();
    let (configs, host, ids) = four_days(&temp);
    assert_eq!(ids.len(), 4);
    assert!(Retention::from_settings(0, 0).keeps_everything());
    assert!(configs
        .prune("ws", &host, Retention::from_settings(0, 0))
        .unwrap()
        .removed
        .is_empty());
    assert_eq!(kept_ids(&configs, &host), ids);
}

#[test]
fn keeping_n_versions_deletes_the_older_ones_and_never_the_newest() {
    let temp = TempDir::new().unwrap();
    let (configs, host, ids) = four_days(&temp);
    let removed = configs
        .prune("ws", &host, Retention::from_settings(2, 0))
        .unwrap()
        .removed;
    assert_eq!(removed, [ids[2].clone(), ids[3].clone()]);
    assert_eq!(kept_ids(&configs, &host), ids[..2]);
    // The files are gone, the kept ones read.
    assert!(configs.read("ws", &host, &ids[3]).is_err());
    assert_eq!(configs.read("ws", &host, &ids[0]).unwrap(), "hostname r4\n");
    // Pruning again changes nothing.
    assert!(configs
        .prune("ws", &host, Retention::from_settings(2, 0))
        .unwrap()
        .removed
        .is_empty());
    // 1 keeps the newest alone.
    configs
        .prune("ws", &host, Retention::from_settings(1, 0))
        .unwrap();
    assert_eq!(kept_ids(&configs, &host), ids[..1]);
}

#[test]
fn keeping_n_days_deletes_the_older_ones_but_the_newest_stays_however_old() {
    let temp = TempDir::new().unwrap();
    let (configs, host, ids) = four_days(&temp);
    // Now is 2026-06-04 12:00Z: one day deletes 06-01 (replaced on 06-02)
    // and keeps 06-02 (replaced exactly a day ago).
    let pruned = configs
        .prune("ws", &host, Retention::from_settings(0, 1))
        .unwrap();
    assert_eq!(pruned.removed, [ids[3].clone()]);
    assert_eq!(pruned.held, None);
    // One more day on, 06-02 goes. 06-03 was replaced over a day ago too,
    // but the one before the newest stays, like the newest.
    let later = ConfigStore::new(temp.path())
        .with_clock(|| Utc.with_ymd_and_hms(2026, 6, 5, 13, 0, 0).unwrap());
    let pruned = later
        .prune("ws", &host, Retention::from_settings(0, 1))
        .unwrap();
    assert_eq!(pruned.removed, [ids[2].clone()]);
    assert_eq!(kept_ids(&later, &host), ids[..2]);
}

/// A device that rarely changes (#530): the configuration in force until the
/// change is there to compare with, though it was saved long before.
#[test]
fn the_version_a_change_replaced_is_kept_and_its_days_count_from_the_change() {
    let temp = TempDir::new().unwrap();
    let start = Utc.with_ymd_and_hms(2026, 1, 1, 2, 0, 0).unwrap();
    let at = std::sync::Arc::new(std::sync::Mutex::new(start));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");
    // A backup every night, each pruning as a backup does. The device
    // changes on day 140 and again on day 150.
    let mut kept = Vec::new();
    for day in 0..=240 {
        *at.lock().unwrap() = start + chrono::Duration::days(day);
        let text = match day {
            0..=139 => "hostname first\n",
            140..=149 => "hostname second\n",
            _ => "hostname third\n",
        };
        configs.save("ws", &host, text, None).unwrap();
        let pruned = configs
            .prune("ws", &host, Retention::from_settings(0, 90))
            .unwrap();
        assert_eq!(pruned.held, None, "day {day}");
        let texts: Vec<String> = kept_ids(&configs, &host)
            .iter()
            .map(|id| configs.read("ws", &host, id).unwrap())
            .collect();
        if kept.last().map(|(_, last)| last) != Some(&texts) {
            kept.push((day, texts));
        }
    }
    let texts = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("hostname {n}\n")).collect()
    };
    assert_eq!(
        kept,
        [
            (0, texts(&["first"])),
            (140, texts(&["second", "first"])),
            (150, texts(&["third", "second", "first"])),
            // Replaced on day 140, kept 90 days from then.
            (231, texts(&["third", "second"])),
        ]
    );
    // The one before the newest never goes for its age, only when the
    // number of versions says so.
    *at.lock().unwrap() = start + chrono::Duration::days(1000);
    let preview = |versions, days| {
        configs
            .prune_preview("ws", &host, Retention::from_settings(versions, days))
            .unwrap()
            .len()
    };
    assert_eq!(preview(0, 90), 0);
    assert_eq!(preview(1, 90), 1);
}

/// Deleting by age is held (#357) when the clock reads far past the newest
/// version: all but the newest two would go at once. It says why; nothing goes.
#[test]
fn deleting_by_age_is_held_when_the_newest_version_is_older_than_the_days_kept() {
    let temp = TempDir::new().unwrap();
    let (_configs, host, ids) = four_days(&temp);
    // A clock a year on.
    let later = ConfigStore::new(temp.path())
        .with_clock(|| Utc.with_ymd_and_hms(2027, 6, 4, 12, 0, 0).unwrap());
    let pruned = later
        .prune("ws", &host, Retention::from_settings(0, 7))
        .unwrap();
    assert!(pruned.removed.is_empty());
    let held = pruned.held.expect("held");
    assert_eq!(
        held,
        PruneHeld::NewestTooOld {
            newest_days: 365,
            keep_days: 7,
            would_remove: 2
        }
    );
    assert!(
        held.explanation().contains("the clock may be ahead"),
        "{}",
        held.explanation()
    );
    assert_eq!(kept_ids(&later, &host), ids);
    // The number of versions kept still applies.
    let pruned = later
        .prune("ws", &host, Retention::from_settings(3, 7))
        .unwrap();
    assert_eq!(pruned.removed, ids[3..]);
    assert!(pruned.held.is_some());
    // The preview counts what the days would remove (the one left), hold
    // or not.
    assert_eq!(
        later
            .prune_preview("ws", &host, Retention::from_settings(0, 7))
            .unwrap(),
        ids[2..3]
    );
}

/// Deleting by age is held (#357) when one pass would remove more than
/// half of a host's versions, even with the clock right.
#[test]
fn deleting_by_age_is_held_when_it_would_remove_more_than_half_at_once() {
    let temp = TempDir::new().unwrap();
    let (configs, host, ids) = four_days(&temp);
    // A fifth version on 06-05 13:00Z: keeping 1 day would remove the
    // three replaced before 06-04 13:00Z, 3 of 5.
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 6, 5, 13, 0, 0).unwrap(),
    ));
    let clocked = clocked(temp.path(), &at);
    clocked.save("ws", &host, "hostname r5\n", None).unwrap();
    let pruned = clocked
        .prune("ws", &host, Retention::from_settings(0, 1))
        .unwrap();
    assert!(pruned.removed.is_empty(), "{pruned:?}");
    assert_eq!(
        pruned.held,
        Some(PruneHeld::TooMany {
            would_remove: 3,
            versions: 5,
            keep_days: 1
        })
    );
    assert_eq!(kept_ids(&configs, &host).len(), 5);
    assert_eq!(kept_ids(&configs, &host)[1..], ids);
}

#[test]
fn both_limits_apply_and_what_is_not_a_version_is_left_alone() {
    let temp = TempDir::new().unwrap();
    let (configs, host, ids) = four_days(&temp);
    let folder = configs.host_folder("ws", &host).unwrap();
    fs::write(folder.join("notes.txt"), "mine\n").unwrap();
    fs::write(folder.join(".unchanged"), "x").unwrap();
    // 3 versions remove 06-01, and 1 day on 06-05 13:00Z removes 06-02 as
    // well: 2 stay.
    let configs = ConfigStore::new(temp.path())
        .with_clock(|| Utc.with_ymd_and_hms(2026, 6, 5, 13, 0, 0).unwrap());
    configs
        .prune("ws", &host, Retention::from_settings(3, 1))
        .unwrap();
    let mut expected = ids[..2].to_vec();
    expected.push("notes".into());
    assert_eq!(kept_ids(&configs, &host), expected);
    assert!(folder.join("notes.txt").is_file());
    assert!(folder.join(".unchanged").is_file());
}

#[tokio::test]
async fn a_backup_prunes_only_what_is_approved_after_it_is_stored_and_a_host_without_a_setting_keeps_all(
) {
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "Site/_folder.yaml",
                "credential_profile: lab
backup_keep_versions: 2
"
                .into(),
            ),
            ("Site/r1.yaml", host(&server, "eos")),
            (
                "Site/r2.yaml",
                format!("{}backup_keep_versions: 0\n", host(&server, "eos")),
            ),
        ],
    );
    let store = store(&workspace);
    let configs = ConfigStore::new(temp.path().join("configs"));
    let ws = id(&workspace).to_string();
    let keep = |value| RetentionKey {
        workspace: ws.clone(),
        host: "Site/r1.yaml".into(),
        kind: RetentionKind::BackupVersions,
        value,
    };
    // Not approved on this computer (#357): nothing is deleted, and the
    // backup says why. Approving 3 does not cover 2 (it would delete more);
    // approving 1 does (2 keeps more).
    let approved = [vec![], vec![], vec![keep(3)], vec![keep(3)], vec![keep(1)]];
    for (n, approved) in approved.iter().enumerate() {
        if n > 0 {
            server.configure(&format!("interface Loopback{n}"));
        }
        let (report, notes) =
            back_up_approving(plan(&workspace, &store, &site()), &configs, approved).await;
        assert!(matches!(
            outcome(&report, "Site/r1.yaml"),
            SaveOutcome::Saved { .. }
        ));
        let r1 = &notes[0];
        assert_eq!(r1.0, HostId::new("Site/r1.yaml"));
        if n < 4 {
            let note = r1.1.as_deref().expect("a note");
            assert!(
                note.contains("asks to keep only 2 versions: not approved on this computer"),
                "{note}"
            );
            assert_eq!(
                configs
                    .versions(id(&workspace), &HostId::new("Site/r1.yaml"))
                    .unwrap()
                    .len(),
                n + 1
            );
        } else {
            assert_eq!(r1.1, None);
        }
        // r2 keeps all: nothing to say.
        assert_eq!(notes[1].1, None);
    }
    // r1 inherits 2 from the folder; r2 sets 0 for itself and keeps all.
    let count = |host: &str| {
        configs
            .versions(id(&workspace), &HostId::new(host))
            .unwrap()
            .len()
    };
    assert_eq!(count("Site/r1.yaml"), 2);
    assert_eq!(count("Site/r2.yaml"), 5);
    // The newest of r1 is the last configuration.
    let newest = &configs
        .versions(id(&workspace), &HostId::new("Site/r1.yaml"))
        .unwrap()[0]
        .id;
    let text = configs
        .read(id(&workspace), &HostId::new("Site/r1.yaml"), newest)
        .unwrap();
    assert!(text.contains("interface Loopback4"), "{text}");
}

#[test]
fn a_utc_name_outranks_an_old_local_name_of_the_same_second() {
    use chrono::Local;
    let temp = TempDir::new().unwrap();
    let instant = Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap();
    let at = std::sync::Arc::new(std::sync::Mutex::new(instant));
    let configs = clocked(temp.path(), &at);
    let host = HostId::new("r1.yaml");
    let folder = configs.host_folder("ws", &host).unwrap();
    fs::create_dir_all(&folder).unwrap();
    // An older app named a version by the local time of the very second
    // the clock now reads (whatever zone this machine is in).
    let old = instant
        .with_timezone(&Local)
        .format("%Y-%m-%d_%H-%M-%S")
        .to_string();
    fs::write(folder.join(format!("{old}.txt")), "old\n").unwrap();

    let saved = configs.save("ws", &host, "new\n", None).unwrap();
    let ids: Vec<String> = configs
        .versions("ws", &host)
        .unwrap()
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, [saved.version().to_string(), old]);
    // The newest is the new one: its text is unchanged, the old one's is not.
    assert_eq!(
        configs.save("ws", &host, "new\n", None).unwrap(),
        SaveOutcome::Unchanged {
            version: saved.version().to_string()
        }
    );
}

/// Two stores on one folder (the app and the headless binary, #159) saving
/// the same host in the same second, from many threads at once: every
/// configuration is kept as a version of its own, none written over.
#[test]
fn two_stores_saving_one_host_at_once_keep_every_version() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("configs");
    let at = || Utc.with_ymd_and_hms(2027, 6, 4, 12, 0, 0).unwrap();
    let stores = [
        ConfigStore::new(&root).with_clock(at),
        ConfigStore::new(&root).with_clock(at),
    ];
    let host = HostId::new("Site/r1.yaml");
    let texts: Vec<String> = (0..16).map(|n| format!("hostname r1\n! {n}\n")).collect();
    std::thread::scope(|scope| {
        for (n, text) in texts.iter().enumerate() {
            let store = &stores[n % 2];
            let host = &host;
            scope.spawn(move || store.save("ws", host, text, None).unwrap());
        }
    });
    let versions = stores[0].versions("ws", &host).unwrap();
    assert_eq!(versions.len(), texts.len());
    let mut kept: Vec<String> = versions
        .iter()
        .map(|version| stores[1].read("ws", &host, &version.id).unwrap())
        .collect();
    kept.sort();
    let mut expected = texts.clone();
    expected.sort();
    assert_eq!(kept, expected);
    // No temporary file is left.
    let folder = root.join("ws").join("Site").join("r1");
    let left: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// What a host's retention asks of this computer (#357): each value not
/// approved, with what it would delete now; approving one removes it from
/// the list, for every host of the workspace asking that much or less.
#[test]
fn a_host_lists_the_retentions_it_asks_for_until_they_are_approved() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "Site/_folder.yaml",
                "backup_keep_versions: 2\nbackup_keep_days: 30\nlog_keep_days: 7\n".into(),
            ),
            ("Site/r1.yaml", "address: 10.0.0.1\n".into()),
            (
                "Site/r2.yaml",
                "address: 10.0.0.2\nbackup_keep_versions: 0\n".into(),
            ),
        ],
    );
    let ws = id(&workspace).to_string();
    let r1 = HostId::new("Site/r1.yaml");
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap(),
    ));
    let configs = clocked(&temp.path().join("configs"), &at);
    for day in 1..=4 {
        *at.lock().unwrap() = Utc.with_ymd_and_hms(2026, 6, day, 12, 0, 0).unwrap();
        configs
            .save(&ws, &r1, &format!("hostname r{day}\n"), None)
            .unwrap();
    }
    *at.lock().unwrap() = Utc.with_ymd_and_hms(2026, 7, 2, 18, 0, 0).unwrap();
    let logs = enodix_core::logging::LogFolder::new(temp.path().join("logs"));
    let approvals = enodix_core::approvals::Approvals::in_memory();

    let asks = retention::asks(&workspace, &r1, &approvals, &configs, &logs);
    let listed: Vec<_> = asks
        .iter()
        .map(|ask| (ask.setting, ask.value, ask.would_delete))
        .collect();
    assert_eq!(
        listed,
        [
            ("backup_keep_versions", 2, 2),
            ("backup_keep_days", 30, 1),
            ("log_keep_days", 7, 0)
        ]
    );
    assert!(
        asks[0]
            .question
            .contains("keep only 2 versions of this host's configuration; 2 versions"),
        "{}",
        asks[0].question
    );
    assert!(
        asks[1]
            .question
            .contains("only 30 days after a newer one replaces them; 1 version kept"),
        "{}",
        asks[1].question
    );

    retention::approve(
        &workspace,
        &r1,
        RetentionKind::BackupVersions,
        2,
        &approvals,
    )
    .unwrap();
    retention::approve(&workspace, &r1, RetentionKind::LogDays, 3, &approvals).unwrap();
    let left: Vec<_> = retention::asks(&workspace, &r1, &approvals, &configs, &logs)
        .into_iter()
        .map(|ask| ask.kind)
        .collect();
    assert_eq!(left, [RetentionKind::BackupDays]);
    // r2 keeps all its versions; r1's approvals are not its own.
    let r2: Vec<_> = retention::asks(
        &workspace,
        &HostId::new("Site/r2.yaml"),
        &approvals,
        &configs,
        &logs,
    )
    .into_iter()
    .map(|ask| ask.kind)
    .collect();
    assert_eq!(r2, [RetentionKind::BackupDays, RetentionKind::LogDays]);
}

/// A retention approved on one host (#357) does not reach another host
/// that a later change of a folder gives the same value: that host asks for
/// itself, with its own count, and its backups delete nothing meanwhile.
#[test]
fn a_retention_approved_on_one_host_does_not_cover_another_a_folder_reaches() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            (
                "Site/r1.yaml",
                "address: 10.0.0.1\nbackup_keep_versions: 3\n".into(),
            ),
            ("Site/r2.yaml", "address: 10.0.0.2\n".into()),
        ],
    );
    let ws = id(&workspace).to_string();
    let (r1, r2) = (HostId::new("Site/r1.yaml"), HostId::new("Site/r2.yaml"));
    let configs = ConfigStore::new(temp.path().join("configs"));
    for n in 0..6 {
        configs
            .save(&ws, &r2, &format!("hostname r2-{n}\n"), None)
            .unwrap();
    }
    let logs = enodix_core::logging::LogFolder::new(temp.path().join("logs"));
    let approvals = enodix_core::approvals::Approvals::in_memory();
    // r1 is near empty: nothing would go; the user allows it there.
    let asks = retention::asks(&workspace, &r1, &approvals, &configs, &logs);
    assert_eq!(asks[0].would_delete, 0);
    retention::approve(
        &workspace,
        &r1,
        RetentionKind::BackupVersions,
        3,
        &approvals,
    )
    .unwrap();
    assert!(retention::asks(&workspace, &r1, &approvals, &configs, &logs).is_empty());

    // A pull sets 3 on the folder: r2 now resolves to it and asks itself.
    fs::write(
        workspace.root().join("Site/_folder.yaml"),
        "backup_keep_versions: 3\n",
    )
    .unwrap();
    let workspace = Workspace::open(workspace.root()).unwrap();
    let asks = retention::asks(&workspace, &r2, &approvals, &configs, &logs);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(
        (
            asks[0].kind,
            asks[0].value,
            asks[0].would_delete,
            asks[0].held
        ),
        (RetentionKind::BackupVersions, 3, 3, false)
    );
    // Its backups delete nothing until then.
    let allowed = approvals.allowed_retention(&ws, r2.as_str(), Retention::from_settings(3, 0));
    assert!(allowed.keeps_everything());
}

/// A long history (#357): an approved deleting by age that would remove
/// more than half at once is held on every pass; the host's settings ask
/// once more with the exact count, and a yes to that count deletes them.
#[test]
fn a_held_deleting_by_age_is_asked_once_more_and_goes_after_the_yes() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[(
            "Site/r1.yaml",
            "address: 10.0.0.1\nbackup_keep_days: 2\n".into(),
        )],
    );
    let ws = id(&workspace).to_string();
    let r1 = HostId::new("Site/r1.yaml");
    let at = std::sync::Arc::new(std::sync::Mutex::new(
        Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap(),
    ));
    let configs = clocked(&temp.path().join("configs"), &at);
    // Forty days of history, one version a day.
    for day in 0..40 {
        *at.lock().unwrap() =
            Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap() + chrono::Duration::days(day);
        configs
            .save(&ws, &r1, &format!("hostname r1-{day}\n"), None)
            .unwrap();
    }
    let logs = enodix_core::logging::LogFolder::new(temp.path().join("logs"));
    let approvals = enodix_core::approvals::Approvals::in_memory();
    retention::approve(&workspace, &r1, RetentionKind::BackupDays, 2, &approvals).unwrap();
    let allowed = approvals.allowed_retention(&ws, r1.as_str(), Retention::from_settings(0, 2));
    assert_eq!(allowed, Retention::from_settings(0, 2));

    // Held, pass after pass.
    for _ in 0..3 {
        let pruned = configs.prune(&ws, &r1, allowed).unwrap();
        assert!(pruned.removed.is_empty());
        assert!(matches!(pruned.held, Some(PruneHeld::TooMany { .. })));
    }
    // Asked once more, with the exact count.
    let asks = retention::asks(&workspace, &r1, &approvals, &configs, &logs);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let ask = &asks[0];
    assert!(ask.held);
    assert_eq!(
        (ask.kind, ask.value, ask.would_delete),
        (RetentionKind::BackupDays, 2, 36)
    );
    assert!(
        ask.question.contains("would delete 36 versions"),
        "{}",
        ask.question
    );

    // A yes to another count, or another value, deletes nothing.
    assert!(retention::delete_held(&workspace, &r1, 2, 35, &approvals, &configs).is_err());
    assert!(retention::delete_held(&workspace, &r1, 3, 36, &approvals, &configs).is_err());
    assert_eq!(configs.versions(&ws, &r1).unwrap().len(), 40);
    // The yes to what was shown deletes them; the next pass holds nothing.
    assert_eq!(
        retention::delete_held(&workspace, &r1, 2, 36, &approvals, &configs),
        Ok(36)
    );
    assert_eq!(configs.versions(&ws, &r1).unwrap().len(), 4);
    assert_eq!(configs.prune(&ws, &r1, allowed).unwrap().held, None);
    assert!(retention::asks(&workspace, &r1, &approvals, &configs, &logs).is_empty());
}
