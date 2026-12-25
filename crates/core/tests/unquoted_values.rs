//! Values written without quotes that YAML reads as numbers or booleans
//! (#515): the app uses the text that was written, so that `asn: 65000.10`
//! never reaches a device as `65000.1`, and a save changes none of them.

use as_listed::AsListed;
use std::fs;

use enodix_core::template::Variables;
use enodix_core::workspace::{Condition, CustomField, HostId, SavedFilter, Settings, Workspace};
use support::workspaces::read;
use tempfile::TempDir;

#[path = "support/as_listed.rs"]
mod as_listed;
mod support;

/// Values whose own text is not what is written: the table of #515, then
/// more ways to write a number or a boolean.
const WRITTEN: [&str; 21] = [
    "65000.10",
    "17.10",
    "2.10",
    "30E102",
    "+34911234567",
    "0x1A2B",
    "1e3",
    "1.0",
    "1.",
    ".50",
    "-0",
    "-0x1f",
    "0o17",
    "0b101",
    "+1.50",
    "123456789012345678.10",
    ".NaN",
    "-.INF",
    "True",
    "TRUE",
    "False",
];

fn workspace_with(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (file, text) in files {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let workspace = open(&temp);
    (temp, workspace)
}

fn open(temp: &TempDir) -> Workspace {
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

fn custom(workspace: &Workspace, key: &str) -> String {
    let host = workspace.host(&r1()).unwrap();
    let field = host.custom.iter().find(|field| field.key == key);
    field.unwrap_or_else(|| panic!("no {key}")).value.clone()
}

/// The app holds what is on disk: nothing is taken for a change from
/// outside, and a fresh start reads the same.
fn assert_in_step(temp: &TempDir, workspace: &mut Workspace) {
    assert_eq!(open(temp).tree(), workspace.tree());
    assert!(!workspace.refresh().unwrap(), "the save read as a change");
}

#[test]
fn a_snippet_sends_a_custom_field_as_it_is_written() {
    for written in WRITTEN {
        let (_temp, workspace) = workspace_with(&[
            (
                "r1.yaml",
                &format!("address: 10.0.0.1\ncustom:\n  asn: {written} # ours\n"),
            ),
            ("_snippets.yaml", "BGP: router bgp {{custom.asn}}\n"),
        ]);
        assert_eq!(
            workspace
                .expand_snippet("BGP", Some(&r1()), &Variables::new())
                .unwrap(),
            [format!("router bgp {written}")]
        );
    }
}

#[test]
fn saving_another_field_leaves_every_value_as_it_is_written() {
    for written in WRITTEN {
        let file = |description: &str| {
            format!(
                "address: 10.0.0.1\n\
                 model: {written}\n\
                 rack_unit: {written}\n\
                 description: {description}\n\
                 tags:\n- {written}\n- core\n\
                 custom:\n  asn: {written}\n  {written}: {written}\n\
                 unknown_key:\n  deeper:\n  - {written}\n  - a: {written}\n"
            )
        };
        let (temp, mut workspace) = workspace_with(&[("r1.yaml", &file("before"))]);
        let mut host = workspace.host(&r1()).unwrap().clone();
        assert_eq!(host.model.as_deref(), Some(written));
        assert_eq!(host.rack_unit.as_deref(), Some(written));
        assert_eq!(host.tags, [written, "core"]);
        assert_eq!(host.custom[1], CustomField::new(written, written));

        host.description = Some("after".into());
        workspace.write_host(&host).unwrap();
        assert_eq!(read(temp.path(), "r1.yaml"), file("after"), "{written}");
        assert_in_step(&temp, &mut workspace);
    }
}

#[test]
fn a_save_from_the_window_with_nothing_edited_writes_nothing() {
    let text =
        "address: 10.0.0.1 # kept\ntags: [2.10, ' x ']\ncustom: {asn: 65000.10, note: ' y '}\n";
    let (temp, mut workspace) = workspace_with(&[("r1.yaml", text)]);
    // The window sends a host without its document.
    let sent = serde_json::to_string(workspace.host(&r1()).unwrap()).unwrap();
    workspace
        .write_host(&serde_json::from_str(&sent).unwrap())
        .unwrap();
    assert_eq!(read(temp.path(), "r1.yaml"), text);
}

#[test]
fn editing_one_custom_field_or_tag_leaves_the_others_as_they_are_written() {
    let (temp, mut workspace) = workspace_with(&[(
        "r1.yaml",
        "address: 10.0.0.1\n\
         tags:\n- 2.10\n- 7\n\
         custom:\n  asn: 65000.10\n  17.10: 1e3\n  10: 20\n  spaced: ' x '\n  owner: netops\n",
    )]);
    let mut host = workspace.host(&r1()).unwrap().clone();
    host.tags.push("3.10".into());
    host.custom.last_mut().unwrap().value = "0x1A2B".into();
    workspace.write_host(&host).unwrap();
    // What the user types is text: quoted where YAML would read a number.
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        "address: 10.0.0.1\n\
         tags:\n- 2.10\n- 7\n- '3.10'\n\
         custom:\n  asn: 65000.10\n  17.10: 1e3\n  10: 20\n  spaced: ' x '\n  owner: '0x1A2B'\n"
    );
    assert_eq!(custom(&workspace, "owner"), "0x1A2B");
    assert_in_step(&temp, &mut workspace);

    let mut host = workspace.host(&r1()).unwrap().clone();
    host.custom[0].value = "65000.1".into();
    workspace.write_host(&host).unwrap();
    assert_eq!(custom(&workspace, "asn"), "65000.1");
    assert_in_step(&temp, &mut workspace);
}

#[test]
fn a_number_rewritten_outside_the_app_is_a_change() {
    let (temp, mut workspace) =
        workspace_with(&[("r1.yaml", "address: 10.0.0.1\ncustom:\n  asn: 65000.1\n")]);
    fs::write(
        temp.path().join("r1.yaml"),
        "address: 10.0.0.1\ncustom:\n  asn: 65000.10\n",
    )
    .unwrap();
    assert!(workspace.refresh().unwrap());
    assert_eq!(custom(&workspace, "asn"), "65000.10");
}

#[test]
fn settings_still_read_numbers_and_booleans_however_they_are_written() {
    let settings = "port: 0x16\nkeepalive: +30\nlogging: False\nlegacy_crypto: TRUE\n\
                    connect_timeout: 0o24\nplatform: 7.10\n";
    let (temp, mut workspace) = workspace_with(&[
        ("r1.yaml", &format!("address: 10.0.0.1\n{settings}")),
        ("Lab/_folder.yaml", &format!("{settings}tags:\n- 2.10\n")),
        ("Lab/r2.yaml", "address: 10.0.0.2\n"),
    ]);
    for id in ["r1.yaml", "Lab/r2.yaml"] {
        let resolved = workspace.resolve_host(&HostId::new(id)).unwrap();
        let settings = resolved.settings;
        assert_eq!(settings.port.unwrap().value, 22, "{id}");
        assert_eq!(settings.platform.unwrap().value, "7.10", "{id}");
        assert_eq!(settings.connect_timeout.value, 20, "{id}");
        assert!(!settings.logging.value, "{id}");
        assert!(settings.legacy_crypto.value, "{id}");
    }

    let edit = Settings {
        credential_profile: Some("lab".into()),
        ..workspace.folder("Lab").unwrap().settings.clone()
    };
    workspace.write_folder_settings("Lab", &edit).unwrap();
    workspace
        .tag_folder("Lab", &["2.10".into(), "lab".into()])
        .unwrap();
    let written = read(temp.path(), "Lab/_folder.yaml");
    for line in settings.lines().chain(["- 2.10", "- lab"]) {
        assert!(written.lines().any(|l| l == line), "{line} in\n{written}");
    }
    assert_in_step(&temp, &mut workspace);
}

#[test]
fn a_host_named_by_a_number_is_found_and_moved_by_its_whole_name() {
    let (temp, mut workspace) = workspace_with(&[
        ("10.10.yaml", "address: 10.0.0.1\nname: 10.10\n"),
        ("r1.yaml", "address: 10.0.0.2\njump_host: 10.10.yaml\n"),
    ]);
    let id = HostId::new("10.10.yaml");
    assert_eq!(workspace.host(&id).unwrap().name, "10.10");
    let moved = workspace.rename_host(&id, "20.20").unwrap();
    assert!(moved.not_rewritten.is_empty(), "{:?}", moved.not_rewritten);
    assert_eq!(
        read(temp.path(), "20.20.yaml"),
        "address: 10.0.0.1\nname: '20.20'\n"
    );
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        "address: 10.0.0.2\njump_host: 20.20.yaml\n"
    );
}

#[test]
fn a_rewritten_reference_leaves_the_numbers_beside_it() {
    let (temp, mut workspace) = workspace_with(&[
        ("hub.yaml", "address: 10.0.0.1\n"),
        (
            "r1.yaml",
            "address: 10.0.0.2 # kept\njump_host: hub.yaml\ncustom:\n  asn: 65000.10\n",
        ),
    ]);
    workspace
        .rename_host(&HostId::new("hub.yaml"), "core")
        .unwrap();
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        "address: 10.0.0.2 # kept\njump_host: core.yaml\ncustom:\n  asn: 65000.10\n"
    );
}

#[test]
fn the_other_workspace_files_read_text_as_it_is_written() {
    let (temp, mut workspace) = workspace_with(&[
        ("r1.yaml", "address: 10.0.0.1\nmodel: 17.10\n"),
        ("r2.yaml", "address: 10.0.0.2\nmodel: 17.1\n"),
        ("_filters.yaml", "Old:\n  model: 17.10\n"),
        (
            "_snippets.yaml",
            "Version: 2.10\nSteps:\n  timeout: +20\n  steps:\n  - send: 1e3\n    wait: False\n",
        ),
        (
            "_jobs.yaml",
            "Nightly:\n  snippet: Version\n  answers:\n    asn: 65000.10\n  \
             carry_on: True\n  parallel: +2\n  host: r1.yaml\n",
        ),
    ]);
    let found = workspace
        .apply_filter(workspace.filter("Old").unwrap())
        .unwrap();
    let found = format!("{found:?}");
    assert!(found.contains("r1.yaml") && !found.contains("r2.yaml"));
    assert_eq!(workspace.snippet("Version").unwrap().text, "2.10");
    let job = format!("{:?}", workspace.saved_job("Nightly").unwrap());
    for read in ["\"65000.10\"", "carry_on: true", "parallel: Some(2)"] {
        assert!(job.contains(read), "{read} in {job}");
    }

    // Saving one entry leaves the others.
    workspace
        .save_filter(
            None,
            &SavedFilter {
                name: "New".into(),
                conditions: vec![Condition::new("model", "3.10")],
            },
        )
        .unwrap();
    assert_eq!(
        read(temp.path(), "_filters.yaml"),
        "Old:\n  model: 17.10\nNew:\n  model: '3.10'\n"
    );
}

/// An anchor's value, and what is under a tag of the file's own.
#[test]
fn anchors_and_tags_of_the_file_do_not_get_in_the_way() {
    let own = "other: !mine 1.50\nmore: !mine\n  a: 0x10\n  b:\n  - !yours 2.10\n  - !yours x\n";
    let (temp, mut workspace) = workspace_with(&[(
        "r1.yaml",
        &format!(
            "address: 10.0.0.1\n\
             custom:\n  asn: &asn 65000.10\n  peer: *asn\n  held: written0n0n\n{own}"
        ),
    )]);
    assert_eq!(custom(&workspace, "asn"), "65000.10");
    assert_eq!(custom(&workspace, "peer"), "65000.10");
    let mut host = workspace.host(&r1()).unwrap().clone();
    host.vendor = Some("cisco".into());
    workspace.write_host(&host).unwrap();
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        format!(
            "address: 10.0.0.1\nvendor: cisco\n\
             custom:\n  asn: &asn 65000.10\n  peer: *asn\n  held: written0n0n\n{own}"
        )
    );
    assert_in_step(&temp, &mut workspace);

    // The anchor's own value cannot be changed where it stands: `peer` would
    // change too. The file is written anew, with what each of them holds.
    let mut host = workspace.host(&r1()).unwrap().clone();
    host.custom[0].value = "65001".into();
    workspace.write_host(&host).unwrap();
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        format!(
            "address: 10.0.0.1\nvendor: cisco\n\
             custom:\n  asn: '65001'\n  peer: 65000.10\n  held: written0n0n\n{own}"
        )
    );
    assert_in_step(&temp, &mut workspace);
}

/// YAML's own tags can make a value that its text alone is not.
#[test]
fn a_value_that_needs_its_tag_does_not_cost_the_settings_beside_it() {
    let (temp, mut workspace) = workspace_with(&[(
        "r1.yaml",
        "address: 10.0.0.1\nport: 0x16\nlogging: False\ncustom:\n  v: !!float 5\n  \
         w: !!float 1.50\n",
    )]);
    let mut host = workspace.host(&r1()).unwrap().clone();
    host.description = Some("edited".into());
    workspace.write_host(&host).unwrap();
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        "address: 10.0.0.1\nport: 0x16\nlogging: False\ndescription: edited\n\
         custom:\n  v: !!float 5\n  w: !!float 1.50\n"
    );
    assert_eq!(workspace.host(&r1()).unwrap().settings.port, Some(22));
    assert_in_step(&temp, &mut workspace);
}

#[test]
fn two_names_that_are_one_number_are_two_names() {
    // #623: YAML compares the keys as numbers, and refused the file.
    let file = |description: &str| {
        format!(
            "address: 10.0.0.1\n\
             description: {description}\n\
             custom:\n  65000.1: madrid\n  65000.10: lisbon\n  '7.0': text\n  True: a\n  true: b\n\
             unknown_key:\n- 1.0: &x {{16: a, 0x10: b}}\n  1.00: *x\n  0: ~\n  -0: !own {{2.1: 0x1, 2.10: 1.50}}\n"
        )
    };
    let (temp, mut workspace) = workspace_with(&[("r1.yaml", &file("before"))]);
    assert_eq!(custom(&workspace, "65000.1"), "madrid");
    assert_eq!(custom(&workspace, "65000.10"), "lisbon");
    assert_eq!(custom(&workspace, "true"), "b");

    let mut host = workspace.host(&r1()).unwrap().clone();
    host.description = Some("after".into());
    workspace.write_host(&host).unwrap();
    assert_eq!(read(temp.path(), "r1.yaml"), file("after"));
    assert_in_step(&temp, &mut workspace);

    // An edit reaches the one it names.
    let field = host
        .custom
        .iter_mut()
        .find(|field| field.key == "65000.10")
        .unwrap();
    field.value = "porto".into();
    workspace.write_host(&host).unwrap();
    assert_eq!(
        read(temp.path(), "r1.yaml"),
        file("after").replace("lisbon", "porto")
    );
    assert_in_step(&temp, &mut workspace);
}

#[test]
fn a_file_refused_beside_such_names_says_what_is_wrong_with_it() {
    for (twice, reason) in [
        (
            "65000.1: a\n  65000.1: b",
            "duplicate entry with key 65000.1",
        ),
        (
            "65000.10: a\n  65000.10: b",
            "duplicate entry with key 65000.10",
        ),
        (
            "65000.1: a\n  65000.10: b\n  site: c\n  site: d",
            "duplicate entry with key \"site\"",
        ),
        ("true: a\n  true: 1", "duplicate entry with key `true`"),
        // The names are fine: what is wrong comes after them.
        (
            "65000.1: a\n  65000.10: b\nserial: [1, 2",
            "did not find expected ',' or ']'",
        ),
        ("site: c\n  site: 1.50", "duplicate entry with key \"site\""),
    ] {
        let temp = TempDir::new().unwrap();
        let text = format!("address: 10.0.0.1\ncustom:\n  {twice}\n");
        fs::write(temp.path().join("r1.yaml"), &text).unwrap();
        let workspace = Workspace::open(temp.path()).unwrap();
        let problems = format!("{:?}", workspace.problems());
        assert!(
            problems.replace('\\', "").contains(reason),
            "{twice}: {problems}"
        );
    }
}
