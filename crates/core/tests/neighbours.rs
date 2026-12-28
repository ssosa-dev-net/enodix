//! The neighbour list (#684): asking devices for their neighbours over LLDP
//! and CDP, comparing what they tell with the workspace's hosts, adding
//! those the user picks, and the refresh that asks again.

mod support;

use std::fs;

use enodix_core::approvals::Approvals;
use enodix_core::credentials::Profiles;
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobPlan, JobStep, LineKind, NeighbourSearch, SkipReason,
    StartError,
};
use enodix_core::neighbours::{
    self, AddError, Discovery, Evidence, Neighbour, NeighbourList, NeighbourStore, NewHost,
    Question, Standing, REFRESH_TITLE,
};
use enodix_core::platform::built_in_platform;
use enodix_core::workspace::{HostId, HostMove};
use support::jobs::{folder, host, host_at, run, Lab};
use support::workspaces::files;
use support::{TestSshServer, WAIT};

fn asked(platform: &str, about: Discovery) -> Question {
    let definition = built_in_platform(platform).unwrap().definition();
    *neighbours::questions(&definition)
        .unwrap()
        .iter()
        .find(|question| question.about == about)
        .unwrap()
}

fn read(platform: &str, about: Discovery, answer: &str) -> Vec<Neighbour> {
    neighbours::read(&asked(platform, about), answer).unwrap()
}

fn refused(platform: &str, about: Discovery, answer: &str) -> String {
    neighbours::read(&asked(platform, about), answer).unwrap_err()
}

const IOS_LLDP: &str = "\
------------------------------------------------
Local Intf: Gi2
Chassis id: 001c.7300.aa01
Port id: Ethernet3
Port Description: to-core1
System Name: leaf1.lab.example

System Description:
Arista Networks EOS version 4.36.0.1F running on an Arista cEOSLab
Local Intf: Gi9
Chassis id: dead.beef.0000

Time remaining: 97 seconds
System Capabilities: B,R
Enabled Capabilities: B,R
Management Addresses:
    IP: 10.0.0.11
    IPV6: fe80::1
Auto Negotiation - not supported
Vlan ID: - not advertised

------------------------------------------------
Local Intf: Gi3
Chassis id: 5254.0012.3456
Port id: eth0
Port Description - not advertised
System Name - not advertised
System Description - not advertised

Time remaining: 110 seconds
System Capabilities - not advertised
Enabled Capabilities - not advertised
Management Addresses - not advertised


Total entries displayed: 2
";

const IOS_CDP: &str = "\
-------------------------
Device ID: leaf1.lab.example
Entry address(es): 
  IP address: 192.168.7.2
Platform: cisco CSR1000V,  Capabilities: Router Switch IGMP 
Interface: GigabitEthernet2,  Port ID (outgoing port): Ethernet3
Holdtime : 138 sec

Version :
Cisco IOS Software [Amsterdam], Virtual XE Software (X86_64_LINUX_IOSD-UNIVERSALK9-M), Version 17.3.8
Technical Support: http://www.cisco.com/techsupport
Copyright (c) 1986-2023 by Cisco Systems, Inc.

advertisement version: 2
Management address(es): 
  IP address: 10.0.0.11

-------------------------
Device ID: n9k-1(FDO12345678)
Entry address(es): 
Platform: N9K-C93180YC-EX,  Capabilities: Router Switch 
Interface: GigabitEthernet4,  Port ID (outgoing port): Ethernet1/1
Holdtime : 138 sec

Version :
Cisco Nexus Operating System (NX-OS) Software, Version 9.3(8)

advertisement version: 2

Total cdp entries displayed : 2
";

#[test]
fn what_ios_tells_over_lldp_is_read() {
    let found = read("ios", Discovery::Lldp, IOS_LLDP);
    assert_eq!(found.len(), 2, "{found:?}");
    let leaf = &found[0];
    assert_eq!(leaf.local_port, "Gi2");
    assert_eq!(leaf.port.as_deref(), Some("Ethernet3"));
    assert_eq!(leaf.port_description.as_deref(), Some("to-core1"));
    assert_eq!(leaf.name.as_deref(), Some("leaf1.lab.example"));
    assert_eq!(leaf.chassis.as_deref(), Some("001c.7300.aa01"));
    // The link-local address reaches nobody from elsewhere.
    assert_eq!(leaf.addresses, ["10.0.0.11"]);
    assert_eq!(leaf.capabilities, ["Bridge", "Router"]);
    // Its description looks like an entry in the middle: it is none.
    let description = leaf.description.as_deref().unwrap();
    assert!(
        description.starts_with("Arista Networks EOS"),
        "{description}"
    );
    assert!(description.contains("Local Intf: Gi9"), "{description}");
    let nameless = &found[1];
    assert_eq!(nameless.local_port, "Gi3");
    assert_eq!(nameless.name, None);
    assert_eq!(nameless.port_description, None);
    assert_eq!(nameless.addresses, [""; 0]);
}

#[test]
fn what_ios_tells_over_cdp_is_read() {
    let found = read("ios", Discovery::Cdp, IOS_CDP);
    assert_eq!(found.len(), 2, "{found:?}");
    let leaf = &found[0];
    assert_eq!(leaf.local_port, "GigabitEthernet2");
    assert_eq!(leaf.port.as_deref(), Some("Ethernet3"));
    assert_eq!(leaf.hardware.as_deref(), Some("cisco CSR1000V"));
    assert_eq!(leaf.capabilities, ["Router", "Switch", "IGMP"]);
    // Where it is managed goes before the port's own address.
    assert_eq!(leaf.addresses, ["10.0.0.11", "192.168.7.2"]);
    assert!(leaf.description.as_deref().unwrap().contains("17.3.8"));
    let nexus = &found[1];
    assert_eq!(nexus.name.as_deref(), Some("n9k-1"));
    assert_eq!(nexus.serial.as_deref(), Some("FDO12345678"));
}

#[test]
fn what_nxos_tells_over_lldp_is_read() {
    let found = read(
        "nxos",
        Discovery::Lldp,
        "\
Capability codes:
  (R) Router, (B) Bridge, (T) Telephone, (C) DOCSIS Cable Device
Device ID            Local Intf      Hold-time  Capability  Port ID

Chassis id: 5000.00d7.0000
Port id: Ethernet1/2
Local Port id: Eth1/1
Port Description: null
System Name: spine1
System Description: Cisco Nexus Operating System (NX-OS) Software 9.3(8)
TAC support: http://www.cisco.com/tac
Time remaining: 113 seconds
System Capabilities: B, R
Enabled Capabilities: B, R
Management Address: 10.0.0.1
Management Address IPV6: not advertised
Vlan ID: 1


Chassis id: 5000.00d8.0000
Port id: Ethernet1/7
Local Port id: Eth1/3
System Name: spine2
System Description: x
Time remaining: 113 seconds

Total entries displayed: 2
",
    );
    let read: Vec<_> = found
        .iter()
        .map(|entry| {
            (
                entry.local_port.as_str(),
                entry.name.as_deref(),
                entry.port.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("Eth1/1", Some("spine1"), Some("Ethernet1/2")),
            ("Eth1/3", Some("spine2"), Some("Ethernet1/7")),
        ]
    );
    assert_eq!(found[0].addresses, ["10.0.0.1"]);
    assert_eq!(found[0].capabilities, ["Bridge", "Router"]);
}

const EOS: &str = r#"{
  "lldpNeighbors": {
    "Ethernet10": { "lldpNeighborInfo": [] },
    "Ethernet2": { "lldpNeighborInfo": [ {
      "chassisIdType": "macAddress",
      "chassisId": "001c.7300.bb02",
      "systemName": "spine2",
      "systemDescription": "Nokia SRLinux 24.10.1",
      "neighborInterfaceInfo": {
        "interfaceIdType": "interfaceName",
        "interfaceId": "\"ethernet-1/1\"",
        "interfaceId_v2": "ethernet-1/1",
        "interfaceDescription": "down"
      },
      "managementAddresses": [ { "addressType": "ipv4", "address": "10.0.0.2" } ],
      "systemCapabilities": { "bridge": true, "router": false }
    } ] }
  }
}"#;

#[test]
fn what_eos_junos_and_sr_linux_tell_is_read() {
    let found = read("eos", Discovery::Lldp, EOS);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].local_port, "Ethernet2");
    assert_eq!(found[0].port.as_deref(), Some("ethernet-1/1"));
    assert_eq!(found[0].addresses, ["10.0.0.2"]);
    assert_eq!(found[0].capabilities, ["Bridge"]);

    // With the line a Virtual Chassis shows above its prompt.
    let junos = r#"{
      "lldp-neighbors-information" : [ {
        "attributes" : {"junos:style" : "brief"},
        "lldp-neighbor-information" : [ {
          "lldp-local-port-id" : [ { "data" : "et-0/0/1" } ],
          "lldp-remote-chassis-id-subtype" : [ { "data" : "Mac address" } ],
          "lldp-remote-chassis-id" : [ { "data" : "00:1c:73:00:bb:02" } ],
          "lldp-remote-port-description" : [ { "data" : "to junos" } ],
          "lldp-remote-system-name" : [ { "data" : "spine2" } ]
        } ]
      } ]
    }

{master:0}"#;
    let found = read("junos", Discovery::Lldp, junos);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].local_port, "et-0/0/1");
    assert_eq!(found[0].name.as_deref(), Some("spine2"));
    assert_eq!(found[0].port.as_deref(), Some("to junos"));
    assert_eq!(found[0].port_description, None);

    let sr_linux = r#"{
      "srl_nokia-system:system": { "srl_nokia-lldp:lldp": { "interface": [ {
        "name": "ethernet-1/1",
        "neighbor": [ {
          "id": "1", "system-name": "ceos1", "chassis-id": "00:1C:73:00:AA:01",
          "port-id": "Ethernet3", "system-description": "Arista Networks EOS",
          "capability": [ { "name": "srl_nokia-lldp-types:MAC_BRIDGE", "enabled": true },
                          { "name": "srl_nokia-lldp-types:ROUTER", "enabled": false } ],
          "management-address": [ { "address": "10.0.0.11", "type": "IPv4" } ]
        } ]
      } ] } }
    }"#;
    let found = read("srlinux", Discovery::Lldp, sr_linux);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].local_port, "ethernet-1/1");
    assert_eq!(found[0].capabilities, ["Mac bridge"]);
    assert_eq!(found[0].addresses, ["10.0.0.11"]);
}

#[test]
fn no_neighbour_is_an_answer_and_a_refusal_is_none() {
    assert!(read(
        "ios",
        Discovery::Lldp,
        "\nLoad for five secs: 1%/0%\n\nTotal entries displayed: 0\n"
    )
    .is_empty());
    assert!(read("ios", Discovery::Cdp, "\nTotal cdp entries displayed : 0\n").is_empty());
    assert!(read("eos", Discovery::Lldp, r#"{"lldpNeighbors": {}}"#).is_empty());
    assert!(read("junos", Discovery::Lldp, "").is_empty());
    assert!(read("srlinux", Discovery::Lldp, "{\n}\n").is_empty());

    assert_eq!(
        refused("ios", Discovery::Lldp, "% LLDP is not enabled\n"),
        "% LLDP is not enabled"
    );
    assert_eq!(
        refused(
            "ios",
            Discovery::Cdp,
            "          ^\n% Invalid input detected at '^' marker.\n"
        ),
        "% Invalid input detected at '^' marker."
    );
    assert_eq!(
        refused(
            "eos",
            Discovery::Lldp,
            r#"{"errors": ["LLDP is not enabled"]}"#
        ),
        "LLDP is not enabled"
    );
    assert_eq!(
        refused(
            "junos",
            Discovery::Lldp,
            "error: the lldp subsystem is not running"
        ),
        "error: the lldp subsystem is not running"
    );
    // Without LLDP in the configuration, asked for JSON (#684): the answer of
    // Junos OS Evolved 25.4R1.13, and that error in other shapes.
    let not_running = r#"{
    "xnm:error" : [
    {
        "attributes" : {"xmlns" : "http://xml.juniper.net/xnm/1.1/xnm",
                        "xmlns:xnm" : "http://xml.juniper.net/xnm/1.1/xnm"
                       },
        "message" : [
        {
            "data" : "the l2cpd-service subsystem is not running"
        }
        ],
        "reason" : [
        {
            "daemon" : [
            {
                "data" : "l2cpd-service"
            }
            ],
            "process-not-running" : [
            {
                "data" : [null]
            }
            ]
        }
        ]
    }
    ],
    "cli" : [
    {
        "banner" : [
        {
        }
        ]
    }
    ]
}"#;
    for answer in [
        not_running.to_string(),
        not_running.replace(
            "[\n        {\n            \"data\" : \"the l2cpd-service subsystem is not running\"\n        }\n        ]",
            r#""\nthe l2cpd-service subsystem is not running\n""#,
        ),
        format!(r#"{{"multi-routing-engine-results": [{{"item": [{not_running}]}}]}}"#),
    ] {
        assert_eq!(
            refused("junos", Discovery::Lldp, &answer),
            "the l2cpd-service subsystem is not running"
        );
    }
    // As a device prints an error inside another: no JSON at all.
    let broken = r#"{
    "xnm:error" : [
    {
        "attributes" : {"xmlns" : "http://xml.juniper.net/xnm/1.1/xnm"},
        "message" : [ { "data" : "the command-handler subsystem is not responding to management requests" } ]
        "error" : [
        {
            "message" : [ { "data" : "the l2cpd-service subsystem is not running" } ],
            "reason" : [ { "daemon" : [ { "data" : "l2cpd-service" } ] } ]
        } ],
    "cli" : [ { "banner" : [ {} ] } ]
}"#;
    assert_eq!(
        refused("junos", Discovery::Lldp, broken),
        "the l2cpd-service subsystem is not running"
    );
    let not_needed = r#"{"xnm:warning": [{"message": [{"data":
        "lldp subsystem not running - not needed by configuration."}]}]}"#;
    assert_eq!(
        refused("junos", Discovery::Lldp, not_needed),
        "lldp subsystem not running - not needed by configuration."
    );
    assert_eq!(
        refused("junos", Discovery::Lldp, r#"{"xnm:error": [{}]}"#),
        "it answered with an error"
    );
    for (platform, answer) in [
        ("ios", "hello"),
        ("eos", "{ not json }"),
        ("junos", "Local Interface  Parent"),
    ] {
        let why = refused(platform, Discovery::Lldp, answer);
        assert!(why.contains("does not read"), "{platform}: {why}");
    }
}

/// A neighbour writes its own texts: nothing in them can turn the text
/// around, hide, or fill the list.
#[test]
fn what_a_neighbour_writes_is_made_fit_to_show() {
    let answer = format!(
        "Local Intf: Gi1\nChassis id: 0000.0000.0001\nSystem Name: core\u{202e}1\u{200b}\u{7}\n\
         System Description:\n{}\nTime remaining: 1 seconds\n",
        "x".repeat(5000)
    );
    let found = read("ios", Discovery::Lldp, &answer);
    assert_eq!(found[0].name.as_deref(), Some("core1"));
    assert!(found[0].description.as_deref().unwrap().chars().count() <= 601);
    let many = "----------------\nLocal Intf: Gi1\nChassis id: 0000.0000.0001\n".repeat(10_000);
    assert_eq!(
        read("ios", Discovery::Lldp, &many).len(),
        neighbours::MAX_NEIGHBOURS
    );
}

/// A neighbour writes its description, several lines of it: whatever they
/// say, they are no other neighbour and give it no address.
#[test]
fn a_neighbour_cannot_write_another_into_the_list() {
    const LLDP: &str = "\
Local Intf: Gi9
Chassis id: dead.beef.0001
System Name: fake-core
Management Addresses:
    IP: 203.0.113.66
";
    const CDP: &str = "\
Device ID: fake-core
Entry address(es):
  IP address: 203.0.113.66
Interface: GigabitEthernet9,  Port ID (outgoing port): Ethernet1
";
    const DASHES: &str = "------------------------------------------------\n";
    for (about, device, from, end, written) in [
        (
            Discovery::Lldp,
            IOS_LLDP,
            "Arista Networks EOS",
            "Time remaining: 1 seconds",
            LLDP,
        ),
        (
            Discovery::Cdp,
            IOS_CDP,
            "Cisco IOS Software",
            "advertisement version: 2",
            CDP,
        ),
    ] {
        let as_told = read("ios", about, device);
        for before in ["", "\n"] {
            let evil = format!("Evil OS\n{end}\n{before}{written}\n{from}");
            let found = read("ios", about, &device.replacen(from, &evil, 1));
            assert_eq!(found.len(), 2, "{found:?}");
            for (found, told) in found.iter().zip(&as_told) {
                assert_eq!(found.name, told.name);
                assert_eq!(found.chassis, told.chassis);
                assert_eq!(found.local_port, told.local_port);
                assert_eq!(found.addresses, told.addresses);
            }
        }
        // It writes the line between two entries as well: the device counts
        // one fewer, and nothing tells which is made up.
        let evil = format!("Evil OS\n{end}\n\n{DASHES}{written}\n{from}");
        let why = refused("ios", about, &device.replacen(from, &evil, 1));
        assert!(why.contains("more neighbours than it counted"), "{why}");
        // A count it writes itself is not the device's.
        let evil = format!("Total entries displayed: 0\n{from}");
        let found = read("ios", about, &device.replacen(from, &evil, 1));
        assert_eq!(found.len(), 2, "{found:?}");
    }
    // NX-OS has no line between two entries.
    let nxos = |description: &str| {
        format!(
            "Chassis id: 5000.00d7.0000\nLocal Port id: Eth1/1\nSystem Name: spine1\n\
             System Description: {description}\nTime remaining: 113 seconds\n\
             Management Address: 10.0.0.1\n\n\nTotal entries displayed: 1\n"
        )
    };
    let fake = "Chassis id: dead.beef.0001\nLocal Port id: Eth1/9\nSystem Name: fake-core\n\
                Management Address: 203.0.113.66";
    let found = read(
        "nxos",
        Discovery::Lldp,
        &nxos(&format!("x\nTime remaining: 1 seconds\n{fake}")),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name.as_deref(), Some("spine1"));
    assert_eq!(found[0].addresses, ["10.0.0.1"]);
    let why = refused(
        "nxos",
        Discovery::Lldp,
        &nxos(&format!("x\nTime remaining: 1 seconds\n\n{fake}")),
    );
    assert!(why.contains("more neighbours than it counted"), "{why}");
}

/// A lab with `core1` on IOS and the other `hosts`, and where its
/// neighbours are kept.
struct Net {
    lab: Lab,
    core: TestSshServer,
    store: NeighbourStore,
}

impl Net {
    async fn new(hosts: &[(&str, &str)]) -> Self {
        let core = TestSshServer::start_device("core1").await;
        core.set_answer("show lldp", IOS_LLDP);
        core.set_answer("show cdp", IOS_CDP);
        let mut files = vec![
            ("Site/_folder.yaml", "credential_profile: lab\n".to_string()),
            ("Site/core1.yaml", host(&core, "ios", "")),
        ];
        files.extend(hosts.iter().map(|(file, text)| (*file, text.to_string())));
        let lab = Lab::new(&files);
        let store = NeighbourStore::new(lab.temp.path().join("neighbours"));
        Self { lab, core, store }
    }

    fn options(&self, by_hand: bool) -> JobOptions {
        JobOptions {
            neighbours: Some(NeighbourSearch {
                store: self.store.clone(),
                by_hand,
            }),
            ..JobOptions::default()
        }
    }

    fn plan(&self) -> JobPlan {
        self.lab.plan(&folder("Site"), &JobStep::Neighbours)
    }

    async fn search(&self) -> support::jobs::Ran {
        let mut plan = self.plan();
        plan.hosts.retain(|host| host.name == "core1");
        run(&support::manager(), plan, self.options(true), WAIT * 3).await
    }

    fn list(&self) -> NeighbourList {
        let searched = self.store.searched(&self.lab.id()).unwrap();
        NeighbourList::of(&self.lab.workspace, &searched)
    }

    fn refresh(&self) -> Option<JobPlan> {
        self.refresh_older_than(0)
    }

    /// The refresh of what was searched more than so many hours ago.
    fn refresh_older_than(&self, hours: u64) -> Option<JobPlan> {
        job::plan_refresh(
            &self.lab.workspace,
            &Profiles::new(&self.lab.store, &self.lab.workspace),
            &self.store.searched(&self.lab.id()).unwrap(),
            std::time::Duration::from_secs(hours * 3600),
            &Approvals::in_memory(),
        )
        .unwrap()
        .map(|(_, plan)| plan)
    }
}

fn core1() -> HostId {
    HostId::new("Site/core1.yaml")
}

#[tokio::test]
async fn a_search_lists_what_is_on_which_port_and_leaves_the_workspace_alone() {
    let net = Net::new(&[
        // Known by its name without the domain, and its address.
        ("Site/leaf1.yaml", "address: 10.0.0.11\nplatform: eos\n"),
        ("Site/frr1.yaml", "address: 10.0.0.77\nplatform: frr\n"),
    ])
    .await;
    let before = files(net.lab.root());
    let content = |net: &Net| {
        files(net.lab.root())
            .iter()
            .filter(|file| !file.ends_with('/'))
            .map(|file| fs::read(net.lab.root().join(file)).unwrap())
            .collect::<Vec<_>>()
    };
    let bytes = content(&net);

    // Pre-flight shows the very commands, and why FRR is not asked.
    let plan = net.plan();
    let shown: Vec<_> = plan.hosts[0]
        .lines
        .iter()
        .filter(|line| line.kind == LineKind::Show)
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        shown,
        ["show lldp neighbors detail", "show cdp neighbors detail"]
    );
    let frr = plan.skipped.iter().find(|h| h.name == "frr1").unwrap();
    assert!(matches!(&frr.reason, SkipReason::NoNeighbours { platform } if platform == "frr"));
    assert!(
        frr.message.contains("neither LLDP nor CDP"),
        "{}",
        frr.message
    );

    let runs = RunStore::new(net.lab.folder("jobs"));
    let mut recorder = runs.begin(&net.lab.id(), &folder("Site"), &plan).unwrap();
    let ran = net.search().await;
    assert_eq!(*ran.state("Site/core1.yaml"), HostState::Done);
    let found = ran.events.iter().find_map(|event| match event {
        JobEvent::Neighbours { host, found } => Some((host.clone(), found.count)),
        _ => None,
    });
    // The two of LLDP, and the Nexus that only CDP told of.
    assert_eq!(found, Some((core1(), 3)));
    for event in &ran.events {
        recorder.record(event).unwrap();
    }
    let kept = recorder.run().host(&core1()).unwrap().neighbours.clone();
    assert_eq!(kept.unwrap().count, 3);

    let list = net.list();
    assert_eq!(list.hosts.len(), 1);
    assert_eq!(list.hosts[0].neighbours, 3);
    assert!(list.hosts[0].answered.is_some());
    let links: Vec<_> = list
        .links
        .iter()
        .map(|link| {
            let device = list.devices.iter().find(|d| d.key == link.device).unwrap();
            (
                link.local_port.as_str(),
                device.name.as_deref(),
                link.port.as_deref(),
                link.heard.clone(),
            )
        })
        .collect();
    assert_eq!(
        links,
        [
            (
                "GigabitEthernet2",
                Some("leaf1.lab.example"),
                Some("Ethernet3"),
                vec![Discovery::Lldp, Discovery::Cdp]
            ),
            ("Gi3", None, Some("eth0"), vec![Discovery::Lldp]),
            (
                "GigabitEthernet4",
                Some("n9k-1"),
                Some("Ethernet1/1"),
                vec![Discovery::Cdp]
            ),
        ]
    );
    let device = |name: Option<&str>| {
        list.devices
            .iter()
            .find(|device| device.name.as_deref() == name)
            .unwrap()
    };
    match &device(Some("leaf1.lab.example")).standing {
        Standing::Known { host } => {
            assert_eq!(host.id.as_str(), "Site/leaf1.yaml");
            assert_eq!(host.evidence, [Evidence::Address, Evidence::Name]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(device(Some("n9k-1")).standing, Standing::Missing);
    assert_eq!(device(Some("n9k-1")).platform.as_deref(), Some("nxos"));
    assert_eq!(device(None).standing, Standing::Missing);

    assert_eq!(files(net.lab.root()), before);
    assert_eq!(content(&net), bytes);
}

#[tokio::test]
async fn one_refused_question_is_told_and_two_fail_the_host_and_keep_the_list() {
    let net = Net::new(&[]).await;
    net.core.set_answer("show cdp", "% CDP is not enabled\n");
    let ran = net.search().await;
    assert_eq!(*ran.state("Site/core1.yaml"), HostState::Done);
    let list = net.list();
    assert_eq!(list.hosts[0].neighbours, 2);
    assert_eq!(list.hosts[0].notes, ["CDP: % CDP is not enabled"]);
    assert_eq!(list.hosts[0].failed, None);

    net.core.set_answer("show lldp", "% LLDP is not enabled\n");
    let ran = net.search().await;
    let why = ran.failure("Site/core1.yaml");
    assert!(why.contains("% LLDP is not enabled"), "{why}");
    let list = net.list();
    assert_eq!(list.hosts[0].neighbours, 2, "the older list stays");
    assert_eq!(list.hosts[0].failed.as_ref().unwrap().reason, why);
}

#[tokio::test]
async fn a_search_needs_somewhere_to_keep_what_it_finds() {
    let net = Net::new(&[]).await;
    assert!(matches!(
        job::start(&support::manager(), net.plan(), JobOptions::default()),
        Err(StartError::NoNeighbourStore)
    ));
    assert_eq!(net.core.logins(), 0);
}

/// What a search found, of one device beside one host.
async fn standing(host: &str) -> Standing {
    let net = Net::new(&[("Site/other.yaml", host)]).await;
    net.search().await;
    let list = net.list();
    let device = list
        .devices
        .iter()
        .find(|device| device.name.as_deref() == Some("leaf1.lab.example"))
        .unwrap();
    device.standing.clone()
}

#[tokio::test]
async fn signs_that_disagree_leave_a_device_uncertain() {
    // The name fits and the address does not.
    match standing("name: LEAF1\naddress: 10.9.9.9\n").await {
        Standing::Uncertain { hosts } => {
            assert_eq!(hosts.len(), 1);
            assert_eq!(hosts[0].evidence, [Evidence::Name]);
            assert_eq!(hosts[0].against, ["the host's address is 10.9.9.9"]);
        }
        other => panic!("{other:?}"),
    }
    // The address fits and the name does not.
    match standing("name: old-switch\naddress: 10.0.0.11\n").await {
        Standing::Uncertain { hosts } => {
            assert_eq!(hosts[0].evidence, [Evidence::Address]);
            assert_eq!(hosts[0].against, ["the host is called old-switch"]);
        }
        other => panic!("{other:?}"),
    }
    // Its name is the host's address, and nothing speaks against it.
    assert!(matches!(
        standing("name: old-switch\naddress: leaf1.lab.example\n").await,
        Standing::Known { .. }
    ));
    // A host of another domain is another host.
    assert_eq!(
        standing("name: leaf1.other.example\naddress: 10.9.9.9\n").await,
        Standing::Missing
    );
    // This computer's own address is a forwarded port's, shared by many.
    assert_eq!(
        standing("name: fwd\naddress: 127.0.0.1\n").await,
        Standing::Missing
    );
}

fn new_host(name: &str, address: &str, platform: Option<&str>) -> NewHost {
    NewHost {
        name: name.into(),
        address: address.into(),
        platform: platform.map(str::to_string),
    }
}

#[test]
fn only_what_was_shown_is_added_and_no_host_is_written_over() {
    let mut lab = Lab::new(&[
        ("New/_folder.yaml", "credential_profile: lab\n".into()),
        ("New/leaf1.yaml", "address: 10.0.0.1\n".into()),
        ("Old/spine1.yaml", "address: 10.0.0.2\n".into()),
    ]);
    let devices = [
        new_host(" spine1 ", "10.0.0.3", Some("arista_eos")),
        new_host("LEAF1", "10.0.0.4", None),
        new_host("a/b", "10.0.0.5", None),
        new_host("no-address", " ", None),
        new_host("flag", "-oProxyCommand=x", None),
        new_host("port", "10.0.0.6:22", None),
        new_host("what", "10.0.0.7", Some("toaster")),
        new_host("spine1", "10.0.0.8", None),
        new_host("spine3", "10.0.0.2", None),
    ];
    let plan = neighbours::plan_add(&lab.workspace, "New", &devices).unwrap();
    assert_eq!(plan.credential_profile.as_deref(), Some("lab"));
    assert_eq!(plan.hosts[0].file, "New/spine1.yaml");
    assert_eq!(plan.hosts[0].platform.as_deref(), Some("eos"));
    assert_eq!(
        plan.hosts[0].warnings,
        ["a host is called spine1 already: Old/spine1.yaml"]
    );
    assert_eq!(
        plan.hosts[8].warnings,
        ["a host has the address 10.0.0.2 already: Old/spine1.yaml"]
    );
    for (at, part) in [
        (1, "in this folder already"),
        (2, "file names cannot contain"),
        (3, "no address"),
        (4, "not a host name"),
        (5, "without the port"),
        (6, "no platform toaster"),
        (7, "another one here"),
    ] {
        let problem = plan.hosts[at].problem.as_deref().unwrap();
        assert!(problem.contains(part), "{problem}");
    }
    let before = files(lab.root());

    // Something else than was shown: nothing is written.
    assert_eq!(
        neighbours::add(&mut lab.workspace, "New", &devices[..1], &plan.digest).unwrap_err(),
        AddError::Changed
    );
    assert_eq!(files(lab.root()), before);

    let report = neighbours::add(&mut lab.workspace, "New", &devices, &plan.digest).unwrap();
    assert_eq!(report.reload_error, None);
    let added: Vec<_> = report
        .hosts
        .iter()
        .filter_map(|host| host.id.as_ref().map(HostId::as_str))
        .collect();
    assert_eq!(added, ["New/spine1.yaml", "New/spine3.yaml"]);
    let text = fs::read_to_string(lab.root().join("New/spine1.yaml")).unwrap();
    assert_eq!(text, "address: 10.0.0.3\nplatform: eos\n");
    assert_eq!(
        fs::read_to_string(lab.root().join("New/leaf1.yaml")).unwrap(),
        "address: 10.0.0.1\n"
    );
    assert_eq!(files(lab.root()).len(), before.len() + 2);
    assert!(lab
        .workspace
        .host(&HostId::new("New/spine1.yaml"))
        .is_some());

    assert_eq!(
        neighbours::plan_add(&lab.workspace, "Gone", &devices).unwrap_err(),
        AddError::NoFolder("Gone".into())
    );
}

#[tokio::test]
async fn the_refresh_asks_only_what_was_searched_by_hand_and_only_the_same_way() {
    let mut net = Net::new(&[]).await;
    assert!(net.refresh().is_none(), "never searched");
    // A run that nobody watched does not count.
    let ran = run(
        &support::manager(),
        net.plan(),
        net.options(false),
        WAIT * 3,
    )
    .await;
    assert_eq!(*ran.state("Site/core1.yaml"), HostState::Done);
    assert!(net.refresh().is_none(), "not by hand");

    net.search().await;
    assert!(net.refresh_older_than(1).is_none(), "it was just asked");
    let plan = net.refresh().expect("it is asked again");
    assert_eq!(plan.hosts.len(), 1);
    let ran = run(&support::manager(), plan, net.options(false), WAIT * 3).await;
    assert_eq!(*ran.state("Site/core1.yaml"), HostState::Done);
    assert!(net.refresh().is_some(), "and again");

    // Somebody sends the host elsewhere, or marks it production.
    let file = net.lab.root().join("Site/core1.yaml");
    let text = fs::read_to_string(&file).unwrap();
    for change in [
        host_at(net.core.port() + 1, "ios", ""),
        text.replace("platform: ios", "platform: eos"),
        format!("{text}environment: production\n"),
    ] {
        fs::write(&file, &change).unwrap();
        net.lab.reload();
        assert!(net.refresh().is_none(), "{change}");
    }
    fs::write(&file, &text).unwrap();
    net.lab.reload();
    assert!(net.refresh().is_some());

    net.store.clear(&net.lab.id()).unwrap();
    assert!(net.refresh().is_none());
    assert_eq!(net.list(), NeighbourList::default());
}

/// A host whose password was refused is not tried again by the refresh, though
/// other hosts were searched since.
#[tokio::test]
async fn a_refused_password_holds_the_refresh() {
    let net = Net::new(&[]).await;
    net.search().await;
    let plan = net.refresh().unwrap();
    let runs = RunStore::new(net.lab.folder("jobs")).with_schedule(REFRESH_TITLE);
    let mut wrong = support::jobs::profile("lab", support::USERNAME);
    wrong.auth = enodix_core::credentials::ProfileAuth::Password {
        password: "changed on the device".into(),
    };
    net.lab.put(wrong);
    let refused = net.refresh().unwrap();
    let mut recorder = runs
        .begin(&net.lab.id(), &folder("Site"), &refused)
        .unwrap();
    let mut job = job::start(&support::manager(), refused, net.options(false)).unwrap();
    while let Some(event) = job.next().await {
        recorder.record(&event).unwrap();
    }
    assert!(recorder.run().schedule.as_deref() == Some(REFRESH_TITLE));
    let held = runs.held_logins(
        &net.lab.id(),
        &folder(""),
        &JobStep::Neighbours,
        &plan.login_profiles(),
        |_| None,
    );
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].profile, "lab");
}

#[tokio::test]
async fn what_is_kept_follows_a_host_that_moves() {
    let net = Net::new(&[]).await;
    net.search().await;
    let id = net.lab.id();
    let to = HostId::new("Site/core-1.yaml");
    let moves = [HostMove {
        from: core1(),
        to: to.clone(),
    }];
    net.store.move_hosts(&id, &moves).unwrap();
    let kept = net.store.searched(&id).unwrap();
    assert_eq!(kept.keys().collect::<Vec<_>>(), [&to]);

    // A damaged list says so, and the next search starts it again.
    let file = net.store.folder().join(format!("{id}.json"));
    fs::write(&file, "{").unwrap();
    let why = net.store.searched(&id).unwrap_err().to_string();
    assert!(why.contains("damaged"), "{why}");
    net.search().await;
    assert_eq!(net.list().hosts.len(), 1);
    // One of a newer version stays as it is.
    fs::write(&file, r#"{"format": 99}"#).unwrap();
    let ran = net.search().await;
    let why = ran.failure("Site/core1.yaml");
    assert!(why.contains("newer version"), "{why}");
    assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"format": 99}"#);
}

/// However many lines an entry has, each is looked at once.
#[test]
fn an_answer_with_one_endless_entry_is_read_quickly() {
    let answer = "Local Intf: Gi1\n\nChassis id: 0000.0000.0001\n".repeat(200_000);
    let begun = std::time::Instant::now();
    let _ = neighbours::read(&asked("ios", Discovery::Lldp), &answer);
    assert!(begun.elapsed() < std::time::Duration::from_secs(20));
}
