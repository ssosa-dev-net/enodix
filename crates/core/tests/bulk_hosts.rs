//! Acting on several hosts at once (#147): connecting to a selection or a
//! folder (what to open and what to ask first), writing one setting to each
//! host, moving the hosts and deleting them. Each is all or nothing for what
//! can be checked beforehand, and says which host failed for what cannot.

#[path = "support/as_listed.rs"]
mod as_listed;

use as_listed::AsListed;
use std::fs;
use std::path::Path;

use enodix_core::import::csv::ImportSetting;
use enodix_core::workspace::{
    EditError, HostId, HostSelection, SettingEdit, Workspace, CONNECT_ASK_ABOVE,
};
use tempfile::TempDir;

fn id(text: &str) -> HostId {
    HostId::new(text)
}

fn ids(texts: &[&str]) -> Vec<HostId> {
    texts.iter().map(|text| id(text)).collect()
}

/// Madrid (production by its folder) with three hosts and a floor below,
/// Paris with two, a lab folder, a bastion and a host reached through it.
fn workspace() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    for (folder, settings) in [
        ("Madrid", "environment: production\n"),
        ("Madrid/Floor1", "tags: [floor1]\n"),
        ("Paris", "tags: [france]\n"),
        ("Lab", ""),
        ("Spare", ""),
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
        if !settings.is_empty() {
            fs::write(root.join(folder).join("_folder.yaml"), settings).unwrap();
        }
    }
    for (file, text) in [
        ("Madrid/r1.yaml", "address: 10.0.0.1\ntags: [core]\n"),
        ("Madrid/r2.yaml", "address: 10.0.0.2\nport: 2222\n"),
        ("Madrid/r3.yaml", "address: 10.0.0.3\n"),
        ("Madrid/Floor1/sw1.yaml", "address: 10.0.1.1\n"),
        ("Paris/p1.yaml", "address: 10.1.0.1\n"),
        (
            "Paris/p2.yaml",
            "address: 10.1.0.2\njump_host: Lab/bastion.yaml\n",
        ),
        ("Lab/bastion.yaml", "address: 10.2.0.1\n"),
        (
            "Lab/behind.yaml",
            "address: 10.2.0.2\njump_host: Madrid/r1.yaml\n",
        ),
        ("Spare/p1.yaml", "address: 10.3.0.1\n"),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    temp
}

fn open(root: &Path) -> Workspace {
    let workspace = Workspace::open(root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

fn read(root: &Path, file: &str) -> String {
    fs::read_to_string(root.join(file)).unwrap()
}

fn port(value: &str) -> SettingEdit {
    SettingEdit {
        setting: ImportSetting::Port,
        value: Some(value.into()),
    }
}

#[test]
fn connecting_to_hosts_opens_each_once_in_tree_order() {
    let temp = workspace();
    let workspace = open(temp.path());
    let plan = workspace
        .connect_plan(&HostSelection::Hosts {
            ids: ids(&[
                "Paris/p1.yaml",
                "Madrid/r2.yaml",
                "Paris/p1.yaml",
                "gone.yaml",
            ]),
        })
        .unwrap();
    assert_eq!(plan.hosts, ids(&["Madrid/r2.yaml", "Paris/p1.yaml"]));
    assert_eq!(plan.missing, ids(&["gone.yaml"]));
    assert_eq!(plan.production, ids(&["Madrid/r2.yaml"]));
    assert!(!plan.asks_for_count);
}

#[test]
fn connecting_to_a_folder_takes_the_hosts_below_it_too() {
    let temp = workspace();
    let workspace = open(temp.path());
    let plan = workspace
        .connect_plan(&HostSelection::Folder {
            path: "Madrid".into(),
        })
        .unwrap();
    assert_eq!(
        plan.hosts,
        ids(&[
            "Madrid/r1.yaml",
            "Madrid/r2.yaml",
            "Madrid/r3.yaml",
            "Madrid/Floor1/sw1.yaml"
        ])
    );
    // The floor inherits production from Madrid; behind.yaml is reached
    // through a production host.
    assert_eq!(plan.production, plan.hosts);

    let lab = workspace
        .connect_plan(&HostSelection::Folder { path: "Lab".into() })
        .unwrap();
    assert_eq!(lab.production, ids(&["Lab/behind.yaml"]));

    assert!(matches!(
        workspace.connect_plan(&HostSelection::Folder {
            path: "Nowhere".into()
        }),
        Err(EditError::NotFound(_))
    ));
}

#[test]
fn the_count_asks_only_above_the_limit() {
    let temp = workspace();
    let workspace = open(temp.path());
    let all: Vec<HostId> = workspace
        .connect_plan(&HostSelection::Folder {
            path: String::new(),
        })
        .unwrap()
        .hosts;
    assert_eq!(all.len(), 9);
    assert!(all.len() > CONNECT_ASK_ABOVE);
    let few = workspace
        .connect_plan(&HostSelection::Hosts {
            ids: all[..CONNECT_ASK_ABOVE].to_vec(),
        })
        .unwrap();
    assert!(!few.asks_for_count);
    let many = workspace
        .connect_plan(&HostSelection::Hosts {
            ids: all[..=CONNECT_ASK_ABOVE].to_vec(),
        })
        .unwrap();
    assert!(many.asks_for_count);
    assert_eq!(many.ask_above, CONNECT_ASK_ABOVE);
}

#[test]
fn a_setting_is_planned_then_written_to_the_files_that_change() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let selected = ids(&["Madrid/r1.yaml", "Madrid/r2.yaml", "Paris/p1.yaml"]);

    // r2 has the port already.
    let plan = workspace.plan_setting(&selected, &port("2222")).unwrap();
    assert_eq!(plan.will_change, ids(&["Madrid/r1.yaml", "Paris/p1.yaml"]));
    assert_eq!(plan.unchanged, ids(&["Madrid/r2.yaml"]));
    // Planning wrote nothing.
    assert_eq!(
        read(root, "Madrid/r1.yaml"),
        "address: 10.0.0.1\ntags: [core]\n"
    );

    let r3_before = read(root, "Madrid/r3.yaml");
    let written = workspace.write_setting(&selected, &port("2222")).unwrap();
    assert_eq!(written.written, plan.will_change);
    assert_eq!(written.unchanged, plan.unchanged);
    assert!(written.failed.is_empty());
    // The key goes where a host file keeps it, after the address.
    assert_eq!(
        read(root, "Madrid/r1.yaml"),
        "address: 10.0.0.1\nport: 2222\ntags: [core]\n"
    );
    assert_eq!(
        read(root, "Paris/p1.yaml"),
        "address: 10.1.0.1\nport: 2222\n"
    );
    assert_eq!(read(root, "Madrid/r3.yaml"), r3_before);
    let seen = workspace
        .resolve_host(&id("Madrid/r1.yaml"))
        .unwrap()
        .settings;
    assert_eq!(seen.port.map(|port| port.value), Some(2222));
}

#[test]
fn a_blank_value_removes_the_setting_from_each_host() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let selected = ids(&["Madrid/r2.yaml", "Madrid/r3.yaml"]);
    let edit = SettingEdit {
        setting: ImportSetting::Port,
        value: Some("  ".into()),
    };
    let written = workspace.write_setting(&selected, &edit).unwrap();
    assert_eq!(written.written, ids(&["Madrid/r2.yaml"]));
    assert_eq!(written.unchanged, ids(&["Madrid/r3.yaml"]));
    assert_eq!(read(root, "Madrid/r2.yaml"), "address: 10.0.0.2\n");
}

#[test]
fn a_value_no_host_could_hold_writes_nothing() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let selected = ids(&["Madrid/r1.yaml", "Paris/p1.yaml"]);
    for edit in [
        port("not a port"),
        port("70000"),
        SettingEdit {
            setting: ImportSetting::Protocol,
            value: Some("carrier pigeon".into()),
        },
        SettingEdit {
            setting: ImportSetting::JumpHost,
            value: Some("nowhere.yaml".into()),
        },
    ] {
        assert!(matches!(
            workspace.write_setting(&selected, &edit),
            Err(EditError::Invalid(_))
        ));
        assert!(matches!(
            workspace.plan_setting(&selected, &edit),
            Err(EditError::Invalid(_))
        ));
    }
    assert_eq!(read(root, "Paris/p1.yaml"), "address: 10.1.0.1\n");
    assert_eq!(
        read(root, "Madrid/r1.yaml"),
        "address: 10.0.0.1\ntags: [core]\n"
    );
}

#[test]
fn a_jump_host_is_written_by_its_id_even_when_named_in_other_letters() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let edit = SettingEdit {
        setting: ImportSetting::JumpHost,
        value: Some("lab/BASTION.yaml".into()),
    };
    workspace
        .write_setting(&ids(&["Paris/p1.yaml"]), &edit)
        .unwrap();
    assert_eq!(
        read(root, "Paris/p1.yaml"),
        "address: 10.1.0.1\njump_host: Lab/bastion.yaml\n"
    );
}

#[test]
fn a_file_changed_outside_stops_the_whole_edit() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    fs::write(root.join("Paris/p1.yaml"), "address: 10.1.0.99\n").unwrap();
    let selected = ids(&["Madrid/r1.yaml", "Paris/p1.yaml"]);
    assert!(matches!(
        workspace.write_setting(&selected, &port("2200")),
        Err(EditError::ChangedOutside { .. })
    ));
    assert_eq!(
        read(root, "Madrid/r1.yaml"),
        "address: 10.0.0.1\ntags: [core]\n"
    );
    assert_eq!(read(root, "Paris/p1.yaml"), "address: 10.1.0.99\n");
}

#[test]
fn a_host_the_workspace_lacks_stops_every_action() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let selected = ids(&["Madrid/r1.yaml", "gone.yaml"]);
    assert!(matches!(
        workspace.write_setting(&selected, &port("2200")),
        Err(EditError::NotFound(_))
    ));
    assert!(matches!(
        workspace.move_hosts(&selected, "Lab"),
        Err(EditError::NotFound(_))
    ));
    let listed = workspace.host(&selected[0]).unwrap().clone();
    let mut gone = listed.clone();
    gone.id = selected[1].clone();
    assert!(matches!(
        workspace.delete_hosts(&[listed, gone]),
        Err(EditError::NotFound(_))
    ));
    assert!(root.join("Madrid/r1.yaml").is_file());
    assert_eq!(
        read(root, "Madrid/r1.yaml"),
        "address: 10.0.0.1\ntags: [core]\n"
    );
}

#[test]
fn hosts_move_to_a_folder_and_what_named_them_follows() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let moved = workspace
        .move_hosts(
            &ids(&["Madrid/r1.yaml", "Paris/p1.yaml", "Lab/bastion.yaml"]),
            "Lab",
        )
        .unwrap();
    // The bastion is already there.
    let pairs: Vec<(String, String)> = moved
        .hosts
        .iter()
        .map(|host| (host.from.to_string(), host.to.to_string()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("Madrid/r1.yaml".to_string(), "Lab/r1.yaml".to_string()),
            ("Paris/p1.yaml".to_string(), "Lab/p1.yaml".to_string()),
        ]
    );
    assert!(moved.to.is_empty());
    assert!(!root.join("Madrid/r1.yaml").exists());
    assert_eq!(
        read(root, "Lab/r1.yaml"),
        "address: 10.0.0.1\ntags: [core]\n"
    );
    // behind.yaml named r1 as its jump host.
    assert_eq!(
        read(root, "Lab/behind.yaml"),
        "address: 10.2.0.2\njump_host: Lab/r1.yaml\n"
    );
    assert!(moved.rewritten.contains(&"Lab/behind.yaml".to_string()));
    assert!(workspace.host(&id("Lab/p1.yaml")).is_some());
}

#[test]
fn a_taken_name_moves_nothing() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    // Spare/p1 is taken by Paris/p1 in Spare.
    let error = workspace
        .move_hosts(&ids(&["Madrid/r1.yaml", "Paris/p1.yaml"]), "Spare")
        .unwrap_err();
    assert!(matches!(error, EditError::AlreadyExists(_)), "{error}");
    assert!(root.join("Madrid/r1.yaml").is_file());
    assert!(root.join("Paris/p1.yaml").is_file());

    // Two of the hosts moved share a file name.
    let error = workspace
        .move_hosts(
            &ids(&["Paris/p1.yaml", "Spare/p1.yaml", "Madrid/r1.yaml"]),
            "Lab",
        )
        .unwrap_err();
    assert!(matches!(error, EditError::AlreadyExists(_)), "{error}");
    assert!(root.join("Paris/p1.yaml").is_file());
    assert!(root.join("Spare/p1.yaml").is_file());
    assert!(root.join("Madrid/r1.yaml").is_file());

    assert!(matches!(
        workspace.move_hosts(&ids(&["Madrid/r1.yaml"]), "Nowhere"),
        Err(EditError::NotFound(_))
    ));
}

#[test]
fn hosts_are_deleted_together() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let deleted = workspace
        .delete_listed_hosts(&ids(&["Paris/p1.yaml", "Madrid/r3.yaml"]))
        .unwrap();
    assert_eq!(deleted.deleted, ids(&["Madrid/r3.yaml", "Paris/p1.yaml"]));
    assert!(deleted.failed.is_empty());
    assert!(!root.join("Paris/p1.yaml").exists());
    assert!(!root.join("Madrid/r3.yaml").exists());
    assert!(root.join("Paris/p2.yaml").is_file());
    assert!(workspace.host(&id("Paris/p1.yaml")).is_none());
}

#[test]
fn a_host_is_never_made_its_own_jump_host() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let edit = SettingEdit {
        setting: ImportSetting::JumpHost,
        value: Some("Lab/bastion.yaml".into()),
    };
    let selected = ids(&["Lab/bastion.yaml", "Paris/p1.yaml"]);
    let plan = workspace.plan_setting(&selected, &edit).unwrap();
    assert_eq!(plan.will_change, ids(&["Paris/p1.yaml"]));
    assert_eq!(plan.unchanged, ids(&["Lab/bastion.yaml"]));
    workspace.write_setting(&selected, &edit).unwrap();
    assert_eq!(
        read(root, "Lab/bastion.yaml"),
        "address: 10.2.0.1
"
    );
    assert_eq!(
        read(root, "Paris/p1.yaml"),
        "address: 10.1.0.1
jump_host: Lab/bastion.yaml
"
    );
}
