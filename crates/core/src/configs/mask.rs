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

/// A secret's value: quoted (Junos, NX-OS) or a word up to a `;`.
const VALUE: &str = r#"(?:"[^"]*"|[^\s;]+)"#;

/// The rules: each one's first group is kept, its second is the secret.
fn rules() -> &'static [Regex] {
    static RULES: OnceLock<Vec<Regex>> = OnceLock::new();
    RULES.get_or_init(|| {
        let v = VALUE;
        let patterns = [
            // `password [0|5|7|8|9] x`, `secret [sha512|scrypt|0..9] x`:
            // enable, username, line, bgp neighbor, ppp, ospf, tacacs...
            format!(r"(?i)(\b(?:password|secret)\s+(?:(?:\d+|sha512|scrypt|sha256)\s+)?)({v})"),
            // Junos `encrypted-password "..."`, `plain-text-password-value`.
            format!(r"(?i)(\b(?:encrypted-password|plain-text-password-value|encrypted-secret)\s+)({v})"),
            // EIGRP / key chains: `key-string [7] x`.
            format!(r"(?i)(\bkey-string\s+(?:\d+\s+)?)({v})"),
            // `authentication-key x`, `ntp authentication-key 1 md5 x [7]`.
            format!(
                r"(?i)(\b(?:authentication-key|trusted-key-secret)\s+(?:\d+\s+(?:md5|sha1|sha256|hmac-sha-1|hmac-sha-256|cmac-aes-128)\s+)?(?:\d+\s+)?)({v})"
            ),
            // `ip ospf message-digest-key 1 md5 [7] x`.
            format!(r"(?i)(\bmessage-digest-key\s+\d+\s+\w+\s+(?:\d+\s+)?)({v})"),
            // `snmp-server community x ro`, Junos `snmp community x`.
            format!(r"(?i)(\bsnmp(?:-server)?\s+community\s+)({v})"),
            // `snmp-server host 10.0.0.1 [traps|informs] [version 2c] x`.
            format!(
                r"(?i)(\bsnmp-server\s+host\s+\S+\s+(?:(?:traps|informs)\s+)?(?:version\s+\S+\s+)?(?:(?:auth|priv|noauth)\s+)?)({v})"
            ),
            // `snmp-server user u g v3 auth md5 x priv aes 128 x`.
            format!(r"(?i)(\bauth\s+(?:md5|sha\d*)\s+(?:\d+\s+)?)({v})"),
            format!(r"(?i)(\bpriv\s+(?:aes|des|3des)(?:\s+(?:128|192|256))?\s+(?:\d+\s+)?)({v})"),
            // Pre-shared keys: `pre-shared-key [local|remote] [7] x`, Junos
            // `pre-shared-key ascii-text x`, `crypto isakmp key [6] x address`.
            format!(
                r"(?i)(\b(?:pre-shared-key|isakmp\s+key|wpa-psk|psk)\s+(?:(?:local|remote|ascii-text|ascii|hexadecimal|hex)\s+)?(?:\d+\s+)?)({v})"
            ),
            // Junos `ascii-text x`, `hexadecimal-text`.
            format!(r"(?i)(\b(?:ascii-text|hexadecimal-text)\s+)({v})"),
            // Hashes anywhere: `$1$`, `$5$`, `$6$`, `$8$`, `$9$`, `$y$`.
            r#"()("?\$(?:[1-9]|y|2[aby])\$[^\s";]+"?)"#.to_string(),
        ];
        patterns
            .iter()
            .map(|pattern| Regex::new(pattern).expect("a masking rule is a valid pattern"))
            .collect()
    })
}

/// `key [7] x` of a TACACS+ or RADIUS server: on a line that names one, or
/// a line that is only that (the key of a `tacacs server` block).
fn server_key() -> &'static Regex {
    static KEY: OnceLock<Regex> = OnceLock::new();
    KEY.get_or_init(|| {
        Regex::new(&format!(r"(?i)((?:^|\s)key\s+(?:\d+\s+)?)({VALUE})"))
            .expect("the key rule is a valid pattern")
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

fn names_a_server(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let trimmed = line.trim_start();
    trimmed.starts_with("key ")
        || line.contains("tacacs")
        || line.contains("radius")
        || line.contains("server-private")
}

fn mask_line(line: &str) -> String {
    if is_free_text(line) {
        return line.to_string();
    }
    let keep = |captures: &Captures| format!("{}{MASK}", &captures[1]);
    let mut text = line.to_string();
    for rule in rules() {
        text = rule.replace_all(&text, keep).into_owned();
    }
    if names_a_server(&text) {
        text = server_key().replace_all(&text, keep).into_owned();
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
