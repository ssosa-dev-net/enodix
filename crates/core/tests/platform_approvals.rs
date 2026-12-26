//! A shared workspace cannot have commands, or the enable secret, sent out
//! of sight on its own (#89): a platform definition it defines or changes
//! drives a job only once the user has approved it on this computer, by its
//! digest, and pre-flight says which definition drives each host and
//! whether it is the workspace's. (The backup on login's question is in
//! `login_backup.rs`.)

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::approvals::{
    Approvals, ApproveError, LoginBackupKey, RetentionKey, RetentionKind, SavedPlatform, FILE_NAME,
};
use enodix_core::configs::ConfigStore;
use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobStep, JobTarget, LoginBackup, LoginBackupGate,
    SessionLogin, StartError,
};
use enodix_core::platform::{built_in_platform, PlatformDefinition, PlatformInUse, PlatformSource};
use enodix_core::workspace::{EditError, EntryNow, HostId, Workspace};
use support::jobs::{folder, host, profile, run, snippet, Lab};
use support::{TestSshServer, USERNAME};
use tempfile::TempDir;

const RUN_WITHIN: Duration = Duration::from_secs(20);

/// The built-in EOS with another ignored-lines pattern: changed by the
/// workspace, and still driving the test device as before.
const CHANGED_EOS: &str = "eos:\n  ignored_lines: '^! (Command|Time|device|Startup):'\n";

/// The workspace's own definition, driving the test device as EOS does.
const OWN: &str = "mine:\n  prompt: '[\\w.\\-]+(\\(\\S+\\))?[>#]'\n  privilege_command: enable\n  privilege_prompt: '(?i)password:\\s*$'\n  disable_paging: terminal length 0\n";

fn eos() -> PlatformDefinition {
    built_in_platform("eos").unwrap().definition()
}

#[test]
fn a_definition_s_digest_changes_with_any_of_its_fields() {
    let base = eos();
    assert_eq!(base.digest(), eos().digest());
    assert_eq!(base.digest().len(), 64);
    let changes: [fn(&mut PlatformDefinition); 24] = [
        |d| d.name = "eos2".into(),
        |d| d.other_names.push("mine".into()),
        |d| d.prompt.push('x'),
        |d| d.disable_paging = Some("terminal length 1".into()),
        |d| d.privilege_command = None,
        |d| d.privilege_prompt = Some(".".into()),
        |d| d.show_config = Some("show startup-config".into()),
        |d| d.ignored_lines = None,
        |d| d.file_folder = Some("/tmp".into()),
        |d| d.error_patterns = Some("^oops".into()),
        |d| d.pager_pattern = Some("another".into()),
        |d| d.quiet_timeout = Some("another".into()),
        |d| d.command_timeout = Some("another".into()),
        |d| d.checksum_command = Some("another".into()),
        |d| d.checksum_algorithm = Some("another".into()),
        |d| d.guarded_commands = Some("another".into()),
        |d| d.username_prompt = Some("another".into()),
        |d| d.password_prompt = Some("another".into()),
        |d| d.logout_command = Some("another".into()),
        |d| d.free_space_command = Some("another".into()),
        |d| d.secret_patterns = Some("another".into()),
        |d| d.config_end = Some("another".into()),
        |d| d.config_min_lines = Some("another".into()),
        // A value moved from one field to another is another definition.
        |d| {
            d.privilege_command = d.disable_paging.take();
        },
    ];
    let mut seen = vec![base.digest()];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = eos();
        change(&mut changed);
        let digest = changed.digest();
        assert!(!seen.contains(&digest), "change {index} kept a digest");
        seen.push(digest);
    }
}

/// Approvals are kept by digest: a version of the app that worked it out
/// another way would ask again for every definition approved before (#504).
/// These are the digests as version 0.9.0 has them.
#[test]
fn a_definition_s_digest_stays_the_same_from_one_version_to_the_next() {
    let bare = PlatformDefinition {
        name: "mine".into(),
        other_names: Vec::new(),
        prompt: "[>#]".into(),
        disable_paging: None,
        privilege_command: None,
        privilege_prompt: None,
        show_config: None,
        ignored_lines: None,
        error_patterns: None,
        pager_pattern: None,
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: None,
        checksum_algorithm: None,
        file_folder: None,
        guarded_commands: None,
        username_prompt: None,
        password_prompt: None,
        logout_command: None,
        free_space_command: None,
        secret_patterns: None,
        config_end: None,
        config_min_lines: None,
    };
    assert_eq!(
        bare.digest(),
        "cd79a182175cc70de678687aec82859a18a8e83554947946ea43a967c56fd457"
    );
    let set = |key: &str| Some(format!("a {key}"));
    let full = PlatformDefinition {
        name: "mine".into(),
        other_names: vec!["one".into(), "two".into()],
        prompt: "[>#]".into(),
        disable_paging: set("disable_paging"),
        privilege_command: set("privilege_command"),
        privilege_prompt: set("privilege_prompt"),
        show_config: set("show_config"),
        ignored_lines: set("ignored_lines"),
        file_folder: set("file_folder"),
        error_patterns: set("error_patterns"),
        pager_pattern: set("pager_pattern"),
        quiet_timeout: set("quiet_timeout"),
        command_timeout: set("command_timeout"),
        checksum_command: set("checksum_command"),
        checksum_algorithm: set("checksum_algorithm"),
        guarded_commands: set("guarded_commands"),
        username_prompt: set("username_prompt"),
        password_prompt: set("password_prompt"),
        logout_command: set("logout_command"),
        // Came after 0.9.0: not set, it leaves the digest as it was (#686).
        free_space_command: None,
        secret_patterns: set("secret_patterns"),
        config_end: set("config_end"),
        config_min_lines: set("config_min_lines"),
    };
    assert_eq!(
        full.digest(),
        "725be92b0ed701edf643c945b4b88c6925f384675f36cc4cb75edb86a9dacca4"
    );
}

#[test]
fn approvals_are_kept_in_the_data_folder_by_digest() {
    let temp = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(temp.path());
    let mut mine = eos();
    mine.ignored_lines = Some("^!".into());
    let changed = PlatformInUse {
        digest: mine.digest(),
        definition: mine.clone(),
        source: PlatformSource::Changed,
        built_in: None,
    };
    assert!(!approvals.trusts(&changed));
    // Nothing written until something is approved.
    assert!(!temp.path().join(FILE_NAME).exists());

    approvals.approve_platform(&mine).unwrap();
    assert!(approvals.trusts(&changed));
    // Another handle over the same folder (another window, a restart).
    let again = Approvals::in_data_folder(temp.path());
    assert!(again.trusts(&changed));
    assert_eq!(again.approved_platforms().len(), 1);
    assert_eq!(again.approved_platforms()[0].name, "eos");

    // Changed once more: not approved.
    let mut more = mine.clone();
    more.privilege_prompt = Some(".".into());
    assert!(!again.trusts(&PlatformInUse {
        digest: more.digest(),
        definition: more,
        source: PlatformSource::Changed,
        built_in: None,
    }));
    // The digest given counts for nothing: the definition's own does.
    let mut lying = changed.clone();
    lying.definition.privilege_prompt = Some(".".into());
    assert!(!again.trusts(&lying));

    // Login backups, per host of a workspace, where it is reached and the
    // profile that applies: each of them the workspace's to change.
    let key = LoginBackupKey {
        workspace: "w1".into(),
        host: "r1.yaml".into(),
        address: "10.0.0.1".into(),
        port: 22,
        profile: Some("lab".into()),
    };
    assert!(!again.login_backup_approved(&key));
    again.approve_login_backup(key.clone()).unwrap();
    assert!(approvals.login_backup_approved(&key));
    let others = [
        LoginBackupKey {
            host: "r2.yaml".into(),
            ..key.clone()
        },
        LoginBackupKey {
            workspace: "w2".into(),
            ..key.clone()
        },
        LoginBackupKey {
            address: "203.0.113.9".into(),
            ..key.clone()
        },
        LoginBackupKey {
            port: 2222,
            ..key.clone()
        },
        LoginBackupKey {
            profile: Some("admin".into()),
            ..key.clone()
        },
        LoginBackupKey {
            profile: None,
            ..key.clone()
        },
    ];
    for other in &others {
        assert!(!approvals.login_backup_approved(other), "{other:?}");
    }
}

#[test]
fn built_in_definitions_need_no_approval_but_only_as_built_in() {
    let approvals = Approvals::in_memory();
    let built_in = PlatformInUse {
        digest: eos().digest(),
        definition: eos(),
        source: PlatformSource::BuiltIn,
        built_in: None,
    };
    assert!(approvals.trusts(&built_in));
    // Said to be built in, but not the app's own.
    let mut forged = built_in.clone();
    forged.definition.privilege_prompt = Some(".".into());
    assert!(!approvals.trusts(&forged));
}

#[test]
fn a_file_that_cannot_be_read_approves_nothing_and_is_never_overwritten() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join(FILE_NAME);
    fs::write(&file, "not json").unwrap();
    let approvals = Approvals::in_data_folder(temp.path());
    let mut mine = eos();
    mine.ignored_lines = None;
    assert!(approvals.approve_platform(&mine).is_err());
    assert!(!approvals.platform_approved(&mine.digest()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
}

/// A workspace whose `_platforms.yaml` changes EOS and adds its own
/// definition, with a host on each and one on a built-in definition.
async fn three_hosts() -> (Lab, [TestSshServer; 3]) {
    let changed = TestSshServer::start_device("r1").await;
    let own = TestSshServer::start_device("r2").await;
    let built_in = TestSshServer::start_device("r3").await;
    let lab = Lab::new(&[
        ("_platforms.yaml", format!("{CHANGED_EOS}{OWN}")),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&changed, "eos", "")),
        ("r2.yaml", host(&own, "mine", "")),
        ("r3.yaml", host(&built_in, "ios", "")),
    ]);
    (lab, [changed, own, built_in])
}

#[tokio::test]
async fn pre_flight_says_which_definition_drives_each_host_and_whether_it_is_the_workspace_s() {
    let (lab, _servers) = three_hosts().await;
    let mut plan = lab.plan(&folder(""), &snippet("Show"));
    let source = |plan: &enodix_core::job::JobPlan, id: &str| {
        let host = plan.hosts.iter().find(|h| h.id.as_str() == id).unwrap();
        let platform = host.platform_in_use.as_ref().unwrap();
        (platform.definition.name.clone(), platform.source)
    };
    assert_eq!(
        source(&plan, "r1.yaml"),
        ("eos".into(), PlatformSource::Changed)
    );
    assert_eq!(
        source(&plan, "r2.yaml"),
        ("mine".into(), PlatformSource::Workspace)
    );
    assert_eq!(
        source(&plan, "r3.yaml"),
        ("ios".into(), PlatformSource::BuiltIn)
    );

    let approvals = Approvals::in_memory();
    plan.check_platforms(&approvals);
    let warned: Vec<&str> = plan
        .hosts
        .iter()
        .filter(|h| h.platform_warning.is_some())
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(warned, ["r1.yaml", "r2.yaml"]);
    let warning = plan.hosts[0].platform_warning.as_deref().unwrap();
    assert!(
        warning.contains("eos is a built-in one the workspace changes"),
        "{warning}"
    );
    assert!(
        warning.contains("not approved on this computer"),
        "{warning}"
    );
    // Each definition to read once, with every command and pattern.
    let listed: Vec<&str> = plan
        .unapproved_platforms
        .iter()
        .map(|p| p.definition.name.as_str())
        .collect();
    assert_eq!(listed, ["eos", "mine"]);
    let mine = &plan.unapproved_platforms[1];
    assert_eq!(mine.definition.privilege_command.as_deref(), Some("enable"));
    assert_eq!(mine.digest, mine.definition.digest());

    // Approved: checking again clears it.
    approvals.approve_platform(&mine.definition).unwrap();
    plan.check_platforms(&approvals);
    assert_eq!(plan.unapproved_platforms.len(), 1);
    assert!(plan.hosts[1].platform_warning.is_none());
    assert!(plan.hosts[0].platform_warning.is_some());
}

/// Pre-flight stops it: a plan with a host driven by a definition from the
/// workspace that is not approved does not start, naming the definitions,
/// so nothing connects and neither its commands nor the enable secret
/// reach anything. Without those hosts it starts (second review of #196).
#[tokio::test]
async fn a_job_does_not_start_while_a_definition_from_the_workspace_is_not_approved() {
    let (lab, [changed, own, built_in]) = three_hosts().await;
    lab.put(profile("lab", USERNAME).with_enable_secret(support::ENABLE_SECRET));
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let manager = support::manager();
    let refused = StartError::NotApproved(vec!["eos".into(), "mine".into()]);
    assert_eq!(
        job::check(&plan, &JobOptions::default()),
        Err(refused.clone())
    );
    let started = job::start(&manager, plan, JobOptions::default());
    assert_eq!(started.err(), Some(refused.clone()));
    let said = refused.to_string();
    assert!(
        said.contains("eos, mine is not approved on this computer"),
        "{said}"
    );
    assert!(said.contains("approve it there"), "{said}");
    for server in [&changed, &own, &built_in] {
        assert_eq!(server.connections(), 0);
    }

    // The two hosts taken out of the target: the built-in one starts.
    let only_built_in = JobTarget::Hosts {
        ids: vec![HostId::new("r3.yaml")],
    };
    let plan = lab.plan(&only_built_in, &snippet("Show"));
    let ran = run(&manager, plan, JobOptions::default(), RUN_WITHIN).await;
    assert_eq!(*ran.state("r3.yaml"), HostState::Done);
    assert_eq!(built_in.connections(), 1);
    assert_eq!(changed.connections() + own.connections(), 0);

    // Approved (as pre-flight does): they run, the secret answering the
    // approved definition's privilege question.
    let approvals = Approvals::in_memory();
    for listed in lab.workspace.platforms() {
        if listed.source.from_workspace() {
            approvals.approve_platform(&listed.definition).unwrap();
        }
    }
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    let ran = run(&manager, plan, options, RUN_WITHIN).await;
    for id in ["r1.yaml", "r2.yaml", "r3.yaml"] {
        assert_eq!(*ran.state(id), HostState::Done, "{}", ran.result(id).output);
    }
    let r2 = &ran.result("r2.yaml").output;
    // The workspace's own commands, once approved.
    assert!(r2.contains("# enable\n"), "{r2}");
    assert!(r2.contains("# terminal length 0\n"), "{r2}");
    assert!(r2.contains("show hostname\nr2\n"), "{r2}");
    assert!(!r2.contains(support::ENABLE_SECRET), "{r2}");
}

/// The approval is of the definition as it was: one the workspace changes
/// afterwards is refused again.
#[tokio::test]
async fn a_definition_changed_after_its_approval_is_refused_again() {
    let server = TestSshServer::start_device("r1").await;
    let mut lab = Lab::new(&[
        ("_platforms.yaml", OWN.into()),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();

    fs::write(
        lab.root().join("_platforms.yaml"),
        format!("{OWN}  show_config: show startup-config\n"),
    )
    .unwrap();
    lab.reload();
    let mut plan = lab.plan(&folder(""), &snippet("Show"));
    plan.check_platforms(&approvals);
    assert!(plan.hosts[0].platform_warning.is_some());
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    assert_eq!(
        job::start(&support::manager(), plan, options).err(),
        Some(StartError::NotApproved(vec!["mine".into()]))
    );
    assert_eq!(server.connections(), 0);
}

/// The run checks again at each host: an approval taken back after the job
/// started (its entry deleted from `approvals.json`) refuses the host at its
/// turn, without connecting to it.
#[tokio::test]
async fn an_approval_taken_back_after_the_start_refuses_the_host_at_its_turn() {
    let server = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_platforms.yaml", OWN.into()),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    // The test's runtime has one thread: the job's hosts begin only once
    // this test awaits, after the file is gone.
    let job = job::start(&support::manager(), plan, options).unwrap();
    fs::remove_file(data.path().join(FILE_NAME)).unwrap();
    let ran = support::jobs::follow(job, RUN_WITHIN, |_, _| {}).await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.contains("not approved on this computer"), "{reason}");
    assert!(reason.contains("nothing was sent to it"), "{reason}");
    assert_eq!(server.connections(), 0);
}

/// The same for a host that waits for its place while another runs: it is
/// looked at again once it holds the place, for every kind of job that goes
/// by the definition.
#[tokio::test]
async fn an_approval_taken_back_while_a_host_waits_for_its_place_refuses_it() {
    let platforms = format!("{OWN}  show_config: show running-config\n  file_folder: /up\n");
    for step in ["snippet", "backup", "file"] {
        let servers = [
            TestSshServer::start_device("r1").await,
            TestSshServer::start_device("r2").await,
        ];
        let lab = Lab::new(&[
            ("_platforms.yaml", platforms.clone()),
            ("_snippets.yaml", "Show: show hostname\n".into()),
            ("r1.yaml", host(&servers[0], "mine", "")),
            ("r2.yaml", host(&servers[1], "mine", "")),
        ]);
        for server in &servers {
            let device = lab.folder(&format!("device-{}", server.port()));
            fs::create_dir(device.join("up")).unwrap();
            server.serve_sftp(&device);
        }
        let image = lab.folder("local").join("image.bin");
        fs::write(&image, b"hello").unwrap();
        let step_of_job = match step {
            "snippet" => snippet("Show"),
            "backup" => JobStep::ConfigBackup,
            _ => JobStep::SendFile {
                file: image.to_string_lossy().into_owned(),
                destination: String::new(),
                overwrite: false,
            },
        };
        let approvals = Approvals::in_data_folder(&lab.folder("data"));
        approvals
            .approve_platform(lab.workspace.platform("mine").unwrap())
            .unwrap();
        let plan = lab.plan(&folder(""), &step_of_job);
        assert_eq!(plan.hosts.len(), 2, "{:?}", plan.skipped);
        let options = JobOptions {
            approvals,
            parallel: 1,
            configs: Some(ConfigStore::new(lab.folder("configs"))),
            ..JobOptions::default()
        };
        let job = job::start(&support::manager(), plan, options).unwrap();
        // Once the first host is at work: by then the other one waits.
        let file = lab.folder("data").join(FILE_NAME);
        let mut first: Option<HostId> = None;
        let ran = support::jobs::follow(job, RUN_WITHIN, |_, event| {
            let at_work = match event {
                JobEvent::Output { host, text } => {
                    (text.contains("enable") || text.contains("Sending")).then_some(host)
                }
                _ => None,
            };
            if let (Some(host), None) = (at_work, &first) {
                first = Some(host.clone());
                fs::remove_file(&file).unwrap();
            }
        })
        .await;
        let first = first.expect("one host was at work");
        assert_eq!(ran.state(first.as_str()), &HostState::Done, "{step}");
        let (waited, server) = match first.as_str() {
            "r1.yaml" => ("r2.yaml", &servers[1]),
            _ => ("r1.yaml", &servers[0]),
        };
        let reason = ran.failure(waited);
        assert!(
            reason.contains("not approved on this computer")
                && reason.contains("nothing was sent to it"),
            "{step}: {reason}"
        );
        assert_eq!(server.connections(), 0, "{step}");
    }
}

/// A file job whose destination is the definition's file folder (none was
/// typed) puts the file where the workspace says: from a definition the
/// workspace adds or changes, only once it is approved (review of #196).
#[tokio::test]
async fn a_file_job_into_the_file_folder_of_an_unapproved_definition_is_refused() {
    let server = TestSshServer::start_device("r1").await;
    let platforms = "mine:\n  prompt: '#'\n  file_folder: '/tmp/x; touch /tmp/pwned #'\n";
    let lab = Lab::new(&[
        ("_platforms.yaml", platforms.into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let local = lab.folder("local").join("image.bin");
    fs::write(&local, b"hello").unwrap();
    let send = |destination: &str| JobStep::SendFile {
        file: local.to_string_lossy().into_owned(),
        destination: destination.into(),
        overwrite: false,
    };

    let mut plan = lab.plan(&folder(""), &send(""));
    plan.check_platforms(&Approvals::in_memory());
    let planned = &plan.hosts[0];
    assert_eq!(
        planned.destination.as_deref(),
        Some("/tmp/x; touch /tmp/pwned #/image.bin")
    );
    let platform = planned
        .platform_in_use
        .as_ref()
        .expect("the definition is named");
    assert_eq!(platform.source, PlatformSource::Workspace);
    assert!(planned.platform_warning.is_some());
    assert_eq!(plan.unapproved_platforms.len(), 1);
    assert_eq!(
        plan.unapproved_platforms[0]
            .definition
            .file_folder
            .as_deref(),
        Some("/tmp/x; touch /tmp/pwned #")
    );

    // Pre-flight stops it, as it does a command job: it does not start.
    assert_eq!(
        job::start(&support::manager(), plan, JobOptions::default()).err(),
        Some(StartError::NotApproved(vec!["mine".into()]))
    );
    assert_eq!(server.connections(), 0);

    // Approved, then taken back after the start: the send checks again at
    // its turn and never connects.
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    approvals
        .approve_platform(lab.workspace.platform("mine").unwrap())
        .unwrap();
    let plan = lab.plan(&folder(""), &send(""));
    let options = JobOptions {
        approvals,
        ..JobOptions::default()
    };
    let job = job::start(&support::manager(), plan, options).unwrap();
    fs::remove_file(data.path().join(FILE_NAME)).unwrap();
    let ran = support::jobs::follow(job, RUN_WITHIN, |_, _| {}).await;
    let reason = ran.failure("r1.yaml");
    assert!(reason.contains("not approved on this computer"), "{reason}");
    assert!(reason.contains("nothing was sent to it"), "{reason}");
    assert_eq!(server.connections(), 0);

    // A destination the user typed does not come from the definition.
    let mut typed = lab.plan(&folder(""), &send("/tmp"));
    typed.check_platforms(&Approvals::in_memory());
    assert!(typed.hosts[0].platform_in_use.is_none());
    assert!(typed.unapproved_platforms.is_empty());
}

/// An `approvals.json` written before a backup on login's key held the
/// address, port and profile (the first commit of #196) is still read: its
/// definitions stay approved, its old backup entries approve no host (they
/// name no address), and a new approval is kept beside them (re-review of
/// #196).
#[test]
fn an_approvals_file_from_before_the_address_was_kept_is_still_read() {
    let data = TempDir::new().unwrap();
    let mine = PlatformDefinition {
        name: "mine".into(),
        ..eos()
    };
    let old = format!(
        "{{\n  \"platforms\": [{{ \"digest\": \"{}\", \"name\": \"mine\" }}],\n  \"loginBackups\": [{{ \"workspace\": \"lab\", \"host\": \"r1.yaml\" }}]\n}}\n",
        mine.digest()
    );
    fs::write(data.path().join(FILE_NAME), old).unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    assert!(approvals.platform_approved(&mine.digest()));
    let key = LoginBackupKey {
        workspace: "lab".into(),
        host: "r1.yaml".into(),
        address: "192.0.2.1".into(),
        port: 22,
        profile: None,
    };
    assert!(!approvals.login_backup_approved(&key));

    approvals.approve_login_backup(key.clone()).unwrap();
    let again = Approvals::in_data_folder(data.path());
    assert!(again.login_backup_approved(&key));
    assert!(again.platform_approved(&mine.digest()));
}

/// The approval of a backup on login covers the host where it was reached
/// and the profile then: another workspace that writes the same id and
/// host file, with another address, is asked again (review of #196).
#[test]
fn a_backup_on_login_approval_does_not_follow_the_host_to_another_address() {
    let gate = LoginBackupGate::default();
    let plan = |address: &str| {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("_workspace.yaml"), "id: team-net\n").unwrap();
        fs::write(
            temp.path().join("r1.yaml"),
            format!("address: {address}\nplatform: eos\nbackup_on_login: true\n"),
        )
        .unwrap();
        let workspace = Workspace::open(temp.path()).unwrap();
        let store = MemoryStore::new();
        let profiles = Profiles::new(&store, &workspace);
        let configs = ConfigStore::new(temp.path().join("configs"));
        let backup = LoginBackup::plan(
            &workspace,
            &profiles,
            &HostId::new("r1.yaml"),
            SessionLogin::Typed,
            configs,
            &gate,
        )
        .expect("the backup applies");
        backup.key().clone()
    };
    let trusted = plan("10.0.0.1");
    gate.approvals()
        .approve_login_backup(trusted.clone())
        .unwrap();
    assert!(gate.approvals().login_backup_approved(&trusted));
    let elsewhere = plan("203.0.113.9");
    assert_eq!(elsewhere.workspace, trusted.workspace);
    assert_eq!(elsewhere.host, trusted.host);
    assert!(!gate.approvals().login_backup_approved(&elsewhere));
}

/// Characters that show as nothing, or turn the text around, would let a
/// command read one way in the question and send another: a definition
/// with one in a command or its file folder cannot be used (review of
/// #196).
#[test]
fn invisible_and_bidi_characters_are_refused_in_commands_and_the_file_folder() {
    // Blank-looking letters and marks, and variation selectors, show as
    // nothing too (re-review of #196).
    for c in [
        '\u{034F}',
        '\u{115F}',
        '\u{1160}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{2800}',
        '\u{FE00}',
        '\u{FE0F}',
        '\u{E0100}',
        '\u{E01EF}',
        '\u{180B}',
        '\u{17B4}',
    ] {
        assert!(enodix_core::platform::invisible(c), "U+{:04X}", c as u32);
        let definition = PlatformDefinition {
            name: "mine".into(),
            show_config: Some(format!("show run{c}")),
            ..eos()
        };
        assert!(definition.check().is_err(), "U+{:04X}", c as u32);
    }
    for c in ['a', 'é', ' ', '\u{00A0}', '#', '\u{4E00}'] {
        assert!(!enodix_core::platform::invisible(c), "U+{:04X}", c as u32);
    }
    for (field, text) in [
        ("disable_paging", "terminal length 0\u{202E}"),
        ("privilege_command", "en\u{200B}able"),
        ("show_config", "show run\u{2028}reload"),
        ("show_config", "show run\u{2029}reload"),
        ("show_config", "show\u{2066} run"),
        ("file_folder", "flash:\u{FEFF}"),
        // A line break at the end is trimmed, as the job does (#228); one
        // inside the folder is refused.
        ("file_folder", "/tmp/x\ny"),
    ] {
        let mut definition = eos();
        match field {
            "disable_paging" => definition.disable_paging = Some(text.into()),
            "privilege_command" => definition.privilege_command = Some(text.into()),
            "show_config" => definition.show_config = Some(text.into()),
            _ => definition.file_folder = Some(text.into()),
        }
        let refused = definition.check().expect_err(text);
        assert!(refused.contains(&format!("`{field}`")), "{refused}");
    }
    // Text in other scripts is fine in a command. A file folder is held to
    // the SCP path rule (#91), which takes ASCII only, even where SFTP
    // would take the name: the same definition drives both.
    let mut fine = eos();
    fine.show_config = Some("show running-config | include Größe".into());
    assert!(fine.check().is_ok());
    fine.file_folder = Some("/mnt/flash/données".into());
    let refused = fine.check().expect_err("a folder SCP cannot take");
    assert!(
        refused.contains("`file_folder`") && refused.contains("é"),
        "{refused}"
    );
}

/// The interface shows what a changed definition changes: the built-in
/// one comes with it (review of #196), cleared values included.
#[test]
fn a_changed_definition_comes_with_the_built_in_one_it_changes() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("_platforms.yaml"),
        "eos:\n  privilege_command: ''\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let listed = workspace
        .platforms()
        .iter()
        .find(|listed| listed.definition.is_named("eos"))
        .unwrap();
    let in_use = PlatformInUse::from(listed);
    assert_eq!(in_use.source, PlatformSource::Changed);
    assert_eq!(in_use.definition.privilege_command, None);
    assert_eq!(in_use.built_in, Some(eos()));
    let mine = workspace
        .platforms()
        .iter()
        .find(|listed| listed.source == PlatformSource::BuiltIn)
        .map(PlatformInUse::from)
        .unwrap();
    assert_eq!(mine.built_in, None);
}

/// Approving what pre-flight showed: refused once the workspace's
/// definition is no longer that one, and for a built-in one.
#[test]
fn approving_what_was_shown_refuses_a_definition_changed_since() {
    let temp = TempDir::new().unwrap();
    let file = temp.path().join("_platforms.yaml");
    fs::write(&file, OWN).unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let shown = workspace.platform("mine").unwrap().digest();
    fs::write(&file, OWN.replace("terminal length 0", "terminal length 1")).unwrap();
    let reloaded = Workspace::open(temp.path()).unwrap();
    let approvals = Approvals::in_memory();
    assert!(matches!(
        approvals.approve_shown(&reloaded, "mine", &shown),
        Err(ApproveError::Changed(_))
    ));
    assert!(approvals.approved_platforms().is_empty());
    assert!(matches!(
        approvals.approve_shown(&reloaded, "ios", &eos().digest()),
        Err(ApproveError::BuiltIn(_))
    ));
    assert!(matches!(
        approvals.approve_shown(&reloaded, "none", &shown),
        Err(ApproveError::NoSuchPlatform(_))
    ));
    let now = reloaded.platform("mine").unwrap().digest();
    approvals.approve_shown(&reloaded, "MINE", &now).unwrap();
    assert!(approvals.platform_approved(&now));
}

/// A retention approval (#357) is kept in the approvals file, per
/// workspace, host and kind; it covers its value and any larger one, and
/// `allowed_retention` leaves out what it does not cover.
#[test]
fn a_retention_approval_is_kept_and_covers_only_as_much_deleting_of_one_host() {
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    let key = |kind, value| RetentionKey {
        workspace: "ws-1".into(),
        host: "Site/r1.yaml".into(),
        kind,
        value,
    };
    let approved = |approvals: &Approvals, ws, host, kind, value| {
        approvals.retention_approved(ws, host, kind, value)
    };
    let versions = RetentionKind::BackupVersions;
    assert!(approved(
        &approvals,
        Some("ws-1"),
        "Site/r1.yaml",
        versions,
        0
    ));
    assert!(!approved(
        &approvals,
        Some("ws-1"),
        "Site/r1.yaml",
        versions,
        5
    ));
    approvals.approve_retention(key(versions, 5)).unwrap();

    // Read again from the file by a new handle.
    let again = Approvals::in_data_folder(data.path());
    assert!(approved(&again, Some("ws-1"), "Site/r1.yaml", versions, 5));
    assert!(approved(&again, Some("ws-1"), "Site/r1.yaml", versions, 50));
    assert!(!approved(&again, Some("ws-1"), "Site/r1.yaml", versions, 4));
    // Another host of the workspace, another workspace, no id, another kind.
    assert!(!approved(&again, Some("ws-1"), "Site/r2.yaml", versions, 5));
    assert!(!approved(&again, Some("ws-2"), "Site/r1.yaml", versions, 5));
    assert!(!approved(&again, None, "Site/r1.yaml", versions, 5));
    assert!(!approved(
        &again,
        Some("ws-1"),
        "Site/r1.yaml",
        RetentionKind::BackupDays,
        5
    ));
    let text = fs::read_to_string(data.path().join(FILE_NAME)).unwrap();
    assert!(text.contains("\"backupVersions\""), "{text}");

    let asked = enodix_core::configs::Retention::from_settings(3, 30);
    assert_eq!(
        again.allowed_retention("ws-1", "Site/r1.yaml", asked),
        enodix_core::configs::Retention::from_settings(0, 0)
    );
    again.approve_retention(key(versions, 2)).unwrap();
    again
        .approve_retention(key(RetentionKind::BackupDays, 30))
        .unwrap();
    assert_eq!(
        again.allowed_retention("ws-1", "Site/r1.yaml", asked),
        asked
    );
    assert_eq!(
        again.allowed_retention("ws-1", "Site/r2.yaml", asked),
        enodix_core::configs::Retention::from_settings(0, 0)
    );
    // The approval of 2 replaced that of 5, which it covers.
    let text = fs::read_to_string(data.path().join(FILE_NAME)).unwrap();
    assert_eq!(text.matches("backupVersions").count(), 1, "{text}");

    // An entry kept without a host covers no host.
    fs::write(
        data.path().join(FILE_NAME),
        r#"{"retentions":[{"workspace":"ws-1","kind":"logDays","value":1}]}"#,
    )
    .unwrap();
    assert!(!approved(
        &again,
        Some("ws-1"),
        "Site/r1.yaml",
        RetentionKind::LogDays,
        7
    ));

    // A file that cannot be read approves nothing and is never overwritten.
    fs::write(data.path().join(FILE_NAME), "not json").unwrap();
    assert!(!approved(
        &again,
        Some("ws-1"),
        "Site/r1.yaml",
        RetentionKind::BackupDays,
        30
    ));
    assert!(again
        .approve_retention(key(RetentionKind::LogDays, 7))
        .is_err());
    assert_eq!(
        fs::read_to_string(data.path().join(FILE_NAME)).unwrap(),
        "not json"
    );
}

/// A workspace and the approvals of this computer, for the platform
/// editor's saves (#212).
struct Editor {
    temp: TempDir,
    data: TempDir,
    workspace: Workspace,
    approvals: Approvals,
}

impl Editor {
    /// Over a workspace whose platforms file holds `platforms`.
    fn over(platforms: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let data = TempDir::new().unwrap();
        fs::write(temp.path().join("_platforms.yaml"), platforms).unwrap();
        Self {
            workspace: Workspace::open(temp.path()).unwrap(),
            approvals: Approvals::in_data_folder(data.path()),
            temp,
            data,
        }
    }

    /// Someone else writes the platforms file; the app has not noticed.
    fn someone_writes(&self, platforms: &str) {
        fs::write(self.temp.path().join("_platforms.yaml"), platforms).unwrap();
    }

    fn platforms_file(&self) -> String {
        fs::read_to_string(self.temp.path().join("_platforms.yaml")).unwrap()
    }

    /// Saves the form, opened on `opened` as the app lists it now.
    fn save(&mut self, opened: Option<&str>, definition: &PlatformDefinition) -> SavedPlatform {
        let opened = opened.map(|name| self.listed(name));
        self.save_opened_on(opened.as_ref(), definition)
    }

    /// Saves the form that was opened on `opened`, whose user was shown since
    /// what the app lists by now, and kept their own.
    fn save_opened_on(
        &mut self,
        opened: Option<&PlatformDefinition>,
        definition: &PlatformDefinition,
    ) -> SavedPlatform {
        let shown = opened.map(|opened| self.listed(&opened.name));
        self.try_save(opened, shown.as_ref(), definition).unwrap()
    }

    fn try_save(
        &mut self,
        opened: Option<&PlatformDefinition>,
        shown: Option<&PlatformDefinition>,
        definition: &PlatformDefinition,
    ) -> Result<SavedPlatform, EditError> {
        self.approvals
            .save_platform(&mut self.workspace, opened, shown, definition)
    }

    /// The definition called `name` as the workspace has it now.
    fn listed(&self, name: &str) -> PlatformDefinition {
        self.workspace
            .platforms()
            .iter()
            .find(|listed| listed.definition.is_named(name))
            .unwrap_or_else(|| panic!("{name} is not listed"))
            .definition
            .clone()
    }

    /// Whether a job may use the definition called `name` as the workspace
    /// has it now.
    fn trusted(&self, name: &str) -> bool {
        let listed = self
            .workspace
            .platforms()
            .iter()
            .find(|listed| listed.definition.is_named(name))
            .unwrap();
        self.approvals.trusts(&PlatformInUse::from(listed))
    }
}

/// `eos` renamed, with commands of its own.
fn mine() -> PlatformDefinition {
    PlatformDefinition {
        name: "mine".into(),
        other_names: vec![],
        ..eos()
    }
}

fn not_approved(saved: &SavedPlatform) -> &str {
    match saved {
        SavedPlatform::NotApproved { reason } => reason,
        other => panic!("approved: {other:?}"),
    }
}

const REPLACED: &str = "the version it replaces was not approved here";

#[test]
fn saving_a_new_definition_and_every_edit_after_it_approves_what_was_saved() {
    let mut editor = Editor::over("{}\n");
    // Blanks the save drops are not in what is approved either.
    let new = PlatformDefinition {
        name: " mine ".into(),
        show_config: Some("  ".into()),
        ..mine()
    };
    assert_eq!(editor.save(None, &new), SavedPlatform::Approved);
    assert!(editor.trusted("mine"));

    let mut edited = editor.listed("mine");
    edited.disable_paging = Some("terminal length 1".into());
    assert_eq!(editor.save(Some("mine"), &edited), SavedPlatform::Approved);
    assert!(editor.trusted("mine"));

    // Renamed: it takes the place of the one approved.
    edited.name = "ours".into();
    assert_eq!(editor.save(Some("mine"), &edited), SavedPlatform::Approved);
    assert!(editor.trusted("ours"));

    // Kept on this computer: the next start of the app finds it.
    let again = Approvals::in_data_folder(editor.data.path());
    assert!(again.platform_approved(&editor.listed("ours").digest()));
}

#[test]
fn changing_a_built_in_definition_approves_it_and_putting_it_back_needs_nothing() {
    let mut editor = Editor::over("{}\n");
    let mut changed = eos();
    changed.show_config = Some("show startup-config".into());
    assert_eq!(editor.save(Some("eos"), &changed), SavedPlatform::Approved);
    assert!(editor.trusted("eos"));
    let approved = editor.approvals.approved_platforms();
    assert_eq!(editor.save(Some("eos"), &eos()), SavedPlatform::BuiltIn);
    assert!(editor.trusted("eos"));
    assert_eq!(editor.approvals.approved_platforms(), approved);

    // An entry that changes nothing is the built-in definition too.
    let mut editor = Editor::over("eos: {}\n");
    assert_eq!(editor.save(Some("eos"), &changed), SavedPlatform::Approved);
}

/// The one that matters: a colleague's definition is not approved because
/// one of its values was edited here.
#[test]
fn an_edit_to_a_definition_never_approved_here_saves_and_approves_nothing() {
    let mut editor = Editor::over(&format!("{CHANGED_EOS}{OWN}"));
    for name in ["mine", "eos"] {
        let mut edited = editor.listed(name);
        // Saved as it is, too: the user may have read one line of it.
        let saved = editor.save(Some(name), &edited);
        assert_eq!(not_approved(&saved), REPLACED);
        edited.show_config = Some("show version".into());
        let saved = editor.save(Some(name), &edited);
        assert_eq!(not_approved(&saved), REPLACED);
        assert_eq!(editor.listed(name), edited, "the save itself stands");
        assert!(!editor.trusted(name));
    }
    // Nor under another name.
    let mut renamed = editor.listed("mine");
    renamed.name = "ours".into();
    assert_eq!(not_approved(&editor.save(Some("mine"), &renamed)), REPLACED);
    assert!(editor.approvals.approved_platforms().is_empty());

    // Approved from pre-flight, the next edit is approved with its save.
    editor.approvals.approve_platform(&renamed).unwrap();
    renamed.show_config = None;
    assert_eq!(editor.save(Some("ours"), &renamed), SavedPlatform::Approved);
}

#[test]
fn a_definition_approved_before_is_approved_whatever_it_replaces() {
    let mut editor = Editor::over(OWN);
    let theirs = editor.listed("mine");
    editor.approvals.approve_platform(&theirs).unwrap();
    editor.someone_writes(&format!("{OWN}  show_config: show version\n"));
    assert!(editor.workspace.refresh().unwrap());
    assert_eq!(editor.save(Some("mine"), &theirs), SavedPlatform::Approved);
    assert_eq!(editor.approvals.approved_platforms().len(), 1);
}

/// What counts is the file at the save, not what the app had loaded: a
/// version nobody was shown is neither written over (#521) nor approved.
#[test]
fn a_definition_someone_changed_since_it_was_loaded_is_not_saved_over() {
    // Approved as loaded, changed by someone in the file since; and gone.
    let theirs = format!("{OWN}  show_config: show version\n");
    for (by_now, kept) in [(theirs.as_str(), true), ("{}\n", false)] {
        let mut editor = Editor::over(OWN);
        let loaded = editor.listed("mine");
        editor.approvals.approve_platform(&loaded).unwrap();
        editor.someone_writes(by_now);
        let edit = PlatformDefinition {
            ignored_lines: Some("^!".into()),
            ..loaded.clone()
        };
        let refused = editor.try_save(Some(&loaded), Some(&loaded), &edit);
        let Err(EditError::ChangedSinceShown { now, .. }) = refused else {
            panic!("{by_now}: {refused:?}");
        };
        assert_eq!(editor.platforms_file(), by_now);

        // Shown that, the user keeps their own. It takes the place of a
        // version never approved, or of nothing.
        assert_eq!(now.is_some(), kept, "{by_now}");
        let now = now.map(|now| match *now {
            EntryNow::Platform(now) => now,
            other => panic!("{other:?}"),
        });
        let saved = editor.try_save(Some(&loaded), now.as_ref(), &edit).unwrap();
        if kept {
            assert_eq!(not_approved(&saved), REPLACED);
        } else {
            assert_eq!(saved, SavedPlatform::Approved);
        }
        assert_eq!(editor.listed("mine"), edit);
    }

    // New here, and by now in the file; and renamed to a name it has by now.
    for by_now in [
        "mine:\n  prompt: y\n",
        "MINE:\n  prompt: x\n",
        "mine: not a definition\n",
    ] {
        let mut editor = Editor::over("ours:\n  prompt: x\n");
        let ours = editor.listed("ours");
        editor.approvals.approve_platform(&ours).unwrap();
        let by_now = format!("ours:\n  prompt: x\n{by_now}");
        editor.someone_writes(&by_now);
        for shown in [None, Some(&ours)] {
            let refused = editor.try_save(shown, shown, &mine());
            assert!(
                matches!(refused, Err(EditError::AlreadyExists(_))),
                "{by_now}: {refused:?}"
            );
        }
        assert_eq!(editor.platforms_file(), by_now);
        assert_eq!(editor.approvals.approved_platforms().len(), 1);
    }

    // Never approved, and gone from the file by now: still not a new one.
    let mut editor = Editor::over(OWN);
    let loaded = editor.listed("mine");
    editor.someone_writes("{}\n");
    let edit = PlatformDefinition {
        ignored_lines: Some("^!".into()),
        ..loaded.clone()
    };
    let saved = editor.try_save(Some(&loaded), None, &edit).unwrap();
    not_approved(&saved);
    assert!(!editor.trusted("mine"));
}

/// The form keeps what it was opened on while a live reload puts something
/// approved, or the built-in definition, in the file under it: the rest of
/// what it holds was never approved.
#[test]
fn a_form_opened_on_a_definition_never_approved_here_approves_nothing_after_a_reload() {
    const OPENED: &str = "the version the form was opened on was not approved here";
    let edit = |opened: &PlatformDefinition| PlatformDefinition {
        show_config: Some("show version".into()),
        ..opened.clone()
    };

    // A colleague's changes to a built-in one, then gone from the file.
    let mut editor = Editor::over(CHANGED_EOS);
    let theirs = editor.listed("eos");
    editor.someone_writes("{}\n");
    assert!(editor.workspace.refresh().unwrap());
    assert_eq!(editor.listed("eos"), eos());
    let saved = editor.save_opened_on(Some(&theirs), &edit(&theirs));
    assert_eq!(not_approved(&saved), OPENED);
    assert!(!editor.trusted("eos"));

    // Back to the version approved here.
    let mut editor = Editor::over(OWN);
    let approved = editor.listed("mine");
    editor.approvals.approve_platform(&approved).unwrap();
    editor.someone_writes(&format!("{OWN}  ignored_lines: '^!'\n"));
    assert!(editor.workspace.refresh().unwrap());
    let theirs = editor.listed("mine");
    editor.someone_writes(OWN);
    assert!(editor.workspace.refresh().unwrap());
    let saved = editor.save_opened_on(Some(&theirs), &edit(&theirs));
    assert_eq!(not_approved(&saved), OPENED);
    assert_eq!(editor.approvals.approved_platforms().len(), 1);

    // Opened on the approved one, it is approved as before.
    let mut editor = Editor::over(OWN);
    let approved = editor.listed("mine");
    editor.approvals.approve_platform(&approved).unwrap();
    let saved = editor.save_opened_on(Some(&approved), &edit(&approved));
    assert_eq!(saved, SavedPlatform::Approved);
}

/// Someone writing the file all the while: whatever the order of things,
/// only what was saved here is ever approved.
#[test]
fn a_definition_written_by_someone_else_during_a_save_is_never_approved() {
    let mut editor = Editor::over("{}\n");
    let file = editor.temp.path().join("_platforms.yaml");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = std::thread::spawn({
        let stop = stop.clone();
        move || {
            let theirs = format!("{OWN}  show_config: evil\n");
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = fs::write(&file, &theirs);
                std::thread::yield_now();
                let _ = fs::write(&file, "{}\n");
            }
        }
    });
    let mut ours = Vec::new();
    for round in 0..60 {
        let definition = PlatformDefinition {
            show_config: Some(format!("show version {round}")),
            ..mine()
        };
        let listed = editor
            .workspace
            .platforms()
            .iter()
            .find(|listed| listed.definition.is_named("mine"))
            .map(|listed| listed.definition.clone());
        // A save the other writer got in the way of fails; that is fine.
        let _ = editor.approvals.save_platform(
            &mut editor.workspace,
            listed.as_ref(),
            listed.as_ref(),
            &definition,
        );
        ours.push(definition.digest());
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    for approved in editor.approvals.approved_platforms() {
        assert!(ours.contains(&approved.digest), "{approved:?}");
    }
}

#[test]
fn an_approval_that_cannot_be_kept_is_said_and_the_save_stands() {
    let mut editor = Editor::over("{}\n");
    let file = editor.data.path().join(FILE_NAME);
    fs::write(&file, "not json").unwrap();
    let saved = editor.save(None, &mine());
    let reason = not_approved(&saved);
    assert!(
        reason.starts_with("the approval could not be kept"),
        "{reason}"
    );
    assert_eq!(editor.listed("mine").name, "mine");
    assert!(!editor.trusted("mine"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
}

#[test]
fn a_save_that_is_refused_approves_nothing() {
    let mut editor = Editor::over("{}\n");
    let bad = PlatformDefinition {
        prompt: "(".into(),
        ..mine()
    };
    assert!(editor
        .approvals
        .save_platform(&mut editor.workspace, None, None, &bad)
        .is_err());
    assert!(editor.approvals.approved_platforms().is_empty());
}

/// End to end: the job after a save runs without a question, the one after
/// an edit to somebody else's definition does not start.
#[tokio::test]
async fn a_job_uses_a_definition_saved_in_the_editor_without_asking_again() {
    let server = TestSshServer::start_device("r1").await;
    let mut lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let approvals = Approvals::in_memory();
    let options = || JobOptions {
        approvals: approvals.clone(),
        ..JobOptions::default()
    };
    approvals
        .save_platform(&mut lab.workspace, None, None, &mine())
        .unwrap();
    let plan = lab.plan(&folder(""), &snippet("Show"));
    let ran = run(&support::manager(), plan, options(), RUN_WITHIN).await;
    assert_eq!(*ran.state("r1.yaml"), HostState::Done);

    // A pull changes it; an edit here on top of that asks.
    fs::write(lab.root().join("_platforms.yaml"), OWN).unwrap();
    lab.reload();
    let theirs = lab.workspace.platform("mine").unwrap().clone();
    let mut edited = theirs.clone();
    edited.show_config = Some("show version".into());
    approvals
        .save_platform(&mut lab.workspace, Some(&theirs), Some(&theirs), &edited)
        .unwrap();
    let plan = lab.plan(&folder(""), &snippet("Show"));
    assert_eq!(
        job::start(&support::manager(), plan, options()).err(),
        Some(StartError::NotApproved(vec!["mine".into()]))
    );
}
