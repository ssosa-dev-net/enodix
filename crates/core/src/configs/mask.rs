//! Masking secrets (#163, part 4; #346): the text of a configuration with
//! its passwords, keys, community strings, hashes, private keys and
//! certificates replaced by [`MASK`], for when a configuration leaves the
//! app (the git store, a copy saved or copied out). The kept versions are
//! never changed: masking happens on the way out only.
//!
//! Four passes, each one failing safe (when unsure, mask):
//!
//! - **Blocks** of several lines: everything between a `-----BEGIN ...-----`
//!   line and its `-----END ...-----` line (a private key, a certificate, an
//!   OpenVPN or other static key, on any platform), and a run of lines of
//!   nothing but hexadecimal groups (an IOS certificate or public key, up
//!   to its `quit`), become one line holding [`MASK`]. A block with no end
//!   is masked to the end of the text. Lines are dropped here and where a
//!   RouterOS export breaks one line into several and it holds a secret
//!   (`Output::push_joined`): the rest of the text keeps its lines.
//! - **Rules**, one line at a time, keeping everything around the secret
//!   (the command, the type, what is known to follow it), so a masked
//!   configuration still reads and diffs like the real one, except that a
//!   changed secret is no change. The type slot takes what the platforms
//!   print (`0`, `7`, `8a`, `sha512`) and the words that describe a secret
//!   (`clear`, `md5`, `ENC`: #489); after type `0` (clear text) the
//!   secret runs to the end of the line, as it does for a bare `enable
//!   password` or `password` line. The rules know Cisco IOS, IOS XE and
//!   NX-OS, Arista EOS, Junos (`set` and braces), Nokia SR Linux, FRR, and
//!   the private keys of WireGuard and VyOS, whatever the host's platform
//!   is, and Cisco ASA and IOS-XR, FortiOS, PAN-OS, AOS-CX and RouterOS
//!   from their manuals only (#160), as well as Check Point
//!   Gaia, Huawei VRP, ArubaOS-Switch, VyOS, Cumulus (NVUE) and SONiC. A platform definition adds its own
//!   ([`MaskRules`]). Where only the lines above tell what a line holds,
//!   it is read with a word before it that says so (`mask/place.rs`).
//! - **The rest of the line** after a masked secret (`mask/tail.rs`): kept
//!   as far as its words are known to follow a secret (`RO`, `role x`).
//!   From the first one that is not, the line is masked and reported.
//! - **A check** of what is left: a known hash form, a type followed by a
//!   long cipher, or a word that names a secret (`password`, `server-key`,
//!   on an SNMP line `community`, on an interface's line
//!   `authentication`) followed by a value that is not masked. Such a
//!   value is masked too, and its line is reported ([`Masked`]), so a gap
//!   in the rules is seen rather than committed in silence.
//!
//! Free text is left alone (a `description`, a remark, a `!` or `#`
//! comment line). Secrets the rules cannot tell from other text stay: see
//! `docs/guide/config-backups.md`. The regex crate has no look-around.

mod place;
mod tail;

use std::cell::OnceCell;
use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::platform::PlatformDefinition;

/// What a secret is replaced by.
pub const MASK: &str = "<masked>";

/// What stands for a secret a rule has masked until the rest of its line
/// was looked at: [`MASK`] in the end. A private use character, so that no
/// configuration holds one; one that does reads as masked.
const SECRET: &str = "\u{F8FE}";

/// A secret's value: quoted (Junos, NX-OS, VyOS) or a word up to a `;` or
/// a `{` (a Junos `password {` opens a block, it holds no secret), which
/// it may only start with.
const VALUE: &str = r#"(?:"[^"]*"|'[^']*'|[^\s;{]+|[;{][^\s;}]\S*)"#;

/// A value for a rule after which the line is not looked at ([`After::Any`]):
/// what is quoted, or a word with all that is in it, but for the marks that
/// end a setting.
const WHOLE_VALUE: &str = r#"(?:"[^"]*"|'[^']*'|\S*[^\s;{}])"#;

/// What the platforms print between a keyword and its secret: a type (`0`,
/// `5`, `7`, `8a`, `9`, `sha512`, [`is_type`]) or a word that describes
/// the secret ([`DESCRIBING`]). None, one or more, always followed by the
/// value: the last word of a line is the value, whatever it reads.
const TYPES: &str = r"(?:(?:\d{1,2}[a-z]?|sha-?\d{1,3}|scrypt|hmac-md5|md5|clear|cleartext|clear-text|encrypted|enc|password6|cipher|irreversible-cipher|ciphertext|plain|plaintext|plain-text|text|string|key)\s+)*";

/// How the name of a secret ends in `name=value`.
const NAMED: &str = "(?:password|passwd|passphrase|secret|pre-shared-key|psk|community)";

/// The other names of a secret in RouterOS's `name=value`, from its list of
/// menus with sensitive parameters. `public-key` and `static-transmit-key`
/// are none.
const ROUTEROS_NAMED: &str = r"(?:secrets|(?:sim-)?pin|cak|key|key-val|(?:[a-z0-9]+-)*(?:ah|auth|authentication|enc|encryption|private|preshared|protection|md5)-key|static-key-\d)";

/// A value after `name=`: a word, or what is quoted, where `\"` does not end
/// it, or, in a script that is itself quoted, what stands between two `\"`.
/// A quote with no end takes the rest of the line.
const NAMED_VALUE: &str = r#"(?:\\"(?:[^"\\]|\\[^"])*(?:\\?"\S*|\\?$)|"(?:[^"\\]|\\.)*(?:"\S*|\\?$)|'[^']*(?:'\S*|$)|\S+)"#;

/// The words of [`TYPES`] that describe a secret (#489): FRR and IOS-XR
/// `clear` and `password6`, FortiOS `ENC`, AOS-CX `ciphertext`, PAN-OS `key`,
/// VRP `irreversible-cipher`.
const DESCRIBING: &[&str] = &[
    "hmac-md5",
    "md5",
    "clear",
    "cleartext",
    "clear-text",
    "encrypted",
    "enc",
    "password6",
    "cipher",
    "irreversible-cipher",
    "ciphertext",
    "plain",
    "plaintext",
    "plain-text",
    "text",
    "string",
    "key",
];

/// The most types and describing words looked for before one value.
const MOST_TYPES: usize = 4;

/// Words that follow `authentication` or `authentication md5` and name
/// where the key is, not the key.
const KEY_ELSEWHERE: &[&str] = &["key-string", "key-chain", "keychain"];

/// Words that follow a rule's keyword without being its secret: `password
/// encryption aes`, Junos `password format sha512`, `pre-shared-key
/// address ...`, `key chain X`. A value whose first word is one of them is left as it is.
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
    "minimum-character-changes",
    "minimum-lifetime",
    "maximum-lifetime",
    "change-type",
    "change-interval",
    "encryption",
    "policy",
    "address",
    "set-key",
    "chain",
    "config-key",
    "version",
    "key-chain",
    "strength-check",
];

/// Words the check (and nothing else) lets follow `password`, `secret` or
/// `key`: `crypto key generate rsa`, `ssh key rsa 2048`, `key chain X`,
/// another keyword.
const CHECK_KEEPS: &[&str] = &[
    "generate",
    "zeroize",
    "import",
    "export",
    "storage",
    "decrypt",
    "encrypt",
    "pubkey-chain",
    "rsa",
    "dsa",
    "ecdsa",
    "password",
    "secret",
    "key",
    "community",
    "level",
];

/// Extra rules for one host: what its platform definition's
/// `secret_patterns` adds to the built-in ones. The default adds nothing.
#[derive(Debug, Clone, Default)]
pub struct MaskRules {
    extra: Option<Regex>,
}

impl MaskRules {
    /// The rules a pattern adds: on every line, the text of its first
    /// capture group (or of the whole match, if it has none) is masked.
    /// A blank pattern adds nothing.
    pub fn with_pattern(pattern: Option<&str>) -> Result<Self, regex::Error> {
        let extra = match pattern.map(str::trim).filter(|p| !p.is_empty()) {
            Some(pattern) => Some(Regex::new(pattern)?),
            None => None,
        };
        Ok(Self { extra })
    }

    /// The rules of a host's platform definition (none: the built-in rules
    /// alone). A pattern that cannot be used adds nothing: a definition
    /// with one is never used (`PlatformDefinition::check`).
    pub fn of(definition: Option<&PlatformDefinition>) -> Self {
        Self::with_pattern(definition.and_then(|d| d.secret_patterns.as_deref()))
            .unwrap_or_default()
    }
}

/// A masked configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Masked {
    /// The text with its secrets replaced by [`MASK`].
    pub text: String,
    /// The lines of `text` (counted from 1) where the check found a value
    /// the rules had left, or a word it does not know after a secret:
    /// masked as well, but worth a look, since a rule may be missing.
    pub may_hold_secret: Vec<usize>,
}

/// One rule: `pattern`'s first group is kept, its second is the secret,
/// a third (if it has one) is kept after it; `only` limits it to the lines
/// it returns true for.
struct Rule {
    pattern: Regex,
    only: fn(&str) -> bool,
    after: After,
}

/// What a rule says about the rest of the line after its secret.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    /// Only words known to follow a secret stay ([`tail`]).
    Known,
    /// The secret is whole by its own form (a hash, a URL's password,
    /// `name=value`), so what follows it says nothing about it.
    Any,
    /// It is whole where the next setting (`name=value`) or nothing follows;
    /// else as [`After::Known`].
    Settings,
}

fn always(_: &str) -> bool {
    true
}

fn is_snmp_user(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("snmp") && line.contains(" user ")
}

/// `snmp-server user`, where every platform's `auth` is followed by a key.
fn is_snmp_server_user(line: &str) -> bool {
    line.to_ascii_lowercase().contains("snmp-server user ")
}

/// An SNMPv3 trap host names a user, not a community, and an NX-OS line
/// may name only the host's VRF or interface.
fn holds_a_community(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    // ASA and AOS-CX name it: `host inside 10.0.0.1 community x`.
    if names_its_community(&line) {
        return false;
    }
    let after_host = line
        .split_whitespace()
        .skip_while(|word| *word != "host")
        .nth(2);
    if matches!(
        after_host,
        Some("use-vrf" | "filter-vrf" | "source-interface")
    ) {
        return false;
    }
    let mut words = line.split_whitespace();
    !words.any(|word| word == "version") || {
        let mut words = line.split_whitespace();
        words.by_ref().any(|word| word == "version");
        !matches!(words.next(), Some("3" | "v3"))
    }
}

/// Whether an `snmp-server host` line says `community` before its community.
fn names_its_community(line: &str) -> bool {
    let mut words = line
        .split_whitespace()
        .skip_while(|word| !word.eq_ignore_ascii_case("host"))
        .skip(2);
    words.any(|word| word.eq_ignore_ascii_case("community"))
        // `version 2c community udp-port 162`: the community is `community`.
        && words
            .next()
            .is_some_and(|word| !word.eq_ignore_ascii_case("udp-port"))
}

/// VRP's `authentication-mode md5 x`, not ArubaOS-Switch's
/// `authentication-mode md5 key-value x`.
fn names_no_key_value(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    !line.contains(" key-value ") && !line.contains(" encrypted-key ")
}

/// A VRP trap host's `securityname` is its community, but for version 3.
fn is_no_v3_host(line: &str) -> bool {
    !line
        .split_whitespace()
        .any(|word| word.eq_ignore_ascii_case("v3"))
}

/// VyOS `... public-keys k key 'x'` is no secret, nor the number of a GRE
/// tunnel's `parameters ip key`.
fn names_no_public_key(line: &str) -> bool {
    !line.contains(" public-keys ") && !line.contains(" parameters ip key ")
}

/// RouterOS names a container's variable `key=`, its value is the secret.
fn is_no_container_env(line: &str) -> bool {
    !line.starts_with(place::CONTAINER_ENV)
}

/// A login before `@` in a URL has a rule of its own.
fn holds_no_url(line: &str) -> bool {
    !line.contains("://")
}

fn names_a_server(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("tacacs") || line.contains("radius") || line.contains("server-private")
}

/// Whether `word` is a type as the platforms print one: a number with or
/// without a letter, or a named algorithm.
fn is_type(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if lower == "scrypt" {
        return true;
    }
    if let Some(size) = lower.strip_prefix("sha") {
        let size = size.strip_prefix('-').unwrap_or(size);
        return size.len() <= 3 && is_number(size);
    }
    let digits = lower.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &lower[digits..];
    (1..=2).contains(&digits)
        && (rest.is_empty() || (rest.len() == 1 && rest.as_bytes()[0].is_ascii_lowercase()))
}

/// Whether `word` may stand between a keyword and its secret ([`TYPES`]).
fn is_qualifier(word: &str) -> bool {
    is_type(word) || DESCRIBING.contains(&word.to_ascii_lowercase().as_str())
}

fn is_number(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

/// A line that is only `key x`, `key 7 x`, `key 8a x` (the key of a
/// `tacacs server` block) or `key <id> 7 x` (an EOS MACsec key). A `key 1`
/// of a key chain, a number alone, is no secret.
fn is_bare_key(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        [key, value] => key.eq_ignore_ascii_case("key") && !is_number(value),
        [key, kind, _] => key.eq_ignore_ascii_case("key") && is_qualifier(kind),
        [key, id, kind, _] | [key, id, kind, _, "fallback"] => {
            key.eq_ignore_ascii_case("key")
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && is_type(kind)
        }
        _ => false,
    }
}

/// A line that is `[enable] password|secret [level n] <text>` with no type
/// before the text: IOS takes the rest of the line as the password
/// (`enable password My Pass`, a line's `password`, FRR's `password x`).
fn is_bare_password(line: &str) -> bool {
    let mut words = line.split_whitespace().peekable();
    if words
        .peek()
        .is_some_and(|word| word.eq_ignore_ascii_case("enable"))
    {
        words.next();
    }
    if !words.next().is_some_and(|word| {
        word.eq_ignore_ascii_case("password") || word.eq_ignore_ascii_case("secret")
    }) {
        return false;
    }
    let mut next = words.next();
    if next.is_some_and(|word| word.eq_ignore_ascii_case("level")) {
        words.next();
        next = words.next();
    }
    match next {
        Some(word) => {
            let rest = words.next().is_some();
            // A type is followed by its value; a lone word is the value.
            !(rest && is_type(word)) && !word.starts_with(['"', '\'', '{', '$', '<', '='])
        }
        None => false,
    }
}

/// Not Junos's `ntp authentication-key 1 type md5`, which names the key's
/// algorithm on a line of its own.
fn is_no_key_type(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    !matches!(words.as_slice(), [.., "authentication-key", id, "type", _] if is_number(id))
}

/// Not key number 0 of a chain written on one line (Junos `key-chain KC
/// key 0 start-time x`): the 0 is no type there.
fn is_no_key_chain(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    !line.contains("key-chain ") && !line.contains("keychain ")
}

/// An `snmp-server user` line whose `auth` no rule has masked.
fn knows_no_auth(line: &str) -> bool {
    static MASKED: OnceLock<Regex> = OnceLock::new();
    let masked = MASKED.get_or_init(|| {
        Regex::new(&format!(r"(?i)\bauth\s+(?:\S+\s+){{1,3}}{SECRET}")).expect("a valid pattern")
    });
    is_snmp_server_user(line) && !masked.is_match(line)
}

/// Settings of passwords that hold none, masked as a password otherwise:
/// EOS `password minimum length 8`, `password encryption-key common`,
/// NX-OS `password secure-mode`, AOS-CX `password complexity`,
/// ArubaOS-Switch `password complexity all`, IOS-XR
/// `password inheritance-disable` and LDP's `10.0.0.1:0 password disable`.
fn is_password_setting(line: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            Regex::new(
                r"(?ix)^\s*(?:
                    (?:no\s+)?password\s+(?:minimum\s+length\s+\d+|encryption-key\s+common
                        |secure-mode|complexity(?:\s+all)?|configuration-control
                        |inheritance-disable)
                    | \d+\.\d+\.\d+\.\d+:\d+\s+password\s+disable
                )\s*$",
            )
            .expect("a valid pattern")
        })
        .is_match(line)
}

impl Rule {
    fn new(pattern: String, only: fn(&str) -> bool, after: After) -> Self {
        Self {
            pattern: Regex::new(&pattern).expect("a masking rule is a valid pattern"),
            only,
            after,
        }
    }

    /// One whose secret is whole, on any line.
    fn whole(pattern: String) -> Self {
        Self::new(pattern, always, After::Any)
    }

    /// A login in a URL: `ftp://user:pass@host/`, up to the last `@`, since
    /// the password may hold one. The user may be empty.
    fn url_login() -> Self {
        Self::whole(r"(?i)(\b[a-z][a-z0-9+.-]*://[^\s:/@]*:)(\S+)(@)".to_string())
    }
}

/// The rules for `name=value`, and those for a place whose secret only its
/// name tells ([`place`]). They come before the [`rules`].
fn named_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let named = NAMED_VALUE;
        let (make, whole) = (Rule::new, Rule::whole);
        vec![
            // A RouterOS container's environment: before `name=value`, which
            // may mask a part of its value.
            whole(format!(
                r"(?i)(^{}(?:.*?\s)?value=)({named})",
                place::CONTAINER_ENV
            )),
            // `name = value`, as a settings file has it: the rest of the
            // line. `name=value` (RouterOS `password=x`,
            // `wpa2-pre-shared-key=x`): a word, or what is quoted.
            whole(format!(
                r"(?i)((?:^|[\s,;?&(])[\w.-]*{NAMED}(?:\s+=\s*|=\s+))(\S.*)"
            )),
            whole(format!(r"(?i)((?:^|[\s,;?&(])[\w.-]*{NAMED}=)({named})")),
            make(
                format!(r"(?i)((?:^|\s)(?:[\w-]+\.)*{ROUTEROS_NAMED}=)({named})"),
                is_no_container_env,
                After::Settings,
            ),
            // What only the line's place tells (`mask/place.rs`): RouterOS
            // `/snmp community` `name=x`, FortiOS `set name "x"`, ZeroTier.
            whole(format!(
                r"(?i)(^{}(?:.*?\s)?name=)({named})",
                place::COMMUNITY_NAME
            )),
            whole(format!(
                r"(?i)(^{}\s*set\s+name\s+)(\S.*)",
                place::COMMUNITY_NAME
            )),
            whole(format!(
                r"(?i)(^{}(?:.*?\s)?identity=)({named})",
                place::ZEROTIER
            )),
        ]
    })
}

/// The other rules.
fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let (v, w, t) = (VALUE, WHOLE_VALUE, TYPES);
        let (make, whole) = (Rule::new, Rule::whole);
        let rule = |pattern, only| make(pattern, only, After::Known);
        vec![
            // SONiC's `config_db.json`, and what NVUE prints as YAML.
            whole(r#"(?i)("(?:[\w-]*[_-])?(?:password|password_hashed|passwd|passkey|secret|passphrase|cak|psk|community|bindpw|(?:authentication|md5|auth|private)[_-]key)"\s*:\s*)("(?:[^"\\]|\\.)*")"#.to_string()),
            whole(r"(?i)(^\s*(?:- )?(?:[\w-]+-)?(?:password|passwd|passphrase|secret|md5-key|auth-(?:md5|sha\d*)|encrypt-(?:aes|des)\d*):\s+)(\S.*)".to_string()),
            whole(format!(
                r#"(?i)(^{}\s*)("(?:[^"\\]|\\.)*"|\S.*?)(\s*:(?:\s.*)?)$"#, place::SECRET_NAME
            )),
            whole(format!(
                r#"(?i)(^{}\s*"value"\s*:\s*)("(?:[^"\\]|\\.)*")"#, place::KEY_VALUE
            )),
            whole(format!(
                r"(?i)(^{}\s*value:\s+)(\S.*)", place::KEY_VALUE
            )),
            // Huawei VRP: its ciphers stand between two marks and may hold
            // any other character; `irreversible-cipher x` is a hash.
            whole(
                r"()(%\^%#.*?%\^%#|%@%@.*?%@%@|%\$%\$.*?%\$%\$|%\+%#.*?%\+%#)".to_string(),
            ),
            whole(r"(?i)(\birreversible-cipher\s+)(\S+)".to_string()),
            // Check Point Gaia `grub2-password-hash grub.pbkdf2...`,
            // `password-hash x` (`*`: no login).
            whole(r"(?i)()(\bgrub\.pbkdf2\.\S+)".to_string()),
            whole(r"(?i)(\bpassword-hash\s+)([^\s*!]\S*)".to_string()),
            whole(format!(
                r"(?i)(\b(?:auth|privacy)-pass-phrase(?:-hashed)?\s+)({w})"
            )),
            // NVUE `auth-sha x encrypt-aes x`.
            whole(format!(
                r"(?i)(\ssnmp-server\s.*?\sauth-(?:md5|sha\d*)\s+)({w})"
            )),
            whole(format!(
                r"(?i)(\ssnmp-server\s.*?\sencrypt-(?:aes|des)\d*\s+)({w})"
            )),
            // VyOS `set ... otp key 'x'`.
            make(
                r"(^\s*set\s(?:[^']*\s)?key\s+)('[^']*')\s*$".to_string(),
                names_no_public_key,
                After::Any,
            ),
            // PAN-OS: whatever its master key encrypts starts this way.
            whole(r#"()("?-AQ==[^\s";<]+"?)"#.to_string()),
            // ASA's Cloud Web Security key.
            whole(r"(?i)(^\s*license\s+)([0-9a-f]{32})\s*$".to_string()),
            // EOS TerminAttr's `-cvauth=key,x` (`token` names a file).
            whole(r"(?i)(auth=key,)(\S+)".to_string()),
            // Type 0 is clear text, which IOS takes to the end of the line
            // (`username admin password 0 My Pass Phrase`).
            rule(
                r"(?i)(\b(?:password|secret|key)\s+(?:level\s+\d+\s+)?0\s+)(\S.*)".to_string(),
                is_no_key_chain,
            ),
            // `enable password My Pass`, a line's `password x`: no type,
            // the rest of the line.
            rule(
                r"(?i)(^\s*(?:enable\s+)?(?:password|secret)\s+(?:level\s+\d+\s+)?)(\S.*)"
                    .to_string(),
                is_bare_password,
            ),
            // IOS `mpls ldp password option 1 for ACL 7 x`, `ip msdp password
            // peer 10.0.0.1 7 x`.
            rule(
                format!(
                    r"(?i)(\b(?:ldp\s+(?:vrf\s+\S+\s+)?password\s+(?:fallback|option\s+\d+\s+for\s+\S+)|msdp\s+(?:vrf\s+\S+\s+)?password\s+peer\s+\S+)\s+{t})({v})"
                ),
                always,
            ),
            // EOS `shared-key 8a x`, `passphrase 8a x`.
            rule(
                format!(r"(?i)((?:^|\s)(?:shared-key|passphrase)\s+{t})({v})"),
                always,
            ),
            // IOS TrustSec `sap pmk x mode-list gcm-encrypt`.
            rule(format!(r"(?i)(\bsap\s+pmk\s+)({v})"), always),
            // `password [level n] [0|5|7|8|8a|9] x`, `secret [sha512|scrypt|0..9] x`:
            // enable, username, line, bgp neighbor, ppp, ospf, tacacs...
            rule(
                format!(r"(?i)(\b(?:password|passwd|secret)\s+(?:level\s+\d+\s+)?{t})({v})"),
                always,
            ),
            // PAN-OS `authpwd x`, ASA `radius-common-pw x`, AOS-CX
            // `auth-pass ciphertext x`.
            rule(
                format!(
                    r"(?i)(\b(?:authpwd|privpwd|radius-common-pw|auth-pass|priv-pass)\s+{t})({v})"
                ),
                always,
            ),
            // ASA `logging ftp-server 10.0.0.1 /path user [8] x`.
            rule(
                format!(r"(?i)(\blogging\s+ftp-server\s+\S+\s+\S+\s+\S+\s+{t})({v})"),
                always,
            ),
            // ASA `aaa-server T (inside) host 10.0.0.1 x timeout 20`.
            rule(
                format!(
                    r"(?i)(^\s*aaa-server\s+\S+\s+(?:\([^)]*\)\s+)?host\s+\S+\s+)({v})"
                ),
                always,
            ),
            // ASA `ldap-dn cn=admin,o=example x`.
            rule(
                format!(r#"(?i)(\bldap-dn\s+(?:"[^"]*"|\S+)\s+)({v})"#),
                always,
            ),
            // ASA `failover key [8|hex] x`.
            rule(
                format!(r"(?i)(\bfailover\s+key\s+(?:hex\s+)?{t})({v})"),
                always,
            ),
            // ASA `authentication key eigrp 100 [8] x key-id 1`.
            rule(
                format!(r"(?i)(\bauthentication\s+key\s+eigrp\s+\d+\s+{t})({v})"),
                always,
            ),
            // VRP `ospf authentication-mode md5 1 cipher x`, `rip
            // authentication-mode md5 usual x`, `privacy-mode aes128 x`.
            rule(
                format!(
                    r"(?i)(\bauthentication-mode\s+(?:simple|md5|hmac-[\w-]+|sha[\w-]*)\s+(?:(?:usual|nonstandard)\s+)?(?:\d+\s+)?{t})({v})"
                ),
                names_no_key_value,
            ),
            rule(
                format!(r"(?i)(\bprivacy-mode\s+(?:aes|des|3des)\S*\s+{t})({v})"),
                always,
            ),
            rule(
                format!(
                    r"(?i)(\bvlink-peer\s+\S+\s(?:.*?\s)?(?:simple|md5|hmac-[\w-]+)\s+(?:\d+\s+)?{t})({v})"
                ),
                always,
            ),
            rule(
                format!(
                    r"(?i)(\bsa\s+(?:string-key|(?:authentication|encryption)-hex)\s+(?:inbound|outbound)\s+(?:ah|esp)\s+{t})({v})"
                ),
                always,
            ),
            // VRP `peer 10.0.0.3 password simple x`, `security wpa2 psk
            // pass-phrase x aes`. The value may hold `;` or `{`: `settings`
            // leaves every line of this form to this rule.
            rule(
                format!(
                    r"(?i)(^\s*(?:(?:local-user|super|peer|ppp)\b.*?\s(?:password|key)|set\s+authentication(?:\s+password)?|pre-shared-key)(?:\s+level\s+\d+)?\s+simple\s+)({v}|\S+)\s*$"
                ),
                always,
            ),
            rule(
                format!(r"(?i)(\bsecurity\s+wpa\S*\s+psk\s+pass-phrase\s+)({v})"),
                always,
            ),
            // VyOS `set protocols nhrp tunnel t cisco-authentication x`.
            rule(
                format!(r"(?i)(^\s*set\s+protocols\s+nhrp\s.*?\s(?:cisco-)?authentication\s+)({v})"),
                always,
            ),
            // VyOS `set container name c environment X value 'x'`, `set service
            // monitoring telegraf influxdb authentication token x`.
            whole(
                r"(?i)(^\s*set\s+container\s+name\s+\S+\s+environment\s+\S+\s+value\s+)('[^']*'|\S.*)"
                    .to_string(),
            ),
            whole(format!(
                r"(?i)(^\s*set\s+service\s+monitoring\s+telegraf\s.*?\sauthentication\s+token\s+)({w})"
            )),
            // VRP `mpls rsvp-te authentication plain x`.
            rule(
                r"(?i)(\brsvp-te\s+authentication\s+(?:cipher|plain)\s+)(\S+)".to_string(),
                always,
            ),
            rule(
                format!(r"(?i)(\bmd5-password\s+(?:plain|cipher)\s+\S+\s+)({v})"),
                always,
            ),
            rule(
                format!(r"(?i)(\bsnmp-agent\s+community\s+(?:(?:read|write)\s+)?(?:simple\s+)?{t})({v})"),
                always,
            ),
            rule(
                format!(r"(?i)(\bsnmp-agent\s+target-host\s.*?\ssecurityname\s+{t})({v})"),
                is_no_v3_host,
            ),
            // Gaia `authtype simple x`, VyOS `domain-password
            // plaintext-password x`, Gaia `snmp traps receiver 10.0.0.1
            // version v2 community x`, VyOS `snmp trap-target 10.0.0.1
            // community x`.
            rule(format!(r"(?i)(\b(?:authtype\s+simple|domain-password\s+plaintext-password|area-password\s+plaintext-password)\s+)({v})"), always),
            rule(
                format!(
                    r"(?i)(\bsnmp\s+(?:traps\s+receiver|trap-target)\s+\S+\s(?:.*?\s)?community\s+)({v})"
                ),
                always,
            ),
            // ArubaOS-Switch `encrypted-key x`, `key-value x`, VyOS
            // `md5-key x`.
            rule(
                format!(
                    r"(?i)(\b(?:encrypted-key|encryption-key|key-value|encrypted-authentication-key|md5-key)\s+{t})({v})"
                ),
                always,
            ),
            rule(
                format!(r"(?i)(\bsnmpv3\s+community\s+index\s+{v}\s+name\s+)({v})"),
                always,
            ),
            // NVUE `snmp-server readonly-community x access any`, `ntp key 1
            // value x`.
            rule(
                format!(r"(?i)(\breadonly-community(?:-v6)?\s+)({v})"),
                always,
            ),
            rule(format!(r"(?i)(\bntp\s+(?:\S+\s+)?key\s+\d+\s+value\s+)({v})"), always),
            // Junos `encrypted-password "..."`, `plain-text-password-value`,
            // and any `<word>-password`, `-secret`, `-passphrase` (SR Linux,
            // SNMP `auth-password`, VyOS).
            rule(
                format!(
                    r"(?i)(\b(?:encrypted-password|plain-text-password-value|encrypted-secret|[a-z0-9]+(?:-[a-z0-9]+)*-(?:password|secret|passphrase)(?:-value)?)\s+{t})({v})"
                ),
                always,
            ),
            // Key chains: `key-string [7] x`, MACsec `key-octet-string 7 x`,
            // IOS-XR `key-string password x`.
            rule(
                format!(r"(?i)(\bkey-(?:octet-)?string\s+(?:password\s+)?{t})({v})"),
                always,
            ),
            // `authentication-key x`, `ntp authentication-key 1 md5 x [7]`,
            // Junos `ntp authentication-key 1 type md5 value x`.
            rule(
                format!(
                    r"(?i)(\b(?:authentication-key|trusted-key-secret)\s+(?:\d+\s+(?:(?:type\s+\S+\s+)?value|md5|sha[\w-]*|(?:hmac|cmac)-[\w-]+)\s+)?{t})({v})"
                ),
                is_no_key_type,
            ),
            // `ip ospf message-digest-key 1 md5 [7] x`.
            rule(
                format!(r"(?i)(\bmessage-digest-key\s+\d+\s+\w+\s+{t})({v})"),
                always,
            ),
            // `snmp-server community x ro`, Junos `snmp community x`,
            // IOS `snmp mib community-map x engineid y`.
            rule(
                format!(r"(?i)(\bsnmp(?:-server)?\s+(?:mib\s+)?community(?:-map)?\s+{t})({v})"),
                always,
            ),
            // Junos `set snmp trap-group x targets 10.0.0.1`: the name is the
            // community its traps are sent with.
            whole(format!(r"(?i)(\bsnmp\s+trap-group\s+)({w})")),
            // Junos `snmp proxy p version-v2c snmp-community x`, IOS and NX-OS
            // `rmon event 1 log trap x description y owner z`.
            whole(format!(r"(?i)(\bsnmp-community\s+)({w})")),
            whole(format!(
                r"(?i)(\brmon\s+event\s+\d+\s+(?:log\s+)?trap\s+)({w})"
            )),
            // `snmp-server host 10.0.0.1 [vrf X] [traps|informs] [version 2c] x`
            // (a version 3 host names a user: left alone).
            rule(
                format!(
                    r"(?i)(\bsnmp-server\s+host\s+\S+\s+(?:vrf\s+\S+\s+)?(?:(?:traps|informs)\s+)?(?:version\s+\S+\s+)?{t})({v})"
                ),
                holds_a_community,
            ),
            // ASA `snmp-server host inside 10.0.0.1 community x`, AOS-CX
            // `host 10.0.0.1 trap version v2c community x`, PAN-OS `snmptrap
            // T version v2c server S community x`.
            rule(
                format!(
                    r"(?i)(\b(?:snmp-server\s+host\s+\S+|snmptrap)\s(?:.*?\s)?community\s+{t})({v})"
                ),
                always,
            ),
            // `snmp-server user u g v3 auth md5 x priv aes 128 x`, NX-OS
            // `auth md5 0xAB priv 0xCD localizedkey`, `priv aes-128 x`,
            // `priv aes256 x`, IOS XE `auth sha-2 256 x`.
            rule(
                format!(
                    r"(?i)(\bauth\s+(?:sha-2\s+(?:224|256|384|512)|md5|sha-?\d*)\s+{t})({v})"
                ),
                always,
            ),
            // The same with an algorithm no rule knows: it is masked, and
            // the key goes with the rest of the line.
            rule(format!(r"(?i)(\bauth\s+{t})({v})"), knows_no_auth),
            rule(
                format!(
                    r"(?i)(\bpriv\s+(?:(?:aes(?:-cfb)?-?(?:128|192|256)|aes|des56|des|3des)\s+(?:(?:128|192|256)\s+)?)?{t})({v})"
                ),
                is_snmp_user,
            ),
            // Pre-shared keys: `pre-shared-key [local|remote] [7] x`, Junos
            // `pre-shared-key ascii-text x`, `pre-shared-key ckn x`,
            // `crypto isakmp key [6] x address`.
            rule(
                format!(
                    r"(?i)(\b(?:pre-shared-key|isakmp\s+key|wpa-psk|psk)\s+(?:(?:local|remote|ascii-text|ascii|hexadecimal|hex|ckn|cak)\s+)?{t})({v})"
                ),
                always,
            ),
            // `pre-shared-key address 0.0.0.0 0.0.0.0 key x`,
            // `pre-shared-key hostname peer key x`.
            rule(
                format!(r"(?i)(\b(?:address\s+\S+(?:\s+\S+)?|hostname\s+\S+)\s+key\s+{t})({v})"),
                always,
            ),
            // WLAN `security wpa psk set-key ascii 0 x`.
            rule(
                format!(r"(?i)(\bset-key\s+(?:(?:ascii|hex)\s+)?{t})({v})"),
                always,
            ),
            // WEP: `security static-wep-key encryption 104 ascii 0 x 1`.
            whole(
                r"(?i)(\bstatic-wep-key\s+encryption\s+\d+\s+(?:ascii|hex)\s+(?:[08]\s+)?)(\S+)"
                    .to_string(),
            ),
            // The Umbrella token of IOS XE.
            whole(format!(r"(?i)(^{}\s*token\s+)(\S.*)", place::UMBRELLA)),
            // Variables of EEM scripts: `event manager environment
            // _email_password x`.
            whole(
                r"(?i)(\bevent\s+manager\s+environment\s+\S*(?:password|passwd|passphrase|secret|_pass|_pwd?)\s+)(\S.*)"
                    .to_string(),
            ),
            // `key config-key password-encrypt x`.
            rule(
                format!(r"(?i)(\bkey\s+config-key\s+password-encrypt\s+)({v})"),
                always,
            ),
            // Junos `ascii-text x`, `hexadecimal-text`.
            rule(format!(r"(?i)(\b(?:ascii-text|hexadecimal-text)\s+)({v})"), always),
            // `key [7|8a] x` of a TACACS+ or RADIUS server, on a line that
            // names one.
            rule(
                format!(r"(?i)((?:^|\s)key\s+{t})({v})"),
                names_a_server,
            ),
            // A line of nothing but `key [type] x` (a `tacacs server`
            // block) or `key <id> <type> x` (EOS MACsec).
            rule(
                format!(r"(?i)(^\s*key\s+(?:\S+\s+)?{t})({v})"),
                is_bare_key,
            ),
            // RADIUS change of authorization: `client 10.0.0.1 server-key
            // [7] x`, `server-key x`.
            rule(format!(r"(?i)(\bserver-key\s+{t})({v})"), always),
            // HSRP `standby 1 authentication [text] x` (not `md5
            // key-string`).
            rule(
                format!(r"(?i)(\bstandby\s+(?:\d+\s+)?authentication\s+{t})({v})"),
                always,
            ),
            // VRRP `vrrp 1 authentication text x`, NX-OS `authentication
            // text x`, EOS `vrrp 1 peer authentication text x`, RIP
            // `ip rip authentication string x`, IOS-XR `text-authentication x`.
            rule(
                format!(
                    r"(?i)(\b(?:authentication\s+(?:text|string)|text-authentication)\s+{t})({v})"
                ),
                always,
            ),
            // NHRP `ip nhrp authentication x`.
            rule(format!(r"(?i)(\bnhrp\s+authentication\s+{t})({v})"), always),
            // NX-OS `ip pim hello-authentication ah-md5 3 x`.
            rule(
                format!(r"(?i)(\bhello-authentication\s+(?:ah-\S+\s+)?{t})({v})"),
                always,
            ),
            // EOS IS-IS `authentication key 7 x`, `authentication key-id 1
            // algorithm sha-256 key 7 x`.
            rule(
                format!(
                    r"(?i)(\b(?:authentication|algorithm\s+\S+)\s+key\s+(?:(?:ascii-text|hexadecimal)\s+)?{t})({v})"
                ),
                always,
            ),
            // Named EIGRP `authentication mode hmac-sha-256 [7] x`.
            rule(
                format!(r"(?i)(\bauthentication\s+mode\s+hmac-sha-256\s+{t})({v})"),
                always,
            ),
            // OSPFv3 with IPsec: `authentication ipsec spi 256 md5 [7] x`,
            // `encryption ipsec spi 256 esp aes-cbc 128 x sha1 x`, IOS-XR
            // `esp aes 256 clear x authentication sha1 password x`.
            rule(
                format!(
                    r"(?i)(\bspi\s+\d+\s+esp\s+(?:aes-cbc\s+\d+|aes-\d+-cbc|aes(?:\s+(?:128|192|256))?|3des-cbc|3des|des-cbc|des)\s+(?:password\s+)?{t})({v})"
                ),
                always,
            ),
            rule(
                format!(r"(?i)(\bspi\s+\d+\s(?:.*?\s)?(?:md5|sha1)\s+(?:passphrase\s+|password\s+)?{t})({v})"),
                always,
            ),
            // A crypto map's manual keys: `set session-key inbound ah 300 x`.
            rule(
                r"(?i)(\bsession-key\s+(?:inbound|outbound)\s+)(\S.*)".to_string(),
                always,
            ),
            // FRR PCEP `tcp-md5-auth x`, PAN-OS `snmp-community-string x`.
            rule(
                format!(r"(?i)(\b(?:tcp-md5-auth|community-string)\s+{t})({v})"),
                always,
            ),
            // FortiOS prints `ENC` before every secret, AOS-CX `ciphertext`
            // or `plaintext`, whatever the word before it is.
            rule(format!(r"((?:^|\s)ENC\s+)({v})"), always),
            rule(
                format!(r"(?i)(\b(?:ciphertext|plaintext)\s+)({v})"),
                always,
            ),
            // Private and pre-shared keys by name: Junos and WireGuard
            // `private-key`, VyOS `private key`, wg-quick `PrivateKey = x`,
            // `PresharedKey`, SR Linux `secret-key`, MACsec `cak`.
            rule(
                format!(
                    r"(?i)(\b(?:private-key|private\s+key|privatekey|preshared-key|presharedkey|secret-key|shared-secret|cak)(?:\s*=\s*|\s+){t})({v})"
                ),
                always,
            ),
            Rule::url_login(),
            // The same without a URL: IOS `mail-server user:pass@host`, EEM
            // `mail server "user:pass@host"` and the variable that holds it.
            // The user may be an address itself.
            make(
                r#"(?i)(\b(?:mail[-\s]server|event\s+manager\s+environment\s+\S+)\s+"?[^\s:"]+:)([^\s"]+)(@)"#
                    .to_string(),
                holds_no_url,
                After::Any,
            ),
            // A certificate or key in base64 on one line (VyOS `pki`):
            // DER always starts `MII`.
            whole(r#"()(["']?MII[A-Za-z0-9+/=]{20,}["']?)"#.to_string()),
            // Hashes anywhere: `$1$`, `$5$`, `$6$`, `$8$`, `$9$`, `$y$`,
            // `$2b$`, SR Linux `$aes1$`.
            whole(
                r#"()("?\$(?:[0-9]{1,2}|2[aby]|[a-z]{1,6}[0-9]{0,2})\$[^\s";]+"?)"#.to_string(),
            ),
        ]
    })
}

/// The words whose lines are free text.
fn is_free_text(line: &str) -> bool {
    let trimmed = line.trim_start();
    let first = trimmed.split_whitespace().next().unwrap_or("");
    trimmed.starts_with('!')
        || trimmed.starts_with('#')
        || matches!(
            first.to_ascii_lowercase().as_str(),
            "description" | "remark" | "alias" | "banner" | "comment"
        )
        || free_text_later().captures(line).is_some_and(|found| {
            // A secret may come before it on the line: the rules look.
            found.name("before").is_none_or(|before| {
                let lower = before.as_str().to_ascii_lowercase();
                ![
                    "passw",
                    "passphrase",
                    "secret",
                    "key",
                    "community",
                    "psk",
                    "cak",
                    "pwd",
                    "auth",
                    "phash",
                    "://",
                    "$",
                    "-aq==",
                ]
                .iter()
                .any(|word| lower.contains(word))
            })
        })
}

/// Free text that does not start its line but is all that follows:
/// `neighbor 10.0.0.1 description x`, `10 remark x`, Junos and PAN-OS `set
/// ... description "x"`, FortiOS `set comments "x"`, ASA `name 10.0.0.1 h1
/// description x`.
fn free_text_later() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?ix)^\s*(?:
            neighbor\s+\S+\s+description\s
            | (?:ip|ipv6)\s+prefix-list\s+\S+\s+description\s
            | name\s+\S+\s+\S+\s+description\s
            | set\s+(?:description|comments?)\s+(?:"(?:[^"\\]|\\.)*"|\S+)\s*$
            | (?:(?:ipv6\s+)?access-list\s+\S+\s+)?(?:(?:sequence\s+)?\d+\s+)?remark\s
            | (?:nv\s+)?set\s(?P<before>[^"']*)\s(?:description|comment)\s+(?:"[^"]*"|'[^']*'|\S+)\s*$
            )"#,
        )
        .expect("a valid pattern")
    })
}

/// Where a word that names a secret is followed by a setting of several
/// words, not the secret: the group is empty, at the first of them. What
/// secret comes after them, a rule of its own masks.
fn settings() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?ix)
            \bldp\s+(?:vrf\s+\S+\s+)?password\s+()
                (?:required|rollover|fallback|option\s+\d+\s+for)(?:\s|$)
            | \bmsdp\s+(?:vrf\s+\S+\s+)?password\s+() peer\s
            | \bsxp\s+connection\s+peer\s.*\spassword\s+() (?:default|none)(?:\s|$)
            | \bpassword\s+() shared-secret\s+() profile\s
            | \bshared-secret\s+() profile\s
            | \b(?:area|domain|lsp|hello)-password\s+() key-?chain\s
            | \bauthentication\s+key\s+() eigrp\s+\d+\s
            | \bfailover\s+key\s+() hex\s
            | \bauth\s+\S+\s+() auth-pass\s
            | \bpriv\s+\S+\s+() priv-pass\s
            | ^\s*aaa-server\s+\S+\s+(?:\([^)]*\)\s+)?host\s+\S+\s+() timeout\s+\d+\s*$
            | \bmd5-password\s+(?:plain|cipher)\s+() \S+\s+\S
            | ^\s*(?:(?:local-user|super|peer|ppp)\b.*?\s(?:password|key)
                |set\s+authentication(?:\s+password)?|pre-shared-key)
                (?:\s+level\s+\d+)?\s+() simple\s+\S+\s*$
            | \bsecurity\s+wpa\S*\s+psk\s+() pass-phrase\s
            | \bsnmp-agent\s+community\s+() (?:read|write)\s
            | \bsnmpv3\s+community\s+() index\s
            | \bprompt-secret\s+() \S
            | password\s+() plaintext-password\s
            | \bauthentication\s+psk\s+() \S+\s+(?:id|secret)\s
            | \bopenvpn\s+shared-secret\s+() \S+\s+(?:key|version)\s
            | \bpublic-keys\s+\S+\s+key\s+() \S
            | \bparameters\s+ip\s+key\s+() \S
            | \bauthorized-key\s+\S+\s+key\s+() \S
            | \bpassphrase\s+() (?:lifetime|warntime|gracetime)\s",
        )
        .expect("a valid pattern")
    })
}

/// Where in `text` one of [`settings`] starts.
fn settings_in(text: &str) -> Vec<usize> {
    settings()
        .captures_iter(text)
        .flat_map(|captures| {
            captures
                .iter()
                .skip(1)
                .flatten()
                .map(|group| group.start())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What the rules ask about a whole line, found once, when first asked.
struct Whole<'a> {
    text: &'a str,
    settings: OnceCell<Vec<usize>>,
    line: OnceCell<tail::Line>,
}

impl<'a> Whole<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            settings: OnceCell::new(),
            line: OnceCell::new(),
        }
    }

    /// Whether the word at `at` starts one of [`settings`].
    fn is_setting(&self, at: usize) -> bool {
        self.settings
            .get_or_init(|| settings_in(self.text))
            .binary_search(&at)
            .is_ok()
    }

    /// Whether the value at `start` to `end`, taken for a secret, is a
    /// word that follows one ([`tail::Line::follows`]).
    fn follows_a_secret(&self, start: usize, end: usize) -> bool {
        let last = end >= self.text.trim_end().len();
        self.line
            .get_or_init(|| tail::Line::of(self.text))
            .follows(&self.text[start..end], last)
    }
}

/// Whether a rule's value is exempt: right after the command
/// word, a word that is no secret (`password encryption aes`); after a type
/// or a level (`password 0 encryption`) it is the secret.
fn exempt(whole: &Whole, captures: &Captures) -> bool {
    let value = captures.get(2).expect("a rule's second group");
    let (at, end, value) = (value.start(), value.end(), value.as_str());
    // `password = <masked>`: the `name = value` rule was here.
    if value.starts_with('=') {
        return value.contains(MASK) || (value == "=" && whole.text[end..].trim() == MASK);
    }
    if whole.is_setting(at) {
        return true;
    }
    // `cak=<masked>`: the `name=value` rule was here.
    if value == MASK && captures[1].ends_with('=') {
        return true;
    }
    if is_a_setting_s_value(whole.text, captures, value) {
        return true;
    }
    let last = captures[1]
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .to_ascii_lowercase();
    let directly = matches!(
        last.as_str(),
        "password" | "secret" | "pre-shared-key" | "psk" | "key" | "authentication"
    );
    let first = value
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if KEY_ELSEWHERE.contains(&first.as_str()) && may_name_a_chain().is_match(&captures[1]) {
        return true;
    }
    (directly && NOT_A_SECRET.contains(&first.as_str()))
        || (last == "pre-shared-key" && first == "hostname")
}

fn is_setting_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}

/// Whether `word` is `name=value`, and not a cipher in base64, which may end
/// in `=` or `==`.
fn is_name_and_value(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, value)| {
        is_setting_name(name) && !value.is_empty() && !value.starts_with('=')
    })
}

/// Whether a rule's keyword is itself the value of a RouterOS setting
/// (`auth-method=pre-shared-key peer=x`, `authentication-types=wpa2-psk
/// name=x`): what follows it is the next setting.
fn is_a_setting_s_value(text: &str, captures: &Captures, next: &str) -> bool {
    let start = captures.get(0).expect("a match").start();
    let word = text[..start]
        .rfind(char::is_whitespace)
        .map_or(&text[..start], |at| text[at..start].trim_start());
    !captures[0].starts_with(char::is_whitespace)
        && word.split_once('=').is_some_and(|(name, value)| {
            is_setting_name(name)
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b','))
        })
        && is_name_and_value(next)
}

/// What a key chain's name may follow in place of a key.
fn may_name_a_chain() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\bauthentication(?:-mode)?\s|\bldp\s+(?:vrf\s+\S+\s+)?password\s")
            .expect("a valid pattern")
    })
}

/// The first group of `captures`, without its last word when that word may
/// be the secret itself: it reads like a type, but the value after it is a
/// word that follows a secret (`community 42 RO`: the community is `42`).
/// Both are masked then, since either may be the secret.
fn without_a_doubtful_type<'a>(whole: &Whole, captures: &'a Captures) -> &'a str {
    let prefix = captures.get(1).map_or("", |prefix| prefix.as_str());
    let last_word = |text: &str| {
        let text = text.trim_end();
        text.rfind(char::is_whitespace).map_or(0, |at| {
            at + text[at..].chars().next().map_or(0, char::len_utf8)
        })
    };
    let start = last_word(prefix);
    let before = prefix[..start].trim_end();
    // The `2c` of `version 2c` is no type.
    let version = before[last_word(before)..].eq_ignore_ascii_case("version");
    let value = captures.get(2).expect("a rule's second group");
    if start > 0
        && !version
        && is_qualifier(prefix[start..].trim_end())
        && whole.follows_a_secret(value.start(), value.end())
    {
        &prefix[..start]
    } else {
        prefix
    }
}

/// One line through the rules, and whether what follows a secret in it
/// was masked too, not being known.
fn mask_line(line: &str) -> (String, bool) {
    if is_password_setting(line) {
        return (line.to_string(), false);
    }
    masked_by(line, named_rules().iter().chain(rules()))
}

/// `line` with what `rules` find masked, as [`mask_line`] says it.
fn masked_by<'r>(line: &str, rules: impl Iterator<Item = &'r Rule>) -> (String, bool) {
    let mut text = line.to_string();
    for rule in rules {
        if !(rule.only)(&text) {
            continue;
        }
        let whole = Whole::new(&text);
        let keep = |captures: &Captures| {
            if exempt(&whole, captures) {
                return captures[0].to_string();
            }
            let after = captures.get(3).map_or("", |m| m.as_str());
            let next = captures.get(0).map_or("", |all| &whole.text[all.end()..]);
            let next = next.split_whitespace().next();
            if rule.after == After::Any
                || (rule.after == After::Settings && next.is_none_or(is_name_and_value))
            {
                return format!("{}{MASK}{after}", &captures[1]);
            }
            let before = without_a_doubtful_type(&whole, captures);
            format!("{before}{SECRET}{after}")
        };
        text = rule.pattern.replace_all(&text, keep).into_owned();
    }
    mask_rest(&text)
}

/// A line of a configuration in JSON whose names are commands, as EOS prints
/// it (`"shared-key 7 x": null`, `"interface Ethernet1": {`): each command
/// masked as the line it is, and the rest as any line. `None` for another
/// line.
fn mask_commands_in_json(line: &str) -> Option<(String, bool)> {
    static COMMAND: OnceLock<Regex> = OnceLock::new();
    let command = COMMAND.get_or_init(|| {
        Regex::new(
            r#"(?x) "( (?:[^"\\]|\\.)* )" \s*:\s* (?:null\b|\{)
            | ^\s* "( (?:[^"\\]|\\.)* )" \s*,?\s*$"#,
        )
        .expect("a valid pattern")
    });
    let both = |text: &str| {
        if is_free_text(text) {
            return (text.to_string(), false);
        }
        let (masked, flagged) = mask_line(text);
        match check_line(&masked) {
            Some(checked) => (checked, true),
            None => (masked, flagged),
        }
    };
    let (mut out, mut flagged, mut at) = (String::with_capacity(line.len()), false, 0);
    for found in command.captures_iter(line) {
        let text = found.get(1).or(found.get(2)).expect("one of the two");
        // One word is a name as any JSON has it.
        if !text.as_str().trim().contains(char::is_whitespace) {
            continue;
        }
        for part in [&line[at..text.start()], text.as_str()] {
            let (part, seen) = both(part);
            out.push_str(&part);
            flagged |= seen;
        }
        at = text.end();
    }
    if at == 0 {
        return None;
    }
    let (rest, seen) = both(&line[at..]);
    out.push_str(&rest);
    Some((out, flagged | seen))
}

/// `text` with the rest of the line after its secrets looked at
/// ([`tail::mask_tail`]) and [`MASK`] in their place.
fn mask_rest(text: &str) -> (String, bool) {
    let (text, unknown) = tail::mask_tail(text);
    (text.replace(SECRET, MASK), unknown)
}

/// `line` with what `extra` matches masked: its first group, or the whole
/// match.
fn mask_extra(line: &str, extra: &Regex) -> String {
    extra
        .replace_all(line, |captures: &Captures| {
            let whole = captures.get(0).expect("a match");
            let secret = captures.get(1).unwrap_or(whole);
            if secret.as_str().is_empty() || secret.as_str() == MASK {
                return whole.as_str().to_string();
            }
            format!(
                "{}{MASK}{}",
                &line[whole.start()..secret.start()],
                &line[secret.end()..whole.end()]
            )
        })
        .into_owned()
}

fn check_patterns() -> &'static [Regex; 2] {
    static PATTERNS: OnceLock<[Regex; 2]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // A hash form.
            Regex::new(r#"\$(?:[0-9]{1,2}|[a-z]{1,6}[0-9]{0,2})\$[^\s";]+"#)
                .expect("a valid pattern"),
            // A type and a long cipher (`7 0822455D0A16`, `8a 1A2B...`).
            Regex::new(r"(?i)(?:^|\s)(?:[05-9]|[0-9]{1,2}[a-z])\s+([0-9a-f]{12,})(?:\s|;|$)")
                .expect("a valid pattern"),
        ]
    })
}

fn word_spans() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\S+").expect("a valid pattern"))
}

/// What the check lets follow a secret word.
fn check_keeps(word: &str) -> bool {
    let lower = word.trim_end_matches(';').to_ascii_lowercase();
    lower.is_empty()
        || lower.contains(&MASK.to_ascii_lowercase())
        || lower.bytes().all(|b| b.is_ascii_punctuation())
        || is_keyword(word)
}

/// Whether `word` is a keyword that may follow a secret word.
fn is_keyword(word: &str) -> bool {
    let lower = word.trim_end_matches(';').to_ascii_lowercase();
    NOT_A_SECRET.contains(&lower.as_str()) || CHECK_KEEPS.contains(&lower.as_str())
}

/// What the check reads a word that may come before a secret as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    Nothing,
    Key,
    Authentication,
    Secret,
}

/// What `word` names on `line` (`words`): a value that is a secret follows
/// it, unless it is one of the words [`check_keeps`] knows.
fn names(word: &str, words: &[&str], snmp: bool) -> Names {
    let lower = word.trim_end_matches(';').to_ascii_lowercase();
    match lower.as_str() {
        "key" => Names::Key,
        "community" if snmp => Names::Secret,
        "authentication" if is_interface_authentication(words) => Names::Authentication,
        "server-key"
        | "snmp-community"
        | "pre-shared-key"
        | "hello-authentication"
        | "passwd"
        | "psksecret"
        | "passphrase"
        | "shared-key" => Names::Secret,
        // `area-password`, `ppk-secret` too.
        _ if lower == "password"
            || lower == "secret"
            || lower.ends_with("-password")
            || lower.ends_with("-secret") =>
        {
            Names::Secret
        }
        _ => Names::Nothing,
    }
}

/// Whether `authentication` on this line is a routing protocol's or a
/// gateway protocol's, whose key may follow it (`ip nhrp authentication
/// x`), not how users log in (`aaa authentication`, `ip http
/// authentication local`).
fn is_interface_authentication(words: &[&str]) -> bool {
    let from = usize::from(words.first().is_some_and(|w| w.eq_ignore_ascii_case("no")));
    let word = |at: usize| words.get(from + at).map(|word| word.to_ascii_lowercase());
    matches!(
        word(0).as_deref(),
        Some("ip" | "ipv6" | "isis" | "ospfv3" | "standby" | "vrrp" | "glbp" | "hsrp")
    ) && !matches!(
        word(1).as_deref(),
        Some("http" | "ssh" | "admission" | "auth-proxy" | "ftp" | "scp")
    )
}

/// Words that follow `authentication` on such a line without being its
/// key.
const AUTHENTICATION_KEEPS: &[&str] = &[
    "mode",
    "md5",
    "ietf-md5",
    "null",
    "message-digest",
    "key-chain",
    "keychain",
    "key-string",
    "key-id",
    "key",
    "ipsec",
    "send-only",
    "check",
    "level-1",
    "level-2",
];

/// What a numbered key of a key chain holds, on one line with its number
/// (Junos `key 1 secret x`, SR Linux `key 1 authentication-key x`).
const KEY_HOLDS: &[&str] = &[
    "secret",
    "key-string",
    "authentication-key",
    "algorithm",
    "cryptographic-algorithm",
    "options",
    "start-time",
    "end-time",
    "type",
    "index",
    "{",
    // The number is of an NTP server's key.
    "prefer",
    "version",
    "source",
    "iburst",
    "burst",
];

/// Words between `pre-shared-key` and its key: whose it is, or its form.
const PRE_SHARED_KEY_OF: &[&str] = &[
    "local",
    "remote",
    "ascii-text",
    "ascii",
    "hexadecimal",
    "hex",
    "ckn",
    "cak",
];

/// A byte range of a line.
type Span = (usize, usize);

/// The spans of `line` the check finds unmasked: those whose
/// form is a secret's, and those that follow a word that names one.
fn unmasked(line: &str) -> (Vec<Span>, Vec<Span>) {
    let mut forms = Vec::new();
    let [hash, cipher] = check_patterns();
    for found in hash.find_iter(line) {
        forms.push((found.start(), found.end()));
    }
    for captures in cipher.captures_iter(line) {
        let value = captures.get(1).expect("the cipher group");
        forms.push((value.start(), value.end()));
    }
    let mut named = Vec::new();
    let settings = settings_in(line);
    let lower = line.to_ascii_lowercase();
    let snmp = lower.contains("snmp");
    // `ntp server 10.0.0.1 key 1 prefer`, `key-chain KC key 1 ...`.
    let numbers_its_keys =
        lower.contains("ntp ") || lower.contains("key-chain") || lower.contains("keychain");
    let spans: Vec<_> = word_spans().find_iter(line).collect();
    let words: Vec<&str> = spans.iter().map(|word| word.as_str()).collect();
    for (index, word) in words.iter().enumerate() {
        let kind = names(word, &words, snmp);
        if kind == Names::Nothing {
            continue;
        }
        let mut next = index + 1;
        if kind == Names::Key {
            // `key 1` of a key chain: an id, then whatever the key holds. A
            // single digit may be a type too (`key 7 x`).
            if words.get(next).is_some_and(|w| is_number(w))
                && !(words[next].len() == 1
                    && !numbers_its_keys
                    && words.get(next + 1).is_some_and(|w| {
                        !KEY_HOLDS.contains(&w.trim_end_matches(';').to_ascii_lowercase().as_str())
                    }))
            {
                continue;
            }
            // `key <ckn> 7 <cak>` (EOS MACsec): the name, then the type.
            if words.get(next + 1).is_some_and(|w| is_type(w)) && words.get(next + 2).is_some() {
                next += 1;
            }
        } else if words
            .get(next)
            .is_some_and(|w| w.eq_ignore_ascii_case("level"))
        {
            next += 2;
        }
        // `pre-shared-key local x`, `pre-shared-key ascii-text x`.
        if word.eq_ignore_ascii_case("pre-shared-key")
            && words
                .get(next)
                .is_some_and(|w| PRE_SHARED_KEY_OF.contains(&w.to_ascii_lowercase().as_str()))
        {
            next += 1;
        }
        // The types and describing words before a value; the last word of a
        // line is the value.
        for _ in 0..MOST_TYPES {
            if words
                .get(next)
                .is_some_and(|w| is_qualifier(w) || w.to_ascii_lowercase().starts_with("ah-"))
                && words.get(next + 1).is_some()
            {
                next += 1;
            }
        }
        let Some(value) = words.get(next) else {
            continue;
        };
        if settings.binary_search(&spans[next].start()).is_ok() {
            continue;
        }
        let lower = value.trim_end_matches(';').to_ascii_lowercase();
        // After a type, a keyword is the secret (`key encrypted policy`).
        let direct = next == index + 1 || kind == Names::Authentication;
        let kept = (check_keeps(value) && (direct || !is_keyword(value)))
            || (word.eq_ignore_ascii_case("pre-shared-key") && lower == "hostname")
            || (kind == Names::Authentication
                && (AUTHENTICATION_KEEPS.contains(&lower.as_str())
                    || lower.parse::<std::net::Ipv4Addr>().is_ok()));
        if !kept {
            let start = spans[next].start();
            named.push((start, start + value.trim_end_matches(';').len()));
        }
    }
    for spans in [&mut forms, &mut named] {
        spans.retain(|(start, end)| !line[*start..*end].contains(MASK));
        spans.sort_unstable();
        spans.dedup();
    }
    (forms, named)
}

/// `line` with what the check finds masked, or `None` when it finds
/// nothing. After a value found by the word before it, only known words
/// stay, as after a rule's.
fn check_line(line: &str) -> Option<String> {
    if is_password_setting(line) {
        return None;
    }
    let (forms, named) = unmasked(line);
    if forms.is_empty() && named.is_empty() {
        return None;
    }
    let mut spans: Vec<_> = forms
        .into_iter()
        .map(|(start, end)| (start, end, MASK))
        .chain(named.into_iter().map(|(start, end)| (start, end, SECRET)))
        .collect();
    spans.sort_unstable();
    Some(mask_rest(&mask_spans(line, &spans)).0)
}

/// `line` with each of `spans` replaced by its mark (overlapping spans merged).
fn mask_spans(line: &str, spans: &[(usize, usize, &str)]) -> String {
    let mut text = String::with_capacity(line.len());
    let mut at = 0;
    for &(start, end, mark) in spans {
        if end <= at {
            continue;
        }
        let start = start.max(at);
        text.push_str(&line[at..start]);
        text.push_str(mark);
        at = end;
    }
    text.push_str(&line[at..]);
    text
}

fn pem_begin() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"-----BEGIN [A-Za-z0-9 ]+-----").expect("a valid pattern"))
}

fn pem_end() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"-----END [A-Za-z0-9 ]+-----").expect("a valid pattern"))
}

/// From the first `-----BEGIN` to the last `-----END` of a text.
fn pem_whole() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?s)(-----BEGIN [A-Za-z0-9 ]+-----).*(-----END [A-Za-z0-9 ]+-----)")
            .expect("a valid pattern")
    })
}

/// Whether `line` is nothing but hexadecimal groups: with `starts`, at
/// least two of eight digits (an IOS certificate's line); else any.
fn is_hex_line(line: &str, starts: bool) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    !words.is_empty()
        && words
            .iter()
            .all(|word| word.bytes().all(|b| b.is_ascii_hexdigit()))
        && (!starts || words.iter().filter(|word| word.len() == 8).count() >= 2)
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// What masking builds, line by line.
struct Output<'a> {
    rules: &'a MaskRules,
    places: place::Places,
    lines: Vec<String>,
    /// For each of `lines`, the first line of the text it stands for.
    from: Vec<usize>,
    /// The line of the text that is being masked, from 0.
    at: usize,
    flagged: Vec<usize>,
}

impl Output<'_> {
    fn push(&mut self, line: String, cr: &str) {
        self.lines.push(line + cr);
        self.from.push(self.at);
    }

    /// One line outside a block: rules, the platform's, then the check.
    fn push_masked(&mut self, line: &str, cr: &str) {
        let (text, flagged) = self.mask(line);
        self.push_flagged(text, flagged, cr);
    }

    fn push_flagged(&mut self, text: String, flagged: bool, cr: &str) {
        if flagged {
            self.flagged.push(self.lines.len() + 1);
        }
        self.push(text, cr);
    }

    /// `line` masked, and whether it is to be reported.
    fn mask(&mut self, line: &str) -> (String, bool) {
        // The rules and the check read what `before` says as the line's
        // own first word; it holds no secret, so it comes off unchanged.
        let before = self.places.of(line);
        if before.is_empty() {
            if let Some((mut text, flagged)) = mask_commands_in_json(line) {
                if let Some(extra) = &self.rules.extra {
                    text = mask_extra(&text, extra);
                }
                return (text, flagged);
            }
        }
        let free = is_free_text(line);
        let (mut text, mut flagged) = if free {
            (line.to_string(), false)
        } else {
            let (text, flagged) = mask_line(&format!("{before}{line}"));
            (without(before, text), flagged)
        };
        if let Some(extra) = &self.rules.extra {
            text = mask_extra(&text, extra);
        }
        if !free {
            if let Some(checked) = check_line(&format!("{before}{text}")) {
                text = without(before, checked);
                flagged = true;
            }
        }
        (text, flagged)
    }

    /// What stands beside a block on its line, masked.
    fn beside_block(&mut self, text: &str) -> String {
        let (mut text, mut flagged) = mask_line(text);
        if let Some(extra) = &self.rules.extra {
            text = mask_extra(&text, extra);
        }
        if let Some(checked) = check_line(&text) {
            text = checked;
            flagged = true;
        }
        let line = self.lines.len() + 1;
        if flagged && self.flagged.last() != Some(&line) {
            self.flagged.push(line);
        }
        text
    }

    /// The keys and certificates that begin on `line`, whose next line is
    /// `lines[index]`: what is between their marks is masked, and what is
    /// beside them as any text. One may begin where another ended. The index
    /// of the line to go on with.
    fn push_blocks(&mut self, line: &str, cr: &str, lines: &[&str], mut index: usize) -> usize {
        // What of the line is masked already, and what is not yet.
        let (mut done, mut rest, mut cr) = (String::new(), line, cr);
        while let Some(begin) = pem_begin().find(rest) {
            done += &self.beside_block(&rest[..begin.start()]);
            done += begin.as_str();
            let after = &rest[begin.end()..];
            if let Some(end) = pem_end().find(after) {
                if !after[..end.start()].trim().is_empty() {
                    done += MASK;
                }
                done += end.as_str();
                rest = &after[end.end()..];
                continue;
            }
            let mut inside = !after.trim().is_empty();
            if inside {
                done += MASK;
            }
            self.push(std::mem::take(&mut done), cr);
            let mut mark_indent: Option<(&str, &str)> = None;
            let mut ended = None;
            while index < lines.len() {
                let (next, next_cr) = split_cr(lines[index]);
                index += 1;
                if let Some(end) = pem_end().find(next) {
                    inside |= !next[..end.start()].trim().is_empty();
                    ended = Some((next, end, next_cr));
                    break;
                }
                inside |= !next.trim().is_empty();
                mark_indent.get_or_insert((indent(next), next_cr));
            }
            if inside {
                let (spaces, mark_cr) = mark_indent.unwrap_or(("", cr));
                self.at += 1;
                self.push(format!("{spaces}{MASK}"), mark_cr);
            }
            let Some((next, end, next_cr)) = ended else {
                return index;
            };
            self.at = index - 1;
            done = format!("{}{}", indent(next), end.as_str());
            rest = &next[end.end()..];
            cr = next_cr;
        }
        done += &self.beside_block(rest);
        self.push(done, cr);
        index
    }

    /// The lines of a RouterOS export that are one, broken with `\`: masked
    /// as one, since a break may stand inside a secret, and one line from
    /// then on. When nothing in them is masked so, each is masked by itself
    /// (they may be another platform's).
    fn push_joined(&mut self, broken: &[&str]) {
        let mut joined = String::new();
        for (index, line) in broken.iter().enumerate() {
            let line = split_cr(line).0;
            let line = if index == 0 { line } else { line.trim_start() };
            let goes_on = index + 1 < broken.len();
            joined.push_str(if goes_on {
                line.strip_suffix('\\').unwrap_or(line)
            } else {
                line
            });
        }
        // A key in a script's text is on this one line.
        let without_keys = pem_whole()
            .replace_all(&joined, format!("$1{MASK}$2"))
            .into_owned();
        let (text, flagged) = self.mask(&without_keys);
        if text == joined {
            for line in broken {
                let (line, cr) = split_cr(line);
                self.push_masked(line, cr);
                self.at += 1;
            }
        } else {
            let cr = split_cr(broken[broken.len() - 1]).1;
            self.push_flagged(text, flagged, cr);
        }
    }
}

/// `text` without the word [`place::Places::of`] put before it.
fn without(before: &str, text: String) -> String {
    match text.strip_prefix(before) {
        Some(rest) => rest.to_string(),
        None => text,
    }
}

/// A line without its `\r`, and the `\r`.
fn split_cr(line: &str) -> (&str, &str) {
    match line.strip_suffix('\r') {
        Some(line) => (line, "\r"),
        None => (line, ""),
    }
}

/// `text` masked with the built-in rules and `rules`, and the lines the
/// check found (see the module's notes). Line endings are kept.
pub fn mask_config(text: &str, rules: &MaskRules) -> Masked {
    let out = masked_lines(text, rules);
    Masked {
        text: out.lines.join("\n"),
        may_hold_secret: out.flagged,
    }
}

/// What each line of `text` (as `\n` ends them) is once masked, to quote one
/// by its number: the lines of a key or a certificate, which
/// [`mask_config`] makes one, are each that one.
pub(crate) fn mask_each_line(text: &str, rules: &MaskRules) -> Vec<String> {
    let masked = masked_lines(text, rules);
    let count = text.split('\n').count();
    let mut each = Vec::with_capacity(count);
    for (index, line) in masked.lines.iter().enumerate() {
        let next = masked.from.get(index + 1).copied().unwrap_or(count);
        while each.len() < next {
            each.push(split_cr(line).0.to_string());
        }
    }
    each
}

fn masked_lines<'r>(text: &str, rules: &'r MaskRules) -> Output<'r> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Output {
        rules,
        places: place::Places::default(),
        lines: Vec::with_capacity(lines.len()),
        from: Vec::with_capacity(lines.len()),
        at: 0,
        flagged: Vec::new(),
    };
    let mut index = 0;
    while index < lines.len() {
        let (line, cr) = split_cr(lines[index]);
        out.at = index;
        index += 1;
        if pem_begin().is_match(line) {
            index = out.push_blocks(line, cr, &lines, index);
            continue;
        }
        if is_hex_line(line, true) {
            let spaces = indent(line).to_string();
            while index < lines.len() && is_hex_line(split_cr(lines[index]).0, false) {
                index += 1;
            }
            out.push(format!("{spaces}{MASK}"), cr);
            continue;
        }
        let first = index - 1;
        while index < lines.len()
            && place::goes_on(line, split_cr(lines[index]).0)
            && split_cr(lines[index - 1]).0.ends_with('\\')
        {
            index += 1;
        }
        // A block that begins in one of them and ends after them is no part
        // of a broken line: the pass over blocks takes it.
        if let Some(begin) = (first..index).find(|at| pem_begin().is_match(lines[*at])) {
            if !lines[begin..index]
                .iter()
                .any(|line| pem_end().is_match(line))
            {
                index = begin;
            }
        }
        if index > first + 1 {
            out.push_joined(&lines[first..index]);
        } else {
            out.push_masked(line, cr);
        }
    }
    out
}

/// `text` with every secret the built-in rules know replaced by [`MASK`]
/// ([`mask_config`] with no platform rules).
pub fn mask_secrets(text: &str) -> String {
    mask_config(text, &MaskRules::default()).text
}

/// Masks lines as they are typed, one after another: what a line holds may
/// only be told by the mode or menu an earlier one entered.
#[derive(Default)]
pub(crate) struct TypedLines {
    places: place::Places,
}

impl TypedLines {
    /// `line`, typed at `prompt`, with the secrets masked that its place
    /// tells and, of a RouterOS command (`routeros`), those it gives as
    /// `name=value` or in a URL. All others are [`mask_secrets`]'s.
    pub(crate) fn mask(&mut self, prompt: &str, line: &str, routeros: bool) -> String {
        static URL: OnceLock<Rule> = OnceLock::new();
        let before = self.places.of_typed(prompt, line);
        let placed = format!("{before}{line}");
        let masked = if routeros {
            let url = URL.get_or_init(Rule::url_login);
            masked_by(&placed, named_rules().iter().chain([url])).0
        } else if before.is_empty() {
            return line.to_string();
        } else {
            let masked = mask_line(&placed).0;
            check_line(&masked).unwrap_or(masked)
        };
        without(before, masked)
    }
}

/// Whether `line` begins a key or certificate in PEM (`-----BEGIN ...`) that
/// it does not end.
pub(crate) fn begins_block(line: &str) -> bool {
    let last = pem_begin().find_iter(line).last();
    last.is_some_and(|begin| !pem_end().is_match(&line[begin.end()..]))
}

/// Where in `line` the mark stands that ends such a block.
pub(crate) fn block_end(line: &str) -> Option<usize> {
    pem_end().find(line).map(|end| end.start())
}

#[cfg(test)]
mod each_line {
    use super::*;

    /// Line by line it is what [`mask_config`] makes of the text up to that
    /// line: what comes after a line does not change it.
    #[test]
    fn each_line_is_the_last_one_of_what_ends_with_it() {
        let text =
            "hostname r1\r\ncertificate self-signed 01\r\n  30820330 30820218 A0030201\r\n  \
                    31312F30 2D060355 04031326\r\n  \tquit\r\nsnmp-server community Hidden RW\r\n\
                    -----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUeM\nMIIBszCCAVmgAwIBAgIUeN\n\
                    -----END CERTIFICATE-----\nusername bob password 7 02050D480809\n\
                    -----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\nend\n";
        let rules = MaskRules::default();
        let each = mask_each_line(text, &rules);
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(each.len(), lines.len());
        for (index, line) in each.iter().enumerate() {
            let until = mask_config(&lines[..=index].join("\n"), &rules).text;
            let last = until.split('\n').next_back().unwrap();
            assert_eq!(line, split_cr(last).0, "line {}", index + 1);
        }
        assert_eq!(each[3], format!("  {MASK}"));
        assert!(each[5].ends_with(&format!("{MASK} RW")), "{}", each[5]);
        assert_eq!(each[13], "end");

        // Lines joined by a `\` are quoted as the one they make.
        let joined = "/interface wireless set password=\"Hid\\\n    den\" name=a\n/end";
        let each = mask_each_line(joined, &rules);
        assert_eq!(each.len(), 3);
        assert!(!each.concat().contains("Hid"), "{each:?}");
        assert_eq!(each[2], "/end");
    }
}
