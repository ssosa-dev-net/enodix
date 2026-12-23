//! What may stay after a masked secret (#489). A rule masks one word, and
//! the rest of the line is kept only as far as it is made of words known
//! to follow a secret (`RO`, `role x`, `address 10.0.0.1`). The first word
//! that is not known may be the secret itself, or more of it: it goes with
//! everything after it, and the line is reported.

use super::{is_qualifier, is_type, MASK, SECRET};

/// Words that may follow a secret by themselves.
const ALONE: &[&str] = &[
    // The form or the owner of an SNMP secret.
    "localizedkey",
    "localizedv2key",
    "systemowner",
    "sdrowner",
    // How a user's password is stored (ASA).
    "encrypted",
    "nt-encrypted",
    "pbkdf2",
    // IS-IS.
    "level-1",
    "level-2",
    "level-1-2",
    "authenticate",
    "snp",
    "validate",
    "send-only",
    // Servers and peers.
    "single-connection",
    "authentication",
    "accounting",
    "no-xauth",
    "fallback",
    // Junos braces and its mark of a secret.
    ";",
    "}",
    "]",
    "##",
    "secret-data",
];

/// Words that may follow a secret with one word of their own.
const WITH_ONE: &[&str] = &[
    "role",
    "privilege",
    "expire",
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
    "port",
    "auth-port",
    "acct-port",
    "timeout",
    "retransmit",
    "priority",
    "weight",
    "idle-time",
    "hostname",
    "algorithm",
    "cryptographic-algorithm",
];

/// Words that start another secret on the same line, which its own rule
/// has masked.
const NEXT_SECRET: &[&str] = &["password", "secret", "key", "auth", "priv", "md5", "sha1"];

/// Ciphers between `priv` and its key.
const CIPHERS: &[&str] = &["aes", "des", "3des", "des56", "128", "192", "256"];

/// The notification types an `snmp-server host` line ends with.
const NOTIFICATIONS: &[&str] = &[
    "aaa_server",
    "bfd",
    "bgp",
    "bridge",
    "bulkstat",
    "cef",
    "config",
    "config-copy",
    "cpu",
    "eigrp",
    "energywise",
    "entity",
    "entity-sensor",
    "envmon",
    "errdisable",
    "event-manager",
    "flash",
    "frame-relay",
    "fru-ctrl",
    "hsrp",
    "ike",
    "ipmulticast",
    "ipsec",
    "ipsla",
    "isis",
    "license",
    "lldp",
    "mac-notification",
    "memory",
    "mpls-ldp",
    "mpls-traffic-eng",
    "mpls-vpn",
    "msdp",
    "ospf",
    "pim",
    "port-security",
    "power-ethernet",
    "snmp",
    "stackwise",
    "storm-control",
    "stpx",
    "syslog",
    "tty",
    "vlan-membership",
    "vlancreate",
    "vlandelete",
    "vrfmib",
    "vrrp",
    "vtp",
];

/// Whether `word` (lower case) is one that follows a secret. After a word
/// that may be a type or the secret itself (`community string RO`), this
/// tells that the word was the secret.
pub(super) fn follows_a_secret(word: &str) -> bool {
    ALONE.contains(&word)
        || WITH_ONE.contains(&word)
        || NEXT_SECRET.contains(&word)
        || matches!(word, "ro" | "rw" | "access" | "address")
}

fn is_ipv4(word: &str) -> bool {
    word.parse::<std::net::Ipv4Addr>().is_ok()
}

/// The kind of line, for what only follows a secret there.
struct Line {
    snmp: bool,
    snmp_host: bool,
    ospf: bool,
    ntp: bool,
}

impl Line {
    fn of(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let snmp = lower.contains("snmp");
        Self {
            snmp,
            snmp_host: snmp && lower.contains(" host "),
            ospf: lower.contains(" ospf "),
            ntp: lower.trim_start().starts_with("ntp "),
        }
    }

    /// How many of `words` (lower case, none empty) the first one takes
    /// with it, itself included; `None` when it is not known to follow a
    /// secret.
    fn known(&self, words: &[&str]) -> Option<usize> {
        let word = words[0];
        let bare = word.trim_end_matches(';');
        if bare == SECRET || bare == MASK || ALONE.contains(&word) || ALONE.contains(&bare) {
            return Some(1);
        }
        if self.snmp && matches!(bare, "ro" | "rw" | "access") {
            // Then an access list: `RO 10`, `RO ipv6 V6 V4`.
            let list = words[1..]
                .iter()
                .take(3)
                .take_while(|word| !follows_a_secret(word) || **word == "ipv6")
                .count();
            return Some(1 + list);
        }
        if word == "address" {
            // `address 10.0.0.1 [255.255.255.0]`, `address ipv6 2001:db8::/32`.
            let first = words.get(1)?;
            let more = words
                .get(2)
                .is_some_and(|second| *first == "ipv6" || is_ipv4(second));
            return Some(2 + usize::from(more));
        }
        if WITH_ONE.contains(&word) {
            return words.get(1).map(|_| 2);
        }
        if NEXT_SECRET.contains(&word) {
            let between = words[1..]
                .iter()
                .take_while(|word| is_qualifier(word) || is_cipher(word))
                .count();
            let value = words.get(1 + between)?.trim_end_matches(';');
            return (value == SECRET || value == MASK).then_some(2 + between);
        }
        let allowed = (self.snmp_host && NOTIFICATIONS.contains(&word))
            // FRR takes the address of an interface last.
            || (self.ospf && is_ipv4(word))
            // `ntp authentication-key 1 md5 x 7`: the type comes last.
            || (self.ntp && words.len() == 1 && is_type(word));
        allowed.then_some(1)
    }
}

fn is_cipher(word: &str) -> bool {
    // `aes-128`, `aes256`, `aes-cfb-128`.
    CIPHERS.contains(&word)
        || (word.starts_with("aes") && word.ends_with(|c: char| c.is_ascii_digit()))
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
