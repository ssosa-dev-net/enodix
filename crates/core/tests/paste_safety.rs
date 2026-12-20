//! Environment marking and paste safety (#23): what a session to a host is
//! marked as (production, staging, lab), whether a paste waits for the
//! user's confirmation, how it is split into lines, and the delay between
//! them, inherited like the other settings.

use std::fs;

use enodix_core::paste::{
    plan_paste, ControlLine, PasteRules, PasteSafety, MAX_CONTROL_LINES, MAX_PASTE_LINE_DELAY_MS,
    MAX_PASTE_WAIT_PROMPT_SECS,
};
use enodix_core::preferences::Preferences;
use enodix_core::workspace::{
    EditError, Effective, Environment, HostId, Origin, Settings, Workspace,
};
use tempfile::TempDir;

fn safety(environment: Option<Environment>) -> PasteSafety {
    PasteSafety {
        environment,
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    }
}

const NOT_MARKED: [Option<Environment>; 3] =
    [None, Some(Environment::Lab), Some(Environment::Staging)];

#[test]
fn a_multi_line_paste_waits_for_confirmation_with_its_exact_lines() {
    for environment in NOT_MARKED
        .into_iter()
        .chain([Some(Environment::Production)])
    {
        let plan = plan_paste(
            "interface Gi0/1\r\n shutdown\nend",
            &safety(environment),
            PasteRules::default(),
        );
        assert!(plan.confirm, "{environment:?}");
        assert_eq!(plan.lines, ["interface Gi0/1\r\n", " shutdown\n", "end"]);
    }
}

#[test]
fn a_line_with_no_line_break_is_sent_at_once_even_on_production() {
    let production = safety(Some(Environment::Production));
    for rules in [PasteRules::default(), PasteRules::OFF] {
        let plan = plan_paste("show version", &production, rules);
        assert!(!plan.confirm);
        assert_eq!(plan.lines, ["show version"]);
    }
    let empty = plan_paste("", &production, PasteRules::default());
    assert!(!empty.confirm);
    assert!(empty.lines.is_empty());
}

#[test]
fn production_asks_for_a_line_break_anywhere_whatever_the_preferences_say() {
    let production = safety(Some(Environment::Production));
    for text in ["reload\n", "reload\r\n", "reload\r", "a\nb", "\n"] {
        for rules in [PasteRules::default(), PasteRules::OFF] {
            let plan = plan_paste(text, &production, rules);
            assert!(plan.confirm, "{text:?}");
            assert_eq!(plan.lines.concat(), text);
        }
    }
}

#[test]
fn other_hosts_ask_for_a_line_that_ends_with_a_line_break_by_preference() {
    // Not a command the guard knows (#120): that asks by its own rule.
    let text = "show clock\n";
    for environment in NOT_MARKED {
        let host = safety(environment);
        // As before: one line, with its line break, goes in at once unless
        // the user asked to be asked (the default).
        assert!(!plan_paste(text, &host, PasteRules::default()).confirm);
        assert!(!plan_paste(text, &host, PasteRules::OFF).confirm);
        // The other preference does not decide for a single line.
        let multi_only = PasteRules {
            confirm_multi_line: true,
            confirm_line_break: false,
            guard_outside_production: false,
        };
        assert!(!plan_paste(text, &host, multi_only).confirm);
        assert!(!PasteRules::default().confirm_line_break);
        let line_break_only = PasteRules {
            confirm_multi_line: false,
            confirm_line_break: true,
            guard_outside_production: false,
        };
        assert!(plan_paste(text, &host, line_break_only).confirm);
        // No line break: nothing runs.
        assert!(!plan_paste("reload", &host, line_break_only).confirm);
    }
}

#[test]
fn control_characters_always_ask_on_any_host_and_are_shown_as_marks() {
    let text = "show\x1b[2J version\x08\x08\x7f";
    for environment in NOT_MARKED
        .into_iter()
        .chain([Some(Environment::Production)])
    {
        let plan = plan_paste(text, &safety(environment), PasteRules::OFF);
        assert!(plan.confirm, "{environment:?}");
        assert!(plan.controls);
        assert_eq!(plan.shown, "show^[[2J version^H^H^?");
        // Nothing is taken out of what is sent, except the end marker.
        assert_eq!(plan.lines.concat(), text);
    }
    // Tab and the line breaks are not control characters here.
    let plain = plan_paste("a\tb", &safety(None), PasteRules::OFF);
    assert!(!plain.controls && !plain.confirm);
    assert_eq!(plain.shown, "a\tb");
    // The 8-bit CSI is one.
    assert!(plan_paste("a\u{9b}b", &safety(None), PasteRules::OFF).controls);
}

#[test]
fn a_long_paste_names_each_line_that_holds_control_characters_and_what_they_are() {
    // 500 lines; the ones that ask are far down, where the text shown in
    // the question would have to be scrolled to (#255).
    let mut text = String::new();
    for number in 1..=500 {
        match number {
            3 => text.push_str("admin\u{202e}nimda\n"),
            480 => text.push_str("\x1b[2Jclear\x08\x1b\n"),
            490 => text.push_str("hidden\r"),
            _ => text.push_str(&format!("line {number}\n")),
        }
    }
    let plan = plan_paste(&text, &safety(None), PasteRules::OFF);
    assert!(plan.confirm && plan.controls);
    assert_eq!(plan.control_line_count, 3);
    let line = |number: usize, characters: &[&str]| ControlLine {
        number,
        characters: characters.iter().map(|c| c.to_string()).collect(),
    };
    assert_eq!(
        plan.control_lines,
        [
            line(3, &["U+202E"]),
            line(480, &["^[ (U+001B)", "^H (U+0008)"]),
            line(490, &["^M (U+000D)"]),
        ]
    );
    // The numbers are those of the lines shown.
    let shown: Vec<&str> = plan.shown.lines().collect();
    assert!(shown[479].starts_with("^[[2Jclear"), "{:?}", shown[479]);
    // A plain paste names none.
    let plain = plan_paste("a\tb\r\nc\n", &safety(None), PasteRules::OFF);
    assert!(plain.control_lines.is_empty() && plain.control_line_count == 0);
    // Every line counted, the first few named.
    let many = "\x07\n".repeat(MAX_CONTROL_LINES + 5);
    let plan = plan_paste(&many, &safety(None), PasteRules::OFF);
    assert_eq!(plan.control_line_count, MAX_CONTROL_LINES + 5);
    assert_eq!(plan.control_lines.len(), MAX_CONTROL_LINES);
    assert_eq!(plan.control_lines[0], line(1, &["^G (U+0007)"]));
}

#[test]
fn the_bracketed_paste_end_marker_is_removed_and_the_paste_asks() {
    let plan = plan_paste("ok\x1b[201~\nreload\n", &safety(None), PasteRules::OFF);
    assert!(plan.confirm && plan.controls && plan.marker_removed);
    assert!(!plan.lines.concat().contains('\x1b'));
    assert_eq!(plan.lines, ["ok\n", "reload\n"]);
    // Removing one marker must not join the pieces of another.
    let sneaky = plan_paste("a\x1b[2\x1b[201~01~b", &safety(None), PasteRules::OFF);
    assert!(
        !sneaky.lines.concat().contains("[201~"),
        "{:?}",
        sneaky.lines
    );
    assert!(sneaky.confirm);
    // The 8-bit form.
    let eight = plan_paste("a\u{9b}201~b", &safety(None), PasteRules::OFF);
    assert_eq!(eight.lines, ["ab"]);
    assert!(eight.confirm);
}

#[test]
fn blank_lines_and_lone_carriage_returns_count_as_lines() {
    let plan = plan_paste("a\r\rb\n\n", &safety(None), PasteRules::default());
    assert_eq!(plan.lines, ["a\r", "\r", "b\n", "\n"]);
    assert!(plan.confirm);
}

#[test]
fn the_confirmation_can_be_turned_off_except_for_production() {
    let text = "conf t\nno router bgp 65000\n";
    for environment in NOT_MARKED {
        assert!(
            !plan_paste(text, &safety(environment), PasteRules::OFF).confirm,
            "{environment:?}"
        );
    }
    // Production hosts always ask, whatever the preference says.
    assert!(
        plan_paste(
            text,
            &safety(Some(Environment::Production)),
            PasteRules::OFF
        )
        .confirm
    );
    assert!(PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms: 0,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    }
    .always_confirms());
    assert!(!safety(Some(Environment::Staging)).always_confirms());
}

#[test]
fn the_plan_carries_the_line_delay_within_its_limit() {
    let slow = PasteSafety {
        environment: None,
        line_delay_ms: 250,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    assert_eq!(
        plan_paste("a\nb\n", &slow, PasteRules::default()).line_delay_ms,
        250
    );
    let too_slow = PasteSafety {
        environment: None,
        line_delay_ms: 1_000_000,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    assert_eq!(
        plan_paste("a\nb\n", &too_slow, PasteRules::default()).line_delay_ms,
        MAX_PASTE_LINE_DELAY_MS
    );
}

#[test]
fn the_line_break_question_is_off_by_default_and_remembered_when_turned_on() {
    assert!(!Preferences::default().confirm_line_break_paste);
    let data = TempDir::new().unwrap();
    Preferences {
        confirm_line_break_paste: true,
        ..Preferences::default()
    }
    .save(data.path())
    .unwrap();
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("confirm_line_break_paste: true"), "{text}");
    let loaded = Preferences::load(data.path());
    assert!(loaded.confirm_line_break_paste);
    assert!(loaded.paste_rules().confirm_line_break);
    let json = serde_json::to_value(Preferences::default()).unwrap();
    assert_eq!(json["confirmLineBreakPaste"], false);
}

#[test]
fn the_confirmation_is_on_by_default_and_remembered_when_turned_off() {
    assert!(Preferences::default().confirm_multi_line_paste);
    let data = TempDir::new().unwrap();
    Preferences {
        confirm_multi_line_paste: false,
        ..Preferences::default()
    }
    .save(data.path())
    .unwrap();
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("confirm_multi_line_paste: false"), "{text}");
    assert!(!Preferences::load(data.path()).confirm_multi_line_paste);
    let json = serde_json::to_value(Preferences::default()).unwrap();
    assert_eq!(json["confirmMultiLinePaste"], true);
}

/// A workspace: `Prod` is production with a slow-paste folder below it,
/// one host there overriding the delay and another marked lab; `lab-r1`
/// at the root has nothing set.
fn marked_workspace() -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("Prod/_folder.yaml", "environment: production\n");
    write("Prod/Old/_folder.yaml", "paste_line_delay: 200\n");
    write("Prod/Old/sw1.yaml", "address: 10.0.0.1\n");
    write(
        "Prod/Old/sw2.yaml",
        "address: 10.0.0.2\npaste_line_delay: 0\n",
    );
    write(
        "Prod/Old/test.yaml",
        "address: 10.0.0.3\nenvironment: lab\n",
    );
    write("Prod/core-r1.yaml", "address: 10.0.0.4\n");
    write("lab-r1.yaml", "address: 10.0.0.5\n");
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

#[test]
fn the_paste_line_delay_inherits_like_the_other_settings() {
    let (_temp, workspace) = marked_workspace();
    let delay = |id: &str| {
        workspace
            .resolve_host(&HostId::new(id))
            .unwrap()
            .settings
            .paste_line_delay
    };
    let folder = |path: &str| Origin::Folder { path: path.into() };
    assert_eq!(
        delay("Prod/Old/sw1.yaml"),
        Effective {
            value: 200,
            origin: folder("Prod/Old")
        }
    );
    assert_eq!(
        delay("Prod/Old/sw2.yaml"),
        Effective {
            value: 0,
            origin: Origin::Host
        }
    );
    assert_eq!(
        delay("lab-r1.yaml"),
        Effective {
            value: 0,
            origin: Origin::Default
        }
    );
}

#[test]
fn each_host_has_the_environment_and_delay_its_sessions_use() {
    let (_temp, workspace) = marked_workspace();
    let all = workspace.host_paste_safety();
    let of = |id: &str| all.get(&HostId::new(id)).cloned();

    let production = |line_delay_ms| PasteSafety {
        environment: Some(Environment::Production),
        line_delay_ms,
        wait_prompt_secs: 0,
        ..PasteSafety::default()
    };
    assert_eq!(of("Prod/Old/sw1.yaml"), Some(production(200)));
    assert_eq!(of("Prod/Old/sw2.yaml"), Some(production(0)));
    assert_eq!(of("Prod/core-r1.yaml"), Some(production(0)));
    // The nearest environment wins, so a host can step out of production.
    assert_eq!(
        of("Prod/Old/test.yaml"),
        Some(PasteSafety {
            environment: Some(Environment::Lab),
            line_delay_ms: 200,
            wait_prompt_secs: 0,
            ..PasteSafety::default()
        })
    );
    assert_eq!(of("lab-r1.yaml"), Some(PasteSafety::default()));
    assert_eq!(all.len(), 5);

    // The same as resolving one host.
    let one = workspace
        .resolve_host(&HostId::new("Prod/Old/sw1.yaml"))
        .unwrap()
        .paste_safety();
    assert_eq!(Some(one), of("Prod/Old/sw1.yaml"));
}

#[test]
fn a_production_snippet_of_several_lines_waits_for_confirmation() {
    let (_temp, workspace) = marked_workspace();
    fs::write(
        workspace.root().join("_snippets.yaml"),
        "shut: \"interface {{port}}\\n shutdown\\n\"\n",
    )
    .unwrap();
    let workspace = Workspace::open(workspace.root()).unwrap();
    let id = HostId::new("Prod/core-r1.yaml");
    let mut answers = enodix_core::template::Variables::new();
    answers.set("port", "Gi0/1");
    let lines = workspace
        .expand_snippet("shut", Some(&id), &answers)
        .unwrap();
    // A snippet is sent as its lines, each ending in a line break.
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();

    let safety = workspace.resolve_host(&id).unwrap().paste_safety();
    let plan = plan_paste(&text, &safety, PasteRules::OFF);
    assert!(plan.confirm);
    assert_eq!(plan.lines, ["interface Gi0/1\n", " shutdown\n"]);
}

#[test]
fn the_paste_line_delay_is_written_and_checked() {
    let (_temp, mut workspace) = marked_workspace();
    let settings = Settings {
        paste_line_delay: Some(50),
        ..Settings::default()
    };
    workspace.write_folder_settings("", &settings).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("_folder.yaml")).unwrap(),
        "paste_line_delay: 50\n"
    );
    assert_eq!(
        workspace.host_paste_safety()[&HostId::new("lab-r1.yaml")].line_delay_ms,
        50
    );

    let mut host = workspace.host(&HostId::new("lab-r1.yaml")).unwrap().clone();
    host.settings.environment = Some(Environment::Staging);
    host.settings.paste_line_delay = Some(10);
    workspace.write_host(&host).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("lab-r1.yaml")).unwrap(),
        "address: 10.0.0.5\nenvironment: staging\npaste_line_delay: 10\n"
    );

    let too_slow = Settings {
        paste_line_delay: Some(MAX_PASTE_LINE_DELAY_MS + 1),
        ..Settings::default()
    };
    let error = workspace.write_folder_settings("", &too_slow).unwrap_err();
    assert!(matches!(error, EditError::Invalid(_)), "{error}");
    assert!(error.to_string().contains("paste line delay"), "{error}");
}

#[test]
fn a_malformed_paste_line_delay_is_reported_for_that_file() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("a.yaml"),
        "address: 1.1.1.1\npaste_line_delay: slow\n",
    )
    .unwrap();
    fs::write(
        temp.path().join("b.yaml"),
        "address: 1.1.1.2\npaste_line_delay: 20000\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let problems: Vec<String> = workspace.problems().iter().map(|p| p.to_string()).collect();
    let message = "`paste_line_delay` must be a number of milliseconds from 0 to 10000";
    assert_eq!(
        problems,
        [format!("a.yaml: {message}"), format!("b.yaml: {message}")]
    );
}

// --- What a hostile paste can do (found by the review of #113 and #114) ---

const ALL_RULES: [PasteRules; 4] = [
    PasteRules::OFF,
    PasteRules {
        confirm_multi_line: true,
        confirm_line_break: false,
        guard_outside_production: false,
    },
    PasteRules {
        confirm_multi_line: false,
        confirm_line_break: true,
        guard_outside_production: false,
    },
    PasteRules {
        confirm_multi_line: true,
        confirm_line_break: true,
        guard_outside_production: false,
    },
];

#[test]
fn every_line_break_form_asks_on_production() {
    let production = safety(Some(Environment::Production));
    for text in [
        "reload\n",
        "reload\r",
        "reload\r\n",
        "\n",
        "\r",
        "\r\n",
        "\n\nreload",
        "\r\rreload",
        "reload\x0b",
        "reload\x0c",
        "reload\u{85}",
        "show\rreload",
    ] {
        for rules in ALL_RULES {
            assert!(
                plan_paste(text, &production, rules).confirm,
                "{text:?} {rules:?}"
            );
        }
    }
}

#[test]
fn unicode_line_and_paragraph_separators_are_not_a_line_break() {
    // A device gets them as UTF-8 bytes, not as Enter.
    let production = safety(Some(Environment::Production));
    let plan = plan_paste("reload\u{2028}", &production, PasteRules::OFF);
    assert!(!plan.confirm);
    assert_eq!(plan.lines.len(), 1);
}

#[test]
fn a_very_long_line_asks_only_with_its_line_break() {
    let production = safety(Some(Environment::Production));
    let long = "a".repeat(2_000_000);
    assert!(!plan_paste(&long, &production, PasteRules::OFF).confirm);
    let plan = plan_paste(&format!("{long}\n"), &production, PasteRules::OFF);
    assert!(plan.confirm);
    assert_eq!(plan.lines.len(), 1);
}

#[test]
fn a_carriage_return_inside_the_text_is_shown_and_always_asks() {
    // `show ver` Enter, then `reload` Enter: drawn on one line it would
    // read `show verreload`.
    for environment in NOT_MARKED
        .into_iter()
        .chain([Some(Environment::Production)])
    {
        for rules in ALL_RULES {
            let plan = plan_paste("show ver\rreload", &safety(environment), rules);
            assert!(plan.confirm && plan.controls, "{environment:?} {rules:?}");
            assert_eq!(plan.lines, ["show ver\r", "reload"]);
            assert_eq!(plan.shown, "show ver^M\nreload");
        }
    }
    // A trailing one is marked too, and a CRLF is just a line break.
    let trailing = plan_paste("reload\r", &safety(None), PasteRules::OFF);
    assert!(trailing.confirm && trailing.controls);
    assert_eq!(trailing.shown, "reload^M\n");
    let crlf = plan_paste("a\r\nb\r\n", &safety(None), PasteRules::OFF);
    assert!(!crlf.controls && !crlf.confirm);
    assert_eq!(crlf.shown, "a\r\nb\r\n");
}

#[test]
fn bidirectional_and_invisible_characters_are_shown_and_ask() {
    let bidi = [
        '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}',
    ];
    let invisible = [
        '\u{200b}', '\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}', '\u{2060}', '\u{feff}',
        '\u{61c}',
    ];
    for character in bidi.into_iter().chain(invisible) {
        let text = format!("show ver{character}sion");
        let plan = plan_paste(&text, &safety(None), PasteRules::OFF);
        assert!(plan.confirm && plan.controls, "U+{:04X}", character as u32);
        assert!(
            !plan.shown.contains(character),
            "U+{:04X}",
            character as u32
        );
        assert_eq!(
            plan.shown,
            format!("show ver\\u{{{:x}}}sion", character as u32)
        );
    }
    // Text in other scripts is not a control.
    let plain = plan_paste("שלום привет 日本", &safety(None), PasteRules::OFF);
    assert!(!plain.controls && !plain.confirm);
}

#[test]
fn what_the_question_shows_is_what_is_sent() {
    let plan = plan_paste(
        "ok\x1b[201~\nre\x1b[20\u{9b}201~1~load\n",
        &safety(None),
        PasteRules::OFF,
    );
    assert!(plan.marker_removed);
    let sent = plan.lines.concat();
    assert!(
        !sent.contains("[201~") && !sent.contains("\u{9b}201~"),
        "{sent:?}"
    );
    assert_eq!(sent.replace('\x1b', "^["), plan.shown);
}

#[test]
fn controls_are_marked_one_by_one() {
    for (text, shown) in [
        ("a\x1bb", "a^[b"),
        ("a\x00b", "a^@b"),
        ("a\x08b", "a^Hb"),
        ("a\x7fb", "a^?b"),
        ("a\u{85}b", "a\\u{85}b"),
        ("a\u{9b}31mb", "a\\u{9b}31mb"),
        ("a\x0bb\x0cc", "a^Kb^Lc"),
    ] {
        let plan = plan_paste(text, &safety(None), PasteRules::OFF);
        assert!(plan.confirm && plan.controls, "{text:?}");
        assert_eq!(plan.shown, shown);
    }
}

#[test]
fn characters_the_devices_encoding_lacks_are_named_in_the_plan() {
    use enodix_core::workspace::Encoding;
    let on = |encoding| PasteSafety {
        encoding,
        ..PasteSafety::default()
    };
    // `?` is the help key on most network command lines: a character the
    // encoding cannot hold must not be sent as one.
    let text = "description café €uro 日本 日\n";
    for (encoding, lacking) in [
        (Encoding::Utf8, ""),
        (Encoding::Iso8859_1, "€日本"),
        (Encoding::Windows1252, "日本"),
        (Encoding::Cp437, "€日本"),
    ] {
        let plan = plan_paste(text, &on(encoding), PasteRules::OFF);
        assert_eq!(plan.unencodable, lacking, "{encoding:?}");
    }
    // Plain ASCII is never in question.
    let plan = plan_paste("show version\n", &on(Encoding::Cp437), PasteRules::OFF);
    assert_eq!(plan.unencodable, "");
}

#[test]
fn a_hosts_encoding_is_in_its_paste_safety() {
    use enodix_core::workspace::Encoding;
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("old.yaml"),
        "address: 10.0.0.1
encoding: iso-8859-1
",
    )
    .unwrap();
    fs::write(
        temp.path().join("new.yaml"),
        "address: 10.0.0.2
",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let safety = workspace.host_paste_safety();
    assert_eq!(
        safety[&HostId::new("old.yaml")].encoding,
        Encoding::Iso8859_1
    );
    assert_eq!(safety[&HostId::new("new.yaml")].encoding, Encoding::Utf8);
}

#[test]
fn the_refused_characters_are_named_by_code_never_drawn() {
    use enodix_core::workspace::Encoding;
    let safety = PasteSafety {
        encoding: Encoding::Cp437,
        ..PasteSafety::default()
    };
    // A zero-width space, a right-to-left override and a C1 control (OSC to
    // a terminal) are outside the encoding, and each of them is invisible
    // or would act on a terminal that showed it.
    let plan = plan_paste(
        "a\u{200b}\u{202e}\u{9d}\u{65e5}b\n",
        &safety,
        PasteRules::OFF,
    );
    assert_eq!(plan.unencodable, "\u{200b}\u{202e}\u{9d}\u{65e5}");
    assert_eq!(
        plan.unencodable_shown,
        "U+200B U+202E U+009D \u{65e5} (U+65E5)"
    );
    assert!(!plan
        .unencodable_shown
        .chars()
        .any(|c| matches!(c, '\u{200b}' | '\u{202e}' | '\u{9d}')));
    // Nothing to name, nothing said.
    let plan = plan_paste("show run\n", &safety, PasteRules::OFF);
    assert_eq!(plan.unencodable_shown, "");
}

#[test]
fn the_wait_for_the_prompt_inherits_is_written_and_checked() {
    let temp = TempDir::new().unwrap();
    let write = |path: &str, text: &str| {
        let full = temp.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    };
    write("Core/_folder.yaml", "paste_wait_prompt: 20\n");
    write("Core/sw1.yaml", "address: 10.0.0.1\n");
    write("Core/sw2.yaml", "address: 10.0.0.2\npaste_wait_prompt: 0\n");
    write("lab.yaml", "address: 10.0.0.3\n");
    let mut workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let wait = |workspace: &Workspace, id: &str| {
        workspace
            .resolve_host(&HostId::new(id))
            .unwrap()
            .settings
            .paste_wait_prompt
    };
    assert_eq!(
        wait(&workspace, "Core/sw1.yaml"),
        Effective {
            value: 20,
            origin: Origin::Folder {
                path: "Core".into()
            }
        }
    );
    assert_eq!(wait(&workspace, "Core/sw2.yaml").value, 0);
    assert_eq!(wait(&workspace, "lab.yaml").value, 0);
    // It reaches the paste's plan.
    let safety = workspace.host_paste_safety();
    assert_eq!(safety[&HostId::new("Core/sw1.yaml")].wait_prompt_secs, 20);
    let text = "a\nb\n";
    let plan = plan_paste(
        text,
        &safety[&HostId::new("Core/sw1.yaml")],
        PasteRules::OFF,
    );
    assert_eq!(plan.wait_prompt_secs, 20);
    assert_eq!(
        plan_paste(text, &safety[&HostId::new("lab.yaml")], PasteRules::OFF).wait_prompt_secs,
        0
    );

    // Written after the line delay, and refused past the limit.
    let settings = Settings {
        paste_line_delay: Some(50),
        paste_wait_prompt: Some(30),
        ..Settings::default()
    };
    workspace.write_folder_settings("", &settings).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("_folder.yaml")).unwrap(),
        "paste_line_delay: 50\npaste_wait_prompt: 30\n"
    );
    let too_long = Settings {
        paste_wait_prompt: Some(MAX_PASTE_WAIT_PROMPT_SECS + 1),
        ..Settings::default()
    };
    let error = workspace.write_folder_settings("", &too_long).unwrap_err();
    assert!(matches!(error, EditError::Invalid(_)), "{error}");
    assert!(error.to_string().contains("wait for the prompt"), "{error}");
}

#[test]
fn a_malformed_wait_for_the_prompt_is_reported_for_that_file() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("a.yaml"),
        "address: 1.1.1.1\npaste_wait_prompt: soon\n",
    )
    .unwrap();
    fs::write(
        temp.path().join("b.yaml"),
        "address: 1.1.1.2\npaste_wait_prompt: 99999\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let problems: Vec<String> = workspace.problems().iter().map(|p| p.to_string()).collect();
    let message = "`paste_wait_prompt` must be a number of seconds from 0 (do not wait) to 3600";
    assert_eq!(
        problems,
        [format!("a.yaml: {message}"), format!("b.yaml: {message}")]
    );
}
