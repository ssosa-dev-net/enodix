//! A workspace written by somebody else: what its links lead to, how deep its
//! folders go and how much its files stand for (docs/dev/security-review.md).

use std::fs;
use std::path::PathBuf;

use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

/// A workspace holding `files`, in a folder of its own.
fn temp_workspace_with(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir(&root).unwrap();
    for (file, text) in files {
        fs::write(root.join(file), text).unwrap();
    }
    (temp, root)
}

/// What the workspace says is wrong with `file`.
fn problem(workspace: &Workspace, file: &str) -> String {
    let problems = workspace.problems();
    let found = problems.iter().find(|problem| problem.file == file);
    found
        .unwrap_or_else(|| panic!("no problem of {file}: {problems:?}"))
        .message
        .clone()
}

fn hosts(workspace: &Workspace) -> Vec<String> {
    let hosts = workspace.tree().hosts.iter();
    hosts.map(|host| host.id.to_string()).collect()
}

#[test]
fn folders_are_read_to_a_depth_and_the_rest_is_a_problem() {
    let (temp, root) = temp_workspace_with(&[("r1.yaml", "address: 192.0.2.1\n")]);
    let mut folder = root.clone();
    // Short names, and made one below the other, as Windows takes only so
    // long a path.
    for _ in 0..70 {
        folder.push("d");
        fs::create_dir(&folder).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert_eq!(hosts(&workspace), ["r1.yaml"]);
    let below = vec!["d"; 65].join("/");
    let said = problem(&workspace, &below);
    assert!(said.contains("more than 64 folders deep"), "{said}");
    assert!(workspace.folder(&vec!["d"; 64].join("/")).is_some());
    drop(temp);
}

#[test]
fn a_file_whose_aliases_stand_for_too_much_is_a_problem_alone() {
    let many = |what: &str| vec![what; 10_000].join(",");
    let text = format!(
        "address: 192.0.2.2\na: &a [{}]\nb: [{}]\n",
        many("x"),
        many("*a")
    );
    let (_temp, root) = temp_workspace_with(&[
        ("r1.yaml", "address: &here 192.0.2.1\ndescription: *here\n"),
        ("r2.yaml", &text),
    ]);
    let workspace = Workspace::open(&root).unwrap();
    assert_eq!(hosts(&workspace), ["r1.yaml"]);
    let said = problem(&workspace, "r2.yaml");
    assert!(said.contains("aliases"), "{said}");
}

#[test]
fn highlight_rules_have_a_size_a_length_and_a_number() {
    let mut text = String::from("big:\n  pattern: '(?:\\w{100}){20}'\n  color: red\n");
    text.push_str(&format!(
        "long:\n  pattern: '{}'\n  color: red\n",
        "a".repeat(10_001)
    ));
    // As long as somebody's list of names may be.
    text.push_str(&format!(
        "names:\n  pattern: '{}'\n  color: red\n",
        vec!["core-switch"; 800].join("|")
    ));
    for rule in 0..300 {
        text.push_str(&format!(
            "rule{rule}:\n  pattern: 'x{rule}'\n  color: red\n"
        ));
    }
    text.push_str("ipv4:\n  enabled: false\n");
    let (_temp, root) = temp_workspace_with(&[("_highlights.yaml", &text)]);
    let workspace = Workspace::open(&root).unwrap();
    let rules = workspace.highlight_rules();
    let own = |name: &str| rules.iter().find(|listed| listed.rule.name == name);
    assert!(own("big").unwrap().error.is_some());
    assert!(own("long").unwrap().error.is_some());
    assert_eq!(own("names").unwrap().error, None);
    assert!(own("rule196").is_some());
    assert!(own("rule197").is_none());
    assert!(!own("ipv4").unwrap().rule.enabled);
    let said = workspace.problems();
    let too_many = said.iter().filter(|p| p.message.contains("more than 200"));
    assert_eq!(too_many.count(), 1, "{said:?}");
}

#[test]
fn platforms_have_patterns_of_a_size_and_a_number() {
    let mut text =
        String::from("big:\n  prompt: '(?:\\w{100}){20}'\nhost:\n  prompt: '[\\w.-]{1,63}[#>]'\n");
    text.push_str(&format!("long:\n  prompt: '{}'\n", "a".repeat(10_001)));
    for platform in 0..300 {
        text.push_str(&format!("p{platform}:\n  prompt: 'x{platform}#'\n"));
    }
    text.push_str("ios:\n  show_config: show run\n");
    let (_temp, root) = temp_workspace_with(&[("_platforms.yaml", &text)]);
    let workspace = Workspace::open(&root).unwrap();
    let listed = workspace.platforms();
    let named = |name: &str| listed.iter().find(|p| p.definition.name == name);
    assert!(named("big").unwrap().error.is_some());
    assert!(named("long").unwrap().error.is_some());
    assert_eq!(named("host").unwrap().error, None);
    assert!(named("p196").is_some());
    assert!(named("p197").is_none());
    let ios = &named("ios").unwrap().definition;
    assert_eq!(ios.show_config.as_deref(), Some("show run"));
    let said = workspace.problems();
    let too_many = said.iter().filter(|p| p.message.contains("more than 200"));
    assert_eq!(too_many.count(), 1, "{said:?}");
}

#[test]
fn a_filter_has_values_of_a_length_and_a_number() {
    let regex = |patterns: usize| {
        let patterns: Vec<String> = (0..patterns).map(|n| format!("'^r{n:0>496}'")).collect();
        format!("{{match: regex, any: [{}]}}", patterns.join(","))
    };
    let names: Vec<String> = (0..5_000).map(|n| format!("r{n}")).collect();
    let many: Vec<String> = (0..10_001).map(|n| format!("r{n}")).collect();
    let text = format!(
        "fine:\n  name: {}\nnames:\n  name: [{}]\nlarge:\n  name: {}\nmany:\n  name: [{}]\nlong:\n  name: '*{}'\n",
        regex(2),
        names.join(","),
        regex(21),
        many.join(","),
        "a".repeat(1_000),
    );
    let (_temp, root) = temp_workspace_with(&[("_filters.yaml", &text)]);
    let workspace = Workspace::open(&root).unwrap();
    let filters = workspace.filters().iter();
    assert_eq!(
        filters
            .map(|filter| filter.name.as_str())
            .collect::<Vec<_>>(),
        ["fine", "names"],
        "{:?}",
        workspace.problems()
    );
}

#[test]
fn the_web_links_of_a_host_take_no_more_than_they_may_together() {
    let links: String = (0..3_000)
        .map(|n| format!("  l{n}: 'http://x/{{{{n}}}}'\n"))
        .collect();
    let value = "1".repeat(16_000);
    let host = format!("address: r1\ncustom:\n  n: '{value}'\nweb_links:\n{links}");
    let (_temp, root) = temp_workspace_with(&[("r1.yaml", &host)]);
    let workspace = Workspace::open(&root).unwrap();
    let host = workspace.resolve_host(&HostId::new("r1.yaml")).unwrap();
    let links = host.web_links();
    assert_eq!(links.len(), 3_000);
    let opened = links.iter().take_while(|link| link.url.is_ok()).count();
    assert!((1_000..1_100).contains(&opened), "{opened}");
    assert!(links[opened..].iter().all(|link| link.url.is_err()));
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::time::Duration;

    use enodix_core::import::csv::{ColumnTarget, CsvImport, CsvTable, HostField};
    use enodix_core::workspace::{FolderDeletion, WatchOptions, WorkspaceWatcher};

    use super::*;

    const HOST: &str = "address: 192.0.2.1\n";

    fn one_host() -> (TempDir, PathBuf) {
        temp_workspace_with(&[("r1.yaml", HOST)])
    }

    /// A file outside the workspace, which must stay as it is.
    fn outside(root: &Path) -> PathBuf {
        let file = root.with_file_name("outside");
        fs::write(&file, "not to be touched\n").unwrap();
        file
    }

    #[test]
    fn a_link_to_a_network_share_is_a_problem_and_other_links_are_read() {
        let (_temp, root) = one_host();
        fs::create_dir(root.join("Core")).unwrap();
        fs::write(root.join("Core/r2.yaml"), "address: 192.0.2.2\n").unwrap();
        let elsewhere = root.with_file_name("r3.yaml");
        fs::write(&elsewhere, "address: 192.0.2.3\n").unwrap();
        for (link, target) in [
            ("inside.yaml", Path::new("Core/r2.yaml")),
            ("elsewhere.yaml", &elsewhere),
            ("share.yaml", Path::new("//server.invalid/team/r4.yaml")),
            ("Share", Path::new(r"\\server.invalid\team")),
            ("_roles.yaml", Path::new("Share/_roles.yaml")),
        ] {
            symlink(target, root.join(link)).unwrap();
        }
        let mut workspace = Workspace::open(&root).unwrap();
        assert_eq!(
            hosts(&workspace),
            ["elsewhere.yaml", "inside.yaml", "r1.yaml"]
        );
        for file in ["share.yaml", "_roles.yaml"] {
            let said = problem(&workspace, file);
            assert!(said.contains("network share"), "{file}: {said}");
        }
        // Nor is one there taken for no identifier.
        symlink("Share/_workspace.yaml", root.join("_workspace.yaml")).unwrap();
        let refused = workspace.ensure_id().unwrap_err().to_string();
        assert!(refused.contains("network share"), "{refused}");
    }

    #[test]
    fn what_is_no_plain_file_is_a_problem_and_not_waited_for() {
        let (_temp, root) = one_host();
        symlink("/dev/zero", root.join("endless.yaml")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(root.join("silent.yaml"))
            .status();
        assert!(made.expect("mkfifo runs").success());
        let workspace = Workspace::open(&root).unwrap();
        assert_eq!(hosts(&workspace), ["r1.yaml"]);
        for file in ["endless.yaml", "silent.yaml"] {
            let said = problem(&workspace, file);
            assert!(said.contains("not a plain file"), "{file}: {said}");
        }
    }

    #[test]
    fn nothing_is_written_through_a_link_at_a_temporary_name() {
        let (_temp, root) = one_host();
        let outside = outside(&root);
        for file in ["_workspace.yaml", "r1.yaml", "r2.yaml"] {
            symlink(&outside, root.join(format!(".{file}.tmp"))).unwrap();
        }
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        workspace.create_host("", "r2", "192.0.2.2").unwrap();
        let shown = workspace.host(&HostId::new("r1.yaml")).unwrap().clone();
        let mut host = shown.clone();
        host.description = Some("changed".into());
        workspace.save_host(&shown, &host).unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "not to be touched\n");
        for file in ["_workspace.yaml", "r1.yaml", "r2.yaml"] {
            let there = fs::symlink_metadata(root.join(file)).unwrap();
            assert!(there.is_file(), "{file}");
            assert!(fs::symlink_metadata(root.join(format!(".{file}.tmp"))).is_err());
        }
    }

    #[test]
    fn an_import_writes_no_host_through_a_linked_folder() {
        let (_temp, root) = one_host();
        let drop_folder = root.with_file_name("drop");
        fs::create_dir(&drop_folder).unwrap();
        symlink(&drop_folder, root.join("Madrid")).unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        let import = CsvImport {
            table: CsvTable::parse(
                b"name,address,folder\nr5,192.0.2.5,Madrid/Racks\nr6,192.0.2.6,Paris\n",
            )
            .unwrap(),
            mapping: vec![
                ColumnTarget::Field {
                    field: HostField::Name,
                },
                ColumnTarget::Field {
                    field: HostField::Address,
                },
                ColumnTarget::FolderPath,
            ],
            target: String::new(),
            split_port: false,
            profiles: Vec::new(),
            existing_profiles: Vec::new(),
        };
        let report = import.run(&mut workspace, &[]).unwrap();
        assert_eq!(report.created.len(), 1, "{report:?}");
        let why = report.failed[0].reason.as_deref().unwrap();
        assert!(why.contains("Madrid is a link"), "{why}");
        assert_eq!(fs::read_dir(&drop_folder).unwrap().count(), 0);
    }

    #[test]
    fn nothing_is_changed_through_a_folder_that_became_a_link() {
        let (_temp, root) = one_host();
        for folder in ["Site", "Site/Sub", "Site/Empty", "Other"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        fs::write(root.join("Site/r2.yaml"), "address: 192.0.2.2\n").unwrap();
        fs::write(root.join("Site/Sub/r3.yaml"), "address: 192.0.2.3\n").unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        let elsewhere = root.with_file_name("elsewhere");
        fs::rename(root.join("Site"), &elsewhere).unwrap();
        symlink(&elsewhere, root.join("Site")).unwrap();

        let r2 = HostId::new("Site/r2.yaml");
        let r1 = HostId::new("r1.yaml");
        // Each on the tree as it was loaded before.
        let mut tries: Vec<String> = Vec::new();
        let mut say = |error: Result<(), enodix_core::workspace::EditError>| {
            tries.push(error.unwrap_err().to_string());
        };
        say(workspace.clone().move_host(&r2, "Other").map(drop));
        say(workspace.clone().move_host(&r1, "Site").map(drop));
        say(workspace.clone().rename_host(&r2, "r9").map(drop));
        say(workspace.clone().move_folder("Site/Sub", "Other").map(drop));
        say(workspace.clone().move_folder("Other", "Site").map(drop));
        say(workspace.clone().create_folder("Site", "New").map(drop));
        say(workspace
            .clone()
            .create_host("Site", "r8", "192.0.2.8")
            .map(drop));
        let empty = workspace.folder("Site/Empty").unwrap().clone();
        say(workspace.delete_folder(&empty, FolderDeletion::IfEmpty));
        for said in &tries {
            assert!(said.contains("Site is a link now"), "{tries:?}");
        }
        let there = |name: &str| elsewhere.join(name).exists();
        assert!(there("r2.yaml") && there("Sub/r3.yaml") && there("Empty"));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 3);
    }

    #[test]
    fn the_watch_follows_no_linked_folder() {
        let (_temp, root) = one_host();
        let elsewhere = root.with_file_name("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, root.join("Linked")).unwrap();
        let (sender, changes) = std::sync::mpsc::channel();
        let options = WatchOptions::default();
        let _watcher = WorkspaceWatcher::start(&root, options, move |change| {
            let _ = sender.send(change);
        })
        .unwrap();
        fs::write(elsewhere.join("r9.yaml"), HOST).unwrap();
        let seen = changes.recv_timeout(Duration::from_secs(2));
        assert!(seen.is_err(), "{seen:?}");
        fs::write(root.join("r2.yaml"), HOST).unwrap();
        changes.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}
