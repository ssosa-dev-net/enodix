//! The subnet calculator: what an address and its prefix or mask mean, and
//! a network split into smaller ones. IPv4 and IPv6 share the arithmetic,
//! on 128-bit numbers.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;

/// The most networks a split lists.
pub const MAX_LISTED: usize = 256;

/// Addresses are numbers of `bits` bits: 32 for IPv4, 128 for IPv6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Network {
    address: u128,
    prefix: u32,
    bits: u32,
}

impl Network {
    /// The bits after the prefix, all set.
    fn host_bits(self) -> u128 {
        match self.bits - self.prefix {
            128 => u128::MAX,
            count => (1 << count) - 1,
        }
    }

    fn first(self) -> u128 {
        self.address & !self.host_bits()
    }

    fn last(self) -> u128 {
        self.address | self.host_bits()
    }

    fn ip(self, address: u128) -> IpAddr {
        ip(address, self.bits)
    }

    fn cidr(self) -> String {
        format!("{}/{}", self.ip(self.first()), self.prefix)
    }

    /// The addresses devices can have: in IPv4 all but the network's own and
    /// the broadcast one, save in a /31 (RFC 3021) and a /32.
    fn usable(self) -> (u128, u128) {
        if self.has_broadcast() {
            (self.first() + 1, self.last() - 1)
        } else {
            (self.first(), self.last())
        }
    }

    fn has_broadcast(self) -> bool {
        self.bits == 32 && self.prefix <= 30
    }
}

fn ip(address: u128, bits: u32) -> IpAddr {
    if bits == 32 {
        // Never more than 32 bits: both ends of an IPv4 network are.
        IpAddr::V4(Ipv4Addr::from(address as u32))
    } else {
        IpAddr::V6(Ipv6Addr::from(address))
    }
}

/// How many addresses `count - 1` is one less than, in digits.
fn one_more(less_one: u128) -> String {
    less_one
        .checked_add(1)
        // 2^128, which fits no number.
        .map_or("340282366920938463463374607431768211456".into(), |count| {
            count.to_string()
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subnet {
    /// 4 or 6.
    pub version: u8,
    /// The address as given.
    pub address: IpAddr,
    /// The network and its prefix: `10.1.2.0/24`.
    pub cidr: String,
    pub prefix: u32,
    pub network: IpAddr,
    /// IPv4 only, as `wildcard`: the mask's opposite, for access lists.
    pub mask: Option<IpAddr>,
    pub wildcard: Option<IpAddr>,
    /// IPv4 networks up to /30.
    pub broadcast: Option<IpAddr>,
    /// The first and last address a device can have.
    pub first: IpAddr,
    pub last: IpAddr,
    /// How many addresses devices can have, in digits (IPv6's do not fit a
    /// number of the interface).
    pub usable: String,
    /// Every address of the network, in digits.
    pub total: String,
    /// What the network is set aside for, if anything ("Private (RFC 1918)").
    pub purpose: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Split {
    /// How many networks there are, in digits.
    pub count: String,
    /// The first [`MAX_LISTED`] of them.
    pub networks: Vec<SplitNetwork>,
    /// There are more than those.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitNetwork {
    pub cidr: String,
    pub first: IpAddr,
    pub last: IpAddr,
    pub broadcast: Option<IpAddr>,
}

/// What `text` means: `10.1.2.3/24`, `10.1.2.3 255.255.255.0`, `10.1.2.3
/// 0.0.0.255` (a wildcard), `10.1.2.3/255.255.255.0` or `2001:db8::1/48`.
pub fn describe(text: &str) -> Result<Subnet, String> {
    let network = read(text)?;
    let (first, last) = network.usable();
    let v4 = network.bits == 32;
    Ok(Subnet {
        version: if v4 { 4 } else { 6 },
        address: network.ip(network.address),
        cidr: network.cidr(),
        prefix: network.prefix,
        network: network.ip(network.first()),
        mask: v4.then(|| network.ip(!network.host_bits() & u128::from(u32::MAX))),
        wildcard: v4.then(|| network.ip(network.host_bits())),
        broadcast: network.has_broadcast().then(|| network.ip(network.last())),
        first: network.ip(first),
        last: network.ip(last),
        usable: one_more(last - first),
        total: one_more(network.host_bits()),
        purpose: purpose(network).map(str::to_owned),
    })
}

/// The networks of `prefix` bits that the network of `text` holds.
pub fn split(text: &str, prefix: u32) -> Result<Split, String> {
    let whole = read(text)?;
    if prefix < whole.prefix || prefix > whole.bits {
        return Err(format!(
            "{} splits into networks from /{} to /{}.",
            whole.cidr(),
            whole.prefix,
            whole.bits
        ));
    }
    // One less than how many there are, which always fits.
    let less_one = match prefix - whole.prefix {
        0 => 0,
        more => u128::MAX >> (128 - more),
    };
    let networks: Vec<_> = (0..=less_one)
        .take(MAX_LISTED)
        .map(|at| {
            let step = whole.bits - prefix;
            let part = Network {
                // A shift by 128 only when there is one network, at 0.
                address: whole.first() | at.checked_shl(step).unwrap_or(0),
                prefix,
                bits: whole.bits,
            };
            let (first, last) = part.usable();
            SplitNetwork {
                cidr: part.cidr(),
                first: part.ip(first),
                last: part.ip(last),
                broadcast: part.has_broadcast().then(|| part.ip(part.last())),
            }
        })
        .collect();
    Ok(Split {
        count: one_more(less_one),
        more: less_one >= MAX_LISTED as u128,
        networks,
    })
}

const EXAMPLE: &str = "Type a network such as 10.1.2.0/24, 10.1.2.3 255.255.255.0 or 2001:db8::/48";

fn read(text: &str) -> Result<Network, String> {
    let mut parts = text
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|part| !part.is_empty());
    let address = parts.next().ok_or(format!("{EXAMPLE}."))?;
    let size = parts.next();
    if parts.next().is_some() {
        return Err(format!(
            "There is more than an address and its size. {EXAMPLE}."
        ));
    }
    let parsed: IpAddr = address
        .parse()
        .map_err(|_| format!("{address} is not an IP address. {EXAMPLE}."))?;
    let (address, bits) = match parsed {
        IpAddr::V4(v4) => (u128::from(u32::from(v4)), 32),
        IpAddr::V6(v6) => (u128::from(v6), 128),
    };
    let size = size.ok_or(format!(
        "Add the size of the network after {parsed}: a prefix length such as /{}{}.",
        if bits == 32 { 24 } else { 64 },
        if bits == 32 { ", or a mask" } else { "" }
    ))?;
    let prefix = if let Ok(mask) = size.parse::<Ipv4Addr>() {
        if bits != 32 {
            return Err("An IPv6 network has a prefix length such as /64, not a mask.".into());
        }
        prefix_of(mask)?
    } else {
        size.parse::<u32>()
            .ok()
            .filter(|prefix| *prefix <= bits && size.bytes().all(|b| b.is_ascii_digit()))
            .ok_or(format!(
                "/{size} is no prefix length: it goes from 0 to {bits}."
            ))?
    };
    Ok(Network {
        address,
        prefix,
        bits,
    })
}

/// The prefix length a mask or a wildcard mask stands for. `0.0.0.0` and
/// `255.255.255.255` could be either: they are taken as masks.
fn prefix_of(mask: Ipv4Addr) -> Result<u32, String> {
    let bits = u32::from(mask);
    for ones in [bits, !bits] {
        if ones.leading_ones() + ones.trailing_zeros() == 32 {
            return Ok(ones.leading_ones());
        }
    }
    Err(format!(
        "{mask} is no mask: its ones must all come before its zeros (or after them, in a \
         wildcard mask)."
    ))
}

/// The ranges set aside for a purpose, narrower ones first.
const PURPOSES: [(&str, &str); 21] = [
    ("10.0.0.0/8", "Private (RFC 1918)"),
    ("172.16.0.0/12", "Private (RFC 1918)"),
    ("192.168.0.0/16", "Private (RFC 1918)"),
    (
        "100.64.0.0/10",
        "Shared by a provider's customers, carrier-grade NAT (RFC 6598)",
    ),
    ("127.0.0.0/8", "Loopback: this computer itself"),
    (
        "169.254.0.0/16",
        "Link-local: chosen when DHCP gives no address",
    ),
    ("192.0.2.0/24", "For documentation (RFC 5737)"),
    ("198.51.100.0/24", "For documentation (RFC 5737)"),
    ("203.0.113.0/24", "For documentation (RFC 5737)"),
    ("198.18.0.0/15", "For benchmark tests (RFC 2544)"),
    ("224.0.0.0/4", "Multicast"),
    ("240.0.0.0/4", "Reserved"),
    ("::1/128", "Loopback: this computer itself"),
    ("::ffff:0:0/96", "IPv4 addresses written as IPv6"),
    ("64:ff9b::/96", "NAT64: IPv4 reached over IPv6 (RFC 6052)"),
    ("2001:db8::/32", "For documentation (RFC 3849)"),
    ("3fff::/20", "For documentation (RFC 9637)"),
    ("fc00::/7", "Private: unique local (RFC 4193)"),
    ("fe80::/10", "Link-local"),
    ("ff00::/8", "Multicast"),
    ("2000::/3", "Public (global unicast)"),
];

/// What the range `network` lies in, wholly, is set aside for.
fn purpose(network: Network) -> Option<&'static str> {
    PURPOSES.iter().find_map(|(range, purpose)| {
        let range = read(range).ok()?;
        (range.bits == network.bits
            && range.prefix <= network.prefix
            && range.first() <= network.first()
            && network.last() <= range.last())
        .then_some(*purpose)
    })
}
