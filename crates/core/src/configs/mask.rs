//! Masking secrets (#163, part 4; #346): the text of a configuration with
//! its passwords, keys, community strings, hashes, private keys and
//! certificates replaced by [`MASK`], for when a configuration leaves the
//! app (the git store, a copy saved or copied out). The kept versions are
//! never changed: masking happens on the way out only.
//!
//! Three passes, each one failing safe (when unsure, mask):
//!
//! - **Blocks** of several lines: everything between a `-----BEGIN ...-----`
//!   line and its `-----END ...-----` line (a private key, a certificate, an
//!   OpenVPN or other static key, on any platform), and a run of lines of
//!   nothing but hexadecimal groups (an IOS certificate or public key, up
//!   to its `quit`), become one line holding [`MASK`]. A block with no end
//!   is masked to the end of the text. This is the one place lines are
//!   dropped: the rest of the text keeps its lines.
//! - **Rules**, one line at a time, keeping everything around the secret
//!   (the command, the type, the rest of the line), so a masked
//!   configuration still reads and diffs like the real one, except that a
//!   changed secret is no change. The type slot takes what the platforms
//!   print (`0`, `7`, `8a`, `sha512`); after type `0` (clear text) the
//!   secret runs to the end of the line, as it does for a bare `enable
//!   password` or `password` line. The rules know Cisco IOS, IOS XE and
//!   NX-OS, Arista EOS, Junos (`set` and braces), Nokia SR Linux, FRR, and
//!   the private keys of WireGuard and VyOS, whatever the host's platform
//!   is. A platform definition adds its own ([`MaskRules`]).
//! - **A check** of what is left: a known hash form, a type followed by a
//!   long cipher, or a `password`, `secret`, `key` (or on an SNMP line,
//!   `community`) word followed by a value that is not masked. Such a
//!   value is masked too, and its line is reported ([`Masked`]), so a gap
//!   in the rules is seen rather than committed in silence.
//!
//! Free text is left alone (a `description`, a remark, a `!` or `#`
//! comment line). Secrets the rules cannot tell from other text stay: see
//! `docs/guide/config-backups.md`. The regex crate has no look-around.

use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::platform::PlatformDefinition;

/// What a secret is replaced by.
pub const MASK: &str = "<masked>";

/// A secret's value: quoted (Junos, NX-OS, VyOS) or a word up to a `;` or
/// a `{` (a Junos `password {` opens a block, it holds no secret).
const VALUE: &str = r#"(?:"[^"]*"|'[^']*'|[^\s;{]+)"#;

/// The type of an encrypted or hashed value as the platforms print it
/// (`0`, `5`, `7`, `8a`, `9`, `sha512`): a number with a letter or a
/// named algorithm. Always followed by the value.
const TYPE: &str = r"(?:\d{1,2}[a-z]?|sha512|sha256|scrypt)";

/// Words that follow a rule's keyword without being its secret: `password
/// encryption aes`, Junos `password format sha512`, `pre-shared-key
/// address ...`, `key chain X`, `standby 1 authentication md5`. A value
/// whose first word is one of them is left as it is.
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
    "md5",
    "key-chain",
    "strength-check",
];

/// Words the check (and nothing else) lets follow `password`, `secret` or
/// `key`: `crypto key generate rsa`, `key chain X`, another keyword.
const CHECK_KEEPS: &[&str] = &[
    "generate",
    "zeroize",
    "import",
    "export",
    "storage",
    "decrypt",
    "encrypt",
    "pubkey-chain",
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
    /// the rules had left: masked as well, but worth a look, since a rule
    /// may be missing.
    pub may_hold_secret: Vec<usize>,
}

/// One rule: `pattern`'s first group is kept, its second is the secret,
/// a third (if it has one) is kept after it; `only` limits it to the lines
/// it returns true for.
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

/// Whether `word` is a type as the platforms print one ([`TYPE`]).
fn is_type(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if matches!(lower.as_str(), "sha512" | "sha256" | "scrypt") {
        return true;
    }
    let digits = lower.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &lower[digits..];
    (1..=2).contains(&digits)
        && (rest.is_empty() || (rest.len() == 1 && rest.as_bytes()[0].is_ascii_lowercase()))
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
        [key, kind, _] => key.eq_ignore_ascii_case("key") && is_type(kind),
        [key, id, kind, _] => {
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
            !(rest && is_type(word)) && !word.starts_with(['"', '\'', '{', '$', '<'])
        }
        None => false,
    }
}

/// The rules.
fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let (v, t) = (VALUE, TYPE);
        let rule = |pattern: String, only: fn(&str) -> bool| Rule {
            pattern: Regex::new(&pattern).expect("a masking rule is a valid pattern"),
            only,
        };
        vec![
            // Type 0 is clear text, which IOS takes to the end of the line
            // (`username admin password 0 My Pass Phrase`).
            rule(
                r"(?i)(\b(?:password|secret|key)\s+(?:level\s+\d+\s+)?0\s+)(\S.*)".to_string(),
                always,
            ),
            // `enable password My Pass`, a line's `password x`: no type,
            // the rest of the line.
            rule(
                r"(?i)(^\s*(?:enable\s+)?(?:password|secret)\s+(?:level\s+\d+\s+)?)(\S.*)"
                    .to_string(),
                is_bare_password,
            ),
            // `password [level n] [0|5|7|8|8a|9] x`, `secret [sha512|scrypt|0..9] x`:
            // enable, username, line, bgp neighbor, ppp, ospf, tacacs...
            rule(
                format!(r"(?i)(\b(?:password|secret)\s+(?:level\s+\d+\s+)?(?:{t}\s+)?)({v})"),
                always,
            ),
            // Junos `encrypted-password "..."`, `plain-text-password-value`,
            // and any `<word>-password`, `-secret`, `-passphrase` (SR Linux,
            // SNMP `auth-password`, VyOS).
            rule(
                format!(
                    r"(?i)(\b(?:encrypted-password|plain-text-password-value|encrypted-secret|[a-z0-9]+(?:-[a-z0-9]+)*-(?:password|secret|passphrase)(?:-value)?)\s+(?:{t}\s+)?)({v})"
                ),
                always,
            ),
            // Key chains: `key-string [7] x`, MACsec `key-octet-string 7 x`.
            rule(
                format!(r"(?i)(\bkey-(?:octet-)?string\s+(?:{t}\s+)?)({v})"),
                always,
            ),
            // `authentication-key x`, `ntp authentication-key 1 md5 x [7]`.
            rule(
                format!(
                    r"(?i)(\b(?:authentication-key|trusted-key-secret)\s+(?:\d+\s+(?:md5|sha1|sha256|hmac-sha-1|hmac-sha-256|cmac-aes-128)\s+)?(?:{t}\s+)?)({v})"
                ),
                always,
            ),
            // `ip ospf message-digest-key 1 md5 [7] x`.
            rule(
                format!(r"(?i)(\bmessage-digest-key\s+\d+\s+\w+\s+(?:{t}\s+)?)({v})"),
                always,
            ),
            // `snmp-server community x ro`, Junos `snmp community x`.
            rule(format!(r"(?i)(\bsnmp(?:-server)?\s+community\s+)({v})"), always),
            // `snmp-server host 10.0.0.1 [vrf X] [traps|informs] [version 2c] x`
            // (a version 3 host names a user: left alone).
            rule(
                format!(
                    r"(?i)(\bsnmp-server\s+host\s+\S+\s+(?:vrf\s+\S+\s+)?(?:(?:traps|informs)\s+)?(?:version\s+\S+\s+)?)({v})"
                ),
                is_not_v3,
            ),
            // `snmp-server user u g v3 auth md5 x priv aes 128 x`, NX-OS
            // `auth md5 0xAB priv 0xCD localizedkey`, `priv aes-128 x`,
            // `priv aes256 x`.
            rule(
                format!(r"(?i)(\bauth\s+(?:md5|sha\d*)\s+(?:{t}\s+)?)({v})"),
                always,
            ),
            rule(
                format!(
                    r"(?i)(\bpriv\s+(?:(?:aes-?(?:128|192|256)|aes|des|3des)\s+(?:(?:128|192|256)\s+)?)?(?:{t}\s+)?)({v})"
                ),
                is_snmp_user,
            ),
            // Pre-shared keys: `pre-shared-key [local|remote] [7] x`, Junos
            // `pre-shared-key ascii-text x`, `pre-shared-key ckn x`,
            // `crypto isakmp key [6] x address`.
            rule(
                format!(
                    r"(?i)(\b(?:pre-shared-key|isakmp\s+key|wpa-psk|psk)\s+(?:(?:local|remote|ascii-text|ascii|hexadecimal|hex|ckn|cak)\s+)?(?:{t}\s+)?)({v})"
                ),
                always,
            ),
            // `pre-shared-key address 0.0.0.0 0.0.0.0 key x`.
            rule(
                format!(r"(?i)(\baddress\s+\S+(?:\s+\S+)?\s+key\s+(?:{t}\s+)?)({v})"),
                always,
            ),
            // WLAN `security wpa psk set-key ascii 0 x`.
            rule(
                format!(r"(?i)(\bset-key\s+(?:(?:ascii|hex)\s+)?(?:{t}\s+)?)({v})"),
                always,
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
                format!(r"(?i)((?:^|\s)key\s+(?:{t}\s+)?)({v})"),
                names_a_server,
            ),
            // A line of nothing but `key [type] x` (a `tacacs server`
            // block) or `key <id> <type> x` (EOS MACsec).
            rule(
                format!(r"(?i)(^\s*key\s+(?:\S+\s+)?(?:{t}\s+)?)({v})"),
                is_bare_key,
            ),
            // HSRP `standby 1 authentication [text] x` (not `md5`).
            rule(
                format!(r"(?i)(\bstandby\s+(?:\d+\s+)?authentication\s+(?:text\s+)?)({v})"),
                always,
            ),
            // VRRP `vrrp 1 authentication text x`, NX-OS `authentication
            // text x`, EOS `vrrp 1 peer authentication text x`.
            rule(format!(r"(?i)(\bauthentication\s+text\s+)({v})"), always),
            // Private and pre-shared keys by name: Junos and WireGuard
            // `private-key`, VyOS `private key`, wg-quick `PrivateKey = x`,
            // `PresharedKey`, SR Linux `secret-key`, MACsec `cak`.
            rule(
                format!(
                    r"(?i)(\b(?:private-key|private\s+key|privatekey|preshared-key|presharedkey|secret-key|shared-secret|cak)(?:\s*=\s*|\s+)(?:{t}\s+)?)({v})"
                ),
                always,
            ),
            // A login in a URL: `ftp://user:pass@host/`.
            rule(
                r"(?i)(\b[a-z][a-z0-9+.-]*://[^\s:/@]+:)([^\s@/]+)(@)".to_string(),
                always,
            ),
            // A certificate or key in base64 on one line (VyOS `pki`):
            // DER always starts `MII`.
            rule(
                r#"()(["']?MII[A-Za-z0-9+/=]{20,}["']?)"#.to_string(),
                always,
            ),
            // Hashes anywhere: `$1$`, `$5$`, `$6$`, `$8$`, `$9$`, `$y$`,
            // `$2b$`, SR Linux `$aes1$`.
            rule(
                r#"()("?\$(?:[0-9]{1,2}|2[aby]|[a-z]{1,6}[0-9]{0,2})\$[^\s";]+"?)"#.to_string(),
                always,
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
}

/// Whether a rule's value is exempt: right after the command word, a word
/// that is no secret (`password encryption aes`); after a type or a level
/// (`password 0 encryption`) it is the secret.
fn exempt(captures: &Captures) -> bool {
    let value = &captures[2];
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
    directly && NOT_A_SECRET.contains(&first.as_str())
}

/// One line through the rules.
fn mask_line(line: &str) -> String {
    let keep = |captures: &Captures| {
        if exempt(captures) {
            captures[0].to_string()
        } else {
            let after = captures.get(3).map_or("", |m| m.as_str());
            format!("{}{MASK}{after}", &captures[1])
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
        || NOT_A_SECRET.contains(&lower.as_str())
        || CHECK_KEEPS.contains(&lower.as_str())
}

/// The spans (byte ranges) of `line` the check finds unmasked.
fn unmasked(line: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let [hash, cipher] = check_patterns();
    for found in hash.find_iter(line) {
        spans.push((found.start(), found.end()));
    }
    for captures in cipher.captures_iter(line) {
        let value = captures.get(1).expect("the cipher group");
        spans.push((value.start(), value.end()));
    }
    let snmp = line.to_ascii_lowercase().contains("snmp");
    let words: Vec<_> = word_spans().find_iter(line).collect();
    for (index, word) in words.iter().enumerate() {
        let lower = word.as_str().to_ascii_lowercase();
        let lower = lower.trim_end_matches(';');
        let is_key = lower == "key";
        if !(matches!(lower, "password" | "secret") || is_key || (snmp && lower == "community")) {
            continue;
        }
        let mut next = index + 1;
        if is_key {
            // `key 1` of a key chain: an id, then whatever the key holds.
            if words.get(next).is_some_and(|w| is_number(w.as_str())) {
                continue;
            }
            // `key <ckn> 7 <cak>` (EOS MACsec): the name, then the type.
            if words.get(next + 1).is_some_and(|w| is_type(w.as_str()))
                && words.get(next + 2).is_some()
            {
                next += 1;
            }
        } else if words
            .get(next)
            .is_some_and(|w| w.as_str().eq_ignore_ascii_case("level"))
        {
            next += 2;
        }
        if words.get(next).is_some_and(|w| is_type(w.as_str())) && words.get(next + 1).is_some() {
            next += 1;
        }
        if let Some(value) = words.get(next) {
            if !check_keeps(value.as_str()) {
                let end = value.start() + value.as_str().trim_end_matches(';').len();
                spans.push((value.start(), end));
            }
        }
    }
    spans.retain(|(start, end)| !line[*start..*end].contains(MASK));
    spans.sort_unstable();
    spans.dedup();
    spans
}

/// `line` with `spans` masked (overlapping spans merged).
fn mask_spans(line: &str, spans: &[(usize, usize)]) -> String {
    let mut text = String::with_capacity(line.len());
    let mut at = 0;
    for &(start, end) in spans {
        if end <= at {
            continue;
        }
        let start = start.max(at);
        text.push_str(&line[at..start]);
        text.push_str(MASK);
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
    lines: Vec<String>,
    flagged: Vec<usize>,
}

impl Output<'_> {
    fn push(&mut self, line: String, cr: &str) {
        self.lines.push(line + cr);
    }

    /// One line outside a block: rules, the platform's, then the check.
    fn push_masked(&mut self, line: &str, cr: &str) {
        let mut text = if is_free_text(line) {
            line.to_string()
        } else {
            mask_line(line)
        };
        if let Some(extra) = &self.rules.extra {
            text = mask_extra(&text, extra);
        }
        if !is_free_text(line) {
            let spans = unmasked(&text);
            if !spans.is_empty() {
                text = mask_spans(&text, &spans);
                self.flagged.push(self.lines.len() + 1);
            }
        }
        self.push(text, cr);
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
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Output {
        rules,
        lines: Vec::with_capacity(lines.len()),
        flagged: Vec::new(),
    };
    let mut index = 0;
    while index < lines.len() {
        let (line, cr) = split_cr(lines[index]);
        index += 1;
        if let Some(begin) = pem_begin().find(line) {
            let before = mask_line(&line[..begin.start()]);
            let after = &line[begin.end()..];
            if let Some(end) = pem_end().find(after) {
                // Begin and end on one line.
                let inside = if after[..end.start()].trim().is_empty() {
                    ""
                } else {
                    MASK
                };
                out.push(
                    format!(
                        "{before}{}{inside}{}",
                        begin.as_str(),
                        &after[end.start()..]
                    ),
                    cr,
                );
                continue;
            }
            let mut inside = !after.trim().is_empty();
            let head = if inside { MASK } else { "" };
            out.push(format!("{before}{}{head}", begin.as_str()), cr);
            let mut mark_indent: Option<(String, &str)> = None;
            let mut end_line = None;
            while index < lines.len() {
                let (next, next_cr) = split_cr(lines[index]);
                index += 1;
                if let Some(end) = pem_end().find(next) {
                    if !next[..end.start()].trim().is_empty() {
                        inside = true;
                    }
                    end_line = Some((format!("{}{}", indent(next), &next[end.start()..]), next_cr));
                    break;
                }
                if !next.trim().is_empty() {
                    inside = true;
                }
                if mark_indent.is_none() {
                    mark_indent = Some((indent(next).to_string(), next_cr));
                }
            }
            if inside {
                let (spaces, mark_cr) = mark_indent.unwrap_or((String::new(), cr));
                out.push(format!("{spaces}{MASK}"), mark_cr);
            }
            if let Some((end, end_cr)) = end_line {
                out.push(end, end_cr);
            }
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
        out.push_masked(line, cr);
    }
    Masked {
        text: out.lines.join("\n"),
        may_hold_secret: out.flagged,
    }
}

/// `text` with every secret the built-in rules know replaced by [`MASK`]
/// ([`mask_config`] with no platform rules).
pub fn mask_secrets(text: &str) -> String {
    mask_config(text, &MaskRules::default()).text
}
