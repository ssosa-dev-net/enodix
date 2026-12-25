//! Saving one host without reading the whole workspace again (#146): after
//! a save, what the workspace holds must be exactly what a fresh open of the
//! files on disk gives, so that the live reload, the check for changes made
//! outside the app (which a later save and Import Replace rely on) and the
//! search all see what is on disk.

use std::fs;
use std::path::Path;

use enodix_core::workspace::{
    Condition, CustomField, EditError, ForwardSetting, HostId, SavedFilter, Workspace,
};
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
        workspace
            .apply_filter(&SavedFilter {
                name: "f".into(),
                conditions: vec![Condition::new(field, value)],
            })
            .unwrap()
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

/// The workspace was read again after a pull, and whoever edits the host still
/// has it as it was before (#521): the whole host would undo the pull.
#[test]
fn a_host_made_from_another_than_the_one_loaded_is_not_saved_over_it() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = HostId::new("Madrid/core-r1.yaml");
    let shown = workspace.host(&id).unwrap().clone();
    let mut host = shown.clone();
    host.description = Some("mine".into());

    let file = root.join(id.as_str());
    let pulled = "address: 10.0.0.77\nrole: spine\n";
    fs::write(&file, pulled).unwrap();
    workspace.refresh().unwrap();
    let error = workspace.save_host(&shown, &host).unwrap_err();
    assert!(matches!(error, EditError::ChangedOutside { .. }), "{error}");
    assert_eq!(fs::read_to_string(&file).unwrap(), pulled);

    let shown = workspace.host(&id).unwrap().clone();
    host = shown.clone();
    host.description = Some("mine".into());
    workspace.save_host(&shown, &host).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!("{pulled}description: mine\n")
    );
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

/// The shell's live reload of a batch of `changed` files
/// (`reload_from_disk` in `src-tauri`), step by step through the public
/// API, with `meanwhile` done by another command between its load of the
/// folder, made without the workspace held, and its taking the workspace
/// again.
fn reload_from_disk(
    workspace: &mut Workspace,
    changed: &[&str],
    meanwhile: impl FnOnce(&mut Workspace),
) {
    let changed: Vec<String> = changed.iter().map(|file| file.to_string()).collect();
    let mut meanwhile = Some(meanwhile);
    if !workspace.note_changes(&changed) {
        if let Some(meanwhile) = meanwhile.take() {
            meanwhile(workspace);
        }
        return;
    }
    let mut revision = workspace.revision();
    loop {
        let fresh = Workspace::open(workspace.root());
        if let Some(meanwhile) = meanwhile.take() {
            meanwhile(workspace);
        }
        if workspace.revision() == revision {
            workspace.refresh_with(fresh).unwrap();
            return;
        }
        if !workspace.awaits_reload() {
            return;
        }
        revision = workspace.revision();
    }
}

/// Saves `id` with a new description, as the host editor does.
fn save(workspace: &mut Workspace, id: &str) -> Result<(), EditError> {
    let mut host = workspace.host(&HostId::new(id)).unwrap().clone();
    host.description = Some("set in the app".into());
    workspace.write_host(&host)
}

#[test]
fn a_save_during_the_reload_of_another_hosts_change_keeps_that_change() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let other = HostId::new("Paris/edge-r1.yaml");
    fs::write(root.join(other.as_str()), "address: 10.1.0.99\n").unwrap();

    reload_from_disk(&mut workspace, &[other.as_str()], |workspace| {
        save(workspace, "Madrid/core-r1.yaml").unwrap();
        // What the save sends back to the window has the change already.
        assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.99");
    });
    // Then the save's own batch.
    reload_from_disk(&mut workspace, &["Madrid/core-r1.yaml"], |_| {});

    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.99");
    assert!(!workspace.awaits_reload());
    assert_as_on_disk(&mut workspace, root);
    // A later save of that host is not refused as changed outside.
    save(&mut workspace, other.as_str()).unwrap();
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_save_during_the_reload_of_its_own_file_changed_outside_is_refused_and_the_change_shows() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let id = "Madrid/core-r2.yaml";
    fs::write(root.join(id), "address: 10.0.0.22\n").unwrap();

    reload_from_disk(&mut workspace, &[id], |workspace| {
        let refused = save(workspace, id);
        assert!(
            matches!(refused, Err(EditError::ChangedOutside { .. })),
            "{refused:?}"
        );
    });

    assert_eq!(
        workspace.host(&HostId::new(id)).unwrap().address,
        "10.0.0.22"
    );
    assert_eq!(
        fs::read_to_string(root.join(id)).unwrap(),
        "address: 10.0.0.22\n"
    );
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_save_during_the_reload_of_its_folders_settings_takes_in_what_it_now_inherits() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let settings = "Madrid/_folder.yaml";
    fs::write(
        root.join(settings),
        "tags: [spain, iberia]\nplatform: cisco_ios\n",
    )
    .unwrap();

    reload_from_disk(&mut workspace, &[settings], |workspace| {
        save(workspace, "Madrid/core-r1.yaml").unwrap();
    });
    reload_from_disk(&mut workspace, &["Madrid/core-r1.yaml"], |_| {});

    let hits = workspace.search("iberia set in the app", 10);
    assert_eq!(hits.total, 1, "{hits:?}");
    assert_eq!(hits.hits[0].id, HostId::new("Madrid/core-r1.yaml"));
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn a_save_and_its_own_batch_alone_read_nothing_else() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    let other = HostId::new("Paris/edge-r1.yaml");

    save(&mut workspace, "Madrid/core-r1.yaml").unwrap();
    // Changed after the save, reported in a batch of its own later.
    fs::write(root.join(other.as_str()), "address: 10.1.0.99\n").unwrap();
    assert!(!workspace.note_changes(&["Madrid/core-r1.yaml".to_string()]));
    assert!(!workspace.awaits_reload());
    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.1");

    reload_from_disk(&mut workspace, &[other.as_str()], |_| {});
    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.99");
    assert_as_on_disk(&mut workspace, root);
}

#[test]
fn without_a_watcher_a_save_takes_in_every_change_from_outside() {
    let temp = workspace();
    let root = temp.path();
    let mut workspace = open(root);
    workspace.set_unwatched(true);
    let other = HostId::new("Paris/edge-r1.yaml");
    fs::write(root.join(other.as_str()), "address: 10.1.0.99\n").unwrap();

    save(&mut workspace, "Madrid/core-r1.yaml").unwrap();

    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.99");
    assert_as_on_disk(&mut workspace, root);
    // Still so after that save's reload.
    fs::write(root.join(other.as_str()), "address: 10.1.0.98\n").unwrap();
    save(&mut workspace, "Madrid/core-r2.yaml").unwrap();
    assert_eq!(workspace.host(&other).unwrap().address, "10.1.0.98");
}

#[test]
fn a_batch_of_many_files_is_taken_for_a_change_without_reading_them() {
    let temp = workspace();
    let root = temp.path();
    for n in 0..17 {
        fs::write(root.join(format!("bulk-{n}.yaml")), "address: 10.2.0.1\n").unwrap();
    }
    let mut workspace = open(root);
    let few: Vec<String> = (0..16).map(|n| format!("bulk-{n}.yaml")).collect();
    let many: Vec<String> = (0..17).map(|n| format!("bulk-{n}.yaml")).collect();
    assert!(workspace.agrees_with_disk(&few));
    assert!(!workspace.agrees_with_disk(&many));
    assert!(workspace.note_changes(&many));
    assert!(workspace.awaits_reload());
    workspace.refresh().unwrap();
    assert!(!workspace.awaits_reload());
}

/// A host file that records a sync from NetBox (#360), with the device id
/// `netbox_id` when given.
fn synced_host(netbox_id: Option<&str>) -> String {
    let custom = netbox_id.map_or(String::new(), |id| format!("custom:\n  netbox_id: {id}\n"));
    format!("address: 10.0.0.2\n{custom}netbox_sync:\n  source: https://netbox.example\n")
}

/// The problems after a save are those a fresh open lists (#624): a save
/// that puts a listed problem right, or that adds one, or a forward put
/// right, reads the workspace again rather than keep the old list.
#[test]
fn a_save_that_changes_what_the_problems_depend_on_reads_the_workspace_again() {
    let id = HostId::new("Madrid/core-r2.yaml");

    // A shared device id is removed from one of two hosts.
    let temp = workspace();
    let root = temp.path();
    fs::write(root.join(id.as_str()), synced_host(Some("7"))).unwrap();
    fs::write(root.join("top.yaml"), synced_host(Some("7"))).unwrap();
    let mut loaded = Workspace::open(root).unwrap();
    assert_eq!(loaded.problems().len(), 1, "{:?}", loaded.problems());
    let mut host = loaded.host(&id).unwrap().clone();
    host.custom.retain(|field| field.key != "netbox_id");
    loaded.write_host(&host).unwrap();
    assert!(loaded.problems().is_empty(), "{:?}", loaded.problems());
    assert_eq!(loaded.problems(), Workspace::open(root).unwrap().problems());
    assert_as_on_disk(&mut loaded, root);

    // A shared device id is added to a host.
    let temp = workspace();
    let root = temp.path();
    fs::write(root.join(id.as_str()), synced_host(None)).unwrap();
    fs::write(root.join("top.yaml"), synced_host(Some("7"))).unwrap();
    let mut loaded = Workspace::open(root).unwrap();
    assert!(loaded.problems().is_empty(), "{:?}", loaded.problems());
    let mut host = loaded.host(&id).unwrap().clone();
    host.custom.push(CustomField::new("netbox_id", "7"));
    loaded.write_host(&host).unwrap();
    assert_eq!(loaded.problems().len(), 1, "{:?}", loaded.problems());
    assert_eq!(loaded.problems(), Workspace::open(root).unwrap().problems());

    // A forward left out is put right by the save.
    let temp = workspace();
    let root = temp.path();
    fs::write(
        root.join(id.as_str()),
        "address: 10.0.0.2\nforwards:\n  web: nonsense\n",
    )
    .unwrap();
    let mut loaded = Workspace::open(root).unwrap();
    assert_eq!(loaded.problems().len(), 1, "{:?}", loaded.problems());
    let mut host = loaded.host(&id).unwrap().clone();
    host.settings.forwards = vec![ForwardSetting::new("web", "L 8443:10.0.0.1:443")];
    loaded.write_host(&host).unwrap();
    assert!(loaded.problems().is_empty(), "{:?}", loaded.problems());
    assert_as_on_disk(&mut loaded, root);
}
