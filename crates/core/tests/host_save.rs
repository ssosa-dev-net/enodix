//! Saving one host without reading the whole workspace again (#146): after
//! a save, what the workspace holds must be exactly what a fresh open of the
//! files on disk gives, so that the live reload, the check for changes made
//! outside the app (which a later save and Import Replace rely on) and the
//! search all see what is on disk.

use std::fs;
use std::path::Path;

use enodix_core::workspace::{Condition, CustomField, EditError, HostId, SavedFilter, Workspace};
use tempfile::TempDir;

/// A workspace whose hosts take tags and a platform from their folders,
/// with a role of its own, so that a host's index entry depends on more
/// than its own file.
fn workspace() -> TempDir {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::write(
        root.join("_roles.yaml"),
        "spine:\n  name: Spine\n  icon: switch\n  color: \"#2563EB\"\n",
    )
    .unwrap();
    for (folder, settings) in [
        ("Madrid", "tags: [spain]\nplatform: cisco_ios\n"),
        ("Madrid/Floor1", "tags: [floor1]\n"),
        ("Paris", "tags: [france]\n"),
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("_folder.yaml"), settings).unwrap();
    }
    for (id, text) in [
        ("Madrid/core-r1.yaml", "address: 10.0.0.1\nrole: spine\n"),
        ("Madrid/core-r2.yaml", "address: 10.0.0.2\n"),
        (
            "Madrid/Floor1/sw1.yaml",
            "address: 10.0.1.1\ntags: [access]\n",
        ),
        ("Madrid/Floor1/sw2.yaml", "address: 10.0.1.2\n"),
        ("Paris/edge-r1.yaml", "address: 10.1.0.1\n"),
        ("top.yaml", "address: 10.9.9.9\n"),
    ] {
        fs::write(root.join(id), text).unwrap();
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

/// What the app can be asked about the workspace: its tree and problems,
/// the roles shown, searches and filters over the index.
fn fingerprint(workspace: &Workspace) -> String {
    let filter = |field: &str, value: &str| {
        workspace.apply_filter(&SavedFilter {
            name: "f".into(),
            conditions: vec![Condition::new(field, value)],
        })
    };
    format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        workspace.tree(),
        workspace.problems(),
        workspace.host_roles(),
        workspace.search("", 100),
        workspace.search("spain", 100),
        workspace.search("set in the app", 100),
        filter("tag", "floor1"),
        filter("platform", "cisco*"),
        filter("text", "spine"),
    )
}

/// After the app's own save, the workspace in memory is what a fresh open
/// of the files gives, and the live reload finds nothing to take in.
fn assert_as_on_disk(workspace: &mut Workspace, root: &Path) {
    assert_eq!(fingerprint(workspace), fingerprint(&open(root)));
    let revision = workspace.revision();
    assert!(
        !workspace.refresh().unwrap(),
        "the reload found memory and disk disagreeing"
    );
    assert_eq!(workspace.revision(), revision);
}

#[test]
fn a_saved_host_is_in_memory_exactly_as_a_fresh_open_reads_its_file() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = HostId::new("Madrid/Floor1/sw1.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.description = Some("set in the app".into());
    host.tags = vec!["access".into(), "poe".into()];
    host.role = Some("spine".into());
    host.address = "10.0.1.11".into();
    host.custom = vec![CustomField {
        key: "owner".into(),
        value: "noc".into(),
    }];
    let revision = workspace.revision();

    workspace.write_host(&host).unwrap();

    assert!(workspace.revision() > revision, "no new revision");
    let saved = workspace.host(&id).unwrap();
    assert_eq!(saved.address, "10.0.1.11");
    assert_eq!(saved.description.as_deref(), Some("set in the app"));
    // Found by what it inherits (the folders' tags and platform) and by
    // what was saved, as before the save.
    let hits = workspace.search("poe floor1 spain", 10);
    assert_eq!(hits.total, 1, "{hits:?}");
    assert_eq!(hits.hits[0].id, id);
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_save_does_not_read_the_rest_of_the_workspace_and_the_reload_still_finds_their_changes() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    // Another host's file changed outside the app (a pull), not reported
    // yet by the watcher.
    let other = HostId::new("Paris/edge-r1.yaml");
    fs::write(root.join(other.as_str()), "address: 10.1.0.99\n").unwrap();

    let id = HostId::new("Madrid/core-r2.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.description = Some("set in the app".into());
    workspace.write_host(&host).unwrap();

    // The save took in its own file only.
    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.1");
    assert_eq!(
        workspace.host(&id).unwrap().description.as_deref(),
        Some("set in the app")
    );
    // The reload the watcher brings takes the other change in, and keeps
    // the save.
    assert!(workspace.refresh().unwrap());
    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.99");
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_host_saved_twice_in_a_row_is_not_taken_for_one_changed_outside() {
    // The check for changes made outside the app (a save's, Import
    // Replace's) compares the file with what is in memory: after a save in
    // place they must agree, or the second save would be refused.
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = HostId::new("Madrid/core-r1.yaml");
    for round in 1..=3 {
        let mut host = workspace.host(&id).unwrap().clone();
        host.description = Some(format!("round {round}"));
        workspace.write_host(&host).unwrap();
    }
    let text = fs::read_to_string(root.join(id.as_str())).unwrap();
    assert!(text.contains("round 3"), "{text}");
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_change_made_outside_after_a_save_is_still_refused_by_the_next_save() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = HostId::new("Madrid/core-r1.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.description = Some("mine".into());
    workspace.write_host(&host).unwrap();

    let theirs = fs::read_to_string(root.join(id.as_str()))
        .unwrap()
        .replace("10.0.0.1", "10.0.0.77");
    fs::write(root.join(id.as_str()), &theirs).unwrap();
    let mut host = workspace.host(&id).unwrap().clone();
    host.description = Some("mine again".into());
    let error = workspace.write_host(&host).unwrap_err();
    assert!(matches!(error, EditError::ChangedOutside { .. }), "{error}");
    assert_eq!(fs::read_to_string(root.join(id.as_str())).unwrap(), theirs);
}

#[test]
fn a_saved_name_puts_the_host_in_its_new_place_in_the_tree() {
    // A new name moves the host among its folder's hosts (they are in
    // name order): that save reads the workspace again, and the result is
    // the same as a fresh open.
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = HostId::new("Madrid/core-r1.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.name = "zz-last".into();
    workspace.write_host(&host).unwrap();
    let names: Vec<_> = workspace
        .folder("Madrid")
        .unwrap()
        .hosts
        .iter()
        .map(|host| host.name.clone())
        .collect();
    assert_eq!(names, ["core-r2", "zz-last"]);
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_host_at_the_top_and_a_host_whose_role_is_dropped_are_saved_as_read() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let top = HostId::new("top.yaml");
    let mut host = workspace.host(&top).unwrap().clone();
    host.tags = vec!["lonely".into()];
    workspace.write_host(&host).unwrap();
    let spine = HostId::new("Madrid/core-r1.yaml");
    let mut host = workspace.host(&spine).unwrap().clone();
    host.role = None;
    workspace.write_host(&host).unwrap();
    assert!(!workspace.host_roles().contains_key(&spine));
    assert_eq!(workspace.search("spine", 10).total, 0);
    assert_as_on_disk(&mut workspace, root);
}
