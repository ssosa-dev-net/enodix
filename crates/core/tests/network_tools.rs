//! The network tools (#685): the subnet calculator, the MAC vendor lookup,
//! and ping and traceroute, which here only ever go to this computer.

use std::fs;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use enodix_core::nettools::mac::{self, MacAddress};
use enodix_core::nettools::probe::{Answer, Family, Probe, ProbeEvent, ProbeRequest, Probes};
use enodix_core::nettools::{host_target, subnet, HostTarget};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

/// Longer than any run here takes on a busy computer.
const LONG: Duration = Duration::from_secs(60);

// The subnet calculator.

#[test]
fn a_network_is_worked_out_from_any_address_in_it() {
    let found = subnet::describe("10.1.2.77/26").unwrap();
    assert_eq!(found.cidr, "10.1.2.64/26");
    assert_eq!(found.address.to_string(), "10.1.2.77");
    assert_eq!(found.mask.unwrap().to_string(), "255.255.255.192");
    assert_eq!(found.wildcard.unwrap().to_string(), "0.0.0.63");
    assert_eq!(found.broadcast.unwrap().to_string(), "10.1.2.127");
    assert_eq!(found.first.to_string(), "10.1.2.65");
    assert_eq!(found.last.to_string(), "10.1.2.126");
    assert_eq!((&*found.usable, &*found.total), ("62", "64"));
    assert_eq!(found.purpose.unwrap(), "Private (RFC 1918)");
}

#[test]
fn a_mask_or_a_wildcard_says_the_size_as_well_as_a_prefix() {
    for text in [
        "192.0.2.9/24",
        " 192.0.2.9  255.255.255.0 ",
        "192.0.2.9/255.255.255.0",
        "192.0.2.9 0.0.0.255",
        "192.0.2.9 /24",
    ] {
        assert_eq!(
            subnet::describe(text).unwrap().cidr,
            "192.0.2.0/24",
            "{text}"
        );
    }
    assert_eq!(subnet::describe("1.2.3.4 0.0.0.0").unwrap().prefix, 0);
    assert_eq!(
        subnet::describe("1.2.3.4 255.255.255.255").unwrap().prefix,
        32
    );
}

#[test]
fn the_smallest_and_largest_networks_have_the_addresses_they_have() {
    let usable = |text| {
        let found = subnet::describe(text).unwrap();
        (
            found.first.to_string(),
            found.last.to_string(),
            found.usable,
            found.broadcast.is_some(),
        )
    };
    // RFC 3021: both ends of a point-to-point link.
    assert_eq!(
        usable("10.0.0.4/31"),
        ("10.0.0.4".into(), "10.0.0.5".into(), "2".into(), false)
    );
    assert_eq!(
        usable("10.0.0.4/32"),
        ("10.0.0.4".into(), "10.0.0.4".into(), "1".into(), false)
    );
    assert_eq!(
        usable("0.0.0.0/0"),
        (
            "0.0.0.1".into(),
            "255.255.255.254".into(),
            "4294967294".into(),
            true
        )
    );
    let ends = "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff";
    assert_eq!(
        usable("::/0"),
        (
            "::".into(),
            ends.into(),
            "340282366920938463463374607431768211456".into(),
            false
        )
    );
}

#[test]
fn an_ipv6_network_has_no_mask_and_no_broadcast() {
    let found = subnet::describe("2001:db8:1:2:3::4/64").unwrap();
    assert_eq!(found.cidr, "2001:db8:1:2::/64");
    assert_eq!(found.total, "18446744073709551616");
    assert_eq!(found.last.to_string(), "2001:db8:1:2:ffff:ffff:ffff:ffff");
    assert_eq!(
        (found.mask, found.wildcard, found.broadcast),
        (None, None, None)
    );
    assert_eq!(found.purpose.unwrap(), "For documentation (RFC 3849)");
}

#[test]
fn what_is_no_network_is_refused_with_what_to_type() {
    for (text, why) in [
        ("", "Type a network"),
        ("10.1.2.3", "Add the size"),
        ("2001:db8::1", "such as /64."),
        ("10.1.2/24", "not an IP address"),
        ("10.1.2.3/33", "from 0 to 32"),
        ("10.1.2.3/+24", "no prefix length"),
        ("::1/129", "from 0 to 128"),
        ("10.1.2.3 255.0.255.0", "is no mask"),
        ("2001:db8:: 255.255.255.0", "not a mask"),
        ("10.0.0.0/8 10.0.0.1", "more than an address"),
    ] {
        let refused = subnet::describe(text).unwrap_err();
        assert!(refused.contains(why), "{text}: {refused}");
    }
}

#[test]
fn a_network_splits_into_smaller_ones() {
    let split = subnet::split("10.1.2.9/24", 26).unwrap();
    assert_eq!((&*split.count, split.more), ("4", false));
    let networks: Vec<_> = split.networks.iter().map(|part| &*part.cidr).collect();
    assert_eq!(
        networks,
        [
            "10.1.2.0/26",
            "10.1.2.64/26",
            "10.1.2.128/26",
            "10.1.2.192/26"
        ]
    );
    assert_eq!(split.networks[3].first.to_string(), "10.1.2.193");
    assert_eq!(
        split.networks[3].broadcast.unwrap().to_string(),
        "10.1.2.255"
    );

    // Itself, and far more than are listed.
    assert_eq!(subnet::split("10.1.2.9/24", 24).unwrap().networks.len(), 1);
    assert_eq!(subnet::split("::/0", 0).unwrap().networks[0].cidr, "::/0");
    let many = subnet::split("2001:db8::/32", 64).unwrap();
    assert_eq!((&*many.count, many.more), ("4294967296", true));
    assert_eq!(many.networks.len(), subnet::MAX_LISTED);
    assert_eq!(many.networks[255].cidr, "2001:db8:0:ff::/64");
    let all = subnet::split("::/0", 128).unwrap();
    assert_eq!(all.count, "340282366920938463463374607431768211456");
    assert!(!subnet::split("10.0.0.0/16", 24).unwrap().more);

    let refused = subnet::split("10.1.2.0/24", 23).unwrap_err();
    assert!(refused.contains("from /24 to /32"), "{refused}");
}

// The MAC vendor lookup.

fn one(text: &str) -> MacAddress {
    let mut answer = mac::look_up(text).unwrap();
    assert_eq!(answer.addresses.len(), 1, "{text}");
    answer.addresses.remove(0)
}

#[test]
fn a_mac_address_is_read_however_it_is_written() {
    for text in [
        "00:00:0c:12:34:56",
        "00-00-0C-12-34-56",
        "0000.0c12.3456",
        "0000-0c12-3456",
        "00000c-123456",
        "00000C123456",
        "0:0:c:12:34:56",
        "00 00 0c 12 34 56",
        "  0000.0c12.3456, ",
    ] {
        let found = one(text);
        assert_eq!(found.colon, "00:00:0c:12:34:56", "{text}");
        assert_eq!(found.hyphen.as_deref(), Some("00-00-0C-12-34-56"));
        assert_eq!(found.dotted.as_deref(), Some("0000.0c12.3456"));
        assert_eq!(found.vendor.as_deref(), Some("Cisco Systems, Inc"));
        assert_eq!(found.note, None);
    }
}

#[test]
fn the_start_of_an_address_is_enough_by_itself() {
    let found = one("00:00:0C");
    assert_eq!(found.colon, "00:00:0c");
    assert_eq!(found.vendor.as_deref(), Some("Cisco Systems, Inc"));
    assert_eq!((found.hyphen, found.dotted), (None, None));
    assert_eq!(one("0000.0c1").colon, "00:00:0c:1");
    for text in [
        "",
        "  ",
        "00:0c",
        "router1",
        "2001:0db8:0001::/48",
        "10.1.2.3",
        "zz:zz:zz:zz:zz:zz",
    ] {
        mac::look_up(text).unwrap_err();
    }
}

#[test]
fn the_smallest_registered_block_names_the_maker() {
    // 8C-1F-64 is shared out in blocks of 36 bits.
    let small = one("8c:1f:64:af:a0:01");
    assert_eq!(
        small.vendor.as_deref(),
        Some("DATA ELECTRONIC DEVICES, INC")
    );
    // C8-5C-E2 in blocks of 28.
    let medium = one("c8:5c:e2:70:00:01");
    assert_eq!(
        medium.vendor.as_deref(),
        Some("SYNERGY SYSTEMS AND SOLUTIONS")
    );
}

#[test]
fn every_address_of_a_devices_table_is_found_once() {
    let answer = mac::look_up(
        "Vlan    Mac Address       Type        Ports\n\
         ----    -----------       --------    -----\n\
         \x20 10    0000.0c12.3456    DYNAMIC     Gi1/0/1\n\
         \x20 10    0000.0c12.3456    DYNAMIC     Po1\n\
         \x20 20    3c22.fb00.0001    DYNAMIC     Te1/1/4\n\
         Internet  10.1.2.3   12   0200.5e10.0001  ARPA  Vlan10\n\
         2026-12-26 123456789012 packets, fe80::1\n",
    )
    .unwrap();
    let found: Vec<_> = answer
        .addresses
        .iter()
        .map(|found| found.dotted.as_deref().unwrap())
        .collect();
    assert_eq!(
        found,
        ["0000.0c12.3456", "3c22.fb00.0001", "0200.5e10.0001"]
    );
    assert_eq!(answer.addresses[1].vendor.as_deref(), Some("Apple, Inc."));
    assert!(!answer.more);
    // The day the list was made is a day.
    assert_eq!(answer.list_date.len(), 10, "{}", answer.list_date);

    let long: String = (0..=mac::MAX_ADDRESSES)
        .map(|number| format!("0000.0c00.{number:04x}\n"))
        .collect();
    let answer = mac::look_up(&long).unwrap();
    assert_eq!(answer.addresses.len(), mac::MAX_ADDRESSES);
    assert!(answer.more);
}

#[test]
fn an_address_no_maker_gave_says_what_it_is() {
    for (text, note) in [
        ("ff:ff:ff:ff:ff:ff", "Broadcast"),
        ("01:00:5e:00:00:05", "IPv4 multicast"),
        ("33:33:00:00:00:01", "IPv6 multicast"),
        ("01:80:c2:00:00:0e", "LLDP"),
        ("0100.0ccc.cccc", "CDP"),
        ("0000.5e00.010a", "VRRP group 10 (IPv4)"),
        ("0000.0c07.ac05", "HSRP group 5"),
        ("0000.0c9f.f123", "HSRP version 2 group 291 (IPv4)"),
        ("0005.73a0.0123", "HSRP version 2 group 291 (IPv6)"),
        ("da:a1:19:00:00:01", "Set by software"),
    ] {
        let found = one(text).note.unwrap_or_default();
        assert!(found.contains(note), "{text}: {found}");
    }
    // Registered long ago, though its bits say that no maker gave it.
    let old = one("aa-00-04-00-01-02");
    assert!(old.vendor.is_some() && old.note.is_none(), "{old:?}");
}

// What a ping of a workspace host means.

fn target(files: &[(&str, &str)], host: &str) -> HostTarget {
    let temp = TempDir::new().unwrap();
    for (path, text) in files {
        let file = temp.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    host_target(&workspace, &HostId::new(host)).unwrap()
}

#[test]
fn a_host_reached_straight_is_pinged_without_a_warning() {
    let direct = HostTarget {
        address: "10.0.0.1".into(),
        warning: None,
    };
    let folder = "proxy: socks5://proxy:1080\n";
    for (settings, host) in [
        ("", "address: 10.0.0.1\n"),
        ("", "address: 10.0.0.1\nprotocol: telnet\n"),
        // The folder's proxy, turned off for the host.
        (folder, "address: 10.0.0.1\nproxy: 'off'\n"),
        // The bastion of its own folder.
        ("jump_host: site/r1.yaml\n", "address: 10.0.0.1\n"),
    ] {
        let files = [("site/_folder.yaml", settings), ("site/r1.yaml", host)];
        assert_eq!(target(&files, "site/r1.yaml"), direct, "{settings}{host}");
    }
}

#[test]
fn a_host_reached_another_way_warns_first() {
    let jump = ("jump.yaml", "name: bastion\naddress: 10.0.0.9\n");
    for (host, says) in [
        ("jump_host: jump.yaml\n", "through the jump host bastion"),
        ("proxy: socks5://proxy:1080\n", "through a proxy"),
        ("proxy_command: relay %h %p\n", "through a proxy command"),
        ("protocol: serial\n", "over its serial console"),
        ("jump_host: gone.yaml\n", "cannot be worked out"),
    ] {
        let text = format!("name: r1\naddress: 10.0.0.1\n{host}");
        let found = target(&[jump, ("r1.yaml", &text)], "r1.yaml");
        let warning = found.warning.expect(host);
        assert!(warning.contains(says), "{host}: {warning}");
        assert!(
            warning.contains("straight to 10.0.0.1") && warning.contains("says little about r1"),
            "{warning}"
        );
        assert_eq!(found.address, "10.0.0.1");
    }
}

// Ping and traceroute.

fn request(target: &str, probe: Probe) -> ProbeRequest {
    ProbeRequest {
        target: target.into(),
        family: Family::Any,
        probe,
    }
}

fn started(probes: &Probes, request: ProbeRequest) -> (u64, Receiver<ProbeEvent>) {
    let (tell, events) = channel();
    let id = probes
        .start(request, move |event| tell.send(event).is_ok())
        .unwrap();
    (id, events)
}

/// Every event of a run, to its last.
fn run(request: ProbeRequest) -> Vec<ProbeEvent> {
    let (_, events) = started(&Probes::default(), request);
    let mut all = Vec::new();
    while !matches!(all.last(), Some(ProbeEvent::Finished { .. })) {
        all.push(events.recv_timeout(LONG).expect("the run goes on"));
    }
    // Nothing follows: the run lets its listener go.
    assert!(events.recv_timeout(LONG).is_err());
    all
}

fn ending(events: &[ProbeEvent]) -> (bool, &str) {
    match events.last() {
        Some(ProbeEvent::Finished { failed, summary }) => (*failed, summary),
        other => panic!("not over: {other:?}"),
    }
}

/// Whether this computer lets the tests ping: Linux may not (a container
/// often does not), and the tool must then say how to allow it.
fn may_ping() -> bool {
    if !cfg!(target_os = "linux") {
        return cfg!(windows);
    }
    let last = run(request("127.0.0.1", Probe::Ping { count: Some(1) }));
    let (failed, summary) = ending(&last);
    if failed {
        assert!(summary.contains("net.ipv4.ping_group_range"), "{summary}");
        assert_eq!(last.len(), 1, "nothing was sent: {last:?}");
    }
    !failed
}

/// Whether this computer has IPv6 at all (a container may not).
fn has_ipv6() -> bool {
    std::net::UdpSocket::bind("[::1]:0").is_ok()
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn this_computer_answers_its_pings() {
    if !may_ping() {
        return;
    }
    let mut targets = vec!["127.0.0.1"];
    if has_ipv6() {
        targets.extend(["::1", "[::1]"]);
    }
    for target in targets {
        let events = run(request(target, Probe::Ping { count: Some(2) }));
        let address = target.trim_matches(['[', ']']);
        assert_eq!(
            events[0],
            ProbeEvent::Started {
                address: address.into(),
                note: None
            }
        );
        let pings: Vec<_> = events[1..events.len() - 1]
            .iter()
            .map(|event| match event {
                ProbeEvent::Ping {
                    number,
                    answer: Answer::Reply { from, millis, .. },
                    tally,
                } => {
                    assert_eq!(from, address);
                    assert!(*millis >= 0.0);
                    (*number, tally.sent, tally.received, tally.lost_percent)
                }
                other => panic!("{target}: {other:?}"),
            })
            .collect();
        assert_eq!(pings, [(1, 1, 1, 0), (2, 2, 2, 0)]);
        assert_eq!(
            ending(&events),
            (false, &*format!("{address} answered every ping."))
        );
    }
}

/// Works on every Linux, allowed to ping or not.
///
/// Without leave to ping, each try goes to a UDP port of its own, and nobody
/// answers for a port that a program has open. Those ports are among the ones
/// Linux hands to any program that asks for one, another test too: one try
/// may go unanswered.
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn this_computer_is_one_hop_away() {
    let may_ping = may_ping();
    let mut targets = vec!["127.0.0.1"];
    if has_ipv6() {
        targets.push("::1");
    }
    for target in targets {
        let events = run(request(target, Probe::Trace));
        let ProbeEvent::Started { note, .. } = &events[0] else {
            panic!("{events:?}");
        };
        assert_eq!(note.is_some(), !may_ping, "{note:?}");
        let mut unanswered = 0;
        for (at, event) in events[1..events.len() - 1].iter().enumerate() {
            let ProbeEvent::Hop {
                hop: 1,
                attempt,
                answer,
            } = event
            else {
                panic!("{event:?}");
            };
            assert_eq!(usize::from(*attempt), at + 1);
            match answer {
                Answer::Reply { from, .. } => assert_eq!(from, target),
                Answer::Silent if !may_ping => unanswered += 1,
                _ => panic!("{event:?}"),
            }
        }
        assert!(unanswered <= 1, "{events:?}");
        assert_eq!(events.len(), 5);
        assert_eq!(
            ending(&events),
            (false, &*format!("Reached {target} in 1 hop."))
        );
    }
}

/// A program on the target that has one of the ports open costs that try its
/// answer, not the traceroute its end.
#[test]
#[cfg(target_os = "linux")]
fn a_traceroute_gets_there_past_a_port_in_use() {
    if may_ping() {
        return;
    }
    // The second try's. In use already does as well.
    let _held = std::net::UdpSocket::bind("127.0.0.1:33436");
    let events = run(request("127.0.0.1", Probe::Trace));
    assert_eq!(
        events[2],
        ProbeEvent::Hop {
            hop: 1,
            attempt: 2,
            answer: Answer::Silent
        }
    );
    assert_eq!(ending(&events), (false, "Reached 127.0.0.1 in 1 hop."));
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn a_ping_until_stopped_ends_when_told_to() {
    if !may_ping() {
        return;
    }
    let probes = Probes::default();
    let (id, events) = started(&probes, request("127.0.0.1", Probe::Ping { count: None }));
    for _ in 0..3 {
        events.recv_timeout(LONG).unwrap();
    }
    assert_eq!(probes.count(), 1);
    probes.stop(id);
    assert_eq!(probes.count(), 0);
    // What was told before the stop, then its end, then nothing.
    let rest: Vec<_> = events.iter().collect();
    assert_eq!(ending(&rest), (false, "Stopped."));
    probes.stop(id);
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn a_run_nobody_listens_to_ends_by_itself() {
    if !may_ping() {
        return;
    }
    let probes = Probes::default();
    let (tell, told) = channel();
    let mut heard = 0;
    probes
        .start(
            request("127.0.0.1", Probe::Ping { count: None }),
            move |_| {
                heard += 1;
                let _ = tell.send(heard);
                heard < 2
            },
        )
        .unwrap();
    assert_eq!(told.iter().last(), Some(2));
}

#[test]
fn an_address_of_the_other_kind_is_said_to_be_none() {
    let v6_only = ProbeRequest {
        family: Family::V4,
        ..request("::1", Probe::Trace)
    };
    assert_eq!(ending(&run(v6_only)), (true, "::1 has no IPv4 address."));
}

#[cfg(target_os = "linux")]
#[test]
fn a_broadcast_address_is_not_blamed_on_a_firewall() {
    let events = run(request("127.255.255.255", Probe::Trace));
    let (failed, summary) = ending(&events);
    assert!(failed && summary.contains("broadcast address"), "{summary}");
}

#[test]
fn what_is_no_target_starts_nothing() {
    let probes = Probes::default();
    let once = Probe::Ping { count: Some(1) };
    for (target, probe) in [
        ("", once),
        ("  ", once),
        ("10.0.0.1 10.0.0.2", once),
        ("10.0.0.0/24", once),
        ("127.0.0.1", Probe::Ping { count: Some(0) }),
        (
            "127.0.0.1",
            Probe::Ping {
                count: Some(100_000),
            },
        ),
    ] {
        let started = probes.start(request(target, probe), |_| panic!("nothing starts"));
        started.unwrap_err();
    }
    assert_eq!(probes.count(), 0);
}
