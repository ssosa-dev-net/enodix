//! What devices told of their neighbours, beside the hosts of the workspace.
//!
//! Nothing here trusts one sign alone where two disagree: a name that fits
//! with an address that does not, or the other way round, is
//! [`Standing::Uncertain`], and it is for the user to look. Only a device
//! that nothing in the workspace resembles is [`Standing::Missing`].

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::read::natural;
use super::{Discovery, FailedSearch, Neighbour, SearchedHost};
use crate::names;
use crate::workspace::{Folder, Host, HostId, Workspace};

/// A sign that a device is a host of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Evidence {
    /// The device's serial number is the host's.
    Serial,
    /// The host's address is one of the device's.
    Address,
    /// One name, with or without its domain.
    Name,
}

/// A host that a device may be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Likely {
    pub id: HostId,
    pub name: String,
    pub evidence: Vec<Evidence>,
    /// What speaks against it, in words; empty if nothing does.
    pub against: Vec<String>,
}

/// Whether the workspace has a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Standing {
    Known {
        host: Likely,
    },
    /// It may be one of these hosts, and the signs do not settle it.
    Uncertain {
        hosts: Vec<Likely>,
    },
    Missing,
}

/// A device that hosts told of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Names it in this list, and in the next one as long as the devices
    /// tell the same of it.
    pub key: String,
    pub name: Option<String>,
    pub chassis: Option<String>,
    pub serial: Option<String>,
    pub hardware: Option<String>,
    pub description: Option<String>,
    pub addresses: Vec<String>,
    pub capabilities: Vec<String>,
    /// A platform of the workspace that its description points to.
    pub platform: Option<String>,
    pub standing: Standing,
}

/// One end of a cable, as the host at that end told of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub host: HostId,
    pub local_port: String,
    /// The [`Device::key`] of what is at the other end.
    pub device: String,
    pub port: Option<String>,
    pub port_description: Option<String>,
    pub heard: Vec<Discovery>,
}

/// A host whose neighbours were asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedHost {
    pub id: HostId,
    pub name: String,
    /// When it last told of its neighbours; `None` if it never did.
    pub answered: Option<String>,
    pub neighbours: usize,
    /// What it did not answer, and why.
    pub notes: Vec<String>,
    /// The last search, if that failed: what is listed is older.
    pub failed: Option<FailedSearch>,
}

/// The neighbours of the hosts that were asked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeighbourList {
    pub hosts: Vec<ListedHost>,
    pub links: Vec<Link>,
    pub devices: Vec<Device>,
}

/// Whether `a` and `b` name one device: the same name, or one of them is
/// the other without its domain. Two names with two domains are two
/// devices.
pub(super) fn one_device_name(a: &str, b: &str) -> bool {
    let (a, b) = (name_key(a), name_key(b));
    a == b
        || (short(&a).is_some_and(|short| short == b) || short(&b).is_some_and(|short| short == a))
}

fn name_key(name: &str) -> String {
    names::trimmed_key(name.trim().trim_end_matches('.'))
}

/// The first label of a name that has a domain. An address has none.
fn short(key: &str) -> Option<&str> {
    if key.parse::<IpAddr>().is_ok() {
        return None;
    }
    key.split_once('.')
        .map(|(short, _)| short)
        .filter(|short| !short.is_empty())
}

/// A chassis id however it is written: `5000.00d7.0000`,
/// `50:00:00:d7:00:00`.
fn chassis_key(chassis: &str) -> String {
    let bare: String = chassis
        .chars()
        .filter(|c| !matches!(c, ':' | '.' | '-' | ' '))
        .collect();
    if bare.len() == 12 && bare.chars().all(|c| c.is_ascii_hexdigit()) {
        return bare.to_lowercase();
    }
    names::trimmed_key(chassis)
}

/// Names that devices have before anybody gave them one: they say nothing.
fn factory_name(key: &str) -> bool {
    matches!(
        short(key).unwrap_or(key),
        "router" | "switch" | "localhost" | "sonic" | "amnesiac" | "host" | "ap" | "none"
    )
}

fn serial_key(serial: &str) -> Option<String> {
    let key = names::trimmed_key(serial);
    (key.len() >= 5).then_some(key)
}

/// A device as put together from what several hosts told of it.
#[derive(Default)]
struct Gathered {
    neighbour: Neighbour,
    chassis: Option<String>,
}

impl Gathered {
    fn of(entry: &Neighbour) -> Self {
        Self {
            neighbour: Neighbour {
                local_port: String::new(),
                port: None,
                port_description: None,
                ..entry.clone()
            },
            chassis: entry.chassis.as_deref().map(chassis_key),
        }
    }

    /// Whether `entry`, which has no chassis id of its own (CDP), can be
    /// this device, whose name it has: nothing it says is contradicted.
    fn may_be(&self, entry: &Neighbour) -> bool {
        let known = &self.neighbour;
        let serials = match (&known.serial, &entry.serial) {
            (Some(a), Some(b)) => names::same_trimmed_name(a, b),
            _ => true,
        };
        serials
            && (known.addresses.is_empty()
                || entry.addresses.is_empty()
                || entry.addresses.iter().any(|a| known.addresses.contains(a)))
    }

    fn take(&mut self, entry: &Neighbour) {
        let known = &mut self.neighbour;
        for (have, new) in [
            (&mut known.name, &entry.name),
            (&mut known.chassis, &entry.chassis),
            (&mut known.serial, &entry.serial),
            (&mut known.hardware, &entry.hardware),
            (&mut known.description, &entry.description),
        ] {
            if have.is_none() {
                have.clone_from(new);
            }
        }
        for address in &entry.addresses {
            if !known.addresses.contains(address) && known.addresses.len() < 16 {
                known.addresses.push(address.clone());
            }
        }
        if known.capabilities.is_empty() {
            known.capabilities.clone_from(&entry.capabilities);
        }
    }

    fn key(&self) -> String {
        let known = &self.neighbour;
        let mut hash = Sha256::new();
        let name = known.name.as_deref().map(name_key);
        for part in [
            self.chassis.as_deref(),
            // A chassis id is enough: the name can change.
            name.as_deref().filter(|_| self.chassis.is_none()),
            known.serial.as_deref().filter(|_| self.chassis.is_none()),
            known
                .addresses
                .first()
                .map(String::as_str)
                .filter(|_| self.chassis.is_none()),
        ] {
            hash.update(part.unwrap_or_default().as_bytes());
            hash.update([0]);
        }
        hash.finalize()
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// Puts what hosts told of into devices: one chassis id is one device; an
/// entry without one belongs to the device of that name, if there is just
/// one that it can be. Returns the devices, and the one of each entry.
fn gather(entries: &[&Neighbour]) -> (Vec<Gathered>, Vec<usize>) {
    let mut devices: Vec<Gathered> = Vec::new();
    let mut of_entry = vec![0; entries.len()];
    let mut by_chassis: HashMap<String, usize> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, entry) in entries.iter().enumerate() {
        let Some(chassis) = entry.chassis.as_deref().map(chassis_key) else {
            continue;
        };
        let device = *by_chassis.entry(chassis).or_insert_with(|| {
            devices.push(Gathered::of(entry));
            devices.len() - 1
        });
        devices[device].take(entry);
        of_entry[at] = device;
    }
    for (at, device) in devices.iter().enumerate() {
        if let Some(name) = &device.neighbour.name {
            by_name.entry(name_key(name)).or_default().push(at);
        }
    }
    for (at, entry) in entries.iter().enumerate() {
        if entry.chassis.is_some() {
            continue;
        }
        let name = entry.name.as_deref().map(name_key).unwrap_or_default();
        let same = by_name.entry(name).or_default();
        let can: Vec<usize> = same
            .iter()
            .copied()
            .filter(|device| devices[*device].may_be(entry))
            .collect();
        of_entry[at] = match can[..] {
            [device] => {
                devices[device].take(entry);
                device
            }
            _ => {
                devices.push(Gathered::of(entry));
                same.push(devices.len() - 1);
                devices.len() - 1
            }
        };
    }
    (devices, of_entry)
}

/// The hosts of a workspace by what a device can be known by.
struct Hosts<'a> {
    all: Vec<&'a Host>,
    names: HashMap<String, Vec<usize>>,
    /// By the first label of a name that has a domain.
    shorts: HashMap<String, Vec<usize>>,
    addresses: HashMap<IpAddr, Vec<usize>>,
    serials: HashMap<String, Vec<usize>>,
}

/// The host's address as an IP address, unless that is this computer's own:
/// many hosts behind forwarded ports share it.
fn host_ip(host: &Host) -> Option<IpAddr> {
    let address = host.address.trim().parse::<IpAddr>().ok()?;
    (!address.is_loopback()).then_some(address)
}

/// What a host is called: its name, and its address where that is a name.
fn host_names(host: &Host) -> Vec<String> {
    let mut names = vec![name_key(&host.name)];
    if host.address.trim().parse::<IpAddr>().is_err() {
        let address = name_key(&host.address);
        if !names.contains(&address) {
            names.push(address);
        }
    }
    names.retain(|name| !name.is_empty());
    names
}

impl<'a> Hosts<'a> {
    fn of(tree: &'a Folder) -> Self {
        let mut hosts = Self {
            all: Vec::new(),
            names: HashMap::new(),
            shorts: HashMap::new(),
            addresses: HashMap::new(),
            serials: HashMap::new(),
        };
        let mut folders = vec![tree];
        while let Some(folder) = folders.pop() {
            folders.extend(&folder.folders);
            hosts.all.extend(&folder.hosts);
        }
        for (at, host) in hosts.all.iter().enumerate() {
            for name in host_names(host) {
                if let Some(short) = short(&name) {
                    hosts.shorts.entry(short.to_string()).or_default().push(at);
                }
                hosts.names.entry(name).or_default().push(at);
            }
            if let Some(address) = host_ip(host) {
                hosts.addresses.entry(address).or_default().push(at);
            }
            if let Some(serial) = host.serial_number.as_deref().and_then(serial_key) {
                hosts.serials.entry(serial).or_default().push(at);
            }
        }
        hosts
    }

    fn standing(&self, device: &Neighbour) -> Standing {
        let mut signs: BTreeMap<usize, Vec<Evidence>> = BTreeMap::new();
        let mut sign = |found: Option<&Vec<usize>>, evidence: Evidence| {
            for at in found.into_iter().flatten() {
                let signs = signs.entry(*at).or_default();
                if !signs.contains(&evidence) {
                    signs.push(evidence);
                }
            }
        };
        // Some devices give their serial number as their chassis id.
        for serial in [&device.serial, &device.chassis].into_iter().flatten() {
            if let Some(key) = serial_key(serial) {
                sign(self.serials.get(&key), Evidence::Serial);
            }
        }
        let addresses: Vec<IpAddr> = device
            .addresses
            .iter()
            .filter_map(|address| address.parse().ok())
            .collect();
        for address in &addresses {
            sign(self.addresses.get(address), Evidence::Address);
        }
        let name = device.name.as_deref().map(name_key);
        if let Some(name) = &name {
            sign(self.names.get(name), Evidence::Name);
            match short(name) {
                Some(short) => sign(self.names.get(short), Evidence::Name),
                None => sign(self.shorts.get(name), Evidence::Name),
            }
        }

        let named = name.as_deref().is_some_and(|name| !factory_name(name));
        let mut sure = Vec::new();
        let mut maybe = Vec::new();
        for (at, evidence) in signs {
            let host = self.all[at];
            let has = |sign| evidence.contains(&sign);
            let mut against = Vec::new();
            if let (Some(theirs), Some(ours)) = (
                device.serial.as_deref().and_then(serial_key),
                host.serial_number.as_deref().and_then(serial_key),
            ) {
                if theirs != ours {
                    against.push(format!(
                        "the host's serial number is {}",
                        host.serial_number.as_deref().unwrap_or_default().trim()
                    ));
                }
            }
            if !has(Evidence::Address) && !addresses.is_empty() && host_ip(host).is_some() {
                against.push(format!("the host's address is {}", host.address.trim()));
            }
            if !has(Evidence::Name) && named {
                against.push(format!("the host is called {}", host.name));
            }
            let settled = has(Evidence::Serial)
                || (against.is_empty()
                    && (has(Evidence::Address) || (has(Evidence::Name) && named)));
            let likely = Likely {
                id: host.id.clone(),
                name: host.name.clone(),
                evidence,
                against,
            };
            if settled {
                sure.push(likely);
            } else {
                maybe.push(likely);
            }
        }
        if sure.len() == 1 {
            return Standing::Known {
                host: sure.remove(0),
            };
        }
        sure.extend(maybe);
        if sure.is_empty() {
            return Standing::Missing;
        }
        sure.sort_by_key(|likely| std::cmp::Reverse(likely.evidence.len()));
        sure.truncate(10);
        Standing::Uncertain { hosts: sure }
    }
}

/// The platform that a description points to, by its built-in name.
fn platform_of(device: &Neighbour) -> Option<&'static str> {
    let text = format!(
        "{} {}",
        device.description.as_deref().unwrap_or_default(),
        device.hardware.as_deref().unwrap_or_default()
    )
    .to_lowercase();
    // `NX-OS` first: it says Cisco too.
    [
        ("nx-os", "nxos"),
        ("ios xr", "iosxr"),
        ("ios-xr", "iosxr"),
        ("cisco ios", "ios"),
        ("arista", "eos"),
        ("junos", "junos"),
        ("juniper", "junos"),
        ("srlinux", "srlinux"),
        ("sr linux", "srlinux"),
    ]
    .iter()
    .find(|(said, _)| text.contains(said))
    .map(|(_, platform)| *platform)
}

impl NeighbourList {
    /// What the hosts in `searched` told of, beside `workspace` as it is
    /// now. A host that the workspace no longer has is left out.
    pub fn of(workspace: &Workspace, searched: &BTreeMap<HostId, SearchedHost>) -> Self {
        let mut hosts = Vec::new();
        let mut told: Vec<(&HostId, &Neighbour)> = Vec::new();
        for (id, searched) in searched {
            let Some(host) = workspace.host(id) else {
                continue;
            };
            let answered = searched.answered.as_ref();
            let neighbours = answered.map_or(&[][..], |answered| &answered.neighbours);
            hosts.push(ListedHost {
                id: id.clone(),
                name: host.name.clone(),
                answered: answered.map(|answered| answered.at.clone()),
                neighbours: neighbours.len(),
                notes: answered.map_or_else(Vec::new, |answered| answered.notes.clone()),
                failed: searched.failed.clone(),
            });
            told.extend(neighbours.iter().map(|neighbour| (id, neighbour)));
        }
        hosts.sort_by_cached_key(|host| natural(&host.name));
        let place: HashMap<&HostId, usize> = hosts
            .iter()
            .enumerate()
            .map(|(at, host)| (&host.id, at))
            .collect();

        let entries: Vec<&Neighbour> = told.iter().map(|(_, neighbour)| *neighbour).collect();
        let (gathered, of_entry) = gather(&entries);
        let mut keys: Vec<String> = Vec::with_capacity(gathered.len());
        let mut used: HashMap<String, usize> = HashMap::new();
        for device in &gathered {
            let key = device.key();
            // Two devices that say the very same of themselves.
            let copy = used.entry(key.clone()).or_insert(0);
            *copy += 1;
            keys.push(match copy {
                1 => key,
                copy => format!("{key}-{copy}"),
            });
        }
        let mut links: Vec<Link> = told
            .iter()
            .zip(&of_entry)
            .map(|((host, neighbour), device)| Link {
                host: (*host).clone(),
                local_port: neighbour.local_port.clone(),
                device: keys[*device].clone(),
                port: neighbour.port.clone(),
                port_description: neighbour.port_description.clone(),
                heard: neighbour.heard.clone(),
            })
            .collect();
        links.sort_by_cached_key(|link| {
            (
                place[&link.host],
                natural(&super::port_key(&link.local_port)),
            )
        });

        let known = Hosts::of(workspace.tree());
        let mut devices: Vec<Device> = gathered
            .into_iter()
            .zip(keys)
            .map(|(device, key)| {
                let device = device.neighbour;
                Device {
                    key,
                    standing: known.standing(&device),
                    platform: platform_of(&device)
                        .and_then(|name| workspace.platform(name))
                        .map(|definition| definition.name.clone()),
                    name: device.name,
                    chassis: device.chassis,
                    serial: device.serial,
                    hardware: device.hardware,
                    description: device.description,
                    addresses: device.addresses,
                    capabilities: device.capabilities,
                }
            })
            .collect();
        devices.sort_by_cached_key(|device| {
            let name = device.name.as_deref().or(device.chassis.as_deref());
            (natural(name.unwrap_or_default()), device.key.clone())
        });
        Self {
            hosts,
            links,
            devices,
        }
    }
}
