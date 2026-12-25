//! Two rules that hold for any input of their kind, tried on made up ones
//! (#500): a planted secret is never in a masked configuration, and a
//! guarded command is found however it is spaced and whatever control
//! characters are in it. A failure is cut down to the shortest input that
//! still breaks the rule: put it in `config_masking.rs` or
//! `command_guard.rs` as a test of its own.

use enodix_core::configs::{mask_config, mask_secrets, MaskRules, MASK};
use enodix_core::guard::CommandGuard;
use enodix_core::platform::BUILT_IN_PLATFORMS;
use proptest::prelude::*;
use proptest::sample::{select, Index};

/// 2000 inputs for each rule, or as many as `PROPTEST_CASES` says (the
/// nightly job tries more). No file of failures is kept: one becomes a test.
fn config() -> ProptestConfig {
    let default = ProptestConfig::default();
    ProptestConfig {
        cases: if std::env::var_os("PROPTEST_CASES").is_some() {
            default.cases
        } else {
            2000
        },
        failure_persistence: None,
        ..default
    }
}

// --- Masking ---

/// Lines that hold a secret where `{}` is, as the platforms print them.
const SECRET_LINES: &[&str] = &[
    // Cisco IOS, IOS XE, NX-OS.
    "enable secret {}",
    "enable secret 5 {}",
    "enable secret 9 {}",
    "enable password 7 {}",
    "enable password level 15 {}",
    "username admin privilege 15 secret 9 {}",
    "username bob password 7 {} role network-admin",
    "username admin password 0 {}",
    " password 7 {}",
    " neighbor 10.0.0.2 password 7 {}",
    " ip ospf message-digest-key 1 md5 7 {}",
    " ip ospf authentication-key {}",
    "ntp authentication-key 1 md5 {}",
    "  key-string 7 {}",
    "snmp-server community {} RO 10",
    "snmp-server community {} view v1 rw",
    "snmp-server host 10.1.1.1 version 2c {}",
    "snmp-server host 10.0.0.1 vrf MGMT informs version 2c {} udp-port 162",
    "snmp-server user ops grp v3 auth sha {} priv aes 128 {}",
    "tacacs-server host 10.0.0.5 key 7 {}",
    "radius-server key 7 \"{}\"",
    " server-private 10.0.0.9 key 7 {}",
    "crypto isakmp key 6 {} address 203.0.113.1",
    " pre-shared-key local 7 {}",
    " standby 1 authentication md5 key-string 7 {}",
    " ppp chap password 0 {}",
    // Arista EOS.
    "enable secret sha512 {}",
    "username admin role network-admin secret sha512 {}",
    "tacacs-server key 8a {}",
    "   neighbor 10.0.0.2 password 8a {}",
    "      key 1234abcd 7 {}",
    // Junos.
    "set system root-authentication encrypted-password \"{}\"",
    "                encrypted-password \"{}\"; ## SECRET-DATA",
    "set system tacplus-server 10.0.0.5 secret \"{}\"",
    "set snmp community {} authorization read-only",
    "set protocols bgp group x authentication-key \"{}\"",
    "set security ike policy p1 pre-shared-key ascii-text \"{}\"",
    // Nokia SR Linux, FRR, WireGuard, VyOS, a settings file.
    "/system aaa server-group tacacs1 server 10.0.0.5 tacacs secret-key {}",
    "/system aaa authentication admin-user password {}",
    " neighbor 10.0.0.2 password {}",
    "PrivateKey = {}",
    "set interfaces wireguard wg0 private-key {}",
    "password={}",
    " path ftp://backup:{}@10.0.0.9/configs/",
];

/// Lines that hold none, around the others.
const OTHER_LINES: &[&str] = &[
    "",
    "!",
    "hostname r1",
    "interface GigabitEthernet0/1",
    " description uplink to the core",
    " ip address 192.0.2.1 255.255.255.0",
    "router bgp 65001",
    "aaa authentication login default group tacacs+ local",
    "service password-encryption",
    "end",
];

/// How much of a secret, in characters, may not be left anywhere.
const PIECE: usize = 6;

/// A secret: what a hash, a cipher or a typed password holds. Not a quote
/// or a blank, which end a value.
fn secret() -> impl Strategy<Value = String> {
    "[A-Za-z0-9$][!#-&(-~]{7,30}"
}

/// A line that holds `secret`, indented and spaced as a configuration may
/// be, and with its words in capitals or not.
fn line_with(line: &str, secret: &str, indent: usize, blanks: &str, capitals: bool) -> String {
    let body = line.trim_start();
    let own = &line[..line.len() - body.len()];
    let spaced = if body.contains('"') || body.contains(" = ") {
        body.to_string()
    } else {
        body.split(' ').collect::<Vec<_>>().join(blanks)
    };
    let spaced = if capitals {
        spaced.to_ascii_uppercase()
    } else {
        spaced
    };
    format!(
        "{}{own}{}",
        " ".repeat(indent),
        spaced.replace("{}", secret)
    )
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_planted_secret_is_never_in_a_masked_configuration(
        line in select(SECRET_LINES),
        secret in secret(),
        indent in 0usize..5,
        blanks in select(&[" ", "  ", "\t"][..]),
        capitals in any::<bool>(),
        before in prop::collection::vec(select(OTHER_LINES), 0..4),
        after in prop::collection::vec(select(OTHER_LINES), 0..4),
        line_end in select(&["\n", "\r\n"][..]),
    ) {
        let holds = line_with(line, &secret, indent, blanks, capitals);
        let mut lines = before;
        lines.push(&holds);
        lines.extend(after);
        let config = lines.join(line_end);

        let masked = mask_config(&config, &MaskRules::default()).text;

        // What the configuration says beside the secret may stay.
        let rest = config.replace(&secret, "\n");
        let secret: Vec<char> = secret.chars().collect();
        for piece in secret.windows(PIECE) {
            let piece: String = piece.iter().collect();
            prop_assert!(
                rest.contains(&piece) || !masked.contains(&piece),
                "{piece:?} of the secret is left:\n{masked}"
            );
        }
        prop_assert!(masked.contains(MASK));
        prop_assert_eq!(
            masked.split(line_end).count(),
            lines.len(),
            "lines are gone:\n{}", masked
        );
        prop_assert_eq!(mask_secrets(&masked), masked.clone(), "masked twice");
    }
}

// --- The command guard ---

/// The characters that a line editor, a terminal or a pager may take out of
/// a line, or act on: C0 and C1 controls, DEL and the ones that show as
/// nothing. No line break, and no tab (a rule of its own).
fn control() -> impl Strategy<Value = char> {
    prop_oneof![
        prop::char::range('\u{0}', '\u{8}'),
        prop::char::range('\u{b}', '\u{c}'),
        prop::char::range('\u{e}', '\u{1f}'),
        prop::char::range('\u{7f}', '\u{84}'),
        prop::char::range('\u{86}', '\u{9f}'),
        prop::char::range('\u{200b}', '\u{200f}'),
        Just('\u{feff}'),
    ]
}

/// One word of a guarded command, as the guard writes it (`rel[oad]`,
/// `<when>`, `<number>`), given in a form that a device takes: `letters` picks how much
/// of it is typed, `capitals` which letters are capitals.
fn typed(word: &str, letters: &Index, capitals: u32) -> String {
    let form = if word == "<number>" {
        "10"
    } else if word.starts_with('<') {
        "in"
    } else if let Some((least, rest)) = word.split_once('[') {
        let rest = rest.trim_end_matches(']');
        let more = letters.index(rest.len() + 1);
        return cased(&format!("{least}{}", &rest[..more]), capitals);
    } else {
        word
    };
    cased(form, capitals)
}

fn cased(word: &str, capitals: u32) -> String {
    word.chars()
        .enumerate()
        .map(|(at, c)| {
            if capitals >> (at % 32) & 1 == 1 {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

/// A guard, one of its commands as it is written, and that command as it
/// may be typed, word by word.
fn guarded() -> impl Strategy<Value = (CommandGuard, String, Vec<String>)> {
    let platform = prop::option::of(select(
        BUILT_IN_PLATFORMS
            .iter()
            .map(|platform| platform.name)
            .collect::<Vec<_>>(),
    ));
    (
        platform,
        any::<Index>(),
        prop::collection::vec((any::<Index>(), any::<u32>()), 8),
    )
        .prop_map(|(platform, which, forms)| {
            let guard = CommandGuard::for_platform(platform, &[]);
            let command = guard.commands()[which.index(guard.commands().len())]
                .command
                .clone();
            let words = command
                .split(' ')
                .zip(&forms)
                .map(|(word, (letters, capitals))| typed(word, letters, *capitals))
                .collect();
            (guard, command, words)
        })
}

/// What may follow the command on its line.
fn arguments() -> impl Strategy<Value = &'static str> {
    select(&["", " in 5", " force", " /noconfirm", " 10.0.0.1"][..])
}

/// `line` with each of `extra` put in where its index says.
fn with_put_in(line: &str, extra: &[(Index, char)]) -> String {
    let mut line: Vec<char> = line.chars().collect();
    for (at, c) in extra {
        line.insert(at.index(line.len() + 1), *c);
    }
    line.into_iter().collect()
}

fn asks(guard: &CommandGuard, line: &str) -> bool {
    !guard.check([line]).is_empty()
}

proptest! {
    #![proptest_config(config())]

    /// Blanks of any number between the words and around them, spaces and
    /// tabs, and control characters anywhere, inside a word too.
    #[test]
    fn a_guarded_command_is_found_with_blanks_and_control_characters_in_it(
        (guard, command, words) in guarded(),
        blanks in prop::collection::vec("[ \t]{1,4}", 9),
        arguments in arguments(),
        controls in prop::collection::vec((any::<Index>(), control()), 0..5),
    ) {
        let mut line = blanks[8].clone();
        for (word, blank) in words.iter().zip(&blanks) {
            line.push_str(word);
            line.push_str(blank);
        }
        line.push_str(arguments);
        let line = with_put_in(&line, &controls);
        prop_assert!(asks(&guard, &line), "{command:?} is not found in {line:?}");
    }

    /// Tabs inside a word, which do nothing where they complete nothing.
    /// The words are then set apart with spaces: the guard's limits name a
    /// line with tabs of both kinds.
    #[test]
    fn a_guarded_command_is_found_with_tabs_inside_its_words(
        (guard, command, words) in guarded(),
        arguments in arguments(),
        tabs in prop::collection::vec(any::<Index>(), 1..4),
    ) {
        let line = format!("{}{arguments}", words.join(" "));
        let tabs: Vec<_> = tabs.into_iter().map(|at| (at, '\t')).collect();
        let line = with_put_in(&line, &tabs);
        prop_assert!(asks(&guard, &line), "{command:?} is not found in {line:?}");
    }
}
