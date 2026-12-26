//! Inherited settings: fixture workspaces whose folders set connection
//! settings, checking what each host and folder ends up with, where each
//! value came from, and what setting or clearing one writes to the files.

#[path = "support/as_listed.rs"]
mod as_listed;
mod support;

use as_listed::AsListed;
use std::fs;
use std::time::Duration;

use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::session::{
    SessionState, SessionTarget, TerminalSize, X11Kind, DEFAULT_CONNECT_TIMEOUT,
};
use enodix_core::workspace::{
    EditError, Effective, EffectiveSettings, Environment, FlowControl, HostId, Origin, Parity,
    Protocol, ResolvedHost, Settings, WebLink, Workspace, X11Forwarding,
};
use support::workspaces::{fixture, fixture_copy, read};
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME};
use tempfile::TempDir;

fn inherit() -> Workspace {
    let workspace = Workspace::open(fixture("inherit")).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

fn resolved(workspace: &Workspace, id: &str) -> ResolvedHost {
    workspace
        .resolve_host(&HostId::new(id))
        .unwrap_or_else(|| panic!("no host {id}"))
}

fn folder(path: &str) -> Origin {
    Origin::Folder { path: path.into() }
}

fn from<T>(value: T, origin: Origin) -> Effective<T> {
    Effective { value, origin }
}

#[test]
fn single_value_settings_resolve_to_the_nearest_definition() {
    let workspace = inherit();

    let core = resolved(&workspace, "Europe/Madrid/core-r1.yaml").settings;
    // Set on the host itself.
    assert_eq!(core.port, Some(from(22, Origin::Host)));
    assert_eq!(
        core.credential_profile,
        Some(from("madrid-ops".to_string(), Origin::Host))
    );
    // Set on its folder.
    assert_eq!(
        core.jump_host,
        Some(from(
            "Europe/Madrid/bastion.yaml".to_string(),
            folder("Europe/Madrid")
        ))
    );
    assert_eq!(core.legacy_crypto, from(true, folder("Europe/Madrid")));
    // Set further up.
    assert_eq!(
        core.environment,
        Some(from(Environment::Production, folder("Europe")))
    );
    assert_eq!(core.logging, from(false, folder("")));
    // Set nowhere.
    assert_eq!(core.protocol, from(Protocol::Ssh, Origin::Default));

    // A sibling overrides other settings and inherits the rest.
    let old = resolved(&workspace, "Europe/Madrid/old-sw1.yaml").settings;
    assert_eq!(old.protocol, from(Protocol::Telnet, Origin::Host));
    assert_eq!(old.environment, Some(from(Environment::Lab, Origin::Host)));
    assert_eq!(old.port, Some(from(2222, folder("Europe"))));
    assert_eq!(
        old.credential_profile,
        Some(from("corp-admin".to_string(), folder("")))
    );
}

#[test]
fn a_host_with_nothing_set_above_it_gets_the_defaults() {
    let workspace = inherit();

    let lab = resolved(&workspace, "lab-r1.yaml");
    assert_eq!(lab.host.address, "192.0.2.1");
    let settings = lab.settings;
    assert_eq!(settings.protocol, from(Protocol::Ssh, Origin::Default));
    // No port anywhere: the protocol's own default applies when connecting.
    assert_eq!(settings.port, None);
    assert_eq!(settings.jump_host, None);
    assert_eq!(settings.environment, None);
    assert_eq!(settings.legacy_crypto, from(false, Origin::Default));
    // Only what the workspace root sets is inherited.
    assert_eq!(settings.logging, from(false, folder("")));
    assert_eq!(
        settings.credential_profile,
        Some(from("corp-admin".to_string(), folder("")))
    );

    // Logging is on unless something turns it off.
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("r1.yaml"), "address: 10.0.0.1\n").unwrap();
    let bare = Workspace::open(temp.path()).unwrap();
    assert_eq!(
        resolved(&bare, "r1.yaml").settings.logging,
        from(true, Origin::Default)
    );
}

#[test]
fn web_links_merge_by_name_and_a_nearer_link_replaces_one_of_the_same_name() {
    let workspace = inherit();

    let links = |id| resolved(&workspace, id).settings.web_links;
    let link = |name: &str, url: &str, origin| from(WebLink::new(name, url), origin);
    assert_eq!(
        links("Europe/Madrid/core-r1.yaml"),
        [
            link("Wiki", "https://wiki.example.net/{name}", folder("")),
            link("NMS", "https://nms-eu.example.net/", folder("Europe")),
            link("GUI", "https://10.1.0.1/", Origin::Host),
        ]
    );
    assert_eq!(
        links("lab-r1.yaml"),
        [
            link("Wiki", "https://wiki.example.net/{name}", folder("")),
            link("NMS", "https://nms.example.net/", folder("")),
        ]
    );
}

#[test]
fn tags_add_up_down_the_tree() {
    let workspace = inherit();

    let core = resolved(&workspace, "Europe/Madrid/core-r1.yaml");
    // The host's own tags are only its own...
    assert_eq!(core.host.tags, ["core"]);
    // ...and it also carries every tag of the folders above it, once each,
    // from the nearest folder that sets it.
    assert_eq!(
        core.settings.tags,
        [
            from("acme".to_string(), folder("")),
            from("europe".to_string(), folder("Europe/Madrid")),
            from("madrid".to_string(), folder("Europe/Madrid")),
            from("core".to_string(), Origin::Host),
        ]
    );
    assert_eq!(
        resolved(&workspace, "lab-r1.yaml").settings.tags,
        [from("acme".to_string(), folder(""))]
    );
}

#[test]
fn serial_parameters_resolve_one_by_one_from_9600_8n1() {
    let workspace = inherit();

    let old = resolved(&workspace, "Europe/Madrid/old-sw1.yaml")
        .settings
        .serial;
    assert_eq!(old.baud_rate, from(115_200, folder("Europe")));
    assert_eq!(old.parity, from(Parity::Even, folder("Europe/Madrid")));
    assert_eq!(old.data_bits, from(8, Origin::Default));
    assert_eq!(old.stop_bits, from(1, Origin::Default));
    assert_eq!(old.flow_control, from(FlowControl::None, Origin::Default));

    let core = resolved(&workspace, "Europe/Madrid/core-r1.yaml")
        .settings
        .serial;
    assert_eq!(core.baud_rate, from(9600, Origin::Host));

    let lab = resolved(&workspace, "lab-r1.yaml").settings.serial;
    assert_eq!(lab.baud_rate, from(9600, Origin::Default));
    assert_eq!(lab.parity, from(Parity::None, Origin::Default));
}

#[test]
fn a_folder_has_effective_settings_too() {
    let workspace = inherit();

    let madrid: EffectiveSettings = workspace.resolve_folder("Europe/Madrid").unwrap();
    assert_eq!(madrid.port, Some(from(2222, folder("Europe"))));
    assert_eq!(madrid.legacy_crypto, from(true, folder("Europe/Madrid")));
    assert_eq!(
        madrid
            .tags
            .iter()
            .map(|t| t.value.as_str())
            .collect::<Vec<_>>(),
        ["acme", "europe", "madrid"]
    );

    let root = workspace.resolve_folder("").unwrap();
    assert_eq!(root.port, None);
    assert_eq!(root.logging, from(false, folder("")));

    assert!(workspace.resolve_folder("Nope").is_none());
    assert!(workspace.resolve_host(&HostId::new("nope.yaml")).is_none());
}

#[test]
fn a_folder_and_a_host_read_their_own_settings() {
    let workspace = inherit();

    let europe = workspace.folder("Europe").unwrap();
    assert_eq!(europe.settings.port, Some(2222));
    assert_eq!(europe.settings.environment, Some(Environment::Production));
    assert_eq!(europe.tags, ["europe"]);
    let core = workspace
        .host(&HostId::new("Europe/Madrid/core-r1.yaml"))
        .unwrap();
    assert_eq!(core.settings.port, Some(22));
    assert_eq!(
        core.settings.web_links,
        [WebLink::new("GUI", "https://10.1.0.1/")]
    );
    assert_eq!(core.settings.serial.baud_rate, Some(9600));
    assert_eq!(core.settings.serial.parity, None);
}

#[test]
fn the_ssh_target_uses_the_resolved_port() {
    let workspace = inherit();

    let target = |id| resolved(&workspace, id).ssh_target("admin".into(), "secret".into());
    let old = target("Europe/Madrid/old-sw1.yaml");
    assert_eq!((old.host.as_str(), old.port), ("10.1.0.9", 2222));
    assert_eq!(old.username, "admin");
    assert_eq!(target("Europe/Madrid/core-r1.yaml").port, 22);
    // No port anywhere: SSH's default.
    assert_eq!(target("lab-r1.yaml").port, 22);
}

#[tokio::test]
async fn connecting_uses_a_port_set_on_the_folder() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    fs::create_dir(temp.path().join("Lab")).unwrap();
    fs::write(
        temp.path().join("Lab/_folder.yaml"),
        format!("port: {}\n", server.port()),
    )
    .unwrap();
    fs::write(temp.path().join("Lab/test-r1.yaml"), "address: 127.0.0.1\n").unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let host = resolved(&workspace, "Lab/test-r1.yaml");

    let manager = support::manager();
    let target = SessionTarget::Ssh(host.ssh_target(USERNAME.into(), PASSWORD.into()));
    let (_id, mut events) = manager.open(target, TerminalSize { cols: 80, rows: 24 });

    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

#[test]
fn the_connect_timeout_inherits_and_reaches_the_target_and_each_jump_host() {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("Far/_folder.yaml", "connect_timeout: 40\n");
    write(
        "Far/slow-r1.yaml",
        "address: 10.9.0.1\njump_host: bastion.yaml\n",
    );
    write(
        "Far/slower-r2.yaml",
        "address: 10.9.0.2\nconnect_timeout: 90\n",
    );
    write("bastion.yaml", "address: 10.0.0.1\nconnect_timeout: 5\n");
    write("near-r3.yaml", "address: 10.0.0.3\n");
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let timeout = |id: &str| resolved(&workspace, id).settings.connect_timeout;
    assert_eq!(timeout("Far/slow-r1.yaml"), from(40, folder("Far")));
    assert_eq!(timeout("Far/slower-r2.yaml"), from(90, Origin::Host));
    assert_eq!(timeout("near-r3.yaml"), from(15, Origin::Default));

    let store = MemoryStore::new();
    let target = Profiles::new(&store, &workspace)
        .prompted_target(
            &HostId::new("Far/slow-r1.yaml"),
            USERNAME.into(),
            PASSWORD.into(),
        )
        .unwrap();
    assert_eq!(target.connect_timeout, Duration::from_secs(40));
    assert_eq!(target.jump_hosts[0].connect_timeout, Duration::from_secs(5));
    assert_eq!(
        resolved(&workspace, "near-r3.yaml")
            .ssh_target(USERNAME.into(), PASSWORD.into())
            .connect_timeout,
        DEFAULT_CONNECT_TIMEOUT
    );
}

#[test]
fn settings_set_on_a_folder_are_written_to_its_settings_file() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();

    let mut settings = workspace.folder("").unwrap().settings.clone();
    settings.protocol = Some(Protocol::Ssh);
    settings.port = Some(2222);
    settings.credential_profile = Some("  noc-ro ".into());
    settings.jump_host = Some("Core/core-r1.yaml".into());
    settings.legacy_crypto = Some(true);
    settings.connect_timeout = Some(30);
    settings.logging = Some(false);
    settings.environment = Some(Environment::Staging);
    settings.web_links = vec![WebLink::new("NMS", "https://nms.example.net/{name}")];
    settings.serial.baud_rate = Some(115_200);
    settings.serial.flow_control = Some(FlowControl::Hardware);
    workspace.write_folder_settings("", &settings).unwrap();

    // The unknown `owner` key is kept where it was.
    assert_eq!(
        read(&root, "_folder.yaml"),
        "\
description: Customer network
protocol: ssh
port: 2222
credential_profile: noc-ro
jump_host: Core/core-r1.yaml
legacy_crypto: true
connect_timeout: 30
logging: false
environment: staging
serial:
  baud_rate: 115200
  flow_control: hardware
web_links:
  NMS: https://nms.example.net/{name}
owner: noc
"
    );
    // Every host below sees them at once.
    let sw1 = resolved(&workspace, "Access/sw1.yaml").settings;
    assert_eq!(sw1.port, Some(from(2222, folder(""))));
    assert_eq!(
        sw1.credential_profile,
        Some(from("noc-ro".to_string(), folder("")))
    );

    // Clearing them removes their keys again.
    workspace
        .write_folder_settings("", &Settings::default())
        .unwrap();
    assert_eq!(
        read(&root, "_folder.yaml"),
        "description: Customer network\nowner: noc\n"
    );
}

#[test]
fn settings_on_a_folder_without_a_settings_file_create_it_and_clearing_removes_it() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();

    let settings = Settings {
        port: Some(830),
        ..Settings::default()
    };
    workspace
        .write_folder_settings("Access", &settings)
        .unwrap();
    assert_eq!(read(&root, "Access/_folder.yaml"), "port: 830\n");

    workspace
        .write_folder_settings("Access", &Settings::default())
        .unwrap();
    assert!(!root.join("Access/_folder.yaml").exists());
}

#[test]
fn folder_tags_are_written_to_its_settings_file() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();

    workspace
        .tag_folder(
            "Core",
            &["dc1".into(), " ".into(), "dc1".into(), "spine".into()],
        )
        .unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\ntags:\n- dc1\n- spine\n"
    );
    assert_eq!(workspace.folder("Core").unwrap().tags, ["dc1", "spine"]);
    let tags: Vec<_> = resolved(&workspace, "Core/core-r1.yaml")
        .settings
        .tags
        .into_iter()
        .map(|tag| (tag.value, tag.origin))
        .collect();
    assert_eq!(
        tags,
        [
            ("dc1".to_string(), Origin::Host),
            ("spine".to_string(), folder("Core")),
            ("core".to_string(), Origin::Host),
        ]
    );

    workspace.tag_folder("Core", &[]).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\n"
    );
}

#[test]
fn settings_set_on_a_host_are_written_to_its_file() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let mut sw = workspace
        .host(&HostId::new("Access/sw1.yaml"))
        .unwrap()
        .clone();

    sw.settings.protocol = Some(Protocol::Telnet);
    sw.settings.port = Some(23);
    sw.settings.environment = Some(Environment::Lab);
    sw.settings.web_links = vec![
        WebLink::new("GUI", "https://{address}/"),
        WebLink::new("Grafana", "https://grafana/d/{name}"),
    ];
    sw.settings.serial.data_bits = Some(7);
    sw.settings.serial.parity = Some(Parity::Odd);
    sw.settings.serial.stop_bits = Some(2);
    workspace.write_host(&sw).unwrap();

    // Settings go after the address, links after the tags.
    assert_eq!(
        read(&root, "Access/sw1.yaml"),
        "\
address: 10.0.2.1
protocol: telnet
port: 23
environment: lab
serial:
  data_bits: 7
  parity: odd
  stop_bits: 2
web_links:
  GUI: https://{address}/
  Grafana: https://grafana/d/{name}
"
    );
    let reopened = Workspace::open(&root).unwrap();
    assert_eq!(
        reopened.host(&sw.id).unwrap(),
        workspace.host(&sw.id).unwrap()
    );

    sw.settings = Settings::default();
    workspace.write_host(&sw).unwrap();
    assert_eq!(read(&root, "Access/sw1.yaml"), "address: 10.0.2.1\n");
}

#[test]
fn a_serial_parameter_set_alone_keeps_the_others_in_the_file() {
    let (_temp, root) = fixture_copy("edit");
    fs::write(
        root.join("Access/_folder.yaml"),
        "serial:\n  baud_rate: 19200\n  break_length: 250\n",
    )
    .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();

    let mut settings = workspace.folder("Access").unwrap().settings.clone();
    assert_eq!(settings.serial.baud_rate, Some(19200));
    settings.serial.stop_bits = Some(2);
    workspace
        .write_folder_settings("Access", &settings)
        .unwrap();

    assert_eq!(
        read(&root, "Access/_folder.yaml"),
        "serial:\n  baud_rate: 19200\n  break_length: 250\n  stop_bits: 2\n"
    );
}

#[test]
fn the_serial_port_is_saved_on_a_host_and_inherits_like_the_other_parameters() {
    let (_temp, root) = fixture_copy("edit");
    fs::write(root.join("Access/_folder.yaml"), "serial:\n  port: COM3\n").unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let id = HostId::new("Access/sw1.yaml");

    let inherited = workspace.resolve_host(&id).unwrap().settings.serial;
    assert_eq!(
        inherited.port,
        Some(from("COM3".to_string(), folder("Access")))
    );
    assert_eq!(
        workspace.resolve_folder("").unwrap().serial.port,
        None,
        "nothing sets a port at the root"
    );

    let mut sw = workspace.host(&id).unwrap().clone();
    sw.settings.serial.port = Some("  COM12 ".into());
    sw.settings.serial.baud_rate = Some(115_200);
    workspace.write_host(&sw).unwrap();
    assert_eq!(
        read(&root, "Access/sw1.yaml"),
        "address: 10.0.2.1\nserial:\n  port: COM12\n  baud_rate: 115200\n"
    );
    let own = workspace.resolve_host(&id).unwrap().settings.serial;
    assert_eq!(own.port, Some(from("COM12".to_string(), Origin::Host)));

    // A blank port is no port: the folder's applies again.
    let mut sw = workspace.host(&id).unwrap().clone();
    sw.settings.serial.port = Some(" ".into());
    workspace.write_host(&sw).unwrap();
    assert_eq!(
        read(&root, "Access/sw1.yaml"),
        "address: 10.0.2.1\nserial:\n  baud_rate: 115200\n"
    );
    assert_eq!(
        workspace.resolve_host(&id).unwrap().settings.serial.port,
        Some(from("COM3".to_string(), folder("Access")))
    );
}

#[test]
fn invalid_settings_are_refused_and_the_file_is_untouched() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let before = read(&root, "_folder.yaml");

    type Change = fn(&mut Settings);
    let refused = |change: Change| {
        let mut settings = Settings::default();
        change(&mut settings);
        settings
    };
    let cases: [(Change, &str); 9] = [
        (|s| s.port = Some(0), "port"),
        (|s| s.connect_timeout = Some(0), "connect timeout"),
        (|s| s.connect_timeout = Some(3601), "connect timeout"),
        (|s| s.serial.baud_rate = Some(0), "baud"),
        (|s| s.serial.data_bits = Some(9), "data bits"),
        (|s| s.serial.stop_bits = Some(3), "stop bits"),
        (
            |s| s.web_links = vec![WebLink::new(" ", "https://x/")],
            "name",
        ),
        (|s| s.web_links = vec![WebLink::new("GUI", " ")], "GUI"),
        (
            |s| {
                s.web_links = vec![
                    WebLink::new("GUI", "https://a/"),
                    WebLink::new("GUI", "https://b/"),
                ]
            },
            "twice",
        ),
    ];
    for (change, words) in cases {
        let error = workspace
            .write_folder_settings("", &refused(change))
            .unwrap_err();
        assert!(matches!(error, EditError::Invalid(_)), "{error}");
        assert!(error.to_string().contains(words), "{error}");
        assert_eq!(read(&root, "_folder.yaml"), before);
    }

    let error = workspace
        .write_folder_settings("Nope", &Settings::default())
        .unwrap_err();
    assert!(matches!(error, EditError::NotFound(_)), "{error}");
}

#[test]
fn malformed_settings_are_reported_for_that_file() {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("a.yaml", "address: 1.1.1.1\nprotocol: ftp\n");
    write("b.yaml", "address: 1.1.1.2\nlegacy_crypto: maybe\n");
    write("c.yaml", "address: 1.1.1.3\nenvironment: prod\n");
    write("d.yaml", "address: 1.1.1.4\nweb_links: [https://x/]\n");
    write("e.yaml", "address: 1.1.1.5\nserial:\n  parity: sometimes\n");
    write("f.yaml", "address: 1.1.1.6\nserial:\n  data_bits: 4\n");
    write("g.yaml", "address: 1.1.1.8\nconnect_timeout: 0\n");
    write(
        "h.yaml",
        "address: 1.1.1.9\nserial:\n  port: [COM1, COM2]\n",
    );
    write("Site/_folder.yaml", "port: twenty-two\n");
    write("Site/r1.yaml", "address: 1.1.1.7\n");

    let workspace = Workspace::open(temp.path()).unwrap();

    let problems: Vec<String> = workspace.problems().iter().map(|p| p.to_string()).collect();
    assert_eq!(
        problems,
        [
            "Site/_folder.yaml: `port` must be a number from 1 to 65535; it is left out, the rest \
             of the file counts",
            "a.yaml: `protocol` must be one of ssh, telnet, raw, serial",
            "b.yaml: `legacy_crypto` must be true or false",
            "c.yaml: `environment` must be one of production, staging, lab",
            "d.yaml: `web_links` must map link names to URLs",
            "e.yaml: `serial.parity` must be one of none, odd, even, mark, space",
            "f.yaml: `serial.data_bits` must be a number from 5 to 8",
            "g.yaml: `connect_timeout` must be a number of seconds from 1 to 3600",
            "h.yaml: `serial.port` must be the name of a serial port, such as COM3 or /dev/ttyUSB0",
        ]
    );
    // The host under the bad folder file still loads, without that setting.
    assert_eq!(resolved(&workspace, "Site/r1.yaml").settings.port, None);
}

// --- Platform (#40) ---

#[test]
fn the_platform_resolves_to_the_nearest_definition_with_its_origin() {
    let workspace = inherit();

    // The host's own value wins over its folders'.
    let core = resolved(&workspace, "Europe/Madrid/core-r1.yaml");
    assert_eq!(
        core.settings.platform,
        Some(from("srlinux".to_string(), Origin::Host))
    );
    assert_eq!(core.host.settings.platform.as_deref(), Some("srlinux"));
    // A host without one gets the nearest folder's.
    let old = resolved(&workspace, "Europe/Madrid/old-sw1.yaml");
    assert_eq!(
        old.settings.platform,
        Some(from("eos".to_string(), folder("Europe")))
    );
    assert_eq!(old.host.settings.platform, None);
    // Nothing above sets one: none applies.
    assert_eq!(resolved(&workspace, "lab-r1.yaml").settings.platform, None);

    // Folders resolve it too, and read their own.
    assert_eq!(
        workspace.resolve_folder("Europe/Madrid").unwrap().platform,
        Some(from("eos".to_string(), folder("Europe")))
    );
    assert_eq!(
        workspace
            .folder("Europe")
            .unwrap()
            .settings
            .platform
            .as_deref(),
        Some("eos")
    );
}

#[test]
fn the_platform_is_set_and_cleared_on_a_folder_and_on_a_host() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();

    let mut settings = workspace.folder("Core").unwrap().settings.clone();
    settings.platform = Some(" eos ".into());
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\nplatform: eos\n"
    );
    let platform =
        |workspace: &Workspace| resolved(workspace, "Core/core-r1.yaml").settings.platform;
    assert_eq!(
        platform(&workspace),
        Some(from("eos".to_string(), folder("Core")))
    );

    // The host's own value goes in its file, after the vendor, and wins.
    let mut core = workspace
        .host(&HostId::new("Core/core-r1.yaml"))
        .unwrap()
        .clone();
    core.settings.platform = Some("srlinux".into());
    workspace.write_host(&core).unwrap();
    assert!(read(&root, "Core/core-r1.yaml")
        .contains("vendor: Arista\nplatform: srlinux\nrole: core\n"));
    assert_eq!(
        platform(&workspace),
        Some(from("srlinux".to_string(), Origin::Host))
    );

    // Clearing the host's own brings back the folder's; clearing that, none.
    core.settings.platform = Some("  ".into());
    workspace.write_host(&core).unwrap();
    assert!(!read(&root, "Core/core-r1.yaml").contains("platform"));
    assert_eq!(
        platform(&workspace),
        Some(from("eos".to_string(), folder("Core")))
    );
    settings.platform = None;
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\n"
    );
    assert_eq!(platform(&workspace), None);
}

#[test]
fn platforms_written_as_before_still_load_and_are_not_rewritten() {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    // A number, a blank value, and one with a comment.
    write("a.yaml", "address: 10.0.0.1\nplatform: 7\n");
    write("b.yaml", "address: 10.0.0.2\nplatform: ''\n");
    write(
        "c.yaml",
        "# lab box\naddress: 10.0.0.3\nplatform: ios   # old\n",
    );
    write("Site/_folder.yaml", "platform: ''\n");
    write("Site/r1.yaml", "address: 10.0.0.4\n");
    let mut workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let own = |workspace: &Workspace, id: &str| {
        workspace
            .host(&HostId::new(id))
            .unwrap()
            .settings
            .platform
            .clone()
    };
    assert_eq!(own(&workspace, "a.yaml").as_deref(), Some("7"));
    assert_eq!(own(&workspace, "b.yaml"), None);
    assert_eq!(own(&workspace, "c.yaml").as_deref(), Some("ios"));
    assert_eq!(resolved(&workspace, "Site/r1.yaml").settings.platform, None);

    // Saving them unchanged writes nothing.
    for id in ["a.yaml", "c.yaml"] {
        let host = workspace.host(&HostId::new(id)).unwrap().clone();
        let before = read(temp.path(), id);
        workspace.write_host(&host).unwrap();
        assert_eq!(read(temp.path(), id), before);
    }
}

#[test]
fn backup_on_login_is_off_by_default_and_inherits_with_its_origin() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let backup = |workspace: &Workspace| {
        resolved(workspace, "Core/core-r1.yaml")
            .settings
            .backup_on_login
    };
    assert_eq!(backup(&workspace), from(false, Origin::Default));

    let mut settings = workspace.folder("Core").unwrap().settings.clone();
    settings.backup_on_login = Some(true);
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\nbackup_on_login: true\n"
    );
    assert_eq!(backup(&workspace), from(true, folder("Core")));
    assert_eq!(
        workspace.resolve_folder("Core").unwrap().backup_on_login,
        from(true, folder("Core"))
    );

    // A host turns it off for itself (after `port`, its nearest predecessor).
    let mut core = workspace
        .host(&HostId::new("Core/core-r1.yaml"))
        .unwrap()
        .clone();
    core.settings.backup_on_login = Some(false);
    workspace.write_host(&core).unwrap();
    assert!(read(&root, "Core/core-r1.yaml").ends_with("port: 22\nbackup_on_login: false\n"));
    assert_eq!(backup(&workspace), from(false, Origin::Host));
}

#[test]
fn backup_retention_keeps_everything_by_default_inherits_and_is_checked() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let keep = |workspace: &Workspace| {
        let settings = resolved(workspace, "Core/core-r1.yaml").settings;
        (settings.backup_keep_versions, settings.backup_keep_days)
    };
    assert_eq!(
        keep(&workspace),
        (from(0, Origin::Default), from(0, Origin::Default))
    );

    let mut settings = workspace.folder("Core").unwrap().settings.clone();
    settings.backup_keep_versions = Some(10);
    settings.backup_keep_days = Some(90);
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer
backup_keep_versions: 10
backup_keep_days: 90
"
    );
    assert_eq!(
        keep(&workspace),
        (from(10, folder("Core")), from(90, folder("Core")))
    );

    // A host sets 0 for itself: keep all.
    let mut core = workspace
        .host(&HostId::new("Core/core-r1.yaml"))
        .unwrap()
        .clone();
    core.settings.backup_keep_versions = Some(0);
    workspace.write_host(&core).unwrap();
    assert_eq!(keep(&workspace).0, from(0, Origin::Host));

    // Beyond the limits is refused.
    let mut too_many = settings.clone();
    too_many.backup_keep_days = Some(36_501);
    assert!(matches!(
        workspace.write_folder_settings("Core", &too_many),
        Err(EditError::Invalid(_))
    ));
}

#[test]
fn agent_forwarding_is_off_by_default_inherits_and_reaches_the_target() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let forwarding = |workspace: &Workspace| {
        resolved(workspace, "Core/core-r1.yaml")
            .settings
            .agent_forwarding
    };
    assert_eq!(forwarding(&workspace), from(false, Origin::Default));

    let mut settings = workspace.folder("Core").unwrap().settings.clone();
    settings.agent_forwarding = Some(true);
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\nagent_forwarding: true\n"
    );
    assert_eq!(forwarding(&workspace), from(true, folder("Core")));

    let store = MemoryStore::new();
    let target = Profiles::new(&store, &workspace)
        .prompted_target(
            &HostId::new("Core/core-r1.yaml"),
            USERNAME.into(),
            PASSWORD.into(),
        )
        .unwrap();
    assert!(target.agent_forwarding);

    // A host turns it off for itself (after `port`, its nearest predecessor).
    let mut core = workspace
        .host(&HostId::new("Core/core-r1.yaml"))
        .unwrap()
        .clone();
    core.settings.agent_forwarding = Some(false);
    workspace.write_host(&core).unwrap();
    assert!(read(&root, "Core/core-r1.yaml").ends_with("port: 22\nagent_forwarding: false\n"));
    assert_eq!(forwarding(&workspace), from(false, Origin::Host));
}

#[test]
fn x11_forwarding_is_off_by_default_inherits_and_reaches_the_target() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let id = HostId::new("Core/core-r1.yaml");
    let forwarding = |workspace: &Workspace| {
        let target = Profiles::new(&MemoryStore::new(), workspace)
            .prompted_target(&id, USERNAME.into(), PASSWORD.into())
            .unwrap();
        let settings = resolved(workspace, "Core/core-r1.yaml").settings;
        (settings.x11_forwarding, target.x11_forwarding)
    };
    assert_eq!(
        forwarding(&workspace),
        (from(X11Forwarding::Off, Origin::Default), None)
    );

    let mut settings = workspace.folder("Core").unwrap().settings.clone();
    settings.x11_forwarding = Some(X11Forwarding::Limited);
    workspace.write_folder_settings("Core", &settings).unwrap();
    assert_eq!(
        read(&root, "Core/_folder.yaml"),
        "description: Core layer\nx11_forwarding: limited\n"
    );
    assert_eq!(
        forwarding(&workspace),
        (
            from(X11Forwarding::Limited, folder("Core")),
            Some(X11Kind::Limited)
        )
    );

    // A host turns it off for itself, in YAML's own word for it too.
    let file = root.join("Core/core-r1.yaml");
    let text = fs::read_to_string(&file).unwrap();
    for (line, expected) in [
        ("off", (X11Forwarding::Off, None)),
        ("false", (X11Forwarding::Off, None)),
        ("full", (X11Forwarding::Full, Some(X11Kind::Full))),
    ] {
        fs::write(&file, format!("{text}x11_forwarding: {line}\n")).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        assert_eq!(
            forwarding(&workspace),
            (from(expected.0, Origin::Host), expected.1),
            "{line}"
        );
    }
}

// --- One bad value in a folder's settings file (#514) ---

/// A workspace with `folder_file` as `Site/_folder.yaml`, the jump host
/// `gw.yaml` and, in `Site`, `r1` with no settings, `lab1` marked lab and
/// `Rack/sw1` a folder further down.
fn site(folder_file: &str) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("gw.yaml", "address: 10.0.0.1\n");
    write("Site/_folder.yaml", folder_file);
    write("Site/r1.yaml", "address: 10.0.0.2\n");
    write(
        "Site/lab1.yaml",
        "address: 10.0.0.3\nenvironment: lab\njump_host: gw.yaml\n",
    );
    write("Site/Rack/sw1.yaml", "address: 10.0.0.4\n");
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn said(workspace: &Workspace) -> Vec<String> {
    workspace.problems().iter().map(|p| p.to_string()).collect()
}

#[test]
fn a_bad_value_in_a_folder_file_is_left_out_alone() {
    for bad in [
        "keepalive: 30s",
        "port: ssh",
        "anti_idle: yes",
        "terminal_type: ghostty",
        "serial: COM3",
        "web_links: [https://x/]",
        "tags: spain",
        "description: [a]",
    ] {
        let (_temp, workspace) = site(&format!(
            "environment: production\njump_host: gw.yaml\ncredential_profile: ops\n{bad}\n"
        ));

        let key = bad.split(':').next().unwrap();
        let problems = said(&workspace);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].starts_with(&format!("Site/_folder.yaml: `{key}` must "))
                && problems[0].ends_with("; it is left out, the rest of the file counts"),
            "{problems:?}"
        );
        for id in ["Site/r1.yaml", "Site/Rack/sw1.yaml"] {
            let settings = resolved(&workspace, id).settings;
            assert_eq!(
                settings.environment,
                Some(from(Environment::Production, folder("Site"))),
                "{bad}"
            );
            assert_eq!(
                settings.jump_host,
                Some(from("gw.yaml".to_string(), folder("Site")))
            );
            assert_eq!(
                settings.credential_profile,
                Some(from("ops".to_string(), folder("Site")))
            );
        }
    }
}

#[test]
fn each_bad_value_of_a_folder_file_is_named() {
    let (_temp, workspace) = site(
        "port: ssh\nkeepalive: 30s\nserial:\n  baud_rate: 19200\n  parity: sometimes\n  \
         data_bits: 4\nforwards:\n  gui: L 8443:10.0.0.9:443\n  bad: L x\n  5: D 1080\n\
         proxy: socks5://p:1080\nproxy_command: nc %h %p\n",
    );
    let problems = said(&workspace);
    for key in [
        "`port`",
        "`keepalive`",
        "`serial.parity`",
        "`serial.data_bits`",
        "`forwards`",
        "forward `bad`",
        "`proxy` and `proxy_command`",
    ] {
        assert_eq!(
            problems
                .iter()
                .filter(|p| p.starts_with(&format!("Site/_folder.yaml: {key} ")))
                .count(),
            1,
            "{key} in {problems:?}"
        );
    }
    assert_eq!(problems.len(), 7, "{problems:?}");
    // What can be used of them is.
    let settings = resolved(&workspace, "Site/r1.yaml").settings;
    assert_eq!(settings.serial.baud_rate, from(19200, folder("Site")));
    let forwards: Vec<&str> = settings
        .forwards
        .iter()
        .map(|forward| forward.value.name.as_str())
        .collect();
    assert_eq!(forwards, ["gui"]);
    assert!(
        problems.iter().any(|p| p.contains("`forwards` must ")
            && p.ends_with("; what is not one is left out, the rest of the file counts")),
        "{problems:?}"
    );
    assert_eq!((settings.proxy, settings.proxy_command), (None, None));
    // Nothing is wrong with the environment, which it does not set.
    assert_eq!(settings.environment, None);
}

#[test]
fn an_environment_that_cannot_be_read_counts_as_production() {
    let merge = "<<<<<<< HEAD\nenvironment: lab\n=======\nenvironment: staging\n>>>>>>> theirs\n";
    for bad in [
        "environment: Production\njump_host: gw.yaml\n",
        "environment: [production]\n",
        "environment: ''\n",
        merge,
        "- a list\n",
        "environment: lab\nenvironment: lab\n",
    ] {
        let (_temp, workspace) = site(bad);
        let problems = said(&workspace);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].starts_with("Site/_folder.yaml: ")
                && problems[0]
                    .ends_with("until it is put right, the hosts below count as production"),
            "{problems:?}"
        );
        for id in ["Site/r1.yaml", "Site/Rack/sw1.yaml"] {
            let host = resolved(&workspace, id);
            assert_eq!(
                host.settings.environment,
                Some(from(Environment::Production, folder("Site"))),
                "{bad}"
            );
            assert_eq!(
                host.paste_safety().environment,
                Some(Environment::Production)
            );
        }
        // A host with an environment of its own keeps it, as it would if
        // the file could be read; hosts elsewhere have nothing to do with it.
        let lab = resolved(&workspace, "Site/lab1.yaml").settings;
        assert_eq!(lab.environment, Some(from(Environment::Lab, Origin::Host)));
        assert_eq!(resolved(&workspace, "gw.yaml").settings.environment, None);
    }
    // The rest of a file whose environment is wrong still counts.
    let (_temp, workspace) = site("environment: Production\njump_host: gw.yaml\n");
    assert_eq!(
        resolved(&workspace, "Site/r1.yaml").settings.jump_host,
        Some(from("gw.yaml".to_string(), folder("Site")))
    );
}

#[test]
fn putting_the_folder_file_right_ends_it() {
    let (temp, mut workspace) = site("environment: Lab\n");
    fs::write(temp.path().join("Site/_folder.yaml"), "environment: lab\n").unwrap();
    assert!(workspace.refresh().unwrap());
    assert!(workspace.problems().is_empty());
    assert_eq!(
        resolved(&workspace, "Site/r1.yaml").settings.environment,
        Some(from(Environment::Lab, folder("Site")))
    );
}

#[test]
fn a_folder_file_under_another_name_is_a_problem() {
    for name in ["_folder.yml", "_Folder.YAML"] {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("Site")).unwrap();
        fs::write(temp.path().join("Site/r1.yaml"), "address: 10.0.0.2\n").unwrap();
        fs::write(
            temp.path().join("Site").join(name),
            "environment: production\n",
        )
        .unwrap();
        let workspace = Workspace::open(temp.path()).unwrap();
        assert_eq!(
            said(&workspace),
            [format!(
                "Site/{name}: a folder's settings are only read from `_folder.yaml`: nothing in \
                 this file counts until it has that name"
            )]
        );
    }
}

#[test]
fn saving_a_folders_settings_keeps_what_could_not_be_used_as_written() {
    let text = "environment: Production\nkeepalive: 30s\nserial:\n  baud_rate: 9600\n  \
                parity: sometimes\nforwards:\n  gui: L 8443:10.0.0.9:443\n  odd: [1]\n";
    let (temp, mut workspace) = site(text);
    let file = || fs::read_to_string(temp.path().join("Site/_folder.yaml")).unwrap();

    let mut settings = workspace.folder("Site").unwrap().settings.clone();
    workspace.write_folder_settings("Site", &settings).unwrap();
    assert_eq!(file(), text);

    settings.serial.baud_rate = Some(19200);
    settings.jump_host = Some("gw.yaml".into());
    settings.forwards.clear();
    workspace.write_folder_settings("Site", &settings).unwrap();
    let saved = file();
    for kept in [
        "environment: Production\n",
        "keepalive: 30s\n",
        "  parity: sometimes\n",
        "  odd: [1]\n",
        "  baud_rate: 19200\n",
        "jump_host: gw.yaml\n",
    ] {
        assert!(saved.contains(kept), "{kept:?} in {saved}");
    }
    assert!(!saved.contains("gui"), "{saved}");
    // It still counts as production, until the environment is set.
    let environment =
        |workspace: &Workspace| resolved(workspace, "Site/r1.yaml").settings.environment;
    assert_eq!(
        environment(&workspace),
        Some(from(Environment::Production, folder("Site")))
    );
    let mut settings = workspace.folder("Site").unwrap().settings.clone();
    settings.environment = Some(Environment::Lab);
    workspace.write_folder_settings("Site", &settings).unwrap();
    assert_eq!(
        environment(&workspace),
        Some(from(Environment::Lab, folder("Site")))
    );
}

#[test]
fn a_telnet_tls_that_cannot_be_read_never_sends_the_login_in_clear() {
    let (_temp, workspace) =
        site("protocol: telnet\ntelnet_tls: yes\nanswer_login: true\ncredential_profile: ops\n");
    let host = resolved(&workspace, "Site/r1.yaml");
    assert_eq!(host.settings.telnet_tls, from(true, folder("Site")));
    let target = host.telnet_target();
    assert!(target.tls.is_some());
    assert_eq!(target.port, 992);
    assert_eq!(
        said(&workspace),
        [
            "Site/_folder.yaml: `telnet_tls` must be true or false; until it is put right, it \
          counts as true"
        ]
    );
}

#[test]
fn a_nearer_folder_file_that_breaks_overrides_the_environment_further_up() {
    let (temp, mut workspace) = site("environment: lab\n");
    let environment = |workspace: &Workspace| {
        resolved(workspace, "Site/Rack/sw1.yaml")
            .settings
            .environment
    };
    assert_eq!(
        environment(&workspace),
        Some(from(Environment::Lab, folder("Site")))
    );
    // It breaks while the workspace is open.
    fs::write(
        temp.path().join("Site/Rack/_folder.yaml"),
        "<<<<<<< HEAD\nport: 22\n",
    )
    .unwrap();
    assert!(workspace.refresh().unwrap());
    assert_eq!(
        environment(&workspace),
        Some(from(Environment::Production, folder("Site/Rack")))
    );
}

#[test]
fn renaming_the_jump_host_of_a_folder_file_with_a_bad_value_rewrites_it() {
    let (temp, mut workspace) = site("jump_host: gw.yaml\nkeepalive: 30s # slow line\n");
    let moved = workspace
        .rename_host(&HostId::new("gw.yaml"), "bastion")
        .unwrap();
    assert!(moved.rewritten.contains(&"Site/_folder.yaml".to_string()));
    assert_eq!(
        fs::read_to_string(temp.path().join("Site/_folder.yaml")).unwrap(),
        "jump_host: bastion.yaml\nkeepalive: 30s # slow line\n"
    );
}
