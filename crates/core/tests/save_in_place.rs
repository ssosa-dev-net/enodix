//! A save changes only the lines of a file that were edited (#533): the
//! comments, blank lines, quotes, lists on one line and line ends of the rest
//! stay, and a comment goes only once the user has said so.

use as_listed::AsListed;
use std::fs;
use std::path::Path;

use enodix_core::import::csv::ImportSetting;
use enodix_core::steps::Step;
use enodix_core::workspace::{
    CustomField, EditError, ForwardSetting, Host, HostId, LostComments, SavedFilter, SettingEdit,
    Settings, Snippet, Workspace,
};
use support::workspaces::{files, read};
use tempfile::TempDir;

#[path = "support/as_listed.rs"]
mod as_listed;
mod support;

const R1: &str = "r1.yaml";

/// A workspace of `files`, each a path and its text.
fn workspace_with(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (file, text) in files {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

fn r1(workspace: &Workspace) -> Host {
    workspace.host(&HostId::new(R1)).unwrap().clone()
}

/// The app holds what is on disk: nothing is taken for a change from
/// outside, and a fresh start reads the same.
fn assert_in_step(root: &Path, workspace: &mut Workspace) {
    assert_eq!(Workspace::open(root).unwrap().tree(), workspace.tree());
    assert!(!workspace.refresh().unwrap(), "the save read as a change");
}

/// The text of a host's file `before`, once the host is saved with `change`.
#[track_caller]
fn saved(before: &str, change: impl FnOnce(&mut Host)) -> String {
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    change(&mut host);
    workspace.write_host(&host).unwrap();
    assert_in_step(temp.path(), &mut workspace);
    let after = read(temp.path(), R1);
    let shown = r1(&workspace);
    assert_eq!(
        (&shown.tags, &shown.custom, &shown.description),
        (&host.tags, &host.custom, &host.description)
    );
    after
}

/// Saving a host with `change` turns the text `before` into `after`.
#[track_caller]
fn assert_saves(before: &str, change: impl FnOnce(&mut Host), after: &str) {
    assert_eq!(saved(before, change), after);
}

/// A file as people keep them: comments, a list on one line, quotes for
/// other tools, blank lines.
const ANNOTATED: &str = "\
# Core router of the Madrid office.
# Do not reload before 6 pm, see the change calendar.
name: core-mad-1
address: 10.0.0.1   # out of band

vendor: Nokia
description: Core router  # as in NetBox
tags: [core, 'yes', \"12:30\"]

# Asked for by the NOC
site: 'yes'
maintenance_window: '12:30'
custom:
  # Who to call
  owner: netops   # call first
  asn: 65000.10
  # More to come
";

#[test]
fn a_new_description_changes_its_line_and_no_other() {
    let crlf = ANNOTATED.replace('\n', "\r\n");
    for (before, line_end) in [(ANNOTATED, "\n"), (crlf.as_str(), "\r\n")] {
        let after = saved(before, |host| {
            host.description = Some("Edge router".into());
        });
        let expected = before.replace("description: Core router  #", "description: Edge router  #");
        assert_eq!(after, expected, "{line_end:?}");
        assert_eq!(after.lines().count(), before.lines().count());
    }
}

#[test]
fn a_byte_order_mark_stays() {
    assert_saves(
        "\u{feff}address: 10.0.0.1 # a\nsite: x\n",
        |host| host.site = Some("y".into()),
        "\u{feff}address: 10.0.0.1 # a\nsite: y\n",
    );
}

#[test]
fn a_value_in_quotes_keeps_them() {
    let before = "address: 10.0.0.1\nsite: 'yes'\nroom: \"a \\\"b\\\"\"\nrack: 12\n";
    assert_saves(
        before,
        |host| {
            host.site = Some("it's no".into());
            host.room = Some("c \"d\"".into());
            host.rack = Some("7: left".into());
        },
        "address: 10.0.0.1\nsite: 'it''s no'\nroom: \"c \\\"d\\\"\"\nrack: '7: left'\n",
    );
}

#[test]
fn a_field_set_for_the_first_time_gets_a_line_of_its_own() {
    // The line break the last line lacks is added only with it.
    let bare = "# Router\naddress: 10.0.0.1  # mgmt\n\n# Tags\ntags: [core]";
    assert_saves(
        bare,
        |host| host.site = Some("Madrid".into()),
        "# Router\naddress: 10.0.0.1  # mgmt\nsite: Madrid\n\n# Tags\ntags: [core]",
    );
    assert_saves(
        bare,
        |host| host.custom.push(CustomField::new("owner", "netops")),
        "# Router\naddress: 10.0.0.1  # mgmt\n\n# Tags\ntags: [core]\ncustom:\n  owner: netops\n",
    );
    // An empty value is filled in on its line.
    assert_saves(
        "address: 10.0.0.1\nsite:   # to be asked\nrack: 4\n",
        |host| host.site = Some("Madrid".into()),
        "address: 10.0.0.1\nsite: Madrid   # to be asked\nrack: 4\n",
    );
    assert_saves(
        "address: 10.0.0.1\ntags:   # to be asked\nrack: 4\n",
        |host| host.tags = vec!["core".into(), "edge".into()],
        "address: 10.0.0.1\ntags:  # to be asked\n- core\n- edge\nrack: 4\n",
    );
}

#[test]
fn a_cleared_field_takes_only_its_line() {
    assert_saves(
        "address: 10.0.0.1\n# Where\nsite: Madrid\nbuilding: B2\n\n# Who\nrack: 4 # left\n",
        |host| host.building = None,
        "address: 10.0.0.1\n# Where\nsite: Madrid\n\n# Who\nrack: 4 # left\n",
    );
}

#[test]
fn a_list_on_one_line_stays_on_it() {
    let tags = |tags: &'static [&str]| {
        move |host: &mut Host| host.tags = tags.iter().map(|tag| (*tag).into()).collect()
    };
    let before = "address: 10.0.0.1\ntags: [ core,'yes',  \"12:30\" ]  # shown in the tree\n";
    for (wanted, line) in [
        (
            &["core", "yes", "12:30", "new"][..],
            "[ core,'yes',  \"12:30\", new ]",
        ),
        (
            &["new", "core", "yes", "12:30"],
            "[ new, core,'yes',  \"12:30\" ]",
        ),
        (&["core", "12:30"], "[ core,\"12:30\" ]"),
        (&["core", "yes"], "[ core,'yes' ]"),
        (&["core", "a, b", "12:30"], "[ core, \"a, b\",\"12:30\" ]"),
        (&["x", "a, b"], "[x, \"a, b\"]"),
    ] {
        assert_saves(
            before,
            tags(wanted),
            &format!("address: 10.0.0.1\ntags: {line}  # shown in the tree\n"),
        );
    }
}

#[test]
fn a_list_on_several_lines_keeps_the_comments_of_its_items() {
    let before = "\
address: 10.0.0.1
tags:
  # The alarm filter needs it
  - core  # do not rename
  - edge
  - lab   # until March
";
    assert_saves(
        before,
        |host| host.tags = vec!["core".into(), "lab".into(), "wan".into()],
        "\
address: 10.0.0.1
tags:
  # The alarm filter needs it
  - core  # do not rename
  - lab   # until March
  - wan
",
    );
    // An item that moves takes its comment along.
    assert_saves(
        before,
        |host| host.tags = vec!["edge".into(), "lab".into(), "core".into()],
        "\
address: 10.0.0.1
tags:
  # The alarm filter needs it
  - edge
  - lab   # until March
  - core  # do not rename
",
    );
}

#[test]
fn a_tag_in_place_of_another_does_not_get_its_comment() {
    let before = "address: 10.0.0.1\ntags:\n- core\n- lab  # until March\n";
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    host.tags[1] = "wan".into();
    let Err(EditError::LosesComments(lost)) = workspace.write_host(&host) else {
        panic!("saved");
    };
    assert_eq!(lost[0].comments, ["# until March"]);
    workspace
        .letting_comments_go(lost, |workspace| workspace.write_host(&host))
        .unwrap();
    assert_eq!(
        read(temp.path(), R1),
        "address: 10.0.0.1\ntags:\n- core\n- wan\n"
    );
}

/// Saves a host with these `tags` over the file `before`; returns the
/// comments that were asked about and the file.
fn retagged(before: &str, tags: &[&str]) -> (Vec<String>, String) {
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    host.tags = tags.iter().map(|tag| (*tag).into()).collect();
    let asked = match workspace.write_host(&host) {
        Err(EditError::LosesComments(mut lost)) => {
            workspace
                .letting_comments_go(lost.clone(), |workspace| workspace.write_host(&host))
                .unwrap();
            lost.remove(0).comments
        }
        saved => {
            saved.unwrap();
            Vec::new()
        }
    };
    assert_eq!(r1(&workspace).tags, host.tags);
    (asked, read(temp.path(), R1))
}

#[test]
fn a_list_in_brackets_on_several_lines_keeps_each_comment_with_its_item() {
    let list = |lines: &str| format!("address: 10.0.0.1\ntags: [\n{lines}]\nrack: 4\n");
    let before = "  core,  # do not rename\n  edge,\n  lab    # until March\n";
    let trailing = "  core,  # do not rename\n  edge,\n  lab,   # until March\n";
    for (before, tags, asked, after) in [
        // Added at the end, in the middle and at the start.
        (
            before,
            &["core", "edge", "lab", "wan"][..],
            &[][..],
            "  core,  # do not rename\n  edge,\n  lab,    # until March\n  wan\n",
        ),
        (
            before,
            &["core", "wan", "edge", "lab"],
            &[],
            "  core,  # do not rename\n  wan,\n  edge,\n  lab    # until March\n",
        ),
        (
            trailing,
            &["wan", "core", "edge", "lab", "x"],
            &[],
            "  wan,\n  core,  # do not rename\n  edge,\n  lab,   # until March\n  x,\n",
        ),
        // Removed: its own comment goes with it, and no other.
        (
            before,
            &["edge", "lab"],
            &["# do not rename"],
            "  edge,\n  lab    # until March\n",
        ),
        (
            before,
            &["core", "edge"],
            &["# until March"],
            "  core,  # do not rename\n  edge\n",
        ),
        (
            before,
            &["core", "lab"],
            &[],
            "  core,  # do not rename\n  lab    # until March\n",
        ),
        (
            trailing,
            &["core"],
            &["# until March"],
            "  core,  # do not rename\n",
        ),
        // Replaced and moved.
        (
            before,
            &["core", "edge", "wan"],
            &["# until March"],
            "  core,  # do not rename\n  edge,\n  wan\n",
        ),
        (
            before,
            &["edge", "lab", "core"],
            &[],
            "  edge,\n  lab,    # until March\n  core  # do not rename\n",
        ),
    ] {
        let expected = (
            asked.iter().map(|text| (*text).to_owned()).collect(),
            list(after),
        );
        assert_eq!(retagged(&list(before), tags), expected, "{tags:?}");
    }
}

#[test]
fn the_item_after_the_bracket_has_its_comment_too() {
    let list = |lines: &str| format!("address: 10.0.0.1\ntags: [{lines}]\n");
    let before = "core,  # never remove\n       lab,   # until March\n       wan";
    for (tags, asked, after) in [
        (
            &["lab", "wan"][..],
            &["# never remove"][..],
            "\n       lab,   # until March\n       wan",
        ),
        (
            &["core", "new", "wan"],
            &["# until March"],
            "core,  # never remove\n       new,\n       wan",
        ),
        (
            &["new", "core", "lab", "wan"],
            &[],
            "new,\n       core,  # never remove\n       lab,   # until March\n       wan",
        ),
        (
            &["lab", "core", "wan"],
            &[],
            "\n       lab,   # until March\n       core,  # never remove\n       wan",
        ),
    ] {
        let expected = (
            asked.iter().map(|text| (*text).to_owned()).collect(),
            list(after),
        );
        assert_eq!(retagged(&list(before), tags), expected, "{tags:?}");
    }
}

#[test]
fn an_entry_that_moves_takes_the_comments_above_it_along() {
    let before = "\
address: 10.0.0.1
custom:
  # Who to call
  owner: netops
  # As registered,
  # see the contract
  asn: '65000.10'
  circuit: ES-7
";
    assert_saves(
        before,
        |host| host.custom.swap(0, 1),
        "\
address: 10.0.0.1
custom:
  # As registered,
  # see the contract
  asn: '65000.10'
  # Who to call
  owner: netops
  circuit: ES-7
",
    );
    assert_saves(
        before,
        |host| host.custom.rotate_left(1),
        "\
address: 10.0.0.1
custom:
  # As registered,
  # see the contract
  asn: '65000.10'
  circuit: ES-7
  # Who to call
  owner: netops
",
    );
}

#[test]
fn an_order_changed_outside_the_app_is_a_change() {
    let before = "address: 10.0.0.1\ncustom:\n  a: x\n  b: y\n";
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    host.site = Some("Madrid".into());
    let swapped = "address: 10.0.0.1\ncustom:\n  b: y\n  a: x\n";
    fs::write(temp.path().join(R1), swapped).unwrap();
    assert!(!workspace.agrees_with_disk(&[R1.into()]));
    let refused = workspace.write_host(&host);
    assert!(matches!(refused, Err(EditError::ChangedOutside { .. })));
    assert_eq!(read(temp.path(), R1), swapped);
}

#[test]
fn a_host_whose_keys_only_changed_places_outside_the_app_can_be_saved() {
    let file = |fields: &str| format!("address: 10.0.0.1\nnetbox_sync:\n  custom:\n{fields}");
    let (temp, mut workspace) = workspace_with(&[(R1, &file("    b: 1\n    a: 2\n"))]);
    let swapped = file("    a: 2\n    b: 1\n");
    fs::write(temp.path().join(R1), &swapped).unwrap();
    // Nothing the app shows is different.
    assert!(!workspace.refresh().unwrap());
    let mut host = r1(&workspace);
    host.site = Some("Madrid".into());
    workspace.write_host(&host).unwrap();
    assert_eq!(
        read(temp.path(), R1),
        swapped.replace("10.0.0.1\n", "10.0.0.1\nsite: Madrid\n")
    );
}

#[test]
fn a_comment_inside_the_last_item_goes_with_a_list_written_anew() {
    let before = "address: 10.0.0.1\ntags:\n- core\n  # about core\nrack: 4\n";
    assert_eq!(
        retagged(before, &["lab"]),
        (
            vec!["# about core".into()],
            "address: 10.0.0.1\ntags:\n- lab\nrack: 4\n".into()
        )
    );
    // The last line has no line break: a new item still goes below it.
    let before = "address: 10.0.0.1\ntags:\n- lab  # never rename\n- core\n  # about core";
    assert_eq!(
        retagged(before, &["lab", "core", "wan"]),
        (Vec::new(), format!("{before}\n- wan\n"))
    );
}

#[test]
fn a_list_with_its_commas_first_asks_rather_than_leave_a_comment_alone() {
    let before = "address: 10.0.0.1\ntags: [\n  core\n  , lab  # until March\n  ]\n";
    let (asked, text) = retagged(before, &["core"]);
    assert_eq!(asked, ["# until March"]);
    assert_eq!(text, "address: 10.0.0.1\ntags: [core]\n");
}

#[test]
fn a_comment_of_a_line_that_items_share_stays_with_the_line() {
    let before = "address: 10.0.0.1\ntags: [a, b,  # ours\n  c, d,  # theirs\n  e ]  # all\n";
    for (tags, list) in [
        (
            &["b", "c", "d", "e"][..],
            "[b,  # ours\n  c, d,  # theirs\n  e ]",
        ),
        (
            &["a", "c", "d", "e"],
            "[a,  # ours\n  c, d,  # theirs\n  e ]",
        ),
        (&["a", "d", "e"], "[a,  # ours\n  d,  # theirs\n  e ]"),
        (
            &["a", "b", "c", "d"],
            "[a, b,  # ours\n  c, d  # theirs\n  ]",
        ),
        (
            &["x", "b", "c", "y", "e"],
            "[x, b,  # ours\n  c, y,  # theirs\n  e ]",
        ),
        (
            &["a", "b", "c", "d", "e", "f"],
            "[a, b,  # ours\n  c, d,  # theirs\n  e, f ]",
        ),
    ] {
        let after = format!("address: 10.0.0.1\ntags: {list}  # all\n");
        assert_eq!(retagged(before, tags), (Vec::new(), after), "{tags:?}");
    }
}

#[test]
fn custom_fields_are_changed_one_by_one() {
    let before = "\
address: 10.0.0.1
custom:
  owner: netops  # call first
  # As registered
  asn: 65000.10
  'on call': 'yes'
  # More to come
contact: noc@example.net  # not a field of the app
";
    assert_saves(
        before,
        |host| {
            host.custom[0].value = "noc".into();
            host.custom[1].key = "as number".into();
            host.custom.push(CustomField::new("circuit", "ES-7"));
        },
        "\
address: 10.0.0.1
custom:
  owner: noc  # call first
  # As registered
  as number: '65000.10'
  'on call': 'yes'
  circuit: ES-7
  # More to come
contact: noc@example.net  # not a field of the app
",
    );
}

#[test]
fn text_of_several_lines_goes_in_and_out() {
    assert_saves(
        "address: 10.0.0.1\r\ndescription: Core  # short\r\nsite: x\r\n",
        |host| host.description = Some("Core\nAsk the NOC".into()),
        "address: 10.0.0.1\r\ndescription: |-  # short\r\n  Core\r\n  Ask the NOC\r\nsite: x\r\n",
    );
    assert_saves(
        "address: 10.0.0.1\ndescription: |-  # long\n  Core # 1\n\n  Ask the NOC\n\n# Where\nsite: x\n",
        |host| host.description = Some("Core".into()),
        "address: 10.0.0.1\ndescription: Core  # long\n\n# Where\nsite: x\n",
    );
}

#[test]
fn text_of_several_lines_does_not_swallow_the_comment_below() {
    assert_saves(
        "address: 10.0.0.1\ndescription: Core\n    # Ask the NOC\nsite: x\n",
        |host| host.description = Some("Core\nSpain".into()),
        "address: 10.0.0.1\ndescription: \"Core\\nSpain\"\n    # Ask the NOC\nsite: x\n",
    );
}

#[test]
fn comments_that_only_a_parser_sees_are_kept_or_asked_about() {
    // Between a tag and its value, and right after the sign of a text block.
    assert_saves(
        "address: 10.0.0.1\nsite: !!str  # as registered\n  Madrid\n",
        |host| host.site = Some("Lisbon".into()),
        "address: 10.0.0.1\nsite: !!str  # as registered\n  Lisbon\n",
    );
    for (before, comment) in [
        (
            "address: 10.0.0.1\ndescription: !!str  # as registered\n  Core\n",
            "# as registered",
        ),
        (
            "address: 10.0.0.1\ndescription: |-# as registered\n  Core\n  Spain\n",
            "# as registered",
        ),
    ] {
        let (temp, mut workspace) = workspace_with(&[(R1, before)]);
        let mut host = r1(&workspace);
        host.description = None;
        let Err(EditError::LosesComments(lost)) = workspace.write_host(&host) else {
            panic!("saved {before:?}");
        };
        assert_eq!(lost[0].comments, [comment]);
        assert_eq!(read(temp.path(), R1), before);
    }
}

#[test]
fn settings_inside_settings_are_changed_in_place() {
    let before = "\
address: 10.0.0.1
serial:
  port: COM3     # the blue cable
  baud_rate: 9600
forwards:
  web: L 8080:10.0.0.5:80    # NetBox
  db: 'L 5432:10.0.0.6:5432'  # read only
";
    assert_saves(
        before,
        |host| {
            host.settings.serial.baud_rate = Some(115_200);
            host.settings.forwards[1].forward = "L 5433:10.0.0.6:5432".into();
            host.settings
                .forwards
                .push(ForwardSetting::new("dns", "L 5353:10.0.0.7:53"));
        },
        "\
address: 10.0.0.1
serial:
  port: COM3     # the blue cable
  baud_rate: 115200
forwards:
  web: L 8080:10.0.0.5:80    # NetBox
  db: 'L 5433:10.0.0.6:5432'  # read only
  dns: L 5353:10.0.0.7:53
",
    );
}

#[test]
fn a_rename_keeps_the_rest_of_the_file() {
    let before = "# Router\nname: 'core 1'  # as in NetBox\naddress: 10.0.0.1\n";
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    workspace.rename_host(&HostId::new(R1), "core 2").unwrap();
    assert_eq!(
        read(temp.path(), "core 2.yaml"),
        "# Router\nname: 'core 2'  # as in NetBox\naddress: 10.0.0.1\n"
    );
}

#[test]
fn a_comment_goes_only_once_the_user_lets_it() {
    let before = "address: 10.0.0.1\nroom: 12  # key at reception\nrack: 4  # left\n";
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    host.room = None;
    let error = workspace.write_host(&host).unwrap_err();
    assert_eq!(
        error.to_string(),
        "this would remove the comment \"# key at reception\" from r1.yaml, so nothing was saved"
    );
    let EditError::LosesComments(lost) = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        lost,
        [LostComments {
            file: R1.into(),
            comments: vec!["# key at reception".into()],
        }]
    );
    assert_eq!(read(temp.path(), R1), before);
    assert_eq!(files(temp.path()), [R1]);
    assert_eq!(r1(&workspace).room.as_deref(), Some("12"));

    // Another comment, or the same in another file, is not what they let go.
    for (file, comment) in [(R1, "# left"), ("r2.yaml", "# key at reception")] {
        let other = vec![LostComments {
            file: file.into(),
            comments: vec![comment.into()],
        }];
        let refused = workspace.letting_comments_go(other, |workspace| workspace.write_host(&host));
        assert!(matches!(refused, Err(EditError::LosesComments(_))));
    }
    // Nor does their word outlive an edit that fails.
    let mut missing = host.clone();
    missing.id = HostId::new("gone.yaml");
    let failed = workspace.letting_comments_go(lost.clone(), |workspace| {
        workspace.write_host(&missing).unwrap_err()
    });
    assert!(matches!(failed, EditError::NotFound(_)));
    let refused = workspace.write_host(&host);
    assert!(matches!(refused, Err(EditError::LosesComments(_))));

    workspace
        .letting_comments_go(lost, |workspace| workspace.write_host(&host))
        .unwrap();
    assert_eq!(
        read(temp.path(), R1),
        "address: 10.0.0.1\nrack: 4  # left\n"
    );
    assert_in_step(temp.path(), &mut workspace);

    // It counted for that save alone.
    fs::write(temp.path().join(R1), before).unwrap();
    workspace.refresh().unwrap();
    let refused = workspace.write_host(&host);
    assert!(matches!(refused, Err(EditError::LosesComments(_))));
}

#[test]
fn a_file_that_must_be_written_anew_asks_for_its_comments() {
    // The value of `building` stands at `site`, so changing one changes both.
    let before = "# Router\naddress: 10.0.0.1\nsite: &here Madrid\nbuilding: *here\n";
    let (temp, mut workspace) = workspace_with(&[(R1, before)]);
    let mut host = r1(&workspace);
    host.site = Some("Lisbon".into());
    let Err(EditError::LosesComments(lost)) = workspace.write_host(&host) else {
        panic!("saved");
    };
    assert_eq!(lost[0].comments, ["# Router"]);
    assert_eq!(read(temp.path(), R1), before);
    workspace
        .letting_comments_go(lost, |workspace| workspace.write_host(&host))
        .unwrap();
    assert_eq!(
        read(temp.path(), R1),
        "address: 10.0.0.1\nsite: Lisbon\nbuilding: Madrid\n"
    );

    // With no comment to lose there is nothing to ask.
    let (temp, mut workspace) = workspace_with(&[(R1, before.split_once('\n').unwrap().1)]);
    workspace.write_host(&host).unwrap();
    assert!(!read(temp.path(), R1).contains('&'));
}

#[test]
fn folder_settings_keep_their_comments_and_the_file_that_holds_them() {
    let file = "Madrid/_folder.yaml";
    let before = "# Asked for by the NOC\ndescription: Madrid\n";
    let (temp, mut workspace) = workspace_with(&[(file, before), ("Madrid/_x", "")]);
    workspace.tag_folder("Madrid", &["es".into()]).unwrap();
    let settings = Settings {
        port: Some(2222),
        ..Settings::default()
    };
    workspace
        .write_folder_settings("Madrid", &settings)
        .unwrap();
    assert_eq!(
        read(temp.path(), file),
        "# Asked for by the NOC\ndescription: Madrid\ntags:\n- es\nport: 2222\n"
    );
    workspace.tag_folder("Madrid", &[]).unwrap();
    workspace.describe_folder("Madrid", None).unwrap();
    workspace
        .write_folder_settings("Madrid", &Settings::default())
        .unwrap();
    // Empty of values, not of what the NOC asked for.
    assert_eq!(read(temp.path(), file), "# Asked for by the NOC\n");
    assert!(workspace.problems().is_empty());
    workspace.describe_folder("Madrid", Some("Spain")).unwrap();
    assert_eq!(
        read(temp.path(), file),
        "# Asked for by the NOC\ndescription: Spain\n"
    );

    // Nor does a file of nothing but comments, or of blanks, stop a save.
    for (before, after) in [
        ("---\n# NOC\n", "---\n# NOC\ndescription: Spain\n"),
        ("\t\n", "description: Spain\n"),
    ] {
        fs::write(temp.path().join(file), before).unwrap();
        workspace.refresh().unwrap();
        workspace.describe_folder("Madrid", Some("Spain")).unwrap();
        assert_eq!(read(temp.path(), file), after);
    }

    fs::write(temp.path().join(file), "description: Madrid\n").unwrap();
    workspace.refresh().unwrap();
    workspace.describe_folder("Madrid", None).unwrap();
    assert!(!temp.path().join(file).exists());
}

const SNIPPETS: &str = "\
# Shared with the NOC
Show version: show version

# Only in a maintenance window
Restart:
  group: Danger   # shown last
  text: |
    # not a comment
    reload

Interfaces:
  text: 'show ip interface brief'
";

#[test]
fn a_snippet_saved_leaves_the_others_as_they_are() {
    let file = "_snippets.yaml";
    let (temp, mut workspace) = workspace_with(&[(file, SNIPPETS)]);
    let mut snippet = workspace.snippet("Restart").unwrap().clone();
    snippet.name = "Reload".into();
    snippet.text = "# not a comment\nreload in 5\n".into();
    workspace
        .save_snippet(workspace.snippet("Restart").cloned().as_ref(), &snippet)
        .unwrap();
    assert_eq!(
        read(temp.path(), file),
        SNIPPETS
            .replace("Restart:", "Reload:")
            .replace("    reload\n", "    reload in 5\n")
    );
    // A new one goes below them, also where the last line has no end.
    fs::write(
        temp.path().join(file),
        "# Ours\nA:\n  text: |\n    show a\n    show b",
    )
    .unwrap();
    workspace.refresh().unwrap();
    workspace
        .save_snippet(None, &Snippet::new("B", "show c"))
        .unwrap();
    assert_eq!(
        read(temp.path(), file),
        "# Ours\nA:\n  text: |-\n    show a\n    show b\nB:\n  text: show c\n"
    );
}

#[test]
fn deleting_a_snippet_asks_for_the_comments_inside_it() {
    let file = "_snippets.yaml";
    let (temp, mut workspace) = workspace_with(&[(file, SNIPPETS)]);
    workspace
        .delete_snippet(&workspace.listed_snippet("Show version"))
        .unwrap();
    let restart = workspace.listed_snippet("Restart");
    let Err(EditError::LosesComments(lost)) = workspace.delete_snippet(&restart) else {
        panic!("deleted");
    };
    assert_eq!(lost[0].comments, ["# shown last"]);
    workspace
        .letting_comments_go(lost, |workspace| workspace.delete_snippet(&restart))
        .unwrap();
    assert_eq!(
        read(temp.path(), file),
        "# Shared with the NOC\n\n# Only in a maintenance window\n\nInterfaces:\n  text: 'show ip interface brief'\n"
    );
}

#[test]
fn the_answers_of_a_snippet_stay_in_the_order_the_user_gives_them() {
    let file = "_snippets.yaml";
    let before = "\
Reload:
  steps:
  - reload
  answer:
    'confirm': 'y'   # the last question
    'proceed': 'yes'  # the first
    'save': 'no'
";
    let (temp, mut workspace) = workspace_with(&[(file, before)]);
    // The first that fits is given, so the order is of the snippet.
    let mut snippet = workspace.snippet("Reload").unwrap().clone();
    let steps = snippet.steps.as_mut().unwrap();
    steps.answers.swap(0, 1);
    workspace
        .save_snippet(workspace.snippet("Reload").cloned().as_ref(), &snippet)
        .unwrap();
    let swapped = "\
Reload:
  steps:
  - reload
  answer:
    'proceed': 'yes'  # the first
    'confirm': 'y'   # the last question
    'save': 'no'
";
    assert_eq!(read(temp.path(), file), swapped);
    assert_eq!(workspace.snippet("Reload"), Some(&snippet));

    // With another change in one go, too.
    let steps = snippet.steps.as_mut().unwrap();
    steps.answers.rotate_left(1);
    steps.steps.push(Step::send("show clock"));
    workspace
        .save_snippet(workspace.snippet("Reload").cloned().as_ref(), &snippet)
        .unwrap();
    assert_eq!(workspace.snippet("Reload"), Some(&snippet));
    assert_eq!(
        read(temp.path(), file),
        "\
Reload:
  steps:
  - reload
  - show clock
  answer:
    'confirm': 'y'   # the last question
    'save': 'no'
    'proceed': 'yes'  # the first
"
    );
    assert_in_step(temp.path(), &mut workspace);
}

#[test]
fn a_filter_saved_leaves_the_others_as_they_are() {
    let file = "_filters.yaml";
    let before = "Spain: {site: Madrid}  # weekly report\n# Labs\nLab:\n  tags: [lab]\n";
    let (temp, mut workspace) = workspace_with(&[(file, before)]);
    let lab = workspace
        .filters()
        .iter()
        .find(|f| f.name == "Lab")
        .unwrap();
    let filter = SavedFilter {
        name: "Lab 2".into(),
        ..lab.clone()
    };
    workspace.save_filter(None, &filter).unwrap();
    assert_eq!(
        read(temp.path(), file),
        format!("{before}Lab 2:\n  tags:\n  - lab\n")
    );
}

#[test]
fn one_setting_for_many_hosts_is_not_written_while_a_comment_would_go() {
    let commented = "address: 10.0.0.1\nport: 2222  # behind the firewall\n";
    let (temp, mut workspace) =
        workspace_with(&[("a.yaml", "address: 10.0.0.2\nport: 22\n"), (R1, commented)]);
    let ids: Vec<HostId> = ["a.yaml", R1].map(HostId::new).into();
    let edit = |value: &str| SettingEdit {
        setting: ImportSetting::Port,
        value: Some(value.into()),
    };
    // A new value keeps the comment.
    workspace.write_setting(&ids, &edit("2022")).unwrap();
    let changed = commented.replace("2222", "2022");
    assert_eq!(read(temp.path(), R1), changed);

    let Err(EditError::LosesComments(lost)) = workspace.write_setting(&ids, &edit("")) else {
        panic!("written");
    };
    assert_eq!(lost.len(), 1);
    assert_eq!(
        read(temp.path(), "a.yaml"),
        "address: 10.0.0.2\nport: 2022\n"
    );
    assert_eq!(read(temp.path(), R1), changed);

    // A comment written meanwhile is asked about together with those that
    // may go: the next answer is for the whole edit.
    let other = "address: 10.0.0.2\nport: 2022  # new\n";
    fs::write(temp.path().join("a.yaml"), other).unwrap();
    workspace.refresh().unwrap();
    let refused =
        workspace.letting_comments_go(lost, |workspace| workspace.write_setting(&ids, &edit("")));
    let Err(EditError::LosesComments(lost)) = refused else {
        panic!("written");
    };
    let named: Vec<&str> = lost.iter().map(|lost| lost.file.as_str()).collect();
    assert_eq!(named, ["a.yaml", R1]);
    let written = workspace
        .letting_comments_go(lost, |workspace| workspace.write_setting(&ids, &edit("")))
        .unwrap();
    assert_eq!(written.written, ids);
    assert_eq!(read(temp.path(), R1), "address: 10.0.0.1\n");
}

#[test]
fn a_reference_that_another_line_repeats_is_changed_with_it() {
    let file = "_jobs.yaml";
    let jobs = "\
# Nightly
Clock:
  script: clock.py
  host: &hub r1.yaml  # the hub
Version:
  script: version.py
  host: *hub
";
    let (temp, mut workspace) = workspace_with(&[(R1, "address: 10.0.0.1\n"), (file, jobs)]);
    let moved = workspace.rename_host(&HostId::new(R1), "hub").unwrap();
    assert_eq!(moved.rewritten, [file]);
    assert_eq!(
        read(temp.path(), file),
        jobs.replace("&hub r1.yaml", "&hub hub.yaml")
            .replace("*hub", "hub.yaml")
    );
}

#[test]
fn a_reference_to_a_renamed_host_keeps_its_line() {
    let host = "address: 10.0.0.2\njump_host: 'r1.yaml'   # the bastion\ntags: [a, b]\n";
    let (temp, mut workspace) = workspace_with(&[(R1, "address: 10.0.0.1\n"), ("r2.yaml", host)]);
    let moved = workspace.rename_host(&HostId::new(R1), "bastion").unwrap();
    assert_eq!(moved.rewritten, ["r2.yaml"]);
    assert_eq!(
        read(temp.path(), "r2.yaml"),
        host.replace("r1.yaml", "bastion.yaml")
    );
}
