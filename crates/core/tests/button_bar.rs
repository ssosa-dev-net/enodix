//! The button bar (#107): the snippets a host, a folder or a platform pins,
//! merged host first, then folder, then platform; a pin naming no snippet
//! stays, with why it cannot be sent.

use std::fs;

use enodix_core::workspace::{ButtonSource, HostId, Settings, Workspace, BUTTONS_FILE};
use tempfile::TempDir;

const SNIPPETS: &str = "\
Show version: show version
Interface errors:
  text: |
    show interface {{interface}}
    show interface counters errors
Save:
  steps:
    - copy running-config startup-config
    - send: write memory
";

/// `Europe` pins one snippet and holds `Madrid`, which pins two; `r1` pins
/// its own, and runs `eos` (which the buttons file pins snippets for).
fn workspace(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("Europe/Madrid")).unwrap();
    fs::write(root.join("_snippets.yaml"), SNIPPETS).unwrap();
    fs::write(
        root.join("Europe/_folder.yaml"),
        "buttons: [Show version]\n",
    )
    .unwrap();
    fs::write(
        root.join("Europe/Madrid/_folder.yaml"),
        "buttons:\n  - save\n  - Interface errors\n",
    )
    .unwrap();
    fs::write(
        root.join("Europe/Madrid/r1.yaml"),
        "address: 10.0.0.1\nplatform: eos\nbuttons: [Gone, show version]\n",
    )
    .unwrap();
    fs::write(root.join("Europe/Madrid/r2.yaml"), "address: 10.0.0.2\n").unwrap();
    for (name, text) in files {
        fs::write(root.join(name), text).unwrap();
    }
    let workspace = Workspace::open(root).unwrap();
    (temp, workspace)
}

fn pins(workspace: &Workspace, host: &str) -> Vec<String> {
    workspace
        .host_buttons(&HostId::new(host))
        .into_iter()
        .map(|button| button.pin)
        .collect()
}

#[test]
fn a_host_lists_its_own_pins_then_its_folders_then_its_platforms() {
    let (_temp, workspace) =
        workspace(&[(BUTTONS_FILE, "eos: [Interface errors, Show version]\n")]);
    // Own first (a name another level repeats, ignoring case, is listed
    // once, where the nearest level has it), then Madrid's, Europe's, eos's.
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r1.yaml"),
        ["Gone", "show version", "save", "Interface errors"]
    );
    // No platform: only the folders' pins, nearest first.
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r2.yaml"),
        ["save", "Interface errors", "Show version"]
    );
}

#[test]
fn a_platform_pins_by_its_name_ignoring_case() {
    let (_temp, workspace) = workspace(&[
        (
            BUTTONS_FILE,
            "EOS: Save
ios: Interface errors
",
        ),
        (
            "Europe/r3.yaml",
            "address: 10.0.0.3
platform: eos
",
        ),
    ]);
    let r3 = workspace.host_buttons(&HostId::new("Europe/r3.yaml"));
    let pinned: Vec<(&str, &ButtonSource)> = r3.iter().map(|b| (&*b.pin, &b.source)).collect();
    assert_eq!(
        pinned,
        [
            (
                "Show version",
                &ButtonSource::Folder {
                    path: "Europe".into()
                }
            ),
            ("Save", &ButtonSource::Platform { name: "EOS".into() })
        ]
    );
}

#[test]
fn a_button_says_what_its_snippet_sends_and_a_missing_one_says_why_not() {
    let (_temp, workspace) = workspace(&[]);
    let buttons = workspace.host_buttons(&HostId::new("Europe/Madrid/r1.yaml"));
    let by_pin = |pin: &str| buttons.iter().find(|b| b.pin == pin).unwrap();

    let gone = by_pin("Gone");
    assert!(gone.snippet.is_none());
    assert_eq!(
        gone.problem.as_deref(),
        Some("The workspace has no snippet named Gone.")
    );

    // Found ignoring case, shown as the workspace spells it.
    let version = by_pin("show version").snippet.as_ref().unwrap();
    assert_eq!(version.name, "Show version");
    assert_eq!(version.first_line, "show version");
    assert_eq!(version.steps, None);
    assert!(by_pin("show version").problem.is_none());

    let errors = by_pin("Interface errors").snippet.as_ref().unwrap();
    assert_eq!(errors.first_line, "show interface {{interface}}");

    let save = by_pin("save").snippet.as_ref().unwrap();
    assert_eq!(save.steps, Some(2));
}

#[test]
fn pins_are_edited_with_the_settings_and_a_bad_value_is_a_problem() {
    let (temp, mut workspace) = workspace(&[]);
    let settings = Settings {
        buttons: vec![
            " Save ".into(),
            "".into(),
            "SAVE".into(),
            "Show version".into(),
        ],
        ..Settings::default()
    };
    workspace
        .write_folder_settings("Europe", &settings)
        .unwrap();
    let text = fs::read_to_string(temp.path().join("Europe/_folder.yaml")).unwrap();
    assert!(text.contains("buttons:"), "{text}");
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r2.yaml"),
        ["save", "Interface errors", "Show version"]
    );

    workspace
        .write_folder_settings("Europe", &Settings::default())
        .unwrap();
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r2.yaml"),
        ["save", "Interface errors"]
    );

    // A file that gives something else than names is a problem, not a pin.
    fs::write(temp.path().join(BUTTONS_FILE), "eos: {a: b}\n").unwrap();
    let reopened = Workspace::open(temp.path()).unwrap();
    assert!(reopened
        .problems()
        .iter()
        .any(|p| p.file == BUTTONS_FILE && p.message.contains("`eos`")));
}

#[test]
fn a_change_of_the_buttons_file_on_disk_is_picked_up_by_a_reload() {
    // `r2` runs `eos`; `Extra` is pinned by no folder.
    let snippets = format!(
        "{SNIPPETS}Extra: show clock
Other: show ntp
"
    );
    let (temp, mut workspace) = workspace(&[
        ("_snippets.yaml", &snippets),
        (
            "Europe/Madrid/r2.yaml",
            "address: 10.0.0.2
platform: eos
",
        ),
        (
            BUTTONS_FILE,
            "eos: [Extra]
",
        ),
    ]);
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r2.yaml"),
        ["save", "Interface errors", "Show version", "Extra"]
    );

    // A pull changes only the buttons file.
    fs::write(
        temp.path().join(BUTTONS_FILE),
        "eos: [Other]
",
    )
    .unwrap();
    assert!(workspace.refresh().unwrap());
    assert_eq!(
        pins(&workspace, "Europe/Madrid/r2.yaml"),
        ["save", "Interface errors", "Show version", "Other"]
    );

    // Nothing changed since: no reload.
    assert!(!workspace.refresh().unwrap());
}
