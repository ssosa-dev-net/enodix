//! The user's keymap (#101): any key to a string, a snippet, Break or an
//! app action, kept in the preferences file; the escapes of a string; and
//! how an entry sits with the keys the app keeps and the user's other
//! bindings.

use std::collections::BTreeMap;
use std::fs;

use enodix_core::guard::CommandGuard;
use enodix_core::keymap::{
    decode_escapes, needs_paste, typed_chunks, KeyAction, MappedPaste, MAX_SEND_BYTES,
};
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
// like a snippet's text (docs/dev/rules.md: every snippet with text,
// key-bound ones too). #341: one command and its Enter used to be typing,
// which skipped the question on production and the command guard.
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

/// The preferences' mapped paste of `chord`, which must be one.
fn mapped(preferences: &Preferences, chord: &str) -> MappedPaste {
    preferences
        .mapped_paste(chord)
        .unwrap_or_else(|| panic!("{chord} is no mapped paste"))
}

// #375: a control character the user wrote in their own mapping (Ctrl-U to
// clear a half-typed line, Ctrl-C, an Escape) asks nothing by itself on a
// lab host, as before #341 when the line was typed. The plan still says
// it holds controls, and its lines pass the gate as any paste's.
#[test]
fn a_control_character_written_in_a_mapping_asks_nothing_by_itself() {
    let preferences = with_keymap(&[
        ("F5", send("^Ushow ip int br\\r")),
        ("F6", send("^Cend\\r")),
        ("F7", send("\\eshow clock\\r")),
        ("F8", send("show ver\\x7f\\x7fversion\\r")),
    ]);
    let gate = PasteGate::new();
    for (chord, line) in [
        ("F5", "\x15show ip int br\r"),
        ("F6", "\x03end\r"),
        ("F7", "\x1bshow clock\r"),
        ("F8", "show ver\x7f\x7fversion\r"),
    ] {
        let planned = gate.plan_mapped(
            SessionId(1),
            &mapped(&preferences, chord),
            lab(),
            PasteRules::default(),
        );
        assert!(!planned.plan.confirm, "{chord}: {:?}", planned.plan);
        assert!(planned.plan.controls, "{chord}");
        assert!(planned.plan.mapped_key, "{chord}");
        assert!(gate.is_mapped_key(&planned.token), "{chord}");
        gate.pasted(
            Some(&planned.token),
            SessionId(1),
            line.as_bytes(),
            None,
            lab(),
        )
        .unwrap();
    }
}

// #375: what the mapping does not settle still asks. The same text from
// the clipboard is no mapping; production asks for any line break; a
// character that cannot be seen or reorders text is not one the user
// writes with an escape.
#[test]
fn a_mapping_with_a_control_character_still_asks_where_a_paste_must() {
    let preferences = with_keymap(&[
        ("F5", send("^Ushow ip int br\\r")),
        ("F6", send("show\\xe2\\x80\\x8b ver\\r")),
        ("F7", send("show\\xc2\\x9b ver\\r")),
    ]);
    let gate = PasteGate::new();
    let f5 = mapped(&preferences, "F5");

    let pasted = gate.plan(SessionId(1), f5.text(), lab(), PasteRules::default());
    assert!(pasted.plan.confirm, "the clipboard's copy asks");
    assert!(!pasted.plan.mapped_key);
    assert!(!gate.is_mapped_key(&pasted.token));

    let production = gate.plan_mapped(SessionId(1), &f5, production(), PasteRules::OFF);
    assert!(production.plan.confirm, "production asks");

    for chord in ["F6", "F7"] {
        let planned = gate.plan_mapped(
            SessionId(1),
            &mapped(&preferences, chord),
            lab(),
            PasteRules::default(),
        );
        assert!(planned.plan.confirm, "{chord}: {:?}", planned.plan);
    }
}

// #375 (and #342's blinding case): the command guard reads a line as the
// device runs it. Ctrl-U or Ctrl-C before `reload` clears the line and
// runs `reload`; a rubbed-out character is gone. A mapped line asks for
// it outside production too (the default rules), and the question names
// the line as run, with no control character in it. So is a `?`, which
// shows help on IOS and stays out of the line (#446).
#[test]
fn the_guard_reads_a_mapped_line_as_the_device_runs_it() {
    let preferences = with_keymap(&[
        ("F5", send("^Ureload\\r")),
        ("F6", send("show ver^Creload\\r")),
        ("F7", send("relx\\boad\\r")),
        ("F8", send("\\ereload\\r")),
        ("F9", send("show ver^Wreload\\r")),
        ("F10", send("rel?oad\\r")),
        // Between two keys that run the line (#470).
        ("F11", send("x^Oreload^Oy\\r")),
    ]);
    let gate = PasteGate::new();
    for chord in ["F5", "F6", "F7", "F8", "F9", "F10", "F11"] {
        let planned = gate.plan_mapped(
            SessionId(1),
            &mapped(&preferences, chord),
            lab(),
            PasteRules::default(),
        );
        assert!(planned.plan.confirm, "{chord}: {:?}", planned.plan);
        assert_eq!(planned.plan.guarded.len(), 1, "{chord}");
        assert_eq!(planned.plan.guarded[0].command, "rel[oad]", "{chord}");
        assert!(
            !planned.plan.guarded[0].line.chars().any(|c| c.is_control()),
            "{chord}: {:?}",
            planned.plan.guarded[0].line
        );
        assert_eq!(
            gate.pasted(
                Some(&planned.token),
                SessionId(1),
                planned.plan.lines[0].replace('\n', "\r").as_bytes(),
                None,
                lab()
            ),
            Err(PasteRefused::NotApproved),
            "{chord}"
        );
    }
    // A pasted line is read the same way.
    let pasted = gate.plan(SessionId(1), "\x15reload\n", lab(), PasteRules::default());
    assert_eq!(pasted.plan.guarded[0].line, "reload");
}

// #375: in the multi-send group the mapped line with Ctrl-U is still one
// plan for every member; a production member asks for all of them, and
// with lab members only it asks nothing.
#[test]
fn a_mapped_line_with_a_control_character_in_the_group_is_one_plan() {
    let preferences = with_keymap(&[("F5", send("^Ushow clock\\r"))]);
    let f5 = mapped(&preferences, "F5");
    let gate = PasteGate::new();

    let labs = gate.plan_group_mapped(
        &[(SessionId(1), true, lab()), (SessionId(2), true, lab())],
        &f5,
        PasteRules {
            confirm_multi_line: false,
            ..PasteRules::default()
        },
        3,
    );
    assert!(!labs.plan.confirm, "{:?}", labs.plan);
    assert!(gate.is_mapped_key(&labs.token));
    for member in [SessionId(1), SessionId(2)] {
        gate.pasted(
            Some(&labs.token),
            member,
            b"\x15show clock\r",
            Some(3),
            lab(),
        )
        .unwrap();
    }

    let mixed = gate.plan_group_mapped(
        &[
            (SessionId(1), true, lab()),
            (SessionId(2), false, production()),
        ],
        &f5,
        PasteRules::OFF,
        4,
    );
    assert!(
        mixed.plan.confirm,
        "the production member left out still asks"
    );
    assert_eq!(mixed.plan.members.len(), 1);
}

// Only a string mapping in force that is sent as a paste is a mapped paste:
// not one that types, nor one with a problem, nor another kind.
#[test]
fn only_a_mapping_in_force_sent_as_a_paste_is_a_mapped_paste() {
    let preferences = with_keymap(&[
        ("F5", send("show clock\\r")),
        ("F6", send("show clock")),
        ("Ctrl+V", send("x\\r")),
        ("F7", KeyAction::Break),
        ("F8", send("x\\q\\r")),
    ]);
    assert_eq!(
        preferences.mapped_paste("F5").map(|m| m.text().to_string()),
        Some("show clock\n".to_string())
    );
    for chord in ["F6", "Ctrl+V", "F7", "F8", "F9"] {
        assert!(preferences.mapped_paste(chord).is_none(), "{chord}");
    }
}

// #375 review: keypad Enter (`ESC O M`) ends a line like any Enter. A
// mapping `reload\eOM` is a paste of a line with its Enter: production
// asks, and the guard names `reload` on any host.
#[test]
fn keypad_enter_in_a_mapping_is_a_line_break_for_every_question() {
    let preferences = with_keymap(&[("F5", send("reload\\eOM")), ("F6", send("show clock\\eOM"))]);
    let gate = PasteGate::new();
    let f5 = mapped(&preferences, "F5");

    let on_production = gate.plan_mapped(SessionId(1), &f5, production(), PasteRules::OFF);
    assert!(on_production.plan.confirm, "{:?}", on_production.plan);
    assert_eq!(on_production.plan.lines, ["reload\x1bOM"]);
    assert!(on_production.plan.has_line_break());

    let lab_plan = gate.plan_mapped(SessionId(1), &f5, lab(), PasteRules::default());
    assert!(lab_plan.plan.confirm, "{:?}", lab_plan.plan);
    assert_eq!(lab_plan.plan.guarded.len(), 1);
    assert_eq!(lab_plan.plan.guarded[0].line, "reload");

    // Any line with its Enter on production asks, a harmless one too.
    let f6 = mapped(&preferences, "F6");
    let harmless = gate.plan_mapped(SessionId(1), &f6, production(), PasteRules::OFF);
    assert!(harmless.plan.confirm);
    // The line goes as the terminal pastes it, keypad Enter as it is.
    let lab_f6 = gate.plan_mapped(SessionId(1), &f6, lab(), PasteRules::default());
    assert!(!lab_f6.plan.confirm, "{:?}", lab_f6.plan);
    gate.pasted(
        Some(&lab_f6.token),
        SessionId(1),
        b"show clock\x1bOM",
        None,
        lab(),
    )
    .unwrap();
}

// #375 review: a control key that runs the line on some command lines
// (`^O` in readline, `^Z` in IOS configuration mode) on a line with no
// Enter: the guard still names a guarded command there, and production
// counts every control character the mapping holds.
#[test]
fn a_guarded_line_ended_by_a_control_key_still_asks() {
    let preferences = with_keymap(&[
        ("F5", send("x\\rsudo reboot^O")),
        ("F6", send("x\\rreload^Z")),
        ("F7", send("show clock\\r^Z")),
    ]);
    let gate = PasteGate::new();
    let rules = PasteRules {
        confirm_multi_line: false,
        confirm_line_break: false,
        guard_outside_production: true,
    };
    for (chord, line) in [("F5", "sudo reboot"), ("F6", "reload")] {
        let planned = gate.plan_mapped(SessionId(1), &mapped(&preferences, chord), lab(), rules);
        assert!(planned.plan.confirm, "{chord}: {:?}", planned.plan);
        assert_eq!(planned.plan.guarded.len(), 1, "{chord}");
        assert_eq!(planned.plan.guarded[0].line, line, "{chord}");
    }
    // On production the control character itself asks, whatever the rules.
    let planned = gate.plan_mapped(
        SessionId(1),
        &mapped(&preferences, "F7"),
        production(),
        PasteRules::OFF,
    );
    assert!(planned.plan.confirm);
    assert!(planned.plan.controls);
}
