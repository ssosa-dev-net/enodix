//! The user's keymap (#101): any key to a string, a snippet, Break or an
//! app action, kept in the preferences file; the escapes of a string; and
//! how an entry sits with the keys the app keeps and the user's other
//! bindings.

use std::collections::BTreeMap;
use std::fs;

use enodix_core::guard::CommandGuard;
use enodix_core::keymap::{decode_escapes, needs_paste, typed_chunks, KeyAction, MAX_SEND_BYTES};
use enodix_core::paste::{is_typing, PasteGate, PasteRefused, PasteRules, PasteSafety, SessionNow};
use enodix_core::preferences::Preferences;
use enodix_core::session::SessionId;
use enodix_core::workspace::{Encoding, Environment};
use tempfile::TempDir;

fn send(text: &str) -> KeyAction {
    KeyAction::Send { text: text.into() }
}

fn with_keymap(entries: &[(&str, KeyAction)]) -> Preferences {
    Preferences {
        keymap: entries
            .iter()
            .map(|(chord, action)| (chord.to_string(), action.clone()))
            .collect(),
        ..Preferences::default()
    }
    .normalized()
}

#[test]
fn escapes_are_read_into_the_text_a_key_types() {
    assert_eq!(decode_escapes("show version\\r").unwrap(), "show version\r");
    assert_eq!(decode_escapes("a\\tb\\nc").unwrap(), "a\tb\nc");
    assert_eq!(decode_escapes("\\e[15~").unwrap(), "\x1b[15~");
    assert_eq!(decode_escapes("\\x1b\\x4f\\x50").unwrap(), "\x1bOP");
    assert_eq!(
        decode_escapes("\\a\\b\\f\\v\\0").unwrap(),
        "\x07\x08\x0c\x0b\0"
    );
    assert_eq!(decode_escapes("back\\\\slash").unwrap(), "back\\slash");
    // Two bytes that are one UTF-8 character.
    assert_eq!(decode_escapes("\\xc3\\xa9").unwrap(), "\u{e9}");
}

#[test]
fn caret_notation_is_a_control_character() {
    assert_eq!(decode_escapes("^C").unwrap(), "\x03");
    assert_eq!(decode_escapes("^v").unwrap(), "\x16");
    assert_eq!(decode_escapes("^[").unwrap(), "\x1b");
    assert_eq!(decode_escapes("^@").unwrap(), "\0");
    assert_eq!(decode_escapes("^?").unwrap(), "\x7f");
    assert_eq!(decode_escapes("^^").unwrap(), "\x1e");
    // A caret before anything else, or escaped, is itself.
    assert_eq!(decode_escapes("x^2").unwrap(), "x^2");
    assert_eq!(decode_escapes("\\^C").unwrap(), "^C");
    assert_eq!(decode_escapes("end^").unwrap(), "end^");
}

#[test]
fn a_slip_in_the_escapes_is_an_error_not_a_guess() {
    for bad in ["\\q", "\\x1", "\\xzz", "trailing\\", "", "\\xff"] {
        assert!(decode_escapes(bad).is_err(), "{bad:?}");
    }
    let long = "a".repeat(MAX_SEND_BYTES + 1);
    assert!(decode_escapes(&long).is_err());
    assert!(decode_escapes(&"a".repeat(MAX_SEND_BYTES)).is_ok());
}

#[test]
fn a_string_is_cut_into_writes_that_count_as_typing() {
    let text = "show version\r\nshow ip\n\x1b\rend\x1bOMx";
    let chunks = typed_chunks(text);
    assert_eq!(
        chunks,
        [
            "show version",
            "\r\n",
            "show ip",
            "\n",
            "\x1b\r",
            "end",
            "\x1bOM",
            "x"
        ]
    );
    assert_eq!(chunks.concat(), text);
    for chunk in &chunks {
        assert!(is_typing(chunk.as_bytes()), "{chunk:?}");
    }
}

#[test]
fn a_mapping_is_remembered_across_restarts_in_every_kind() {
    let data = TempDir::new().unwrap();
    let chosen = with_keymap(&[
        ("F5", send("show version\\r")),
        ("Ctrl+Alt+B", KeyAction::Break),
        (
            "Alt+S",
            KeyAction::Snippet {
                name: "save".into(),
            },
        ),
        (
            "F9",
            KeyAction::Action {
                id: "details".into(),
            },
        ),
    ]);

    chosen.save(data.path()).unwrap();
    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.keymap, chosen.keymap);
    assert_eq!(loaded.keymap.len(), 4);
    assert_eq!(loaded, chosen);
    // What the file holds is readable, and has nothing derived in it.
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("keymap:") && text.contains("F5:"), "{text}");
    assert!(
        !text.contains("chunks") && !text.contains("resolved"),
        "{text}"
    );
}

#[test]
fn a_string_mapping_resolves_to_what_is_typed() {
    let preferences = with_keymap(&[("F5", send("show version"))]);

    let key = &preferences.keymap_resolved["F5"];

    assert_eq!(key.problem, None);
    assert_eq!(key.chunks, ["show version"]);
    assert_eq!(key.paste, None);
}

#[test]
fn chords_are_read_in_any_spelling_and_plain_typing_cannot_be_mapped() {
    let preferences = with_keymap(&[
        ("ctrl+alt+q", send("a")),
        ("f12", send("b")),
        ("Q", send("c")),
        ("Shift+X", send("d")),
        ("nonsense", send("e")),
    ]);

    let chords: Vec<&str> = preferences.keymap.keys().map(String::as_str).collect();

    assert_eq!(chords, ["Ctrl+Alt+Q", "F12"]);
}

#[test]
fn a_mapping_on_a_key_the_app_keeps_is_kept_but_not_in_force() {
    let preferences = with_keymap(&[("Ctrl+V", send("^V")), ("Ctrl+Shift+Tab", KeyAction::Break)]);

    assert_eq!(preferences.keymap.len(), 2, "nothing is dropped");
    let problem = preferences.keymap_resolved["Ctrl+V"].problem.as_deref();
    assert_eq!(problem, Some("Ctrl+V is kept by the app: it pastes"));
    assert!(preferences.keymap_resolved["Ctrl+Shift+Tab"]
        .problem
        .is_some());
}

#[test]
fn a_bad_string_is_flagged_in_place() {
    let preferences = with_keymap(&[("F5", send("oops\\q"))]);

    assert_eq!(preferences.keymap["F5"], send("oops\\q"));
    let key = &preferences.keymap_resolved["F5"];
    assert!(key.problem.as_deref().unwrap().contains("\\q"));
    assert!(key.chunks.is_empty());
}

#[test]
fn an_unknown_app_action_is_flagged() {
    let preferences = with_keymap(&[(
        "F6",
        KeyAction::Action {
            id: "explode".into(),
        },
    )]);

    assert_eq!(
        preferences.keymap_resolved["F6"].problem.as_deref(),
        Some("there is no action explode")
    );
}

#[test]
fn a_mapping_gives_way_to_a_shortcut_or_snippet_key_the_user_moved() {
    let mut preferences = Preferences {
        shortcuts: BTreeMap::from([("quick-open".into(), "F7".into())]),
        snippet_keys: BTreeMap::from([("F8".into(), "save".into())]),
        ..Preferences::default()
    };
    preferences.keymap.insert("F7".into(), send("a"));
    preferences.keymap.insert("F8".into(), send("b"));
    preferences.keymap.insert("F9".into(), send("c"));
    let preferences = preferences.normalized();

    assert_eq!(preferences.keymap.len(), 3);
    assert!(preferences.keymap_resolved["F7"]
        .problem
        .as_deref()
        .unwrap()
        .contains("quick-open"));
    assert!(preferences.keymap_resolved["F8"]
        .problem
        .as_deref()
        .unwrap()
        .contains("save"));
    assert_eq!(preferences.keymap_resolved["F9"].problem, None);
}

#[test]
fn a_mapping_wins_over_a_default_key_and_the_action_goes_without() {
    let preferences = with_keymap(&[("Ctrl+K", send("^K"))]);

    let shortcuts = preferences.effective_shortcuts();

    assert_eq!(preferences.keymap_resolved["Ctrl+K"].problem, None);
    assert!(!shortcuts.contains_key("quick-open"));
    assert_eq!(shortcuts["close-tab"], "Ctrl+Shift+W");
}

#[test]
fn a_mapping_that_is_not_in_force_takes_no_default_key() {
    // Ctrl+Shift+Tab is the app's: the mapping is flagged and nothing else
    // changes.
    let preferences = with_keymap(&[("Ctrl+K", send("^K")), ("Ctrl+Shift+V", send("x"))]);
    assert!(!preferences.effective_shortcuts().contains_key("quick-open"));

    let flagged = with_keymap(&[("Ctrl+Shift+V", send("x"))]);
    assert_eq!(flagged.effective_shortcuts().len(), 11);
}

#[test]
fn send_the_next_key_has_a_default_key_that_yields_to_the_users_own() {
    let defaults = Preferences::default().effective_shortcuts();
    assert_eq!(defaults["send-next-key"], "Ctrl+Shift+Q");

    let mapped = with_keymap(&[("Ctrl+Shift+Q", send("^Q"))]);
    assert!(!mapped.effective_shortcuts().contains_key("send-next-key"));

    let snippet = Preferences {
        snippet_keys: BTreeMap::from([("Ctrl+Shift+Q".into(), "save".into())]),
        ..Preferences::default()
    }
    .normalized();
    assert!(!snippet.effective_shortcuts().contains_key("send-next-key"));
    assert_eq!(snippet.snippet_keys.len(), 1);
}

#[test]
fn a_hand_edited_file_is_read_forgivingly() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "keymap:\n  F5:\n    kind: send\n    text: \"hi\\\\r\"\n  F6: not a mapping\n  F7:\n    kind: teleport\n  F8:\n    kind: break\n  Alt+Z:\n    kind: snippet\n    name: '  '\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    let chords: Vec<&str> = loaded.keymap.keys().map(String::as_str).collect();
    assert_eq!(chords, ["F5", "F8"]);
    assert_eq!(loaded.keymap["F5"], send("hi\\r"));
}

#[test]
fn what_the_interface_sends_back_is_read_without_its_copy_of_the_derived_part() {
    let preferences = with_keymap(&[("F5", send("a"))]);
    let mut json = serde_json::to_value(&preferences).unwrap();
    assert!(json["keymapResolved"]["F5"]["chunks"].is_array());
    json["keymapResolved"] = serde_json::json!({"F5": {"chunks": ["tampered"], "problem": null}});

    let back: Preferences = serde_json::from_value(json).unwrap();
    let back = back.normalized();

    assert_eq!(back.keymap_resolved["F5"].chunks, ["a"]);
}

// A text left on the line is typing; a line with its Enter is a stored
// command sent by one key, so it is a paste and goes through the paste gates
// like a snippet's text (CLAUDE.md: every snippet with text, key-bound ones
// too). #341: one command and its Enter used to be typing, which skipped the
// question on production and the command guard.
#[test]
fn text_left_on_the_line_is_typing_and_a_line_with_its_enter_is_a_paste() {
    for typing in [
        "show version",
        "^C",
        "\x03",
        "\t",
        // One key's sequence alone, as the key itself sends it.
        "\r",
        "\n",
        "\r\n",
        "\x1b\r",
        "\x1bOM",
        "\x1b[15~",
    ] {
        assert!(!needs_paste(typing), "{typing:?}");
    }
    for paste in [
        "reload\r",
        "show version\n",
        "x\r\n",
        "wr er\r",
        "conf t\rreload\r",
        "a\nb",
        "a\r\nb\r\n",
        "\r\r",
        "a\x1bOMb",
        "a\x1bOM",
        "a\x1b\r",
        "a\rb",
    ] {
        assert!(needs_paste(paste), "{paste:?}");
    }
}

#[test]
fn a_mapped_line_resolves_to_a_paste_and_text_left_on_the_line_to_typing() {
    let preferences = with_keymap(&[
        ("F5", send("conf t\\rreload\\r")),
        ("F6", send("reload\\r")),
        ("F7", send("^C")),
        ("F8", send("show version")),
    ]);

    let two = &preferences.keymap_resolved["F5"];
    assert_eq!(two.problem, None);
    assert_eq!(two.paste.as_deref(), Some("conf t\nreload\n"));
    assert!(two.chunks.is_empty(), "never typed");

    let one = &preferences.keymap_resolved["F6"];
    assert_eq!(one.paste.as_deref(), Some("reload\n"));
    assert!(one.chunks.is_empty(), "never typed");

    assert_eq!(preferences.keymap_resolved["F7"].paste, None);
    assert_eq!(preferences.keymap_resolved["F7"].chunks, ["\x03"]);
    assert_eq!(preferences.keymap_resolved["F8"].paste, None);
    assert_eq!(preferences.keymap_resolved["F8"].chunks, ["show version"]);
}

// What is typed is one write, so no part of it can go on after another part
// stopped a snippet's steps (#341): the core sees the whole text as one input.
#[test]
fn what_a_mapping_types_is_one_write() {
    for text in ["show version", "^C", "\\r", "\\e\\r", "\\e[15~", "a\\tb"] {
        let preferences = with_keymap(&[("F5", send(text))]);
        let key = &preferences.keymap_resolved["F5"];
        assert_eq!(key.problem, None, "{text}");
        assert_eq!(key.paste, None, "{text}");
        assert_eq!(key.chunks.len(), 1, "{text}: {:?}", key.chunks);
        assert!(is_typing(key.chunks[0].as_bytes()), "{text}");
    }
}

/// A production host, as the session's record has it.
fn production() -> SessionNow {
    SessionNow {
        safety: PasteSafety {
            environment: Some(Environment::Production),
            line_delay_ms: 0,
            wait_prompt_secs: 0,
            encoding: Encoding::Utf8,
        },
        guard: CommandGuard::everywhere(),
        connection: Some(1),
    }
}

fn lab() -> SessionNow {
    SessionNow {
        safety: PasteSafety::default(),
        guard: CommandGuard::everywhere(),
        connection: Some(1),
    }
}

// #341: a key mapped to `reload` and its Enter asks on a production host,
// and the command guard names the line, as the same line pasted does; no
// line goes out before the yes.
#[test]
fn a_mapped_reload_and_its_enter_asks_on_production() {
    let preferences = with_keymap(&[("F5", send("reload\\r"))]);
    let text = preferences.keymap_resolved["F5"].paste.clone().unwrap();
    let gate = PasteGate::new();

    let planned = gate.plan(SessionId(1), &text, production(), PasteRules::OFF);

    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.lines, ["reload\n"]);
    assert!(!planned.plan.guarded.is_empty(), "{:?}", planned.plan);
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            SessionId(1),
            b"reload\r",
            None,
            production()
        ),
        Err(PasteRefused::NotApproved)
    );
    assert!(gate.approve(&planned.token));
    gate.pasted(
        Some(&planned.token),
        SessionId(1),
        b"reload\r",
        None,
        production(),
    )
    .unwrap();
}

// #341: in the multi-send group the mapped line is the group's paste: one
// plan for every member, asked once (a member is production), each member
// in it, and no member gets it before the yes.
#[test]
fn a_mapped_line_in_the_group_asks_once_for_every_member() {
    let preferences = with_keymap(&[("F5", send("wr er\\r"))]);
    let text = preferences.keymap_resolved["F5"].paste.clone().unwrap();
    let gate = PasteGate::new();

    let planned = gate.plan_group(
        &[
            (SessionId(1), Some(text.as_str()), lab()),
            (SessionId(2), Some(text.as_str()), production()),
        ],
        PasteRules::OFF,
        3,
    );

    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.environment, Some(Environment::Production));
    // A plan per member, in the members' order, for the question to name.
    assert_eq!(planned.plan.members.len(), 2);
    for member in &planned.plan.members {
        assert_eq!(member.lines, ["wr er\n"]);
    }
    for (member, now) in [(SessionId(1), lab()), (SessionId(2), production())] {
        assert_eq!(
            gate.pasted(Some(&planned.token), member, b"wr er\r", Some(3), now),
            Err(PasteRefused::NotApproved)
        );
    }
}

// A mapping writes Enter as `\r`; pasted, a lone CR would ask on every host
// (drawn, it hides what came before it). The text to paste has its line
// breaks as LF: the terminal pastes every line break as CR (Enter), so the
// device gets Enter for each, and a lab host asks no more than for the same
// line pasted.
#[test]
fn a_mapped_line_on_a_lab_host_with_the_default_rules_is_not_asked() {
    let preferences = with_keymap(&[
        ("F5", send("show version\\r")),
        ("F6", send("show version\\r\\n")),
        ("F7", send("conf t\\rend\\r")),
    ]);
    let gate = PasteGate::new();
    for (chord, lines) in [
        ("F5", vec!["show version\n"]),
        ("F6", vec!["show version\n"]),
        ("F7", vec!["conf t\n", "end\n"]),
    ] {
        let text = preferences.keymap_resolved[chord].paste.clone().unwrap();
        let rules = PasteRules {
            confirm_multi_line: false,
            ..PasteRules::default()
        };
        let planned = gate.plan(SessionId(1), &text, lab(), rules);
        assert!(!planned.plan.confirm, "{chord}: {:?}", planned.plan);
        assert!(!planned.plan.controls, "{chord}");
        assert_eq!(planned.plan.lines, lines, "{chord}");
        // Sent as the terminal pastes it: CR for each break.
        for line in &planned.plan.lines {
            let sent = line.replace('\n', "\r");
            gate.pasted(
                Some(&planned.token),
                SessionId(1),
                sent.as_bytes(),
                None,
                lab(),
            )
            .unwrap();
        }
    }
    // A single line asks nothing with the default rules either.
    let text = preferences.keymap_resolved["F5"].paste.clone().unwrap();
    assert!(
        !gate
            .plan(SessionId(1), &text, lab(), PasteRules::default())
            .plan
            .confirm
    );
}

// The size shown beside a mapping is of the text as written, once its
// escapes are read (what the limit counts), not of the text to paste.
#[test]
fn a_mapping_counts_the_bytes_of_its_text_as_written() {
    let preferences = with_keymap(&[
        ("F5", send("a\\r\\n")),
        ("F6", send("show")),
        ("F7", send("x\\q")),
        ("F8", KeyAction::Break),
    ]);
    let bytes = |chord: &str| preferences.keymap_resolved[chord].bytes;
    assert_eq!(
        preferences.keymap_resolved["F5"].paste.as_deref(),
        Some("a\n")
    );
    assert_eq!(bytes("F5"), 3);
    assert_eq!(bytes("F6"), 4);
    assert_eq!(bytes("F7"), 0);
    assert_eq!(bytes("F8"), 0);
}
