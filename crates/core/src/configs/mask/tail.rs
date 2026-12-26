//! What may stay after a masked secret (#489). A rule masks one word, and
//! the rest of the line is kept only as far as it is made of words known
//! to follow a secret (`RO`, `role x`, `address 10.0.0.1`). The first word
//! that is not known may be the secret itself, or more of it: it goes with
//! everything after it, and the line is reported.

use super::{is_qualifier, is_type, MASK, MOST_TYPES, SECRET};

/// Words known to follow a secret on one kind of line: by themselves, and
/// with one word of their own. A word that is known everywhere would let
/// more of a password in clear text stay (`password my view x`).
struct Known {
    alone: &'static [&'static str],
    with_one: &'static [&'static str],
}

/// On any line: how a user's password is stored (ASA), and the marks of
/// Junos.
const ANYWHERE: Known = Known {
    alone: &[
        "encrypted",
        "nt-encrypted",
        "pbkdf2",
        ";",
        "}",
        "]",
        "##",
        "secret-data",
    ],
    with_one: &[],
};

const SNMP: Known = Known {
    alone: &["localizedkey", "localizedv2key", "systemowner", "sdrowner"],
    with_one: &[
        "view",
        "group",
        "authorization",
        "clients",
        "client-list-name",
        "routing-instance",
        "use-acl",
        "use-ipv4acl",
        "use-ipv6acl",
        "ipv4",
        "ipv6",
        "context",
        "engineid",
        "security-name",
        "target-list",
        "udp-port",
        "vrf",
        "source-interface",
        "version",
        "port",
        "access-level",
    ],
};

/// A user's login, a SIP one (`password 7 x realm y`) and ASA's `vpdn
/// username x password y store-local`.
const USER: Known = Known {
    alone: &["store-local"],
    with_one: &["role", "privilege", "expire", "group", "realm"],
};

/// A TACACS+ or RADIUS server.
const SERVER: Known = Known {
    alone: &["single-connection", "authentication", "accounting", "oobm"],
    with_one: &[
        "port",
        "auth-port",
        "acct-port",
        "timeout",
        "retransmit",
        "priority",
        "weight",
        "idle-time",
        "time-window",
        "ack-reserved-interval",
        "vrf",
        "source-interface",
    ],
};

const PRE_SHARED: Known = Known {
    alone: &["no-xauth"],
    with_one: &["hostname", "netmask"],
};

const ISIS: Known = Known {
    alone: &[
        "level-1",
        "level-2",
        "level-1-2",
        "authenticate",
        "snp",
        "validate",
        "send-only",
    ],
    with_one: &["level"],
};

/// An NTP server's key on AOS-CX.
const NTP: Known = Known {
    alone: &["trusted"],
    with_one: &[],
};

/// ASA `authentication key eigrp 100 x key-id 1`, `rip authentication key x
/// key_id 1`.
const ROUTING_KEY: Known = Known {
    alone: &[],
    with_one: &["key-id", "key_id"],
};

/// IOS-XR `digest secret 7 x hash MD5`.
const DIGEST: Known = Known {
    alone: &[],
    with_one: &["hash"],
};

/// Key chains, MACsec and HSRP's `key-string x timeout 30`.
const KEY: Known = Known {
    alone: &["fallback"],
    with_one: &["algorithm", "cryptographic-algorithm", "timeout"],
};

/// IOS TrustSec `sap pmk x mode-list gcm-encrypt gmac`.
const SAP: Known = Known {
    alone: &[
        "mode-list",
        "gcm",
        "gcm-encrypt",
        "gmac",
        "null",
        "no-encap",
    ],
    with_one: &[],
};

/// After an SNMP secret on platforms that are not built in, each on its own
/// form of line: Gaia, VRP, ArubaOS-Switch, VyOS and NVUE.
const SNMP_OF: &[(&str, Known)] = &[
    (
        "set snmp community ",
        Known {
            alone: &["read-only", "read-write"],
            with_one: &[],
        },
    ),
    (
        "snmp-agent ",
        Known {
            alone: &["v1", "v2c", "private-netmanager"],
            with_one: &["acl", "mib-view"],
        },
    ),
    (
        "snmp-server community ",
        Known {
            alone: &["operator", "manager", "restricted", "unrestricted"],
            with_one: &[],
        },
    ),
    (
        "snmp-server host ",
        Known {
            alone: &["not-info"],
            with_one: &["trap-level"],
        },
    ),
    (
        "snmpv3 community ",
        Known {
            alone: &[],
            with_one: &["sec-name", "tag"],
        },
    ),
    (
        "set service snmp community ",
        Known {
            alone: &[],
            with_one: &["network"],
        },
    ),
    (
        "nv set system snmp-server ",
        Known {
            alone: &[],
            with_one: &["oid", "engine-id"],
        },
    ),
];

/// A WLAN's pre-shared key on VRP.
const WPA: Known = Known {
    alone: &["aes", "tkip", "aes-tkip"],
    with_one: &[],
};

/// Words that start another secret on the same line, which its own rule
/// has masked.
const NEXT_SECRET: &[&str] = &[
    "password",
    "secret",
    "key",
    "auth",
    "priv",
    "md5",
    "sha1",
    "cak",
    "privacy-mode",
];

/// Words between one of [`NEXT_SECRET`] and its secret that name it once
/// more: AOS-CX `priv aes priv-pass x`, IOS-XR `authentication md5 password x`.
const NAMED_AGAIN: &[&str] = &["password", "auth-pass", "priv-pass"];

/// Ciphers between `priv` and its key.
const CIPHERS: &[&str] = &["aes", "des", "3des", "des56", "128", "192", "256"];

/// The notification types an `snmp-server host` line ends with.
const NOTIFICATIONS: &[&str] = &[
    "aaa_server",
    "adslline",
    "alarms",
    "auth-framework",
    "bfd",
    "bgp",
    "bridge",
    "bulkstat",
    "c3g",
    "call-home",
    "cef",
    "cluster",
    "cnpd",
    "config",
    "config-copy",
    "config-ctid",
    "copy-config",
    "cpu",
    "dhcp",
    "dial",
    "dlsw",
    "dot11-qos",
    "dot1x",
    "ds1",
    "ds3",
    "eigrp",
    "energywise",
    "entity",
    "entity-diag",
    "entity-perf",
    "entity-qfp",
    "entity-sensor",
    "entity-state",
    "envmon",
    "errdisable",
    "ethernet",
    "event-manager",
    "fast-reroute",
    "firewall",
    "flash",
    "flowmon",
    "frame-relay",
    "fru-ctrl",
    "hsrp",
    "ike",
    "ipmobile",
    "ipmulticast",
    "ipsec",
    "ipsla",
    "isakmp",
    "isdn",
    "isis",
    "l2tun-pseudowire-status",
    "l2tun-session",
    "license",
    "lisp",
    "lldp",
    "local-auth",
    "mac-notification",
    "memory",
    "mpls-ldp",
    "mpls-traffic-eng",
    "mpls-vpn",
    "msdp",
    "mvpn",
    "nhrp",
    "ospf",
    "ospfv3",
    "pfr",
    "pim",
    "pki",
    "port-security",
    "power-ethernet",
    "pppoe",
    "pw",
    "rep",
    "resource-policy",
    "rf",
    "rsvp",
    "slb",
    "smart-license",
    "snmp",
    "sonet",
    "srp",
    "stackwise",
    "storm-control",
    "stpx",
    "stun",
    "switch-over",
    "syslog",
    "transceiver",
    "trustsec",
    "tty",
    "tunnel",
    "vlan",
    "vlan-mac-limit",
    "vlan-membership",
    "vlancreate",
    "vlandelete",
    "voice",
    "vrfmib",
    "vrrp",
    "vstack",
    "vtp",
    "wireless",
];

fn is_ipv4(word: &str) -> bool {
    word.parse::<std::net::Ipv4Addr>().is_ok()
}

/// A date, a time or `infinite` of a key's lifetime.
fn is_time(word: &str) -> bool {
    word == "infinite"
        || (word.contains(['-', ':', '/'])
            && word
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'/')))
}

fn is_cipher(word: &str) -> bool {
    // `aes-128`, `aes256`, `aes-cfb-128`.
    CIPHERS.contains(&word)
        || (word.starts_with("aes") && word.ends_with(|c: char| c.is_ascii_digit()))
}

/// The kind of line, for what follows a secret there.
pub(super) struct Line {
    snmp: bool,
    snmp_host: bool,
    ospf: bool,
    ntp: bool,
    pre_shared: bool,
    /// OSPFv3 with IPsec.
    spi: bool,
    known: Vec<&'static Known>,
}

impl Line {
    pub(super) fn of(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let has = |word: &str| lower.contains(word);
        let snmp = has("snmp");
        let pre_shared = has("isakmp") || has("pre-shared-key");
        let mut known = vec![&ANYWHERE];
        for (is, words) in [
            (snmp, &SNMP),
            (has("user"), &USER),
            (has("radius") || has("tacacs") || has("server"), &SERVER),
            (pre_shared, &PRE_SHARED),
            (
                has("isis")
                    || has("-password")
                    || lower.trim_start().starts_with("authentication key"),
                &ISIS,
            ),
            (has("key"), &KEY),
            (has("sap pmk"), &SAP),
            (has(" pass-phrase "), &WPA),
            (
                lower.trim_start().starts_with(['n', 's']) && has("ntp "),
                &NTP,
            ),
            (has("authentication key "), &ROUTING_KEY),
            (has("digest secret "), &DIGEST),
        ] {
            if is {
                known.push(words);
            }
        }
        let words = lower.trim_start();
        known.extend(
            SNMP_OF
                .iter()
                .filter(|(start, _)| words.starts_with(start))
                .map(|(_, words)| words),
        );
        Self {
            snmp,
            snmp_host: snmp && has(" host "),
            ospf: has(" ospf "),
            ntp: lower.trim_start().starts_with("ntp "),
            pre_shared,
            spi: has(" spi "),
            known,
        }
    }

    fn is_alone(&self, word: &str) -> bool {
        self.known.iter().any(|known| known.alone.contains(&word))
            || (self.snmp_host && NOTIFICATIONS.contains(&word))
            // FRR takes the address of an interface last.
            || (self.ospf && is_ipv4(word))
    }

    fn takes_one(&self, word: &str) -> bool {
        self.known
            .iter()
            .any(|known| known.with_one.contains(&word))
    }

    /// Whether `word` (the line's `last` or not) follows a secret on this
    /// line, or starts what does. The word before it, which reads like a
    /// type, may then be the secret (`community 42 RO`).
    pub(super) fn follows(&self, word: &str, last: bool) -> bool {
        let word = word.trim_end_matches(';').to_ascii_lowercase();
        let word = word.as_str();
        self.is_alone(word)
            || self.takes_one(word)
            || self.is_next_secret(word)
            || matches!(word, "receive-lifetime" | "transmit-lifetime")
            || (self.snmp && matches!(word, "ro" | "rw" | "access"))
            || (self.pre_shared && word == "address")
            || self.is_ntp_type(word, last)
    }

    fn is_next_secret(&self, word: &str) -> bool {
        NEXT_SECRET.contains(&word) || (self.spi && word == "authentication")
    }

    /// `ntp authentication-key 1 md5 x 7`: the type comes last.
    fn is_ntp_type(&self, word: &str, last: bool) -> bool {
        self.ntp && last && is_type(word)
    }

    /// How many of `words` (lower case, none empty) the first one takes
    /// with it, itself included; `None` when it is not known to follow a
    /// secret.
    fn known(&self, words: &[&str]) -> Option<usize> {
        let word = words[0];
        let bare = word.trim_end_matches(';');
        if bare == SECRET || bare == MASK || self.is_alone(word) || self.is_alone(bare) {
            return Some(1);
        }
        if self.snmp && matches!(bare, "ro" | "rw" | "access") {
            // Then an access list: `RO 10`, `RO ipv6 V6 V4`.
            let list = words[1..]
                .iter()
                .take(3)
                .take_while(|word| !self.follows(word, false) || **word == "ipv6")
                .count();
            return Some(1 + list);
        }
        if self.pre_shared && word == "address" {
            // `address 10.0.0.1 [255.255.255.0]`, `address ipv6 2001:db8::/32`.
            let first = words.get(1)?;
            let more = words
                .get(2)
                .is_some_and(|second| *first == "ipv6" || is_ipv4(second));
            return Some(2 + usize::from(more));
        }
        if matches!(word, "receive-lifetime" | "transmit-lifetime") {
            return Some(1 + words[1..].iter().take_while(|word| is_time(word)).count());
        }
        if self.takes_one(word) {
            return words.get(1).map(|_| 2);
        }
        if self.is_next_secret(word) {
            let between = words[1..]
                .iter()
                .take(MOST_TYPES)
                .take_while(|word| {
                    is_qualifier(word) || is_cipher(word) || NAMED_AGAIN.contains(word)
                })
                .count();
            let value = words.get(1 + between)?.trim_end_matches(';');
            return (value == SECRET || value == MASK).then_some(2 + between);
        }
        self.is_ntp_type(word, words.len() == 1).then_some(1)
    }
}

/// `text`, whose secrets the rules have replaced by [`SECRET`], with the
/// rest of the line masked from the first word that is not known to follow
/// a secret; and whether there was one.
pub(super) fn mask_tail(text: &str) -> (String, bool) {
    let Some(at) = text.find(SECRET) else {
        return (text.to_string(), false);
    };
    let mut kept = at + SECRET.len();
    let rest = &text[kept..];
    let attached = rest.split_whitespace().next().unwrap_or("");
    let unknown_end = !rest.starts_with(char::is_whitespace)
        && !attached.is_empty()
        && !attached.bytes().all(|b| matches!(b, b';' | b'}' | b']'));
    if !unknown_end {
        // The end of a statement is no word: `<masked>;`.
        if !rest.starts_with(char::is_whitespace) {
            kept += attached.len();
        }
        let spans: Vec<_> = super::word_spans().find_iter(&text[kept..]).collect();
        let lower: Vec<String> = spans
            .iter()
            .map(|word| word.as_str().to_ascii_lowercase())
            .collect();
        let words: Vec<&str> = lower.iter().map(String::as_str).collect();
        let line = Line::of(text);
        let mut index = 0;
        while index < words.len() {
            match line.known(&words[index..]) {
                Some(taken) => index += taken,
                None => break,
            }
        }
        if index >= words.len() {
            return (text.to_string(), false);
        }
        if index > 0 {
            kept += spans[index - 1].end();
        }
    }
    let mut masked = text[..kept].to_string();
    if !masked.ends_with(SECRET) && !masked.ends_with(MASK) {
        masked.push(' ');
        masked.push_str(SECRET);
    }
    (masked, true)
}
