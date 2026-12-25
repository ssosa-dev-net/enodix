//! A jump host or a proxy that is set but cannot be read (#620): no
//! connection over the network starts for the hosts it applies to, however
//! it is made, as that could go around it.

mod support;

use std::fs;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, HostLogin, LoginPlaces, MemoryStore, ProfileAuth,
    ProfileError, Profiles,
};
use enodix_core::inventory::{self, Limit};
use enodix_core::job::{self, JobStep, JobTarget, SkipReason};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::quick::{quick_ssh_target, QuickLogin, QuickSsh};
use enodix_core::session::{
    CloseReason, HostWay, OpenOptions, ReconnectRefused, Reconnection, SessionState, TerminalSize,
    TypedLogin,
};
use enodix_core::tunnel::{self, TunnelOptions, TunnelState, Tunnels};
use enodix_core::workspace::{
    HostId, JumpChainError, Origin, Protocol, Settings, TerminalType, UnreadableWay, Workspace,
};
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// The first line of a `_folder.yaml` that sets a way that cannot be read,
/// and what of the way that is.
const UNREADABLE: [(&str, UnreadableWay); 7] = [
    ("jump_host: [gw.yaml]", UnreadableWay::JumpHost),
    ("jump_host: ''", UnreadableWay::JumpHost),
    ("proxy: proxy.example.com", UnreadableWay::Proxy),
    ("proxy_command: ssh -W %z gw", UnreadableWay::Proxy),
    (
        "proxy: socks5://10.0.0.8:1080\nproxy_command: nc %h %p",
        UnreadableWay::Proxy,
    ),
    // One of the two can be read.
    (
        "proxy: socks5://10.0.0.8:1080\nproxy_command: [nc, gw]",
        UnreadableWay::Proxy,
    ),
    ("proxy: 7\nproxy_command: nc %h %p", UnreadableWay::Proxy),
];

struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
}

impl Lab {
    /// A workspace of `files` (path, text) and the profile `lab`.
    fn new(files: &[(&str, &str)]) -> Self {
        let temp = TempDir::new().unwrap();
        for (path, text) in files {
            write(&temp, path, text);
        }
        let mut workspace = Workspace::open(temp.path().join("ws")).unwrap();
        workspace.ensure_id().unwrap();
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
        Self {
            temp,
            workspace,
            store,
        }
    }

    /// The hosts of `Site`, whose `_folder.yaml` is `folder_file`, with a
    /// host for each protocol.
    fn site(folder_file: &str) -> Self {
        Self::new(&[
            ("gw.yaml", "address: 10.0.0.1\ncredential_profile: lab\n"),
            ("Site/_folder.yaml", &format!("{folder_file}\n")),
            (
                "Site/ssh.yaml",
                "address: 10.0.0.2\nplatform: frr\ncredential_profile: lab\n",
            ),
            ("Site/telnet.yaml", "address: 10.0.0.3\nprotocol: telnet\n"),
            (
                "Site/raw.yaml",
                "address: 10.0.0.4\nprotocol: raw\nport: 7001\n",
            ),
            (
                "Site/serial.yaml",
                "address: x\nprotocol: serial\nserial:\n  port: COM9\n",
            ),
        ])
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace)
    }

    fn rewrite(&mut self, path: &str, text: &str) {
        write(&self.temp, path, text);
        assert!(self.workspace.refresh().unwrap());
    }

    /// What refuses the way to the host `id`.
    fn refused(&self, id: &str) -> Option<JumpChainError> {
        let host = self.workspace.resolve_host(&HostId::new(id)).unwrap();
        self.workspace.unreadable_way(&host)
    }

    /// The problems of the file `path`.
    fn problems(&self, path: &str) -> Vec<&str> {
        let problems = self.workspace.problems().iter();
        problems
            .filter(|problem| problem.file == path)
            .map(|problem| problem.message.as_str())
            .collect()
    }
}

fn write(temp: &TempDir, path: &str, text: &str) {
    let file = temp.path().join("ws").join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn typed() -> HostWay {
    HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    }
}

/// Whether `result` is refused for a way in `Site/_folder.yaml`.
fn is_refused<T>(result: Result<T, ProfileError>, what: UnreadableWay) -> bool {
    matches!(
        result,
        Err(ProfileError::JumpChain(JumpChainError::Unreadable { what: found, file, .. }))
            if found == what && file == "Site/_folder.yaml"
    )
}

#[test]
fn every_way_in_over_the_network_is_refused() {
    for (bad, what) in UNREADABLE {
        let lab = Lab::site(bad);
        let profiles = lab.profiles();
        for id in ["Site/ssh.yaml", "Site/telnet.yaml", "Site/raw.yaml"] {
            let id = HostId::new(id);
            for way in [
                HostWay::Ssh { typed: None },
                typed(),
                HostWay::Telnet,
                HostWay::Raw,
            ] {
                let session = profiles.host_session(&id, way);
                // Raw TCP is refused for its missing port first.
                let no_port = matches!(&session, Err(ProfileError::Invalid(reason)) if reason.contains("no port"));
                assert!(no_port || is_refused(session, what), "{bad}: {id}");
            }
            assert!(is_refused(profiles.system_ssh_host(&id), what), "{bad}");
            assert!(is_refused(profiles.jump_hosts(&id), what), "{bad}");
            assert!(is_refused(profiles.proxy(&id), what), "{bad}");
            // Nor is a login asked for, or handed to a script.
            assert!(is_refused(profiles.login(&id), what), "{bad}");
            assert!(is_refused(profiles.host_profile(&id), what), "{bad}");
        }
        // As the jump host of a quick connection.
        let quick = QuickSsh {
            host: "10.0.0.9".into(),
            port: 22,
            username: USERNAME.into(),
            login: QuickLogin::Password(PASSWORD.into()),
            jump_host: Some(HostId::new("Site/ssh.yaml")),
            legacy_crypto: false,
            terminal_type: TerminalType::default(),
        };
        assert!(is_refused(quick_ssh_target(Some(&profiles), quick), what));
        // The serial console goes no way at all.
        let serial = HostId::new("Site/serial.yaml");
        assert!(profiles.host_session(&serial, HostWay::Serial).is_ok());
        assert_eq!(profiles.login(&serial), Ok(HostLogin::Serial));
        // Hosts outside the folder are reached as ever.
        assert!(profiles.profile_target(&HostId::new("gw.yaml")).is_ok());
    }
}

#[test]
fn the_reason_names_the_host_and_the_file() {
    let lab = Lab::site("jump_host: [gw.yaml]");
    assert_eq!(
        lab.refused("Site/ssh.yaml").unwrap().to_string(),
        "the jump host of Site/ssh.yaml cannot be read from Site/_folder.yaml, and connecting \
         could go around it: put that file right first, as the workspace's problems say"
    );
    assert_eq!(
        lab.problems("Site/_folder.yaml"),
        [
            "`jump_host` must be text; until it is put right, the hosts below are not connected \
             to over the network, unless something nearer sets its own: they could be reached \
             around it"
        ]
    );
    let settings = lab
        .workspace
        .resolve_host(&HostId::new("Site/ssh.yaml"))
        .unwrap()
        .settings;
    assert_eq!(settings.jump_host, None);
    let site = Origin::Folder {
        path: "Site".into(),
    };
    assert_eq!(settings.unusable_jump_host, Some(site));
}

#[test]
fn the_nearest_way_counts_whether_it_can_be_read_or_not() {
    let lab = Lab::new(&[
        ("gw.yaml", "address: 10.0.0.1\n"),
        // Not what the hosts of `Bad` fall back to.
        ("Site/_folder.yaml", "jump_host: gw.yaml\nproxy: off\n"),
        (
            "Site/Bad/_folder.yaml",
            "jump_host: {id: gw.yaml}\nproxy: 7\n",
        ),
        ("Site/Bad/r1.yaml", "address: 10.0.0.2\n"),
        (
            "Site/Bad/own.yaml",
            "address: 10.0.0.3\njump_host: gw.yaml\n",
        ),
        ("Site/Bad/Good/_folder.yaml", "jump_host: gw.yaml\n"),
        ("Site/Bad/Good/r2.yaml", "address: 10.0.0.4\n"),
        ("Alone/_folder.yaml", "proxy: 7\n"),
        ("Alone/r3.yaml", "address: 10.0.0.5\n"),
        ("Alone/direct.yaml", "address: 10.0.0.6\nproxy: off\n"),
        (
            "Alone/command.yaml",
            "address: 10.0.0.7\nproxy_command: nc %h %p\n",
        ),
        // Reached through its jump host, whose own proxy is the one used.
        (
            "Alone/behind.yaml",
            "address: 10.0.0.8\njump_host: gw.yaml\n",
        ),
        // Named by its own folder: reached directly, by its own proxy.
        ("Hub/_folder.yaml", "jump_host: Hub/hub.yaml\nproxy: 7\n"),
        ("Hub/hub.yaml", "address: 10.0.0.9\n"),
    ]);
    let refused = |id: &str| match lab.refused(id) {
        Some(JumpChainError::Unreadable { what, .. }) => Some(what),
        other => {
            assert_eq!(other, None);
            None
        }
    };
    assert_eq!(refused("Site/Bad/r1.yaml"), Some(UnreadableWay::JumpHost));
    assert_eq!(refused("Site/Bad/own.yaml"), None);
    assert_eq!(refused("Site/Bad/Good/r2.yaml"), None);
    assert_eq!(refused("Alone/r3.yaml"), Some(UnreadableWay::Proxy));
    assert_eq!(refused("Alone/direct.yaml"), None);
    assert_eq!(refused("Alone/command.yaml"), None);
    assert_eq!(refused("Alone/behind.yaml"), None);
    assert_eq!(refused("Hub/hub.yaml"), Some(UnreadableWay::Proxy));
    let command = lab
        .workspace
        .resolve_host(&HostId::new("Alone/command.yaml"));
    assert!(command.unwrap().proxy_command().is_some());
}

#[test]
fn a_host_behind_a_jump_host_whose_way_cannot_be_read_is_refused_too() {
    for (bad, what) in UNREADABLE {
        let lab = Lab::new(&[
            ("Gateways/_folder.yaml", &format!("{bad}\n")),
            ("Gateways/bastion.yaml", "address: 10.0.0.1\n"),
            (
                "Site/r1.yaml",
                "address: 10.0.0.2\njump_host: Gateways/bastion.yaml\n",
            ),
        ]);
        assert_eq!(
            lab.refused("Site/r1.yaml"),
            Some(JumpChainError::Unreadable {
                host: HostId::new("Gateways/bastion.yaml"),
                what,
                file: "Gateways/_folder.yaml".into(),
            }),
            "{bad}"
        );
    }
}

#[test]
fn a_file_that_is_not_yaml_refuses_only_what_it_may_have_set() {
    // The marks a merge leaves behind.
    let merged = |setting: &str| {
        format!("<<<<<<< HEAD\n{setting}\n=======\n{setting}2\n>>>>>>> origin/main\n")
    };
    let nothing = Lab::site(&merged("credential_profile: lab"));
    assert_eq!(nothing.refused("Site/ssh.yaml"), None);
    let problems = nothing.problems("Site/_folder.yaml");
    assert!(!problems[0].contains("not connected to"), "{problems:?}");

    for (setting, expected) in [
        ("jump_host: gw.yaml", UnreadableWay::JumpHost),
        ("proxy: off", UnreadableWay::Proxy),
        ("proxy_command: nc %h %p", UnreadableWay::Proxy),
    ] {
        let lab = Lab::site(&merged(setting));
        assert!(
            is_refused(
                lab.profiles().profile_target(&HostId::new("Site/ssh.yaml")),
                expected
            ),
            "{setting}"
        );
        let problems = lab.problems("Site/_folder.yaml");
        assert!(problems[0].contains("not connected to"), "{problems:?}");
    }

    // Nothing is known of what is not text: it may have set either.
    let lab = Lab::site("");
    let file = lab.temp.path().join("ws/Site/_folder.yaml");
    fs::write(file, [0xff, 0xfe, b'j', 0, b'u', 0]).unwrap();
    let lab = Lab {
        workspace: Workspace::open(lab.temp.path().join("ws")).unwrap(),
        ..lab
    };
    assert!(lab.refused("Site/ssh.yaml").is_some());
}

/// The device answers directly, so a connection around the jump host would
/// succeed: none is made, not even to reconnect.
#[tokio::test]
async fn a_session_does_not_reconnect_around_a_jump_host_that_broke_meanwhile() {
    let device = TestSshServer::start().await;
    let mut lab = Lab::new(&[
        ("gw.yaml", "address: 127.0.0.1\nport: 1\n"),
        (
            "Site/r1.yaml",
            &format!(
                "address: 127.0.0.1\nport: {}\ncredential_profile: lab\n",
                device.port()
            ),
        ),
    ]);
    let id = HostId::new("Site/r1.yaml");
    let manager = support::manager();
    let mut open = Vec::new();
    for way in [HostWay::Ssh { typed: None }, typed()] {
        let session = lab.profiles().host_session(&id, way).unwrap();
        let (session, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, PROMPT).await;
        open.push((session, events));
    }
    assert_eq!(device.connections(), 2);

    lab.rewrite("Site/_folder.yaml", "jump_host: [gw.yaml]\n");
    for (session, mut events) in open {
        manager.write(session, b"exit\r".to_vec()).unwrap();
        assert!(matches!(
            next_state(&mut events).await,
            SessionState::Closed(CloseReason::RemoteExited { .. })
        ));
        let origin = manager.origin(session).unwrap().unwrap();
        let refused = Reconnection::work_out(&origin, Some(&lab.profiles())).unwrap_err();
        assert!(
            matches!(&refused, ReconnectRefused::Unusable { reason, .. }
                if matches!(reason, ProfileError::JumpChain(error) if error.is_unreadable())),
            "{refused:?}"
        );
    }
    assert_eq!(device.connections(), 2);

    // Put right, it is reached again.
    lab.rewrite("Site/_folder.yaml", "tags: [lab]\n");
    assert!(lab.profiles().profile_target(&id).is_ok());
}

#[test]
fn a_job_leaves_the_hosts_out_with_the_reason() {
    for (bad, what) in UNREADABLE {
        let mut lab = Lab::site(bad);
        lab.rewrite("_snippets.yaml", "Show: show version\n");
        lab.rewrite("_scripts/show.py", "print('hi')\n");
        let folder = JobTarget::Folder {
            path: "Site".into(),
        };
        for step in [
            JobStep::Snippet {
                name: "Show".into(),
                answers: Default::default(),
                carry_on: false,
            },
            JobStep::Script {
                path: "_scripts/show.py".into(),
            },
        ] {
            let plan = job::plan(&lab.workspace, &lab.profiles(), &folder, &step).unwrap();
            let runs: Vec<&str> = plan.hosts.iter().map(|host| host.id.as_str()).collect();
            assert!(
                runs.is_empty() || runs == ["Site/serial.yaml"],
                "{bad}: {runs:?}"
            );
            for host in &plan.skipped {
                if host.id.as_str() == "Site/serial.yaml" || host.id.as_str() == "Site/raw.yaml" {
                    continue;
                }
                let expected = lab.refused(host.id.as_str()).unwrap();
                assert!(
                    matches!(expected, JumpChainError::Unreadable { what: found, .. } if found == what)
                );
                // A telnet host is refused earlier for having no login answers.
                let earlier = matches!(host.reason, SkipReason::NoLoginAnswers { .. });
                assert!(
                    earlier
                        || host.reason
                            == SkipReason::JumpChain {
                                error: expected.to_string()
                            },
                    "{bad}: {:?}",
                    host.reason
                );
            }
        }
    }
}

#[tokio::test]
async fn a_tunnel_and_the_export_say_why_whatever_the_protocol() {
    for (bad, _) in UNREADABLE {
        let lab = Lab::site(bad);
        let ids: Vec<HostId> = ["ssh", "telnet", "raw", "serial"]
            .iter()
            .map(|name| HostId::new(format!("Site/{name}.yaml")))
            .collect();
        let network = &ids[..3];
        assert_eq!(tunnel::behind_jump_hosts(&lab.workspace, &ids), network);
        let known_hosts = KnownHosts::in_memory();
        let plan = tunnel::plan(&lab.workspace, &lab.profiles(), &known_hosts, &ids, &[443]);
        let tunnels = Tunnels::open(plan, known_hosts, TunnelOptions::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(tunnels.status().len(), 3, "{bad}");
        for status in tunnels.status() {
            let expected = lab.refused(status.host.as_str()).unwrap().to_string();
            assert!(
                matches!(&status.state, TunnelState::Refused { reason } if *reason == expected),
                "{bad}: {status:?}"
            );
        }

        let export = inventory::export(&lab.workspace, &Limit::Folder("Site".into())).unwrap();
        for host in &export.hosts {
            let expected = (host.settings.protocol != Protocol::Serial)
                .then(|| lab.refused(host.id.as_str()).unwrap().to_string());
            assert_eq!(host.way_error, expected, "{bad}: {}", host.id);
            assert_eq!(host.jump_chain_error, expected, "{bad}: {}", host.id);
        }
    }
    // A chain broken otherwise is not a way that cannot be read.
    let lab = Lab::site("jump_host: gone.yaml");
    let export = inventory::export(&lab.workspace, &Limit::All).unwrap();
    assert!(export.hosts.iter().all(|host| host.way_error.is_none()));
}

#[test]
fn no_address_waits_for_a_yes_while_the_way_there_is_not_known() {
    let mut lab = Lab::site("tags: [lab]");
    let data = lab.temp.path().join("data");
    let places = || LoginPlaces::in_data_folder(&data);
    let waiting = |lab: &Lab| {
        let profiles = lab.profiles().with_places(places());
        profiles.logins_waiting().unwrap()
    };
    // The workspace as first seen here is taken as it is.
    assert!(waiting(&lab).is_empty());
    let new_host = "address: 10.0.0.9\ncredential_profile: lab\n";
    lab.rewrite("Site/new.yaml", new_host);
    assert_eq!(waiting(&lab).len(), 1);

    lab.rewrite("Site/_folder.yaml", "proxy: 7\n");
    assert!(waiting(&lab).is_empty());
    let id = HostId::new("Site/new.yaml");
    let profiles = lab.profiles().with_places(places());
    assert!(is_refused(profiles.login(&id), UnreadableWay::Proxy));
    assert!(is_refused(profiles.host_profile(&id), UnreadableWay::Proxy));
    drop(profiles);

    // Not taken for seen meanwhile, either.
    lab.rewrite("Site/_folder.yaml", "tags: [lab]\n");
    assert_eq!(waiting(&lab).len(), 1);
}

/// Saves as the window does: what it was shown went through JSON.
fn save_shown(lab: &mut Lab, settings: &Settings) {
    let shown = &lab.workspace.folder("Site").unwrap().settings;
    let shown: Settings = serde_json::from_value(serde_json::to_value(shown).unwrap()).unwrap();
    lab.workspace
        .save_folder_settings("Site", &shown, settings)
        .unwrap();
}

#[test]
fn setting_the_way_in_the_app_puts_the_file_right() {
    for (bad, what) in UNREADABLE {
        // Another edit leaves the values as written, and the hosts refused.
        let mut lab = Lab::site(bad);
        let mut settings = lab.workspace.folder("Site").unwrap().settings.clone();
        settings.port = Some(2222);
        save_shown(&mut lab, &settings);
        assert!(lab.refused("Site/ssh.yaml").is_some(), "{bad}");
        let file = lab.temp.path().join("ws/Site/_folder.yaml");
        let read = |text: &str| -> serde_json::Value { serde_norway::from_str(text).unwrap() };
        let mut expected = read(bad);
        expected["port"] = 2222.into();
        assert_eq!(read(&fs::read_to_string(file).unwrap()), expected, "{bad}");

        let mut settings = lab.workspace.folder("Site").unwrap().settings.clone();
        match what {
            UnreadableWay::JumpHost => settings.jump_host = Some("gw.yaml".into()),
            UnreadableWay::Proxy => {
                settings.proxy = Some("off".into());
                settings.proxy_command = None;
            }
        }
        save_shown(&mut lab, &settings);
        assert_eq!(lab.refused("Site/ssh.yaml"), None, "{bad}");
        assert!(lab.problems("Site/_folder.yaml").is_empty(), "{bad}");
        if what == UnreadableWay::Proxy {
            let mut settings = lab.workspace.folder("Site").unwrap().settings.clone();
            assert_eq!(settings.proxy_command, None);
            settings.proxy = None;
            settings.proxy_command = Some("nc %h %p".into());
            save_shown(&mut lab, &settings);
            assert_eq!(lab.refused("Site/ssh.yaml"), None, "{bad}");
        }
    }
}
