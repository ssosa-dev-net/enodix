//! Nornir import: reading a simple inventory (hosts, groups and defaults
//! files), group and defaults inheritance, data as custom fields, passwords
//! never written, the no-overwrite rule and the report. Each import is
//! checked by reading the workspace files on disk afterwards.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::import::nornir::{
    GroupFolder, NornirError, NornirFile, NornirImport, NornirImportError, NornirInventory,
};
use enodix_core::import::{ImportReport, PreviewOutcome, ReportEntry};
use enodix_core::workspace::{CustomField, HostId, Workspace};
use support::workspaces::{files, fixture_copy, read};
use tempfile::TempDir;

/// The `edit` fixture (Access/sw1, Core/core-r1, Core/core-r2.yml, Empty) as
/// a writable copy, opened.
fn workspace() -> (TempDir, std::path::PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn import(hosts: &str, groups: Option<&str>, defaults: Option<&str>, target: &str) -> NornirImport {
    NornirImport {
        inventory: NornirInventory::parse(hosts, groups, defaults).unwrap(),
        target: target.into(),
        group_folders: None,
    }
}

/// `(line, name, reason)` of each entry.
fn entries(entries: &[ReportEntry]) -> Vec<(Option<usize>, String, Option<String>)> {
    entries
        .iter()
        .map(|e| (e.line, e.name.clone(), e.reason.clone()))
        .collect()
}

fn names(entries: &[ReportEntry]) -> Vec<String> {
    entries.iter().map(|e| e.name.clone()).collect()
}

fn created(report: &ImportReport) -> Vec<String> {
    report
        .created
        .iter()
        .map(|e| e.host.as_ref().unwrap().to_string())
        .collect()
}

fn id(path: &str) -> HostId {
    HostId::new(path)
}

/// The host's own tags, in order.
fn tags(workspace: &Workspace, host: &str) -> Vec<String> {
    workspace.host(&id(host)).unwrap().tags.clone()
}

fn custom(workspace: &Workspace, host: &str) -> Vec<(String, String)> {
    workspace
        .host(&id(host))
        .unwrap()
        .custom
        .iter()
        .map(|f| (f.key.clone(), f.value.clone()))
        .collect()
}

/// Every file of the workspace, concatenated: for checking that a value
/// was written nowhere.
fn all_text(root: &std::path::Path) -> String {
    files(root)
        .iter()
        .filter(|path| !path.ends_with('/'))
        .map(|path| read(root, path))
        .collect::<Vec<_>>()
        .join("\n")
}

// --- Hosts files alone -----------------------------------------------------

#[test]
fn a_hosts_file_alone_imports_its_hosts_into_the_target_folder() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
---
edge-r1:
  hostname: 10.1.0.1
  port: 2222
  platform: ios
edge-r2:
  hostname: edge-r2.example.net
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();

    assert_eq!(
        created(&report),
        ["Empty/edge-r1.yaml", "Empty/edge-r2.yaml"]
    );
    assert_eq!(entries(&report.created)[0].0, Some(2));
    assert_eq!(entries(&report.created)[1].0, Some(6));
    assert!(report.skipped.is_empty() && report.failed.is_empty());

    let r1 = ws.resolve_host(&id("Empty/edge-r1.yaml")).unwrap();
    assert_eq!(r1.host.name, "edge-r1");
    assert_eq!(r1.host.address, "10.1.0.1");
    assert_eq!(r1.host.settings.platform.as_deref(), Some("ios"));
    assert_eq!(r1.settings.port.map(|port| port.value), Some(2222));
    let r2 = ws.host(&id("Empty/edge-r2.yaml")).unwrap();
    assert_eq!(r2.address, "edge-r2.example.net");
    assert_eq!(r2.settings.port, None);
    assert_eq!(r2.settings.platform, None);
    assert_eq!(
        read(&root, "Empty/edge-r1.yaml"),
        "address: 10.1.0.1\nport: 2222\nplatform: ios\n"
    );
}

#[test]
fn without_a_groups_file_group_membership_still_becomes_tags() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  groups: [madrid, core]
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert_eq!(tags(&ws, "Empty/r1.yaml"), ["madrid", "core"]);
}

#[test]
fn an_empty_hosts_file_imports_nothing() {
    let (_temp, root, mut ws) = workspace();
    let before = files(&root);
    let report = import("# nothing yet\n", None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(report, ImportReport::default());
    assert_eq!(files(&root), before);
}

// --- Groups and defaults ---------------------------------------------------

const GROUPS: &str = "\
---
core:
  port: 830
  platform: junos
  groups:
    - dc1
  data:
    layer: core
    owner: core-team
madrid:
  hostname: madrid-default.example.net
  platform: eos
  data:
    site_code: MAD
    owner: madrid-noc
dc1:
  port: 2200
  data:
    datacenter: DC1
    layer: dc
";

const DEFAULTS: &str = "\
---
port: 22
platform: ios
data:
  owner: noc
  domain: example.net
";

#[test]
fn values_come_from_the_host_then_its_groups_in_order_then_defaults() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  groups: [core, madrid]
r2:
  groups: [madrid, core]
  data:
    owner: r2-owner
r3:
  hostname: 10.1.0.3
  port: 23
r4:
  hostname: 10.1.0.4
  groups: [dc1]
";
    let report = import(hosts, Some(GROUPS), Some(DEFAULTS), "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/r1.yaml",
            "Empty/r2.yaml",
            "Empty/r3.yaml",
            "Empty/r4.yaml"
        ]
    );

    // r1: its own hostname; core's port and platform (before madrid's).
    let r1 = ws.host(&id("Empty/r1.yaml")).unwrap();
    assert_eq!(r1.address, "10.1.0.1");
    assert_eq!(r1.settings.port, Some(830));
    assert_eq!(r1.settings.platform.as_deref(), Some("junos"));
    // A parent group (core → dc1) counts as membership too.
    assert_eq!(tags(&ws, "Empty/r1.yaml"), ["core", "dc1", "madrid"]);

    // r2: madrid first, so its hostname and platform; core's port.
    let r2 = ws.host(&id("Empty/r2.yaml")).unwrap();
    assert_eq!(r2.address, "madrid-default.example.net");
    assert_eq!(r2.settings.platform.as_deref(), Some("eos"));
    assert_eq!(r2.settings.port, Some(830));
    assert_eq!(tags(&ws, "Empty/r2.yaml"), ["madrid", "core", "dc1"]);

    // r3: no groups; its own port, the defaults' platform.
    let r3 = ws.host(&id("Empty/r3.yaml")).unwrap();
    assert_eq!(r3.settings.port, Some(23));
    assert_eq!(r3.settings.platform.as_deref(), Some("ios"));
    assert!(r3.tags.is_empty());

    // r4: the group's port over the defaults'.
    let r4 = ws.host(&id("Empty/r4.yaml")).unwrap();
    assert_eq!(r4.settings.port, Some(2200));
    assert_eq!(r4.settings.platform.as_deref(), Some("ios"));
}

#[test]
fn data_is_inherited_key_by_key_nearest_first() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  groups: [core, madrid]
r2:
  hostname: 10.1.0.2
  groups: [madrid, core]
  data:
    owner: r2-owner
r3:
  hostname: 10.1.0.3
";
    import(hosts, Some(GROUPS), Some(DEFAULTS), "Empty")
        .run(&mut ws, &[])
        .unwrap();

    let field = |k: &str, v: &str| (k.to_string(), v.to_string());
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [
            field("layer", "core"),
            field("owner", "core-team"),
            field("datacenter", "DC1"),
            field("site_code", "MAD"),
            field("domain", "example.net"),
        ]
    );
    assert_eq!(
        custom(&ws, "Empty/r2.yaml"),
        [
            field("owner", "r2-owner"),
            field("site_code", "MAD"),
            field("layer", "core"),
            field("datacenter", "DC1"),
            field("domain", "example.net"),
        ]
    );
    assert_eq!(
        custom(&ws, "Empty/r3.yaml"),
        [field("owner", "noc"), field("domain", "example.net")]
    );
}

#[test]
fn a_group_missing_from_the_groups_file_is_a_tag_and_a_report_note() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  groups: [core, lab]
";
    let report = import(hosts, Some(GROUPS), None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert_eq!(tags(&ws, "Empty/r1.yaml"), ["core", "dc1", "lab"]);
    assert_eq!(
        entries(&report.skipped),
        [(
            None,
            "group lab".to_string(),
            Some("not defined in the groups file: its hosts get the tag only".to_string())
        )]
    );
}

#[test]
fn groups_naming_each_other_in_a_loop_do_not_hang() {
    let (_temp, _root, mut ws) = workspace();
    let groups = "\
a:
  groups: [b]
  data: { from_a: 1 }
b:
  groups: [a]
  data: { from_b: 2 }
";
    let hosts = "r1:\n  hostname: 10.1.0.1\n  groups: [a]\n";
    import(hosts, Some(groups), None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(tags(&ws, "Empty/r1.yaml"), ["a", "b"]);
    assert_eq!(custom(&ws, "Empty/r1.yaml").len(), 2);
}

#[test]
fn yaml_anchors_and_merge_keys_are_followed() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
base: &base
  hostname: 10.9.9.9
  platform: nxos
r1:
  <<: *base
  hostname: 10.1.0.1
";
    import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    let r1 = ws.host(&id("Empty/r1.yaml")).unwrap();
    assert_eq!(r1.address, "10.1.0.1");
    assert_eq!(r1.settings.platform.as_deref(), Some("nxos"));
}

// --- Data ------------------------------------------------------------------

#[test]
fn entries_under_data_become_custom_fields() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  data:
    site: Madrid
    asn: 65001
    managed: true
    vlans: [10, 20, 30]
    snmp:
      location: Rack 4
      contact: noc@example.net
    empty:
    routes:
      - prefix: 10.0.0.0/8
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    let host = ws.host(&id("Empty/r1.yaml")).unwrap();
    // Data never fills a built-in field: `site` stays a custom field.
    assert_eq!(host.site, None);
    assert_eq!(
        host.custom,
        [
            CustomField::new("site", "Madrid"),
            CustomField::new("asn", "65001"),
            CustomField::new("managed", "true"),
            CustomField::new("vlans", "10, 20, 30"),
            CustomField::new("snmp.location", "Rack 4"),
            CustomField::new("snmp.contact", "noc@example.net"),
            CustomField::new("routes", r#"[{"prefix":"10.0.0.0/8"}]"#),
        ]
    );
    assert!(read(&root, "Empty/r1.yaml").contains("custom:\n  site: Madrid\n"));
}

// --- Passwords -------------------------------------------------------------

#[test]
fn passwords_are_never_written_and_are_listed_as_skipped() {
    let (_temp, root, mut ws) = workspace();
    let defaults = "\
username: admin
password: DefaultPass1
";
    let groups = "\
core:
  password: GroupPass2
  connection_options:
    netmiko:
      extras:
        secret: EnableSecret3
";
    let hosts = "\
r1:
  hostname: 10.1.0.1
  password: HostPass4
  groups: [core]
  data:
    snmp_community: Community7
    snmp:
      auth_password: SnmpPass5
    enable_secret: EnableSecret6
    api_token: Token8
    tacacs_key: Key9
    users:
      - name: ops
        password: ListPass10
    site: Madrid
";
    let preview = import(hosts, Some(groups), Some(defaults), "Empty")
        .preview(&ws)
        .unwrap();
    let skipped = [
        "defaults: password",
        "group core: password",
        "group core: connection_options.netmiko.extras.secret",
        "host r1: password",
        "host r1: data.snmp_community",
        "host r1: data.snmp.auth_password",
        "host r1: data.enable_secret",
        "host r1: data.api_token",
        "host r1: data.tacacs_key",
        "host r1: data.users.0.password",
    ];
    let secrets: Vec<String> = preview
        .skipped
        .iter()
        .filter(|e| e.reason.as_deref() == Some("passwords are never written to the workspace"))
        .map(|e| e.name.clone())
        .collect();
    assert_eq!(secrets, skipped);

    let report = import(hosts, Some(groups), Some(defaults), "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    for name in skipped {
        assert!(names(&report.skipped).contains(&name.to_string()), "{name}");
    }
    let text = all_text(&root);
    for secret in [
        "DefaultPass1",
        "GroupPass2",
        "EnableSecret3",
        "HostPass4",
        "SnmpPass5",
        "EnableSecret6",
        "Community7",
        "Token8",
        "Key9",
        "ListPass10",
    ] {
        assert!(!text.contains(secret), "{secret} was written");
    }
    // Other data is imported; a list keeps its entries' other values.
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [
            ("users".to_string(), r#"[{"name":"ops"}]"#.to_string()),
            ("site".to_string(), "Madrid".to_string()),
        ]
    );
}

#[test]
fn usernames_and_connection_options_are_not_imported_and_say_so() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1
  username: admin
  connection_options:
    napalm:
      platform: ios
      extras:
        optional_args: { transport: ssh }
  unknown_field: x
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert_eq!(
        entries(&report.skipped),
        [
            (
                Some(1),
                "host r1: username".to_string(),
                Some("usernames belong in a credential profile; not imported".to_string())
            ),
            (
                Some(1),
                "host r1: connection_options".to_string(),
                Some(
                    "connection options are not imported, apart from the port and an SSH or Telnet transport"
                        .to_string()
                )
            ),
            (
                Some(1),
                "host r1: unknown_field".to_string(),
                Some("not part of a Nornir simple inventory; not imported".to_string())
            ),
        ]
    );
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 10.1.0.1\nprotocol: ssh\n"
    );
}

// --- Failures --------------------------------------------------------------

#[test]
fn hosts_that_cannot_be_imported_fail_with_a_reason_and_the_rest_go_in() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
no-address:
  platform: ios
bad-port:
  hostname: 10.1.0.2
  port: 70000
'bad:name':
  hostname: 10.1.0.3
ok:
  hostname: 10.1.0.4
OK:
  hostname: 10.1.0.5
not-a-mapping: [1, 2]
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/ok.yaml"]);
    let failed = entries(&report.failed);
    let failed: Vec<(Option<usize>, &str)> = failed
        .iter()
        .map(|(line, name, _)| (*line, name.as_str()))
        .collect();
    assert_eq!(
        failed,
        [
            (Some(1), "no-address"),
            (Some(3), "bad-port"),
            (Some(6), "bad:name"),
            (Some(10), "OK"),
            (Some(12), "not-a-mapping"),
        ]
    );
    let reason = |i: usize| report.failed[i].reason.clone().unwrap();
    assert_eq!(
        reason(0),
        "no hostname: not set on the host, its groups or the defaults"
    );
    assert_eq!(reason(1), "port 70000 is not a port number (1 to 65535)");
    assert!(reason(2).contains("cannot contain"), "{}", reason(2));
    assert_eq!(
        reason(3),
        "ok (line 8) already imports a host with this name"
    );
    assert_eq!(reason(4), "the host's entry is not a mapping");
}

/// The check New host makes (#116, #131). A Nornir inventory has a `port`,
/// so a `hostname` with a port after it gives the host that port, unless
/// its `port` (own, a group's or the defaults') says another; a hostname
/// with a space in it fails the host. IPv6 addresses are kept.
#[test]
fn a_hostname_with_a_port_takes_it_as_the_port_and_one_with_a_space_fails() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.1.0.1:2222
r2:
  hostname: 10.1.0.2:22
  port: 22
r3:
  hostname: 10.1.0.3:2222
  port: 22
r4:
  hostname: 10.1.0.4 10.1.0.5
r5:
  hostname: 2001:db8::5
";
    let job = import(hosts, None, None, "Empty");
    let preview = job.preview(&ws).unwrap();
    let r1 = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(
        (r1.address.as_str(), r1.settings.port),
        ("10.1.0.1", Some(2222))
    );

    let report = job.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        ["Empty/r1.yaml", "Empty/r2.yaml", "Empty/r5.yaml"]
    );
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 10.1.0.1\nport: 2222\n"
    );
    assert_eq!(
        read(&root, "Empty/r2.yaml"),
        "address: 10.1.0.2\nport: 22\n"
    );
    assert_eq!(read(&root, "Empty/r5.yaml"), "address: 2001:db8::5\n");
    assert_eq!(
        entries(&report.failed),
        [
            (
                Some(6),
                "r3".to_string(),
                Some(
                    "hostname 10.1.0.3:2222 has port 2222 after it, but port is 22: write the \
                     hostname without the port, or make them the same"
                        .to_string()
                )
            ),
            (
                Some(9),
                "r4".to_string(),
                Some(
                    "the address has a space in it (10.1.0.4 10.1.0.5): write one host name or \
                     IP address"
                        .to_string()
                )
            ),
        ]
    );
}

#[test]
fn files_that_are_not_an_inventory_are_refused_naming_the_file() {
    let error = NornirInventory::parse("r1: [unclosed\n", None, None).unwrap_err();
    assert!(
        matches!(
            &error,
            NornirError::Yaml {
                file: NornirFile::Hosts,
                ..
            }
        ),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .starts_with("the hosts file is not valid YAML"),
        "{error}"
    );

    let error = NornirInventory::parse("r1: {}\n", Some("- a\n- b\n"), None).unwrap_err();
    assert!(
        matches!(
            &error,
            NornirError::NotAMapping {
                file: NornirFile::Groups
            }
        ),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "the groups file is not a mapping of names to entries"
    );

    let error = NornirInventory::parse("r1: {}\n", None, Some("just text\n")).unwrap_err();
    assert!(matches!(
        &error,
        NornirError::NotAMapping {
            file: NornirFile::Defaults
        }
    ));
}

#[test]
fn inventories_are_read_from_files() {
    let temp = TempDir::new().unwrap();
    let hosts = temp.path().join("hosts.yaml");
    let groups = temp.path().join("groups.yaml");
    fs::write(&hosts, "r1:\n  groups: [core]\n").unwrap();
    fs::write(&groups, "core:\n  hostname: 10.0.0.1\n").unwrap();
    let inventory = NornirInventory::read(&hosts, Some(&groups), None).unwrap();

    let (_temp, _root, mut ws) = workspace();
    let report = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .run(&mut ws, &[])
    .unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert_eq!(ws.host(&id("Empty/r1.yaml")).unwrap().address, "10.0.0.1");

    let missing = temp.path().join("defaults.yaml");
    let error = NornirInventory::read(&hosts, None, Some(&missing)).unwrap_err();
    assert!(matches!(
        &error,
        NornirError::Io {
            file: NornirFile::Defaults,
            ..
        }
    ));
    // In the user's words, not the system's "os error 2" (#116).
    assert_eq!(
        error.to_string(),
        "cannot read the defaults file: there is no such file; check the path"
    );
}

#[test]
fn the_target_folder_must_exist() {
    let (_temp, _root, mut ws) = workspace();
    let error = import("r1:\n  hostname: 10.1.0.1\n", None, None, "Nowhere")
        .run(&mut ws, &[])
        .unwrap_err();
    assert!(matches!(error, NornirImportError::NoSuchFolder(ref f) if f == "Nowhere"));
}

// --- Existing hosts and the report -----------------------------------------

#[test]
fn the_preview_shows_what_each_host_would_do_and_writes_nothing() {
    let (_temp, root, ws) = workspace();
    let before = files(&root);
    let hosts = "\
core-r1:
  hostname: 10.9.0.1
CORE-R2:
  hostname: 10.9.0.2
core-r3:
  hostname: 10.9.0.3
broken: {}
";
    let preview = import(hosts, None, None, "Core").preview(&ws).unwrap();
    let outcomes: Vec<(Option<usize>, &str, &PreviewOutcome)> = preview
        .hosts
        .iter()
        .map(|h| (h.line, h.name.as_str(), &h.outcome))
        .collect();
    assert_eq!(
        outcomes[..3],
        [
            (
                Some(1),
                "core-r1",
                &PreviewOutcome::Exists {
                    id: id("Core/core-r1.yaml")
                }
            ),
            (
                Some(3),
                "CORE-R2",
                &PreviewOutcome::Exists {
                    id: id("Core/core-r2.yml")
                }
            ),
            (
                Some(5),
                "core-r3",
                &PreviewOutcome::Create {
                    id: id("Core/core-r3.yaml")
                }
            ),
        ]
    );
    assert!(matches!(outcomes[3].2, PreviewOutcome::Fail { .. }));
    let host = preview.hosts[2].host.as_ref().unwrap();
    assert_eq!(host.address, "10.9.0.3");
    assert_eq!(host.folder, "Core");
    assert_eq!(files(&root), before);
}

#[test]
fn existing_hosts_are_skipped_unless_confirmed() {
    let (_temp, root, mut ws) = workspace();
    let r1_before = read(&root, "Core/core-r1.yaml");
    let r2_before = read(&root, "Core/core-r2.yml");
    let hosts = "\
core-r1:
  hostname: 10.9.0.1
  platform: eos
  groups: [imported]
  data:
    owner: nornir
core-r2:
  hostname: 10.9.0.2
core-r3:
  hostname: 10.9.0.3
";
    let report = import(hosts, None, None, "Core").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Core/core-r3.yaml"]);
    assert_eq!(
        entries(&report.skipped),
        [
            (
                Some(1),
                "core-r1".to_string(),
                Some(
                    "Core/core-r1.yaml already exists; it is only replaced when you confirm it"
                        .to_string()
                )
            ),
            (
                Some(7),
                "core-r2".to_string(),
                Some(
                    "Core/core-r2.yml already exists; it is only replaced when you confirm it"
                        .to_string()
                )
            ),
        ]
    );
    assert_eq!(read(&root, "Core/core-r1.yaml"), r1_before);
    assert_eq!(read(&root, "Core/core-r2.yml"), r2_before);

    // Confirmed: it takes the imported values and keeps the rest.
    let report = import(hosts, None, None, "Core")
        .run(&mut ws, &[id("Core/core-r1.yaml")])
        .unwrap();
    assert!(report.created.is_empty());
    assert_eq!(names(&report.updated), ["core-r1"]);
    assert_eq!(names(&report.skipped), ["core-r2", "core-r3"]);
    let r1 = ws.host(&id("Core/core-r1.yaml")).unwrap();
    assert_eq!(r1.address, "10.9.0.1");
    assert_eq!(r1.settings.platform.as_deref(), Some("eos"));
    assert_eq!(r1.vendor.as_deref(), Some("Arista"));
    assert_eq!(r1.tags, ["imported"]);
    assert_eq!(
        custom(&ws, "Core/core-r1.yaml"),
        [
            ("contract".to_string(), "ACME-1234".to_string()),
            ("owner".to_string(), "nornir".to_string()),
        ]
    );
    assert_eq!(read(&root, "Core/core-r2.yml"), r2_before);
}

#[test]
fn a_host_created_after_the_preview_is_not_overwritten() {
    let (_temp, root, mut ws) = workspace();
    let nornir = import("late:\n  hostname: 10.9.0.9\n", None, None, "Empty");
    let preview = nornir.preview(&ws).unwrap();
    assert!(matches!(
        preview.hosts[0].outcome,
        PreviewOutcome::Create { .. }
    ));
    // Someone else writes it meanwhile (the workspace is not reloaded).
    fs::write(root.join("Empty/LATE.yaml"), "address: 10.0.0.99\n").unwrap();

    let report = nornir.run(&mut ws, &[]).unwrap();
    assert!(report.created.is_empty());
    assert_eq!(names(&report.skipped), ["late"]);
    assert_eq!(read(&root, "Empty/LATE.yaml"), "address: 10.0.0.99\n");
}

fn with_folders(
    hosts: &str,
    groups: &str,
    target: &str,
    pick: Option<GroupFolder>,
) -> NornirImport {
    let mut import = import(hosts, Some(groups), None, target);
    import.group_folders = pick;
    import
}

const FOLDER_GROUPS: &str = "\
core:
  port: 2222
  platform: ios
  groups: [routers]
routers:
  platform: generic
lab: {}
";

#[test]
fn groups_become_folders_with_their_parents_and_their_own_values() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [core, lab]\nloose:\n  hostname: 10.0.0.9\n";
    let import = with_folders(hosts, FOLDER_GROUPS, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert_eq!(preview.new_folders, ["Empty/routers", "Empty/routers/core"]);
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        ["Empty/routers/core/r1.yaml", "Empty/loose.yaml"]
    );
    assert_eq!(
        report.created_folders,
        ["Empty/routers", "Empty/routers/core"]
    );
    // The group's own values are in its folder, once; the host does not
    // repeat them.
    let core = read(&root, "Empty/routers/core/_folder.yaml");
    assert!(
        core.contains("port: 2222") && core.contains("platform: ios"),
        "{core}"
    );
    let routers = read(&root, "Empty/routers/_folder.yaml");
    assert!(routers.contains("platform: generic"), "{routers}");
    let r1 = read(&root, "Empty/routers/core/r1.yaml");
    assert!(!r1.contains("port:") && !r1.contains("platform:"), "{r1}");
    assert!(r1.contains("address: 10.0.0.1"), "{r1}");
    // The effective values are what the groups say.
    let host = ws.resolve_host(&id("Empty/routers/core/r1.yaml")).unwrap();
    assert_eq!(
        host.settings.port.unwrap().value,
        2222,
        "the host inherits the port of its folder"
    );
    // A host without groups stays in the target.
    assert!(root.join("Empty/loose.yaml").exists());
}

#[test]
fn the_last_group_makes_the_folder_when_asked() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [core, lab]\n";
    let import = with_folders(hosts, FOLDER_GROUPS, "Empty", Some(GroupFolder::Last));
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/lab/r1.yaml"]);
    // `lab` has no values, so its folder has no settings file, and the host
    // keeps what its other groups give it.
    assert!(!root.join("Empty/lab/_folder.yaml").exists());
    let r1 = read(&root, "Empty/lab/r1.yaml");
    assert!(
        r1.contains("port: 2222") && r1.contains("platform: ios"),
        "{r1}"
    );
}

#[test]
fn a_host_keeps_a_value_its_folder_would_not_give_it() {
    let (_temp, root, mut ws) = workspace();
    let groups = "x:\n  port: 99\ncore:\n  port: 2222\n";
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [x, core]\n";
    // Nornir takes the port of the first group, x; the folder `core` says
    // 2222, so the host says 99 itself.
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::Last));
    import.run(&mut ws, &[]).unwrap();
    let r1 = read(&root, "Empty/core/r1.yaml");
    assert!(r1.contains("port: 99"), "{r1}");
    assert!(read(&root, "Empty/core/_folder.yaml").contains("port: 2222"));
}

#[test]
fn a_folder_that_exists_is_never_given_settings() {
    let (_temp, root, mut ws) = workspace();
    let groups = "Core:\n  port: 2222\n";
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [Core]\n";
    let before = files(&root);
    let import = with_folders(hosts, groups, "", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert!(preview.new_folders.is_empty());
    import.run(&mut ws, &[]).unwrap();
    let added: Vec<String> = files(&root)
        .into_iter()
        .filter(|file| !before.contains(file))
        .collect();
    assert_eq!(added, ["Core/r1.yaml"]);
    // The host says the port itself: the folder is not changed to hold it.
    assert!(read(&root, "Core/r1.yaml").contains("port: 2222"));
}

#[test]
fn a_group_that_cannot_be_a_folder_fails_its_host_and_a_loop_ends() {
    let (_temp, _root, ws) = workspace();
    let hosts = "bad:\n  hostname: 10.0.0.1\n  groups: ['a/b']\nloop:\n  hostname: 10.0.0.2\n  groups: [p]\n";
    let groups = "p:\n  groups: [q]\nq:\n  groups: [p]\n'a/b': {}\n";
    let preview = with_folders(hosts, groups, "Empty", Some(GroupFolder::First))
        .preview(&ws)
        .unwrap();
    match &preview.hosts[0].outcome {
        PreviewOutcome::Fail { reason } => {
            assert!(reason.contains("group a/b cannot be a folder"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    // p's parent is q, q's parent is p again: the chain stops there.
    assert_eq!(preview.new_folders, ["Empty/q", "Empty/q/p"]);
}

#[test]
fn connection_options_give_the_port_and_the_transport() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
telnet-box:
  hostname: 10.0.0.1
  connection_options:
    netmiko:
      port: 2323
      extras: { device_type: cisco_ios_telnet }
set-port:
  hostname: 10.0.0.2
  port: 22
  connection_options:
    napalm: { port: 8022 }
";
    import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(
        read(&root, "Empty/telnet-box.yaml"),
        "address: 10.0.0.1\nprotocol: telnet\nport: 2323\n"
    );
    // The port the host sets itself wins.
    assert_eq!(
        read(&root, "Empty/set-port.yaml"),
        "address: 10.0.0.2\nport: 22\n"
    );
}

#[test]
fn plugins_that_disagree_on_the_transport_are_noted() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
mixed:
  hostname: 10.0.0.1
  connection_options:
    napalm:
      extras: { transport: telnet }
    netmiko:
      extras: { device_type: cisco_ios }
agreed:
  hostname: 10.0.0.2
  connection_options:
    napalm:
      extras: { transport: telnet }
    netmiko:
      extras: { device_type: cisco_ios_telnet }
";
    let report = import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    // The first named still wins, as before; the host says what it lost.
    assert_eq!(
        read(&root, "Empty/mixed.yaml"),
        "address: 10.0.0.1\nprotocol: telnet\n"
    );
    let notes: Vec<_> = entries(&report.skipped)
        .into_iter()
        .filter(|(_, _, reason)| {
            reason
                .as_deref()
                .is_some_and(|reason| reason.contains("disagree"))
        })
        .collect();
    assert_eq!(
        notes,
        [(
            Some(1),
            "host mixed: connection_options".to_string(),
            Some(
                "the connection plugins disagree on the transport (napalm: Telnet, netmiko: \
                 SSH); Telnet is imported, the first named: check the host's protocol"
                    .to_string()
            )
        )]
    );
}

#[test]
fn a_name_too_long_for_a_file_fails_its_host_or_group_up_front() {
    let (_temp, root, mut ws) = workspace();
    let long = "g".repeat(300);
    let hosts = format!(
        "{long}:\n  hostname: 10.0.0.1\nshort:\n  hostname: 10.0.0.2\n  groups: [{long}]\n"
    );
    let groups = format!("{long}: {{}}\n");
    let mut job = import(&hosts, Some(&groups), None, "Empty");
    job.group_folders = Some(GroupFolder::First);
    let preview = job.preview(&ws).unwrap();
    for host in &preview.hosts {
        let PreviewOutcome::Fail { reason } = &host.outcome else {
            panic!("{} should fail: {:?}", host.name, host.outcome);
        };
        assert!(reason.contains("too long"), "{reason}");
    }
    let report = job.run(&mut ws, &[]).unwrap();
    assert!(created(&report).is_empty());
    assert_eq!(report.failed.len(), 2);
    assert!(!files(&root).iter().any(|file| file.contains("ggg")));
}

#[test]
fn an_ansible_ini_inventory_goes_the_same_path() {
    let (_temp, root, mut ws) = workspace();
    let text = "\
# an inventory
r0 ansible_host=10.0.0.10

[routers]
r1 ansible_host=10.0.0.1 ansible_port=2222 ansible_user=admin ansible_password=MADE-UP-ANSIBLE-SECRET
r2 ansible_host=10.0.0.2 ansible_network_os=ios site_note=\"two words\"
web[01:02].example.net

[routers:vars]
ansible_connection=ssh

[site:children]
routers

[site:vars]
site_name=Madrid
";
    let mut import = NornirImport {
        inventory: NornirInventory::parse_ansible(text).unwrap(),
        target: "Empty".into(),
        group_folders: Some(GroupFolder::First),
    };
    let preview = import.preview(&ws).unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        names,
        ["r0", "r1", "r2", "web01.example.net", "web02.example.net"]
    );
    assert_eq!(preview.new_folders, ["Empty/site", "Empty/site/routers"]);
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(report.created.len(), 5);
    assert_eq!(
        read(&root, "Empty/site/routers/r1.yaml"),
        "address: 10.0.0.1\nprotocol: ssh\nport: 2222\ntags:\n- routers\n- site\n\
         custom:\n  site_name: Madrid\n"
            .to_string()
    );
    assert!(root.join("Empty/r0.yaml").exists());
    // The secret is in no file and is reported.
    for file in files(&root) {
        if file.ends_with(".yaml") {
            assert!(
                !read(&root, &file).contains("MADE-UP-ANSIBLE-SECRET"),
                "{file}"
            );
        }
    }
    assert!(report
        .skipped
        .iter()
        .any(|entry| entry.name.contains("ansible_password")));
    // With one folder, the same inventory makes plain hosts in the target.
    import.group_folders = None;
    let _ = import.preview(&ws).unwrap();
}

#[test]
fn an_ansible_yaml_inventory_goes_the_same_path() {
    let (_temp, _root, ws) = workspace();
    let text = "\
all:
  vars:
    ansible_network_os: ios
  children:
    routers:
      hosts:
        r1: { ansible_host: 10.0.0.1, ansible_port: 2222 }
        r2:
      vars:
        ansible_connection: telnet
    lab:
      hosts:
        r1:
";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(text).unwrap(),
        target: "Empty".into(),
        group_folders: None,
    };
    let preview = import.preview(&ws).unwrap();
    let r1 = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(r1.address, "10.0.0.1");
    assert_eq!(r1.settings.port, Some(2222));
    assert_eq!(r1.tags, ["routers", "lab"]);
    assert_eq!(r1.fields[0].value, "ios");
    // The group's transport is the host's protocol.
    assert_eq!(
        r1.settings.protocol.map(|protocol| protocol.as_str()),
        Some("telnet")
    );
    // A host without ansible_host is its own address.
    assert_eq!(preview.hosts[1].host.as_ref().unwrap().address, "r2");
}

#[test]
fn a_group_folder_is_found_ignoring_case() {
    let (_temp, root, mut ws) = workspace();
    // The workspace has Core; the group is `core`.
    let groups = "core:\n  port: 2203\n  platform: junos\n";
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [core]\n";
    let before = files(&root);
    let import = with_folders(hosts, groups, "", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert!(preview.new_folders.is_empty(), "{:?}", preview.new_folders);
    import.run(&mut ws, &[]).unwrap();
    let added: Vec<String> = files(&root)
        .into_iter()
        .filter(|file| !before.contains(file))
        .collect();
    // The host goes to the folder as it is spelled, which keeps its settings,
    // and says the port and platform itself.
    assert_eq!(added, ["Core/r1.yaml"]);
    let r1 = read(&root, "Core/r1.yaml");
    assert!(
        r1.contains("port: 2203") && r1.contains("platform: junos"),
        "{r1}"
    );
}

#[test]
fn groups_named_by_their_path_below_their_parent_become_that_folder() {
    // The groups the Python bridge gives a workspace's folders: each named
    // by its path, its parent the folder above (#255).
    let (_temp, root, mut ws) = workspace();
    let groups = "\
Europe: {}
Europe/Madrid:
  groups: [Europe]
  port: 2201
Europe/Madrid/Lab:
  groups: [Europe/Madrid]
  platform: junos
Paris: {}
Paris/Lab:
  groups: [Paris]
";
    let hosts = "\
lab-sw1:
  hostname: 10.0.0.1
  groups: [Europe/Madrid/Lab]
core-r1:
  hostname: 10.0.0.2
  groups: [Europe/Madrid]
par-sw1:
  hostname: 10.0.0.3
  groups: [Paris/Lab]
";
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert_eq!(
        preview.new_folders,
        [
            "Empty/Europe",
            "Empty/Europe/Madrid",
            "Empty/Europe/Madrid/Lab",
            "Empty/Paris",
            "Empty/Paris/Lab",
        ]
    );
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/Europe/Madrid/Lab/lab-sw1.yaml",
            "Empty/Europe/Madrid/core-r1.yaml",
            "Empty/Paris/Lab/par-sw1.yaml",
        ]
    );
    // Each folder gets its own group's values, and its hosts do not repeat
    // them.
    assert!(read(&root, "Empty/Europe/Madrid/_folder.yaml").contains("port: 2201"));
    assert!(read(&root, "Empty/Europe/Madrid/Lab/_folder.yaml").contains("platform: junos"));
    let lab = read(&root, "Empty/Europe/Madrid/Lab/lab-sw1.yaml");
    assert!(
        !lab.contains("port:") && !lab.contains("platform:"),
        "{lab}"
    );
    // The groups are still the hosts' tags, as named.
    assert!(tags(&ws, "Empty/Paris/Lab/par-sw1.yaml").contains(&"Paris/Lab".to_string()));
}

#[test]
fn a_path_named_group_that_is_not_below_its_parent_is_still_refused() {
    let (_temp, _root, ws) = workspace();
    // `Madrid/Lab` whose parent is `Paris`, and `Madrid/` with nothing after.
    let groups = "\
Paris: {}
Madrid/Lab:
  groups: [Paris]
Madrid: {}
Madrid/:
  groups: [Madrid]
";
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [Madrid/Lab]
r2:
  hostname: 10.0.0.2
  groups: [Madrid/]
";
    let preview = with_folders(hosts, groups, "Empty", Some(GroupFolder::First))
        .preview(&ws)
        .unwrap();
    for (host, group) in [(0, "Madrid/Lab"), (1, "Madrid/")] {
        match &preview.hosts[host].outcome {
            PreviewOutcome::Fail { reason } => assert!(
                reason.contains(&format!("group {group} cannot be a folder")),
                "{reason}"
            ),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_path_named_group_whose_rest_is_not_a_folder_name_is_refused_and_writes_nothing() {
    let (temp, root, mut ws) = workspace();
    // Below `Madrid`: a path two levels down, `..`, and a backslash. And
    // `a/b` with no parent at all.
    let groups = "\
Madrid: {}
Madrid/Lab/x:
  groups: [Madrid]
Madrid/..:
  groups: [Madrid]
'Madrid/a\\b':
  groups: [Madrid]
a/b: {}
";
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [Madrid/Lab/x]
r2:
  hostname: 10.0.0.2
  groups: [Madrid/..]
r3:
  hostname: 10.0.0.3
  groups: ['Madrid/a\\b']
r4:
  hostname: 10.0.0.4
  groups: [a/b]
";
    let outside = |temp: &TempDir| files(temp.path());
    let before = (files(&root), outside(&temp));
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    for (host, group) in ["Madrid/Lab/x", "Madrid/..", "Madrid/a\\b", "a/b"]
        .into_iter()
        .enumerate()
    {
        match &preview.hosts[host].outcome {
            PreviewOutcome::Fail { reason } => assert!(
                reason.contains(&format!("group {group} cannot be a folder")),
                "{reason}"
            ),
            other => panic!("{group}: {other:?}"),
        }
    }
    let report = import.run(&mut ws, &[]).unwrap();
    assert!(report.created.is_empty(), "{:?}", report.created);
    assert!(report.created_folders.is_empty());
    // Nothing written, in the workspace or beside it.
    assert_eq!((files(&root), outside(&temp)), before);
}

#[test]
fn only_a_groups_first_parent_makes_the_folder_above_it() {
    let (_temp, _root, mut ws) = workspace();
    // `Madrid/Lab`'s first parent is `Madrid`: below it, as `Lab`. `Paris`
    // is only a tag. `Madrid/Core`'s first parent is `Paris`, so the name is
    // not a path below it and is refused, though `Madrid` is a parent too.
    let groups = "\
Madrid: {}
Paris: {}
Madrid/Lab:
  groups: [Madrid, Paris]
Madrid/Core:
  groups: [Paris, Madrid]
";
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [Madrid/Lab]
r2:
  hostname: 10.0.0.2
  groups: [Madrid/Core]
";
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    match &preview.hosts[1].outcome {
        PreviewOutcome::Fail { reason } => assert!(
            reason.contains("group Madrid/Core cannot be a folder"),
            "{reason}"
        ),
        other => panic!("{other:?}"),
    }
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/Madrid/Lab/r1.yaml"]);
    assert_eq!(report.created_folders, ["Empty/Madrid", "Empty/Madrid/Lab"]);
    assert_eq!(
        tags(&ws, "Empty/Madrid/Lab/r1.yaml"),
        ["Madrid/Lab", "Madrid", "Paris"]
    );
}

#[test]
fn two_groups_that_make_one_folder_share_it_and_the_report_says_so() {
    let (_temp, root, mut ws) = workspace();
    // `Lab` below `Madrid`, and `Madrid/Lab` below `Madrid`: both are the
    // folder `Madrid/Lab`.
    let groups = "\
Madrid: {}
Lab:
  groups: [Madrid]
  port: 2201
Madrid/Lab:
  groups: [Madrid]
  port: 2202
";
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [Lab]
r2:
  hostname: 10.0.0.2
  groups: [Madrid/Lab]
";
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert_eq!(preview.new_folders, ["Empty/Madrid", "Empty/Madrid/Lab"]);
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        ["Empty/Madrid/Lab/r1.yaml", "Empty/Madrid/Lab/r2.yaml"]
    );
    // The folder has the first group's port; the second group's hosts say
    // their own.
    assert!(read(&root, "Empty/Madrid/Lab/_folder.yaml").contains("port: 2201"));
    assert!(!read(&root, "Empty/Madrid/Lab/r1.yaml").contains("port:"));
    assert!(read(&root, "Empty/Madrid/Lab/r2.yaml").contains("port: 2202"));
    // Not silent: the report names the group that shares the folder.
    assert_eq!(
        entries(&report.skipped),
        [(
            Some(5),
            "group Madrid/Lab".to_string(),
            Some(
                "makes the folder Empty/Madrid/Lab, as group Lab does: its hosts go there too, \
                 and its own port and platform stay on them"
                    .to_string()
            )
        )]
    );
}

#[test]
fn an_ansible_group_named_by_its_path_below_its_parent_becomes_that_folder() {
    let (_temp, root, mut ws) = workspace();
    let text = "\
[Madrid/Lab]
lab-sw1 ansible_host=10.0.0.1

[Madrid:children]
Madrid/Lab
";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(text).unwrap(),
        target: "Empty".into(),
        group_folders: Some(GroupFolder::First),
    };
    let preview = import.preview(&ws).unwrap();
    assert_eq!(preview.new_folders, ["Empty/Madrid", "Empty/Madrid/Lab"]);
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/Madrid/Lab/lab-sw1.yaml"]);
    assert!(read(&root, "Empty/Madrid/Lab/lab-sw1.yaml").contains("address: 10.0.0.1"));
    assert_eq!(
        tags(&ws, "Empty/Madrid/Lab/lab-sw1.yaml"),
        ["Madrid/Lab", "Madrid"]
    );
}

#[test]
fn two_groups_that_differ_only_in_case_share_one_folder() {
    let (_temp, root, mut ws) = workspace();
    let groups = "Lab:\n  port: 2201\nlab:\n  port: 2202\n";
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [Lab]
r2:
  hostname: 10.0.0.2
  groups: [lab]
";
    let import = with_folders(hosts, groups, "Empty", Some(GroupFolder::First));
    let preview = import.preview(&ws).unwrap();
    assert_eq!(preview.new_folders, ["Empty/Lab"]);
    let report = import.run(&mut ws, &[]).unwrap();
    assert!(read(&root, "Empty/Lab/_folder.yaml").contains("port: 2201"));
    assert!(!read(&root, "Empty/Lab/r1.yaml").contains("port:"));
    // The second group's port is not in the folder, so its host says it.
    assert!(read(&root, "Empty/Lab/r2.yaml").contains("port: 2202"));
    // And the report says the second group shares the first one's folder.
    assert_eq!(names(&report.skipped), ["group lab"]);
}

#[test]
fn only_ssh_plugins_give_a_port_and_the_hosts_own_wins() {
    let (_temp, root, mut ws) = workspace();
    let hosts = "\
both:
  hostname: 10.0.0.1
  connection_options:
    netconf: { port: 830 }
    netmiko: { port: 22 }
netconf-only:
  hostname: 10.0.0.2
  connection_options:
    netconf: { port: 830 }
napalm-only:
  hostname: 10.0.0.4
  connection_options:
    napalm: { port: 830 }
in-group:
  hostname: 10.0.0.3
  groups: [g]
  connection_options:
    netmiko: { port: 2222 }
";
    let groups = "g:\n  port: 22\n";
    import(hosts, Some(groups), None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(
        read(&root, "Empty/both.yaml"),
        "address: 10.0.0.1\nport: 22\n"
    );
    assert_eq!(
        read(&root, "Empty/netconf-only.yaml"),
        "address: 10.0.0.2\n"
    );
    // NAPALM's port is its driver's API port (NETCONF here), not SSH.
    assert_eq!(read(&root, "Empty/napalm-only.yaml"), "address: 10.0.0.4\n");
    // The host's own plugin port is more specific than its group's port.
    assert!(read(&root, "Empty/in-group.yaml").contains("port: 2222"));
}

#[test]
fn an_inventory_nested_very_deep_is_refused_at_once() {
    // The YAML library takes minutes to refuse these (#601).
    let started = Instant::now();
    for before in [
        "a:\n  ",
        "--- ",
        "---a: ",
        "a: it\n  \"s\nb: ",
        "a: it\n  's\nb: ",
        "a: |1\n  \"\nb: ",
        "a: b #\"\nc: ",
        "a: b\rc: ",
        "? - ",
    ] {
        let deep = format!("{before}{}", "{a: ".repeat(60_000));
        for error in [
            NornirInventory::parse(&deep, None, None).unwrap_err(),
            NornirInventory::parse("r1:\n", Some(&deep), None).unwrap_err(),
            NornirInventory::parse("r1:\n", None, Some(&deep)).unwrap_err(),
            NornirInventory::parse_ansible(&deep).unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("nested deeper"),
                "{before:?}: {error}"
            );
        }
    }
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
}

/// As deep as the YAML library reads, and no less.
#[test]
fn an_inventory_may_be_nested_as_deep_as_the_library_reads() {
    let nested = |levels: usize| format!("r1: {}{}", "{a: ".repeat(levels), "}".repeat(levels));
    // The file's own mapping is one more.
    let inventory = NornirInventory::parse(&nested(127), None, None);
    assert!(inventory.is_ok(), "{inventory:?}");
    let error = NornirInventory::parse(&nested(128), None, None).unwrap_err();
    assert!(error.to_string().contains("nested deeper"), "{error}");
}

#[test]
fn ansible_yaml_that_does_not_parse_is_an_error_not_an_ini_file() {
    for text in [
        "all:\n  hosts:\n    r1: [unclosed\n",
        "all:\n\thosts:\n",
        "all:\n  children: {a: 1\n",
    ] {
        let error = NornirInventory::parse_ansible(text).unwrap_err();
        assert!(
            matches!(
                error,
                NornirError::Yaml {
                    file: NornirFile::Ansible,
                    ..
                }
            ),
            "{text:?}: {error}"
        );
    }
    // An INI file with no section is still INI.
    let inventory = NornirInventory::parse_ansible("r1 ansible_host=10.0.0.1\n").unwrap();
    let (_temp, _root, ws) = workspace();
    let preview = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    assert_eq!(preview.hosts[0].name, "r1");
}

#[test]
fn broken_ansible_yaml_with_a_bracketed_line_is_still_a_yaml_error() {
    for text in [
        // A flow list on a line of its own looks like an INI section.
        "all:\n  hosts:\n    r1:\n      tags:\n        [a, b]\n    r2: {unclosed\n",
        "[a, b]\nall:\n  hosts: {r1\n",
        "all:\n  vars:\n    x: 1\n[web]\nr1\n",
    ] {
        let error = NornirInventory::parse_ansible(text).unwrap_err();
        assert!(
            matches!(
                error,
                NornirError::Yaml {
                    file: NornirFile::Ansible,
                    ..
                }
            ),
            "{text:?}: {error}"
        );
    }
    // A real INI inventory, sections and all, is still read.
    let inventory = NornirInventory::parse_ansible(
        "[web]   # front ends\nweb1 ansible_host=10.0.0.1 note=\"a: b\"\n\
         [web:vars]\nansible_port=2222\n[all:children]\nweb\n",
    )
    .unwrap();
    let (_temp, _root, ws) = workspace();
    let preview = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    assert_eq!(preview.hosts.len(), 1);
    assert_eq!(preview.hosts[0].name, "web1");
}

#[test]
fn ini_lines_that_only_look_like_yaml_are_still_ini() {
    let (_temp, _root, ws) = workspace();
    for (text, hosts) in [
        // A bracketed IPv6 host with a port is a host line, not a flow list.
        (
            "[routers]\n[2001:db8::1]:22 ansible_user=x\nr2 ansible_host=10.0.0.2\n",
            &["[2001:db8::1]:22", "r2"][..],
        ),
        // A comment with a colon in it is a comment, as Ansible reads it.
        ("r1   # site: lab\n", &["r1"][..]),
        ("[web]\nw1\n[all:children]\nweb  # note: x\n", &["w1"][..]),
        // A comment right after a section header, or after a tab.
        ("[web]# c\nw1\n[db]\t# c\nd1\n", &["w1", "d1"][..]),
    ] {
        let inventory = NornirInventory::parse_ansible(text)
            .unwrap_or_else(|error| panic!("{text:?}: {error}"));
        let preview = NornirImport {
            inventory,
            target: "Empty".into(),
            group_folders: None,
        }
        .preview(&ws)
        .unwrap();
        let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, hosts, "{text:?}");
    }
    // The headers with a comment right after them are groups.
    let inventory = NornirInventory::parse_ansible("[web]# c\nw1\n[db]\t# c\nd1\n").unwrap();
    let preview = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    let tags: Vec<Vec<String>> = preview
        .hosts
        .iter()
        .map(|host| host.host.as_ref().unwrap().tags.clone())
        .collect();
    assert_eq!(tags, [vec!["web".to_string()], vec!["db".to_string()]]);
}

#[test]
fn a_top_level_yaml_list_is_refused_with_what_the_file_should_be() {
    for text in ["- r1\n- r2\n", "- name: r1\n  ansible_host: 10.0.0.1\n"] {
        let error = NornirInventory::parse_ansible(text).unwrap_err();
        assert!(
            matches!(
                error,
                NornirError::NotAMapping {
                    file: NornirFile::Ansible
                }
            ),
            "{text:?}: {error}"
        );
        let message = error.to_string();
        assert!(message.contains("a list of hosts is neither"), "{message}");
    }
}

#[test]
fn vault_ciphertext_is_dropped_and_reported_like_a_secret() {
    let (_temp, root, mut ws) = workspace();
    let text = "\
all:
  children:
    lab:
      hosts:
        r1:
          ansible_host: 10.0.0.1
          location: !vault |
            $ANSIBLE_VAULT;1.1;AES256
            6162636465666768696a6b6c6d6e6f70
          notes:
            - fine
            - !vault |
              $ANSIBLE_VAULT;1.1;AES256
              7172737475767778797a
          plain: $ANSIBLE_VAULT;1.1;AES256;abcdef
";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(text).unwrap(),
        target: "Empty".into(),
        group_folders: None,
    };
    let preview = import.preview(&ws).unwrap();
    let r1 = preview.hosts[0].host.as_ref().unwrap();
    assert!(r1
        .custom
        .iter()
        .all(|field| field.key != "location" && field.key != "plain"));
    assert!(r1
        .custom
        .iter()
        .any(|field| field.key == "notes" && field.value == "fine"));
    let skipped = names(&preview.skipped).join(" | ");
    assert!(
        skipped.contains("location") && skipped.contains("plain"),
        "{skipped}"
    );
    import.run(&mut ws, &[]).unwrap();
    for file in files(&root) {
        if file.ends_with(".yaml") {
            let written = read(&root, &file);
            assert!(!written.contains("ANSIBLE_VAULT"), "{file}");
            assert!(!written.contains("6162636465"), "{file}");
        }
    }
}

#[test]
fn an_ansible_inventory_has_a_limit_on_its_hosts() {
    let mut text = String::from("[all]\n");
    for line in 0..60 {
        text.push_str(&format!("h{line}x[0:4095]\n"));
    }
    let started = std::time::Instant::now();
    let error = NornirInventory::parse_ansible(&text).unwrap_err();
    assert!(matches!(error, NornirError::TooManyHosts { .. }), "{error}");
    assert!(error.to_string().contains("more than 200000 hosts"));
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}

#[test]
fn a_letter_range_needs_two_letters_of_one_case_and_fqcn_transports_are_read() {
    let inventory = NornirInventory::parse_ansible(
        "wide[a:\u{2fff}]\nok[a:c]\nmixed[a:C]\n\
         r1 ansible_ssh_host=10.0.0.1 ansible_connection=ansible.netcommon.network_cli\n",
    )
    .unwrap();
    let (_temp, _root, ws) = workspace();
    let preview = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        names,
        ["wide[a:\u{2fff}]", "oka", "okb", "okc", "mixed[a:C]", "r1"]
    );
    let r1 = preview.hosts[5].host.as_ref().unwrap();
    assert_eq!(r1.address, "10.0.0.1");
    assert_eq!(
        r1.settings.protocol.map(|protocol| protocol.as_str()),
        Some("ssh")
    );
}

#[test]
fn a_range_may_have_a_step() {
    let inventory = NornirInventory::parse_ansible(
        "n[1:7:3]\nz[01:09:4].lab\nl[a:e:2]\nzero[1:3:0]\nword[1:3:x]\nfour[1:3:1:1]\n",
    )
    .unwrap();
    let (_temp, _root, ws) = workspace();
    let preview = NornirImport {
        inventory,
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "n1",
            "n4",
            "n7",
            "z01.lab",
            "z05.lab",
            "z09.lab",
            "la",
            "lc",
            "le",
            "zero[1:3:0]",
            "word[1:3:x]",
            "four[1:3:1:1]"
        ]
    );
}

#[test]
fn two_entries_that_are_one_host_of_the_workspace_fail_the_second() {
    let (_temp, root, _) = workspace();
    std::fs::write(
        root.join("Empty/sw1.yaml"),
        "name: core\naddress: 10.0.0.1\n",
    )
    .unwrap();
    let ws = Workspace::open(&root).unwrap();
    let preview = NornirImport {
        inventory: NornirInventory::parse_ansible(
            "sw1 ansible_host=10.0.0.8\ncore ansible_host=10.0.0.9\n",
        )
        .unwrap(),
        target: "Empty".into(),
        group_folders: None,
    }
    .preview(&ws)
    .unwrap();
    assert!(matches!(
        preview.hosts[0].outcome,
        PreviewOutcome::Exists { .. }
    ));
    let PreviewOutcome::Fail { reason } = &preview.hosts[1].outcome else {
        panic!("{:?}", preview.hosts[1].outcome);
    };
    assert_eq!(
        reason,
        "sw1 is the same host, Empty/sw1.yaml: keep one of them"
    );
    assert!(preview.hosts[1].host.is_none());
}

// --- Values without quotes ---------------------------------------------------

#[test]
fn values_without_quotes_are_imported_as_they_are_written() {
    let (_temp, root, mut ws) = workspace();
    let written = [
        "65000.10",
        "17.10",
        "30E102",
        "+34911234567",
        "0x1A2B",
        "1e3",
        "-0",
        "123456789012345678.10",
        "True",
    ];
    let mut hosts = String::from("r1:\n  hostname: 10.0.0.1\n  data:\n");
    for (index, value) in written.iter().enumerate() {
        hosts.push_str(&format!("    v{index}: {value}\n"));
    }
    import(&hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();

    let expected: Vec<(String, String)> = written
        .iter()
        .enumerate()
        .map(|(index, value)| (format!("v{index}"), value.to_string()))
        .collect();
    assert_eq!(custom(&ws, "Empty/r1.yaml"), expected);
    // And so they stay once the file is read again.
    let ws = Workspace::open(&root).unwrap();
    assert_eq!(custom(&ws, "Empty/r1.yaml"), expected);
}

#[test]
fn values_as_written_come_through_groups_lists_keys_and_yaml_merges() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
1.10:
  hostname: 10.0.0.1
  port: 0x16
  platform: 7.10
  groups: [65000.10]
  data:
    peers: [65000.10, 65000.20]
    nested:
      3.10: 4.20
    routes:
      - asn: 65000.10
        metric: 20
        active: True
    tagged: !asn 65000.30
";
    let groups = "\
common: &common
  data:
    version: 17.10
65000.10:
  <<: *common
";
    let defaults = "data:\n  phone: +34911234567\n";
    let report = import(hosts, Some(groups), Some(defaults), "Empty")
        .run(&mut ws, &[])
        .unwrap();

    assert_eq!(created(&report), ["Empty/1.10.yaml"]);
    assert_eq!(entries(&report.created)[0].0, Some(1));
    // The group is found by its name, so nothing says that it is missing.
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(tags(&ws, "Empty/1.10.yaml"), ["65000.10"]);
    let resolved = ws.resolve_host(&id("Empty/1.10.yaml")).unwrap();
    assert_eq!(resolved.settings.port.unwrap().value, 22);
    assert_eq!(
        ws.host(&id("Empty/1.10.yaml"))
            .unwrap()
            .settings
            .platform
            .as_deref(),
        Some("7.10")
    );
    let field = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        custom(&ws, "Empty/1.10.yaml"),
        [
            field("peers", "65000.10, 65000.20"),
            field("nested.3.10", "4.20"),
            // JSON has no way to write `True`, and whoever reads a JSON
            // number shortens it again.
            field(
                "routes",
                r#"[{"asn":"65000.10","metric":20,"active":true}]"#
            ),
            field("tagged", "65000.30"),
            field("version", "17.10"),
            field("phone", "+34911234567"),
        ]
    );
}

#[test]
fn an_ansible_yaml_inventory_keeps_values_as_written() {
    let (_temp, _root, mut ws) = workspace();
    let inventory = "\
all:
  vars:
    version: 17.10
  children:
    2.10:
      vars:
        asn: 65000.10
      hosts:
        r1:
          ansible_host: 10.0.0.1
          ansible_port: 0x16
          contact: +34911234567
";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(inventory).unwrap(),
        target: "Empty".into(),
        group_folders: None,
    };
    let report = import.run(&mut ws, &[]).unwrap();

    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert_eq!(tags(&ws, "Empty/r1.yaml"), ["2.10"]);
    let resolved = ws.resolve_host(&id("Empty/r1.yaml")).unwrap();
    assert_eq!(resolved.settings.port.unwrap().value, 22);
    let field = |key: &str, value: &str| (key.to_string(), value.to_string());
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [
            field("contact", "+34911234567"),
            field("asn", "65000.10"),
            field("version", "17.10"),
        ]
    );
}

#[test]
fn a_reason_shows_the_value_as_it_is_written() {
    let (_temp, _root, ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.0.0.1
  port: 22.10
r2:
  hostname: [65000.10]
";
    let preview = import(hosts, None, None, "Empty").preview(&ws).unwrap();
    let reasons: Vec<String> = preview
        .hosts
        .iter()
        .map(|host| format!("{:?}", host.outcome))
        .collect();
    assert!(reasons[0].contains("port 22.10 is not"), "{reasons:?}");
    assert!(reasons[1].contains("65000.10"), "{reasons:?}");
    assert!(!reasons[1].contains("as written"), "{reasons:?}");
}

#[test]
fn a_group_named_like_a_number_makes_the_folder_it_is_written_as() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "r1:\n  hostname: 10.0.0.1\n  groups: [2.10]\n";
    let report = with_folders(
        hosts,
        "2.10:\n  port: 0x16\n",
        "Empty",
        Some(GroupFolder::First),
    )
    .run(&mut ws, &[])
    .unwrap();
    assert_eq!(created(&report), ["Empty/2.10/r1.yaml"]);
    let resolved = ws.resolve_host(&id("Empty/2.10/r1.yaml")).unwrap();
    assert_eq!(resolved.settings.port.unwrap().value, 22);
}

#[test]
fn secrets_beside_values_as_written_are_still_removed() {
    let (_temp, root, mut ws) = workspace();
    let inventory = "\
all:
  hosts:
    r1:
      ansible_host: 10.0.0.1
      asn: 65000.10
      password: 7000.10
      motd: !vault |
        $ANSIBLE_VAULT;1.1;AES256
        6162636465
      peers:
        - asn: 65000.20
          secret: 8000.10
";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(inventory).unwrap(),
        target: "Empty".into(),
        group_folders: None,
    };
    let report = import.run(&mut ws, &[]).unwrap();
    assert_eq!(report.skipped.len(), 3, "{:?}", report.skipped);
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [
            ("asn".to_string(), "65000.10".to_string()),
            ("peers".to_string(), r#"[{"asn":"65000.20"}]"#.to_string()),
        ]
    );
    let text = all_text(&root);
    for secret in ["7000.1", "8000.1", "ANSIBLE_VAULT"] {
        assert!(!text.contains(secret), "{secret} was written");
    }
}

#[test]
fn importing_again_and_replacing_corrects_a_shortened_value() {
    let (_temp, _root, mut ws) = workspace();
    let run = |ws: &mut Workspace, asn: &str, replace: &[HostId]| {
        let hosts = format!("r1:\n  hostname: 10.0.0.1\n  data:\n    asn: {asn}\n");
        import(&hosts, None, None, "Empty")
            .run(ws, replace)
            .unwrap()
    };
    run(&mut ws, "'65000.1'", &[]);
    let report = run(&mut ws, "65000.10", &[id("Empty/r1.yaml")]);
    assert_eq!(names(&report.updated), ["r1"]);
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [("asn".to_string(), "65000.10".to_string())]
    );
}

#[test]
fn groups_that_are_one_number_written_two_ways_are_two_groups() {
    let hosts = "\
r1:
  hostname: 10.0.0.1
  groups: [65000.1]
r2:
  hostname: 10.0.0.2
  groups: [65000.10]
";
    let groups = "65000.1:\n  platform: ios\n65000.10:\n  platform: eos\n";
    let ansible = "\
all:
  children:
    65000.1:
      vars: {ansible_network_os: ios}
      hosts:
        r1: {ansible_host: 10.0.0.1}
    65000.10:
      vars: {ansible_network_os: eos}
      hosts:
        r2: {ansible_host: 10.0.0.2}
";
    for inventory in [
        NornirInventory::parse(hosts, Some(groups), None).unwrap(),
        NornirInventory::parse_ansible(ansible).unwrap(),
    ] {
        let (_temp, _root, mut ws) = workspace();
        let import = NornirImport {
            inventory,
            target: "Empty".into(),
            group_folders: None,
        };
        let report = import.run(&mut ws, &[]).unwrap();
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        for (host, tag, platform) in [("r1", "65000.1", "ios"), ("r2", "65000.10", "eos")] {
            let path = format!("Empty/{host}.yaml");
            assert_eq!(tags(&ws, &path), [tag]);
            assert_eq!(
                ws.host(&id(&path)).unwrap().settings.platform.as_deref(),
                Some(platform)
            );
        }
    }
}

#[test]
fn names_that_differ_only_in_how_they_are_written_stay_apart_in_json() {
    let (_temp, _root, mut ws) = workspace();
    let hosts = "\
r1:
  hostname: 10.0.0.1
  data:
    list: [{True: a, true: b, 1.0: c, 1.00: d, up: True}]
";
    import(hosts, None, None, "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(
        custom(&ws, "Empty/r1.yaml"),
        [(
            "list".to_string(),
            r#"[{"True":"a","true":"b","1.0":"c","1.00":"d","up":true}]"#.to_string()
        )]
    );
}

#[test]
fn a_name_of_very_many_ranges_is_one_name() {
    let many = format!("r{}\n", "[0:1]".repeat(20_000));
    let inventory = NornirInventory::parse_ansible(&many).unwrap();
    let import = NornirImport {
        inventory,
        target: "".into(),
        group_folders: None,
    };
    let (_temp, _root, workspace) = workspace();
    assert_eq!(import.preview(&workspace).unwrap().hosts.len(), 1);
}

fn ansible_preview(text: &str) -> Result<String, String> {
    let inventory = NornirInventory::parse_ansible(text).map_err(|error| error.to_string())?;
    let (_temp, _root, workspace) = workspace();
    let import = NornirImport {
        inventory,
        target: String::new(),
        group_folders: None,
    };
    let preview = import.preview(&workspace);
    preview
        .map(|preview| format!("{} hosts", preview.hosts.len()))
        .map_err(|error| error.to_string())
}

#[test]
fn what_an_inventory_gives_to_many_hosts_has_a_limit() {
    let long = "x".repeat(1_000_000);
    let groups: String = (0..300)
        .map(|n| format!("[g{n}{}]\nh[1:4096]\n", "x".repeat(5_000)))
        .collect();
    for text in [
        // A value of a range, a group of a range, and a value of all.
        format!("h[1:4096] note={long}\n"),
        groups,
        format!("h[1:4096]\n[all:vars]\nnote={long}\n"),
        format!("all:\n  hosts:\n    h[1:4096]:\n      note: {long}\n"),
    ] {
        let refused = ansible_preview(&text).unwrap_err();
        assert!(refused.contains("more than 256 MB"), "{refused}");
    }
    // As a large network has it.
    let vars: String = (0..50).map(|n| format!("key{n}=value{n}\n")).collect();
    let text = format!("[core]\nr[1:4000]\n[edge]\ne[1:4000]\nc[1:2000]\n[all:vars]\n{vars}");
    assert_eq!(ansible_preview(&text).unwrap(), "10000 hosts");
}

#[test]
fn groups_that_very_many_hosts_inherit_have_a_limit() {
    let long = "x".repeat(400);
    let parents: Vec<String> = (0..5_000).map(|n| format!("g{n}{long}")).collect();
    let groups = format!("top: {{groups: [{}]}}\n", parents.join(", "));
    let hosts: String = (0..5_000)
        .map(|n| format!("r{n}: {{hostname: 10.0.0.1, groups: [top]}}\n"))
        .collect();
    let (_temp, _root, workspace) = workspace();
    let started = Instant::now();
    let error = import(&hosts, Some(&groups), None, "")
        .preview(&workspace)
        .unwrap_err();
    assert!(matches!(error, NornirImportError::TooMuch(_)), "{error}");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn text_of_several_lines_is_kept_on_one_and_what_hides_is_listed() {
    let hosts = "r1:\n  hostname: 10.0.0.1\n  platform: \"ios\\nreload\"\n  \
                 groups: [core, \"a\\u202eb\"]\n  data:\n    uplink: \"Gi0/1\\tup\"\n    \
                 \"a\\nb\": x\n    note: |\n      first\n\n        second\n    \
                 mood: \"\\u2601\\uFE0F fine\"\n    bell: \"a\\ab\"\n    \
                 list: [a, \"b\\rc\", \"d\\u200b\"]\n";
    let (_temp, _root, workspace) = workspace();
    let preview = import(hosts, None, None, "").preview(&workspace).unwrap();
    let host = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(host.tags, ["core"]);
    assert_eq!(host.fields[0].value, "ios reload");
    assert_eq!(
        host.custom,
        [
            CustomField::new("uplink", "Gi0/1 up"),
            CustomField::new("note", "first second"),
            CustomField::new("mood", "\u{2601}\u{FE0F} fine"),
            CustomField::new("list", "a, b c"),
        ]
    );
    let reason = "it holds control or invisible characters; not imported";
    let mut left_out = names(&preview.skipped);
    left_out.sort();
    assert_eq!(
        left_out,
        [
            "host r1: data.a\\u{a}b",
            "host r1: data.bell",
            "host r1: data.list.2",
            "host r1: groups.1",
        ]
    );
    let listed = |entry: &ReportEntry| entry.reason.as_deref() == Some(reason);
    assert!(preview.skipped.iter().all(listed));

    let ini = "r1 note='one\ttwo'\n";
    let import = NornirImport {
        inventory: NornirInventory::parse_ansible(ini).unwrap(),
        target: String::new(),
        group_folders: None,
    };
    let preview = import.preview(&workspace).unwrap();
    let host = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(host.custom, [CustomField::new("note", "one two")]);
}

#[test]
fn a_group_with_an_emoji_makes_its_folder_and_one_that_hides_does_not() {
    let (_temp, _root, workspace) = workspace();
    let odd = "Lab\u{200B}";
    let hosts = format!("r1: {{hostname: 10.0.0.1, groups: [\"{odd}\"]}}\n");
    let mut job = import(&hosts, None, None, "");
    job.group_folders = Some(GroupFolder::First);
    // Its name would hide as a tag, so the group is left out and listed.
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(preview.skipped.len(), 1);
    assert!(preview.new_folders.is_empty());
    let cloud = "\u{2601}\u{FE0F} Cloud";
    let hosts = format!("r1: {{hostname: 10.0.0.1, groups: [\"{cloud}\"]}}\n");
    let mut job = import(&hosts, None, None, "");
    job.group_folders = Some(GroupFolder::First);
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(preview.new_folders, [cloud]);
}

#[test]
fn a_dictionary_in_an_ini_inventory_keeps_no_secret() {
    let text = "r1 plain={a:b}\nr2 snmp='{\"community\": \"hunter2\", \"location\": \"lab\"}'\n\
                r3 snmp={\"community\":\"hunter2\"}\n[all:vars]\n\
                users=[{'name': 'ops', 'password': 'hunter2'}]\npeer=[2001:db8::1]\nt={{ x }}\n";
    let inventory = NornirInventory::parse_ansible(text).unwrap();
    let (_temp, _root, workspace) = workspace();
    let import = NornirImport {
        inventory,
        target: String::new(),
        group_folders: None,
    };
    let preview = import.preview(&workspace).unwrap();
    assert!(!format!("{preview:?}").contains("hunter2"), "{preview:?}");
    let custom = |at: usize| {
        let host = preview.hosts[at].host.as_ref().unwrap();
        let fields = host.custom.iter();
        fields
            .map(|field| (field.key.as_str(), field.value.as_str()))
            .collect::<Vec<_>>()
    };
    let all = [
        ("users", r#"[{"name":"ops"}]"#),
        ("peer", "[2001:db8::1]"),
        ("t", "{{ x }}"),
    ];
    assert_eq!(custom(0), [&[("plain", "{a:b}")][..], &all].concat());
    assert_eq!(custom(1), [&[("snmp.location", "lab")][..], &all].concat());
    assert_eq!(custom(2), all);
    let mut left_out = names(&preview.skipped);
    left_out.sort();
    assert_eq!(
        left_out,
        [
            "defaults: data.users.0.password",
            "host r2: data.snmp.community",
            "host r3: data.snmp"
        ]
    );
}

#[test]
fn the_preview_gives_the_port_and_platform_of_a_new_folder() {
    let hosts = "r1: {hostname: 10.0.0.1, groups: [lab]}\n";
    let groups = "lab: {port: 2222, platform: ios}\n";
    let mut job = import(hosts, Some(groups), None, "");
    job.group_folders = Some(GroupFolder::First);
    let (_temp, _root, workspace) = workspace();
    let shown = serde_json::to_value(job.preview(&workspace).unwrap()).unwrap();
    let folder = &shown["folderSettings"][0];
    assert_eq!(folder[0], "lab");
    assert_eq!(folder[1]["port"], 2222);
    assert_eq!(folder[1]["platform"], "ios");
}

#[test]
fn a_name_or_address_with_an_invisible_character_fails_its_host() {
    let hosts = "\"core1\\u200b\": {hostname: 10.0.0.1}\nr2: {hostname: \"10.0.0.2\\u202e\"}\n";
    let (_temp, _root, workspace) = workspace();
    let preview = import(hosts, None, None, "").preview(&workspace).unwrap();
    for (host, shown) in preview
        .hosts
        .iter()
        .zip(["core1\\u{200b}", "10.0.0.2\\u{202e}"])
    {
        let PreviewOutcome::Fail { reason } = &host.outcome else {
            panic!("{} should fail", host.name);
        };
        assert!(reason.contains(shown), "{reason}");
    }
}
