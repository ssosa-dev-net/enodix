//! Jobs planned to run with nobody to ask (#159, `job::Unattended`): the
//! target an inventory limit names, a saved job narrowed to a limit, and
//! the hosts left out because nobody is there to confirm them (production
//! hosts, lines the command guard asks about). Planning only: nothing is
//! connected to (the headless binary's tests run them, `crates/cli/tests/jobs.rs`).

use std::fs;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, ManagedLogin, MemoryStore, ProfileAuth, Profiles,
    SecretReference,
};
use enodix_core::inventory::{ExportError, Limit};
use enodix_core::job::{
    self, JobPlan, JobSettings, JobStep, JobTarget, PlanError, SkipReason, Unattended,
    UnattendedError,
};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

const HOST: &str = "address: 192.0.2.1\nplatform: frr\ncredential_profile: lab\n";

struct Lab {
    _temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
}

impl Lab {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        let production = format!("{HOST}environment: production\n");
        for (path, text) in [
            ("Site/r1.yaml", HOST.to_string()),
            ("Site/r2.yaml", HOST.to_string()),
            ("Site/Core/p1.yaml", production),
            ("Other/r3.yaml", HOST.to_string()),
            ("_filters.yaml", "Core hosts:\n  name: \"p*\"\n".to_string()),
            (
                "_snippets.yaml",
                "Hello: echo hello\nReset: clear ip bgp *\n".to_string(),
            ),
            (
                "_jobs.yaml",
                "Greet:\n  snippet: Hello\n  folder: Site\nReset:\n  snippet: Reset\n  folder: Site\n"
                    .to_string(),
            ),
        ] {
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
        let store = MemoryStore::new();
        store
            .put(
                &workspace.credential_scope(),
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
        Self {
            _temp: temp,
            workspace,
            store,
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace)
    }

    fn saved(&self, name: &str, limit: Limit) -> Result<(JobTarget, JobPlan), UnattendedError> {
        // Everything allowed: the tests leave hosts out themselves.
        let all = Unattended {
            production: true,
            guarded: true,
            guard_outside_production: true,
        };
        job::plan_saved_within(&self.workspace, &self.profiles(), name, &limit, &all)
    }
}

fn ids(plan: &JobPlan) -> Vec<String> {
    plan.hosts.iter().map(|host| host.id.to_string()).collect()
}

fn skipped(plan: &JobPlan) -> Vec<(String, SkipReason)> {
    plan.skipped
        .iter()
        .map(|host| (host.id.to_string(), host.reason.clone()))
        .collect()
}

#[test]
fn a_limit_names_the_target_as_the_workspace_writes_it() {
    let lab = Lab::new();
    let target = |limit: Limit| job::target_of(&lab.workspace, &limit);
    assert_eq!(
        target(Limit::All).unwrap(),
        JobTarget::Folder {
            path: String::new()
        }
    );
    assert_eq!(
        target(Limit::Folder("site\\core".into())).unwrap(),
        JobTarget::Folder {
            path: "Site/Core".into()
        }
    );
    assert_eq!(
        target(Limit::Filter("CORE HOSTS".into())).unwrap(),
        JobTarget::Filter {
            name: "Core hosts".into()
        }
    );
    assert_eq!(
        target(Limit::Hosts(vec![
            "other/R3.yaml".into(),
            "Site/r1.yaml".into()
        ]))
        .unwrap(),
        JobTarget::Hosts {
            ids: vec![HostId::new("Other/r3.yaml"), HostId::new("Site/r1.yaml")]
        }
    );
    assert_eq!(
        target(Limit::Folder("Nowhere".into())),
        Err(ExportError::UnknownFolder("Nowhere".into()))
    );
    assert!(matches!(
        target(Limit::Filter("None".into())),
        Err(ExportError::UnknownFilter { .. })
    ));
    assert_eq!(
        target(Limit::Hosts(vec!["gone.yaml".into()])),
        Err(ExportError::UnknownHosts(vec!["gone.yaml".into()]))
    );
}

#[test]
fn a_saved_job_is_narrowed_to_its_hosts_within_the_limit_in_its_order() {
    let lab = Lab::new();
    let (target, plan) = lab.saved("greet", Limit::All).unwrap();
    assert_eq!(
        target,
        JobTarget::Folder {
            path: "Site".into()
        }
    );
    assert_eq!(
        ids(&plan),
        ["Site/r1.yaml", "Site/r2.yaml", "Site/Core/p1.yaml"]
    );

    // Within a limit: only its own hosts, in its order.
    let (target, plan) = lab
        .saved(
            "Greet",
            Limit::Hosts(vec![
                "Site/Core/p1.yaml".into(),
                "Other/r3.yaml".into(),
                "Site/r1.yaml".into(),
            ]),
        )
        .unwrap();
    assert_eq!(
        target,
        JobTarget::Hosts {
            ids: vec![
                HostId::new("Site/r1.yaml"),
                HostId::new("Site/Core/p1.yaml")
            ]
        }
    );
    assert_eq!(ids(&plan), ["Site/r1.yaml", "Site/Core/p1.yaml"]);
    let (_, plan) = lab
        .saved("Greet", Limit::Filter("core hosts".into()))
        .unwrap();
    assert_eq!(ids(&plan), ["Site/Core/p1.yaml"]);

    assert_eq!(
        lab.saved("Greet", Limit::Folder("Other".into()))
            .unwrap_err(),
        UnattendedError::NoneWithin {
            job: "Greet".into()
        }
    );
    assert_eq!(
        lab.saved("Greet", Limit::Folder("Nowhere".into()))
            .unwrap_err(),
        UnattendedError::Limit(ExportError::UnknownFolder("Nowhere".into()))
    );
    assert_eq!(
        lab.saved("Absent", Limit::All).unwrap_err(),
        UnattendedError::Plan(PlanError::NoSuchJob("Absent".into()))
    );
}

#[test]
fn production_hosts_are_left_out_unless_allowed() {
    let lab = Lab::new();
    let (_, plan) = lab.saved("Greet", Limit::All).unwrap();
    assert_eq!(plan.production, [HostId::new("Site/Core/p1.yaml")]);

    let left = plan.clone().unattended(&Unattended::default());
    assert_eq!(ids(&left), ["Site/r1.yaml", "Site/r2.yaml"]);
    assert_eq!(
        skipped(&left),
        [("Site/Core/p1.yaml".to_string(), SkipReason::Production)]
    );
    assert!(left.skipped[0].message.contains("marked production"));
    assert!(left.production.is_empty());

    let all = plan.unattended(&Unattended {
        production: true,
        ..Unattended::default()
    });
    assert_eq!(ids(&all).len(), 3);
    assert!(all.skipped.is_empty());
    assert_eq!(all.production, [HostId::new("Site/Core/p1.yaml")]);
}

#[test]
fn guarded_lines_leave_the_host_out_unless_allowed() {
    let lab = Lab::new();
    let (_, plan) = lab.saved("Reset", Limit::All).unwrap();
    let guarded = || SkipReason::Guarded {
        lines: vec!["clear ip bgp *".into()],
    };

    // The guard asks everywhere (the preference's default): every host is
    // left out, the production one for production first.
    let left = plan.clone().unattended(&Unattended {
        guard_outside_production: true,
        ..Unattended::default()
    });
    assert!(left.hosts.is_empty());
    assert_eq!(
        skipped(&left),
        [
            ("Site/r1.yaml".to_string(), guarded()),
            ("Site/r2.yaml".to_string(), guarded()),
            ("Site/Core/p1.yaml".to_string(), SkipReason::Production),
        ]
    );
    assert!(left.skipped[0].message.contains("\"clear ip bgp *\""));

    // Only on production: the others run; the production host, allowed,
    // still needs the yes to its guarded lines.
    let left = plan.clone().unattended(&Unattended {
        production: true,
        guard_outside_production: false,
        ..Unattended::default()
    });
    assert_eq!(ids(&left), ["Site/r1.yaml", "Site/r2.yaml"]);
    assert_eq!(
        skipped(&left),
        [("Site/Core/p1.yaml".to_string(), guarded())]
    );

    let all = plan.unattended(&Unattended {
        production: true,
        guarded: true,
        guard_outside_production: true,
    });
    assert_eq!(ids(&all).len(), 3);
}

#[test]
fn a_config_backup_on_a_limit_plans_like_the_app_s() {
    let lab = Lab::new();
    let target = job::target_of(&lab.workspace, &Limit::Folder("site".into())).unwrap();
    let plan = job::plan(
        &lab.workspace,
        &lab.profiles(),
        &target,
        &JobStep::ConfigBackup,
    )
    .unwrap()
    .unattended(&Unattended::default());
    assert_eq!(ids(&plan), ["Site/r1.yaml", "Site/r2.yaml"]);
    assert_eq!(
        skipped(&plan),
        [("Site/Core/p1.yaml".to_string(), SkipReason::Production)]
    );
}

/// The production hosts are left out before planning, so their logins are
/// never read: one whose profile is not even stored here is skipped as
/// production, not for its profile.
#[test]
fn a_production_host_left_out_has_no_login_read() {
    let lab = Lab::new();
    fs::write(
        lab.workspace.root().join("Site/Core/p1.yaml"),
        "address: 192.0.2.1
platform: frr
credential_profile: nowhere
environment: production
",
    )
    .unwrap();
    let workspace = Workspace::open(lab.workspace.root()).unwrap();
    let profiles = Profiles::new(&lab.store, &workspace);
    let target = JobTarget::Folder {
        path: "Site".into(),
    };
    let plan = job::plan_unattended(
        &workspace,
        &profiles,
        &target,
        &JobStep::ConfigBackup,
        None,
        &Unattended::default(),
    )
    .unwrap();
    assert_eq!(ids(&plan), ["Site/r1.yaml", "Site/r2.yaml"]);
    assert_eq!(
        skipped(&plan),
        [("Site/Core/p1.yaml".to_string(), SkipReason::Production)]
    );
    // Allowed, its profile is looked for (and is not there).
    let plan = job::plan_unattended(
        &workspace,
        &profiles,
        &target,
        &JobStep::ConfigBackup,
        None,
        &Unattended {
            production: true,
            ..Unattended::default()
        },
    )
    .unwrap();
    assert!(matches!(
        skipped(&plan)[0].1,
        SkipReason::ProfileNotSetUp { .. }
    ));
}

/// The review digest is the same for the same plan in any process (it is
/// not keyed), changes with what would be sent or where, and holds no
/// secret: a secret-looking answer does not change it.
#[test]
fn the_review_digest_names_what_would_be_sent() {
    let lab = Lab::new();
    let all = Unattended {
        production: true,
        guarded: true,
        guard_outside_production: true,
    };
    let digest = |workspace: &Workspace, step: &JobStep| {
        job::plan_unattended(
            workspace,
            &Profiles::new(&lab.store, workspace),
            &JobTarget::Folder {
                path: "Site".into(),
            },
            step,
            None,
            &all,
        )
        .unwrap()
        .review_digest()
    };
    let hello = JobStep::Snippet {
        name: "Hello".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let first = digest(&lab.workspace, &hello);
    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(digest(&lab.workspace, &hello), first);
    assert_ne!(digest(&lab.workspace, &JobStep::ConfigBackup), first);

    // How many hosts run at once, as the saved job sets it (#504): one at a
    // time may be what keeps the site up.
    let saved = |parallel: &str| {
        let jobs = format!("Greet:\n  snippet: Hello\n  folder: Site\n{parallel}");
        fs::write(lab.workspace.root().join("_jobs.yaml"), jobs).unwrap();
        let workspace = Workspace::open(lab.workspace.root()).unwrap();
        let profiles = Profiles::new(&lab.store, &workspace);
        let (_, plan) =
            job::plan_saved_within(&workspace, &profiles, "Greet", &Limit::All, &all).unwrap();
        (plan.default_parallel, plan.review_digest())
    };
    let one = saved("  parallel: 1\n");
    let many = saved("  parallel: 50\n");
    assert_eq!((one.0, many.0), (1, 50));
    assert_ne!(one.1, many.1);
    // Not set, the run uses the app's number: the same as that number set.
    let unset = saved("");
    assert_eq!(unset.1, first);
    assert_eq!(saved(&format!("  parallel: {}\n", unset.0)).1, first);

    // A teammate changes the snippet.
    fs::write(
        lab.workspace.root().join("_snippets.yaml"),
        "Hello: reload
Reset: clear ip bgp *
Secret: \"echo {{password}}\"
",
    )
    .unwrap();
    let changed = Workspace::open(lab.workspace.root()).unwrap();
    assert_ne!(digest(&changed, &hello), first);

    // A secret answer is hidden: another one gives the same digest.
    let secret = |answer: &str| JobStep::Snippet {
        name: "Secret".into(),
        answers: [("password".to_string(), answer.to_string())].into(),
        carry_on: false,
    };
    assert_eq!(
        digest(&changed, &secret("one")),
        digest(&changed, &secret("two"))
    );

    // Fewer hosts: another digest.
    let fewer = job::plan_unattended(
        &changed,
        &Profiles::new(&lab.store, &changed),
        &JobTarget::Folder {
            path: "Site/Core".into(),
        },
        &hello,
        None,
        &all,
    )
    .unwrap()
    .review_digest();
    assert_ne!(fewer, digest(&changed, &hello));
}

/// A file job sends no lines: where the file goes (or comes from) is in
/// the review digest, so a host variable that moves it changes the digest
/// (#159).
#[test]
fn a_host_variable_that_moves_a_file_changes_the_digest() {
    let lab = Lab::new();
    let local = lab._temp.path().join("image.bin");
    fs::write(&local, b"image").unwrap();
    let all = Unattended {
        production: true,
        guarded: true,
        guard_outside_production: true,
    };
    let digest = |step: &JobStep| {
        let workspace = Workspace::open(lab.workspace.root()).unwrap();
        let plan = job::plan_unattended(
            &workspace,
            &Profiles::new(&lab.store, &workspace),
            &JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
            step,
            None,
            &all,
        )
        .unwrap();
        assert_eq!(ids(&plan), ["Site/r1.yaml"], "{:?}", plan.skipped);
        plan.review_digest()
    };
    let send = JobStep::SendFile {
        file: local.to_string_lossy().into_owned(),
        destination: "/flash/{{site}}".into(),
        overwrite: true,
    };
    let fetch = JobStep::FetchFile {
        path: "/flash/{{site}}.cfg".into(),
        folder: lab
            ._temp
            .path()
            .join("fetched")
            .to_string_lossy()
            .into_owned(),
        overwrite: false,
    };
    let r1 = lab.workspace.root().join("Site/r1.yaml");
    fs::write(&r1, format!("{HOST}site: madrid\n")).unwrap();
    let (sent, fetched) = (digest(&send), digest(&fetch));
    assert_eq!(digest(&send), sent);
    fs::write(&r1, format!("{HOST}site: bilbao\n")).unwrap();
    assert_ne!(digest(&send), sent);
    assert_ne!(digest(&fetch), fetched);
}

/// What a run waits for before it sends the next line is in the review
/// digest (#504): the platform's prompt, the question it answers with the
/// enable secret, and the pause between a snippet's steps.
#[test]
fn what_a_run_waits_for_changes_the_digest() {
    let lab = Lab::new();
    let root = lab.workspace.root();
    fs::write(
        root.join("_snippets.yaml"),
        "Hello: echo hello\nSteps:\n  steps:\n    - send: echo one\n      wait: none\n    - send: echo two\n",
    )
    .unwrap();
    let digest = |platform: &str, host: &str, name: &str| {
        fs::write(root.join("_platforms.yaml"), format!("mine:\n{platform}")).unwrap();
        let host = format!("{}{host}", HOST.replace("frr", "mine"));
        fs::write(root.join("Site/r1.yaml"), host).unwrap();
        let workspace = Workspace::open(root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let plan = job::plan_unattended(
            &workspace,
            &Profiles::new(&lab.store, &workspace),
            &JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
            &JobStep::Snippet {
                name: name.into(),
                answers: Default::default(),
                carry_on: false,
            },
            None,
            &Unattended::default(),
        )
        .unwrap();
        assert_eq!(ids(&plan), ["Site/r1.yaml"], "{:?}", plan.skipped);
        plan.review_digest()
    };
    let mine = "  prompt: '[>#]'\n  privilege_command: enable\n  privilege_prompt: 'word:'\n";
    let first = digest(mine, "", "Hello");
    assert_eq!(digest(mine, "", "Hello"), first);
    assert_ne!(digest(&mine.replace("[>#]", "[>#$]"), "", "Hello"), first);
    assert_ne!(digest(&mine.replace("word:", "code:"), "", "Hello"), first);
    assert_ne!(digest(mine, "terminal_type: vt100\n", "Hello"), first);
    let telnet = "protocol: telnet\nanswer_login: true\n";
    assert_ne!(
        digest(mine, &format!("{telnet}terminal_type: vt100\n"), "Hello"),
        digest(mine, telnet, "Hello")
    );
    let steps = digest(mine, "", "Steps");
    assert_ne!(digest(mine, "paste_line_delay: 500\n", "Steps"), steps);
}

/// A workspace that takes back what it added to a built-in platform leaves
/// one that needs no approval, so the review digest must tell (#504): the
/// secrets a backup masks, and the commands guarded as steps run.
#[test]
fn an_addition_to_a_built_in_platform_taken_back_changes_the_digest() {
    let lab = Lab::new();
    let root = lab.workspace.root();
    fs::write(
        root.join("_snippets.yaml"),
        "Steps:\n  steps:\n    - send: echo one\n    - send: echo two\n",
    )
    .unwrap();
    let digest = |platforms: &str, step: &JobStep| {
        fs::write(root.join("_platforms.yaml"), platforms).unwrap();
        let workspace = Workspace::open(root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let plan = job::plan_unattended(
            &workspace,
            &Profiles::new(&lab.store, &workspace),
            &JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
            step,
            None,
            &Unattended::default(),
        )
        .unwrap();
        assert_eq!(ids(&plan), ["Site/r1.yaml"], "{:?}", plan.skipped);
        plan.review_digest()
    };
    let steps = JobStep::Snippet {
        name: "Steps".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let masks = "frr:\n  secret_patterns: 'site-key (\\S+)'\n";
    let guards = "frr:\n  guarded_commands: site-wipe\n";
    assert_ne!(
        digest(masks, &JobStep::ConfigBackup),
        digest("", &JobStep::ConfigBackup)
    );
    assert_ne!(digest(guards, &steps), digest("", &steps));
}

/// The review digest covers everything that decides where and how a host
/// is reached and logged in to (#362): a teammate who changes any of it
/// changes the digest, so `--expect-digest` refuses the run. Each case is
/// one change to the host `Site/r1.yaml` (or its jump host, or the job's
/// settings); every digest differs from every other.
#[test]
fn every_way_a_host_is_reached_changes_the_digest() {
    let lab = Lab::new();
    let all = Unattended {
        production: true,
        guarded: true,
        guard_outside_production: true,
    };
    let hello = JobStep::Snippet {
        name: "Hello".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let r1 = lab.workspace.root().join("Site/r1.yaml");
    let r3 = lab.workspace.root().join("Other/r3.yaml");
    let digest = |host: &str, jump: &str, settings: Option<&JobSettings>| {
        fs::write(&r1, host).unwrap();
        fs::write(&r3, format!("{HOST}{jump}")).unwrap();
        let workspace = Workspace::open(lab.workspace.root()).unwrap();
        let plan = job::plan_unattended(
            &workspace,
            &Profiles::new(&lab.store, &workspace),
            &JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
            &hello,
            settings,
            &all,
        )
        .unwrap();
        assert_eq!(ids(&plan), ["Site/r1.yaml"], "{host}: {:?}", plan.skipped);
        plan.review_digest()
    };
    let telnet = format!("{HOST}protocol: telnet\nanswer_login: true\n");
    let port = if cfg!(windows) {
        "COM3"
    } else {
        "/dev/ttyUSB0"
    };
    let serial = format!("{HOST}protocol: serial\nanswer_login: true\nserial:\n  port: {port}\n");
    let quiet = JobSettings {
        quiet_timeout: Some(42),
        ..JobSettings::default()
    };
    let longest = JobSettings {
        command_timeout: Some(42),
        ..JobSettings::default()
    };
    let cases: Vec<(&str, String, &str, Option<&JobSettings>)> = vec![
        ("ssh", HOST.into(), "", None),
        ("ssh port", format!("{HOST}port: 2222\n"), "", None),
        (
            "ssh address",
            HOST.replace("192.0.2.1", "192.0.2.2"),
            "",
            None,
        ),
        ("legacy", format!("{HOST}legacy_crypto: true\n"), "", None),
        (
            "forwarding",
            format!("{HOST}agent_forwarding: true\n"),
            "",
            None,
        ),
        (
            "connect timeout",
            format!("{HOST}connect_timeout: 30\n"),
            "",
            None,
        ),
        ("keepalive", format!("{HOST}keepalive: off\n"), "", None),
        (
            "keepalive max",
            format!("{HOST}keepalive_max: 5\n"),
            "",
            None,
        ),
        (
            "proxy",
            format!("{HOST}proxy: socks5://192.0.2.9:1080\n"),
            "",
            None,
        ),
        (
            "http proxy",
            format!("{HOST}proxy: http://192.0.2.9:1080\n"),
            "",
            None,
        ),
        (
            "jump",
            format!("{HOST}jump_host: Other/r3.yaml\n"),
            "",
            None,
        ),
        (
            "jump port",
            format!("{HOST}jump_host: Other/r3.yaml\n"),
            "port: 2200\n",
            None,
        ),
        (
            "jump timeout",
            format!("{HOST}jump_host: Other/r3.yaml\n"),
            "connect_timeout: 30\n",
            None,
        ),
        (
            "jump legacy",
            format!("{HOST}jump_host: Other/r3.yaml\n"),
            "legacy_crypto: true\n",
            None,
        ),
        ("quiet timeout", HOST.into(), "", Some(&quiet)),
        ("longest command", HOST.into(), "", Some(&longest)),
        ("telnet", telnet.clone(), "", None),
        ("telnet port", format!("{telnet}port: 2323\n"), "", None),
        (
            "telnet tls",
            format!("{telnet}telnet_tls: true\n"),
            "",
            None,
        ),
        (
            "telnet tls same port",
            format!("{telnet}telnet_tls: true\nport: 23\n"),
            "",
            None,
        ),
        (
            "telnet timeout",
            format!("{telnet}connect_timeout: 30\n"),
            "",
            None,
        ),
        (
            "telnet enter",
            format!("{telnet}enter_sends: cr\n"),
            "",
            None,
        ),
        (
            "telnet proxy",
            format!("{telnet}proxy: socks5://192.0.2.9:1080\n"),
            "",
            None,
        ),
        (
            "telnet jump",
            format!("{telnet}jump_host: Other/r3.yaml\n"),
            "",
            None,
        ),
        (
            "telnet jump port",
            format!("{telnet}jump_host: Other/r3.yaml\n"),
            "port: 2200\n",
            None,
        ),
        ("telnet quiet timeout", telnet.clone(), "", Some(&quiet)),
        ("serial", serial.clone(), "", None),
        (
            "serial baud",
            format!("{serial}  baud_rate: 115200\n"),
            "",
            None,
        ),
        (
            "serial parity",
            format!("{serial}  parity: even\n"),
            "",
            None,
        ),
        ("serial bits", format!("{serial}  data_bits: 7\n"), "", None),
        ("serial stop", format!("{serial}  stop_bits: 2\n"), "", None),
        (
            "serial flow",
            format!("{serial}  flow_control: hardware\n"),
            "",
            None,
        ),
    ];
    let mut seen: std::collections::HashMap<String, &str> = Default::default();
    for (name, host, jump, settings) in &cases {
        let first = digest(host, jump, *settings);
        assert_eq!(digest(host, jump, *settings), first, "{name}: stable");
        if let Some(other) = seen.insert(first, name) {
            panic!("{name} has the same digest as {other}");
        }
    }
}

/// The same reference in another account is another login (#177): of the
/// password and of the enable secret, over SSH and in a console's answers.
#[test]
fn another_account_of_a_secret_manager_changes_the_digest() {
    let lab = Lab::new();
    let r1 = lab.workspace.root().join("Site/r1.yaml");
    let digest = |host: &str, password: &str, enable: &str| {
        fs::write(&r1, host).unwrap();
        let workspace = Workspace::open(lab.workspace.root()).unwrap();
        let at = |account: &str| SecretReference::OnePassword {
            reference: "op://lab/core/password".into(),
            account: Some(account.into()),
        };
        let profile = CredentialProfile {
            name: "lab".into(),
            username: "noc".into(),
            auth: ProfileAuth::Managed(Box::new(ManagedLogin {
                auth: ProfileAuth::Password {
                    password: String::new(),
                },
                secret: Some(at(password)),
                enable_secret: Some(at(enable)),
            })),
            enable_secret: None,
        };
        lab.store
            .put(&workspace.credential_scope(), &profile)
            .unwrap();
        let plan = job::plan_unattended(
            &workspace,
            &Profiles::new(&lab.store, &workspace),
            &JobTarget::Hosts {
                ids: vec![HostId::new("Site/r1.yaml")],
            },
            &JobStep::ConfigBackup,
            None,
            &Unattended::default(),
        )
        .unwrap();
        assert_eq!(ids(&plan), ["Site/r1.yaml"], "{:?}", plan.skipped);
        plan.review_digest()
    };
    let telnet = format!("{HOST}protocol: telnet\nanswer_login: true\n");
    for host in [HOST, telnet.as_str()] {
        let reviewed = digest(host, "a.example", "a.example");
        assert_eq!(reviewed, digest(host, "a.example", "a.example"));
        assert_ne!(reviewed, digest(host, "b.example", "a.example"), "{host}");
        assert_ne!(reviewed, digest(host, "a.example", "b.example"), "{host}");
    }
}
