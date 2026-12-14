//! The plans the interface tests are given (`src/test/paste-plans.json`).
//!
//! The interface's vitest tests stand in for the shell with a fake
//! `paste_plan`. So that the fake cannot drift from the rule, it answers
//! only from this file, and this test fails when the file is not what the
//! core plans (default preferences). After changing the rule or the cases,
//! rewrite the file with `UPDATE_PASTE_PLANS=1 cargo test -p enodix-core
//! --test paste_plan_fixtures` and look at the diff. (Prettier skips the
//! file, so what this writes needs no formatting.)

use std::fs;
use std::path::PathBuf;

use enodix_core::guard::CommandGuard;
use enodix_core::keymap::KeyAction;
use enodix_core::paste::{plan_paste, PasteGate, PasteRules, PasteSafety, SessionNow};
use enodix_core::preferences::Preferences;
use enodix_core::session::SessionId;
use enodix_core::workspace::{Encoding, Environment};
use serde_json::{json, Value};

/// The texts the interface tests paste, with the host's environment and
/// encoding.
const CASES: &[(&str, Option<Environment>, Encoding)] = &[
    ("show version", None, Encoding::Utf8),
    (
        "show version",
        Some(Environment::Production),
        Encoding::Utf8,
    ),
    ("show version\nshow clock\n", None, Encoding::Utf8),
    ("conf t\nend\n", None, Encoding::Utf8),
    // A keymap text with two lines (#101).
    ("conf t\nreload\n", None, Encoding::Utf8),
    (
        "conf t\nreload\n",
        Some(Environment::Production),
        Encoding::Utf8,
    ),
    ("show run\n", None, Encoding::Utf8),
    ("reload\n", None, Encoding::Utf8),
    ("reload\n", Some(Environment::Production), Encoding::Utf8),
    ("reload\r", Some(Environment::Production), Encoding::Utf8),
    ("show version\x1b[2K\x08\x08\x08", None, Encoding::Utf8),
    ("show ver\rreload", None, Encoding::Utf8),
    ("show ver\u{202e}sion", None, Encoding::Utf8),
    (
        "ok\x1b[201~\nreload\n",
        Some(Environment::Production),
        Encoding::Utf8,
    ),
    ("show run\n", None, Encoding::Iso8859_1),
    ("x\u{200b}\u{202e}\u{9d}y\n", None, Encoding::Cp437),
    (
        "description caf\u{e9} \u{20ac} \u{65e5}\n",
        None,
        Encoding::Iso8859_1,
    ),
];

/// The keys the interface tests press (#374, #375): a mapping's text as
/// the user writes it in Preferences, and the host's environment. Planned
/// as the shell plans a mapped key (`PasteGate::plan_mapped`); the entry's
/// `text` is the text the mapping pastes, `key` is true.
const KEYS: &[(&str, Option<Environment>)] = &[
    ("show version\\r", None),
    ("^Ushow ip int br\\r", None),
    ("^Ushow ip int br\\r", Some(Environment::Production)),
    ("^Ureload\\r", None),
];

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src/test/paste-plans.json")
}

fn planned() -> Value {
    Value::Array(
        CASES
            .iter()
            .map(|&(text, environment, encoding)| {
                let safety = PasteSafety {
                    environment,
                    line_delay_ms: 0,
                    wait_prompt_secs: 0,
                    encoding,
                };
                json!({
                    "text": text,
                    "key": false,
                    "environment": environment,
                    "encoding": encoding,
                    "plan": plan_paste(text, &safety, PasteRules::default()),
                })
            })
            .chain(KEYS.iter().map(|&(written, environment)| {
                let preferences = Preferences {
                    keymap: [(
                        "F5".to_string(),
                        KeyAction::Send {
                            text: written.into(),
                        },
                    )]
                    .into(),
                    ..Preferences::default()
                }
                .normalized();
                let mapped = preferences.mapped_paste("F5").expect("a mapped paste");
                let now = SessionNow {
                    safety: PasteSafety {
                        environment,
                        ..PasteSafety::default()
                    },
                    guard: CommandGuard::everywhere(),
                    connection: Some(1),
                };
                let planned =
                    PasteGate::new().plan_mapped(SessionId(1), &mapped, now, PasteRules::default());
                json!({
                    "text": mapped.text(),
                    "key": true,
                    "environment": environment,
                    "encoding": Encoding::Utf8,
                    "plan": planned.plan,
                })
            }))
            .collect(),
    )
}

#[test]
fn the_interface_tests_are_given_the_plans_the_core_makes() {
    let wanted = planned();
    if std::env::var_os("UPDATE_PASTE_PLANS").is_some() {
        let text = serde_json::to_string_pretty(&wanted).unwrap() + "\n";
        fs::write(path(), text).unwrap();
    }
    let found: Value = fs::read_to_string(path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(
        found, wanted,
        "src/test/paste-plans.json is not what the core plans: rewrite it with UPDATE_PASTE_PLANS=1"
    );
}
