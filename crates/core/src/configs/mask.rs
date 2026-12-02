//! Masking secrets (#163, part 4): the text of a configuration with its
//! passwords, keys, community strings and hashes replaced by [`MASK`], for
//! when a configuration leaves the app (the git store, a copy saved or
//! copied out). The kept versions are never changed: masking happens on the
//! way out only.
//!
//! The rules work one line at a time and keep everything around the secret
//! (the command, the type digit, the rest of the line), so a masked
//! configuration still reads and diffs like the real one, except that a
//! changed secret is no change. A line is never added or dropped.
//!
//! What they know: Cisco IOS, IOS XE and NX-OS, Arista EOS and Junos
//! (`set` and braces form). Free text is left alone (a `description`, a
//! remark, a `!` or `#` comment line). Secrets the rules cannot tell from
//! other text stay: see `docs/guide/config-backups.md`.

use std::sync::OnceLock;

use regex::{Captures, Regex};

/// What a secret is replaced by.
pub const MASK: &str = "<masked>";

/// A secret's value: quoted (Junos, NX-OS) or a word up to a `;` or a `{`
/// (a Junos `password {` opens a block, it holds no secret).
const VALUE: &str = r#"(?:"[^"]*"|[^\s;{]+)"#;

/// Words that follow a rule's keyword without being its secret: `password
/// encryption aes`, Junos `password format sha512`, `pre-shared-key
/// address ...`, `key chain X`. A value that is one of them is left as it
/// is.
const NOT_A_SECRET: &[&str] = &[
    "format",
    "minimum-length",
    "maximum-length",
    "minimum-changes",
    "minimum-numerics",
    "minimum-upper-cases",
    "minimum-lower-cases",
    "minimum-punctuations",
    "minimum-reuse",
    "change-type",
    "change-interval",
    "encryption",
    "policy",
    "address",
    "set-key",
    "chain",
    "config-key",
    "version",
];

/// One rule: `pattern`'s first group is kept, its second is the secret;
/// `only` limits it to the lines it returns true for.
struct Rule {
    pattern: Regex,
    only: fn(&str) -> bool,
}

fn always(_: &str) -> bool {
    true
}

fn is_snmp_user(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("snmp") && line.contains(" user ")
}

/// An SNMPv3 trap host names a user, not a community.
fn is_not_v3(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let mut words = line.split_whitespace();
    !words.any(|word| word == "version") || {
        let mut words = line.split_whitespace();
        words.by_ref().any(|word| word == "version");
        !matches!(words.next(), Some("3"))
    }
}

fn names_a_server(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("tacacs") || line.contains("radius") || line.contains("server-private")
}

/// A line that is only `key x` or `key 7 x` (0, 6 or 7): the key of a
/// `tacacs server` block. A `key 1` of a key chain, a number alone, is no
/// secret.
fn is_bare_key(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        [key, value] => {
            key.eq_ignore_ascii_case("key") && !value.bytes().all(|b| b.is_ascii_digit())
        }
        [key, kind, _] => key.eq_ignore_ascii_case("key") && matches!(*kind, "0" | "6" | "7"),
        _ => false,
    }
}

/// The rules.
fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let v = VALUE;
        let rule = |pattern: String, only: fn(&str) -> bool| Rule {
            pattern: Regex::new(&pattern).expect("a masking rule is a valid pattern"),
            only,
        };
        vec![
            // `password [level n] [0|5|7|8|9] x`, `secret [sha512|scrypt|0..9] x`:
            // enable, username, line, bgp neighbor, ppp, ospf, tacacs...
            rule(
                format!(r"(?i)(\b(?:password|secret)\s+(?:level\s+\d+\s+)?(?:(?:\d+|sha512|scrypt|sha256)\s+)?)({v})"),
                always,
            ),
            // Junos `encrypted-password "..."`, `plain-text-password-value`.
            rule(
                format!(r"(?i)(\b(?:encrypted-password|plain-text-password-value|encrypted-secret)\s+)({v})"),
                always,
            ),
            // EIGRP / key chains: `key-string [7] x`.
            rule(format!(r"(?i)(\bkey-string\s+(?:\d+\s+)?)({v})"), always),
            // `authentication-key x`, `ntp authentication-key 1 md5 x [7]`.
            rule(
                format!(
                    r"(?i)(\b(?:authentication-key|trusted-key-secret)\s+(?:\d+\s+(?:md5|sha1|sha256|hmac-sha-1|hmac-sha-256|cmac-aes-128)\s+)?(?:\d+\s+)?)({v})"
                ),
                always,
            ),
            // `ip ospf message-digest-key 1 md5 [7] x`.
            rule(
                format!(r"(?i)(\bmessage-digest-key\s+\d+\s+\w+\s+(?:\d+\s+)?)({v})"),
                always,
            ),
            // `snmp-server community x ro`, Junos `snmp community x`.
            rule(format!(r"(?i)(\bsnmp(?:-server)?\s+community\s+)({v})"), always),
            // `snmp-server host 10.0.0.1 [traps|informs] [version 2c] x`
            // (a version 3 host names a user: left alone).
            rule(
                format!(
                    r"(?i)(\bsnmp-server\s+host\s+\S+\s+(?:(?:traps|informs)\s+)?(?:version\s+\S+\s+)?)({v})"
                ),
                is_not_v3,
            ),
            // `snmp-server user u g v3 auth md5 x priv aes 128 x`, NX-OS
            // `auth md5 0xAB priv 0xCD localizedkey`, `priv aes-128 x`,
            // `priv aes256 x`.
            rule(format!(r"(?i)(\bauth\s+(?:md5|sha\d*)\s+(?:\d+\s+)?)({v})"), always),
            rule(
                format!(
                    r"(?i)(\bpriv\s+(?:(?:aes-?(?:128|192|256)|aes|des|3des)\s+(?:(?:128|192|256)\s+)?)?(?:\d+\s+)?)({v})"
                ),
                is_snmp_user,
            ),
            // Pre-shared keys: `pre-shared-key [local|remote] [7] x`, Junos
            // `pre-shared-key ascii-text x`, `crypto isakmp key [6] x address`.
            rule(
                format!(
                    r"(?i)(\b(?:pre-shared-key|isakmp\s+key|wpa-psk|psk)\s+(?:(?:local|remote|ascii-text|ascii|hexadecimal|hex)\s+)?(?:\d+\s+)?)({v})"
                ),
                always,
            ),
            // `pre-shared-key address 0.0.0.0 0.0.0.0 key x`.
            rule(
                format!(r"(?i)(\baddress\s+\S+(?:\s+\S+)?\s+key\s+(?:\d+\s+)?)({v})"),
                always,
            ),
            // WLAN `security wpa psk set-key ascii 0 x`.
            rule(
                format!(r"(?i)(\bset-key\s+(?:(?:ascii|hex)\s+)?(?:\d+\s+)?)({v})"),
                always,
            ),
            // `key config-key password-encrypt x`.
            rule(
                format!(r"(?i)(\bkey\s+config-key\s+password-encrypt\s+)({v})"),
                always,
            ),
            // Junos `ascii-text x`, `hexadecimal-text`.
            rule(format!(r"(?i)(\b(?:ascii-text|hexadecimal-text)\s+)({v})"), always),
            // `key [7] x` of a TACACS+ or RADIUS server, on a line that
            // names one.
            rule(format!(r"(?i)((?:^|\s)key\s+(?:\d+\s+)?)({v})"), names_a_server),
            // A line of nothing but `key x` (a `tacacs server` block).
            rule(format!(r"(?i)(^\s*key\s+(?:[067]\s+)?)({v})"), is_bare_key),
            // Hashes anywhere: `$1$`, `$5$`, `$6$`, `$8$`, `$9$`, `$y$`.
            rule(r#"()("?\$(?:[1-9]|y|2[aby])\$[^\s";]+"?)"#.to_string(), always),
        ]
    })
}

/// The words whose lines are free text.
fn is_free_text(line: &str) -> bool {
    let trimmed = line.trim_start();
    let first = trimmed.split_whitespace().next().unwrap_or("");
    trimmed.starts_with('!')
        || trimmed.starts_with('#')
        || trimmed.starts_with("##")
        || matches!(
            first.to_ascii_lowercase().as_str(),
            "description" | "remark" | "alias" | "banner" | "comment"
        )
}

fn mask_line(line: &str) -> String {
    if is_free_text(line) {
        return line.to_string();
    }
    let keep = |captures: &Captures| {
        let value = &captures[2];
        // A keyword is exempt only straight after the command word: after
        // a type or a level (`password 0 encryption`) it is the secret.
        let last = captures[1]
            .split_whitespace()
            .next_back()
            .unwrap_or("")
            .to_ascii_lowercase();
        let directly = matches!(
            last.as_str(),
            "password" | "secret" | "pre-shared-key" | "psk" | "key"
        );
        if directly && NOT_A_SECRET.contains(&value.to_ascii_lowercase().as_str()) {
            captures[0].to_string()
        } else {
            format!("{}{MASK}", &captures[1])
        }
    };
    let mut text = line.to_string();
    for rule in rules() {
        if (rule.only)(&text) {
            text = rule.pattern.replace_all(&text, keep).into_owned();
        }
    }
    text
}

/// `text` with every secret the rules know replaced by [`MASK`]; line
/// endings and every other line are kept as they are.
pub fn mask_secrets(text: &str) -> String {
    text.split('\n')
        .map(mask_line)
        .collect::<Vec<_>>()
        .join("\n")
}
