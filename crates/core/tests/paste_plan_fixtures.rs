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

use enodix_core::paste::{plan_paste, PasteRules, PasteSafety};
use enodix_core::workspace::Environment;
use serde_json::{json, Value};

/// The texts the interface tests paste, with the host's environment.
const CASES: &[(&str, Option<Environment>)] = &[
    ("show version", None),
    ("show version", Some(Environment::Production)),
    ("show version\nshow clock\n", None),
    ("conf t\nend\n", None),
    ("show run\n", None),
    ("reload\n", None),
    ("reload\n", Some(Environment::Production)),
    ("reload\r", Some(Environment::Production)),
    ("show version\x1b[2K\x08\x08\x08", None),
    ("show ver\rreload", None),
    ("show ver\u{202e}sion", None),
    ("ok\x1b[201~\nreload\n", Some(Environment::Production)),
];

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src/test/paste-plans.json")
}

fn planned() -> Value {
    Value::Array(
        CASES
            .iter()
            .map(|&(text, environment)| {
                let safety = PasteSafety {
                    environment,
                    line_delay_ms: 0,
                };
                json!({
                    "text": text,
                    "environment": environment,
                    "plan": plan_paste(text, &safety, PasteRules::default()),
                })
            })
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
