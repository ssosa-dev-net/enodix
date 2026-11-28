//! What the Backspace and Delete keys send (#100): two settings inherited
//! like the terminal type, and the keys rewritten on their way to the
//! device.

use std::fs;

use enodix_core::keys::KeyMap;
use enodix_core::layout::InputOrigin;
use enodix_core::session::{SessionId, SessionRecord, SessionRecords};
use enodix_core::workspace::{
    BackspaceKey, DeleteKey, Effective, HostId, Origin, Settings, Workspace,
};
use tempfile::TempDir;

fn workspace() -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let write = |path: &str, text: &str| {
        let path = temp.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        "Old/_folder.yaml",
        "backspace: control-h\ndelete_key: delete\n",
    );
    write("Old/sw1.yaml", "address: 10.0.0.1\n");
    write("Old/sw2.yaml", "address: 10.0.0.2\nbackspace: delete\n");
    write("new.yaml", "address: 10.0.0.3\n");
    let workspace = Workspace::open(temp.path()).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

fn keys_of(workspace: &Workspace, id: &str) -> KeyMap {
    KeyMap::of(&workspace.resolve_host(&HostId::new(id)).unwrap().settings)
}

#[test]
fn the_keys_inherit_like_the_other_settings() {
    let (_temp, workspace) = workspace();
    let settings = |id: &str| workspace.resolve_host(&HostId::new(id)).unwrap().settings;

    assert_eq!(
        settings("new.yaml").backspace,
        Effective {
            value: BackspaceKey::Delete,
            origin: Origin::Default
        }
    );
    assert_eq!(settings("new.yaml").delete_key.value, DeleteKey::Vt220);
    assert_eq!(
        settings("Old/sw1.yaml").backspace,
        Effective {
            value: BackspaceKey::ControlH,
            origin: Origin::Folder { path: "Old".into() }
        }
    );
    assert_eq!(settings("Old/sw1.yaml").delete_key.value, DeleteKey::Delete);
    assert_eq!(
        settings("Old/sw2.yaml").backspace,
        Effective {
            value: BackspaceKey::Delete,
            origin: Origin::Host
        }
    );
}

#[test]
fn the_keys_are_written_checked_and_sent_as_in_files() {
    let (_temp, mut workspace) = workspace();

    let mut host = workspace.host(&HostId::new("new.yaml")).unwrap().clone();
    host.settings.backspace = Some(BackspaceKey::ControlH);
    host.settings.delete_key = Some(DeleteKey::ControlH);
    workspace.write_host(&host).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("new.yaml")).unwrap(),
        "address: 10.0.0.3\nbackspace: control-h\ndelete_key: control-h\n"
    );
    host.settings.backspace = None;
    host.settings.delete_key = None;
    workspace.write_host(&host).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("new.yaml")).unwrap(),
        "address: 10.0.0.3\n"
    );

    let folder = Settings {
        delete_key: Some(DeleteKey::Vt220),
        ..Settings::default()
    };
    workspace.write_folder_settings("", &folder).unwrap();
    assert_eq!(
        fs::read_to_string(workspace.root().join("_folder.yaml")).unwrap(),
        "delete_key: vt220\n"
    );

    let edit: Settings =
        serde_json::from_str(r#"{"backspace": "control-h", "delete_key": "delete"}"#).unwrap();
    assert_eq!(edit.backspace, Some(BackspaceKey::ControlH));
    assert_eq!(edit.delete_key, Some(DeleteKey::Delete));
}

#[test]
fn an_unknown_key_choice_is_reported_for_that_file() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("a.yaml"),
        "address: 10.0.0.1\nbackspace: escape\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();
    let problems = workspace.problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].message.contains("backspace"),
        "{}",
        problems[0].message
    );
}

#[test]
fn a_typed_key_goes_out_as_the_host_wants_it() {
    let (_temp, workspace) = workspace();
    let old = keys_of(&workspace, "Old/sw1.yaml");
    let plain = keys_of(&workspace, "new.yaml");

    assert_eq!(old.translate(InputOrigin::Typed, b"\x7f").as_ref(), b"\x08");
    assert_eq!(
        old.translate(InputOrigin::Typed, b"\x1b[3~").as_ref(),
        b"\x7f"
    );
    // The default sends what the terminal does.
    assert_eq!(
        plain.translate(InputOrigin::Typed, b"\x7f").as_ref(),
        b"\x7f"
    );
    assert_eq!(
        plain.translate(InputOrigin::Typed, b"\x1b[3~").as_ref(),
        b"\x1b[3~"
    );
}

#[test]
fn only_a_lone_typed_key_is_rewritten() {
    let (_temp, workspace) = workspace();
    let old = keys_of(&workspace, "Old/sw1.yaml");

    for origin in [
        InputOrigin::Pasted,
        InputOrigin::GroupPaste,
        InputOrigin::Reply,
        InputOrigin::Mouse,
    ] {
        assert_eq!(
            old.translate(origin, b"\x7f").as_ref(),
            b"\x7f",
            "{origin:?}"
        );
        assert_eq!(
            old.translate(origin, b"\x1b[3~").as_ref(),
            b"\x1b[3~",
            "{origin:?}"
        );
    }
    // A longer chunk (typed text, a sequence of another key) is not a key.
    assert_eq!(
        old.translate(InputOrigin::Typed, b"a\x7f").as_ref(),
        b"a\x7f"
    );
    assert_eq!(
        old.translate(InputOrigin::Typed, b"\x1b[3;5~").as_ref(),
        b"\x1b[3;5~"
    );
}

fn record_of(workspace: &Workspace, id: &str) -> SessionRecord {
    SessionRecord {
        keys: keys_of(workspace, id),
        ..SessionRecord::new(id, id)
    }
}

/// Typed in a tab of the multi-send group, a key goes to every member: each
/// one gets what its own host wants.
#[test]
fn each_target_of_typed_input_gets_what_its_own_host_wants() {
    let (_temp, workspace) = workspace();
    let records = SessionRecords::new();
    let (old, plain, none) = (SessionId(1), SessionId(2), SessionId(3));
    records.record(old, record_of(&workspace, "Old/sw1.yaml"));
    records.record(plain, record_of(&workspace, "new.yaml"));
    // A session with no record (a quick connection) sends the default.

    let routes = records.route_input(&[old, plain, none], InputOrigin::Typed, b"\x7f");
    assert_eq!(
        routes,
        vec![
            (vec![old], b"\x08".to_vec()),
            (vec![plain, none], b"\x7f".to_vec())
        ]
    );

    // The same bytes together: one write for them all.
    let routes = records.route_input(&[plain, none], InputOrigin::Typed, b"\x7f");
    assert_eq!(routes, vec![(vec![plain, none], b"\x7f".to_vec())]);
}

#[test]
fn input_that_is_not_a_typed_key_goes_to_every_target_as_it_is() {
    let (_temp, workspace) = workspace();
    let records = SessionRecords::new();
    let (old, plain) = (SessionId(1), SessionId(2));
    records.record(old, record_of(&workspace, "Old/sw1.yaml"));
    records.record(plain, record_of(&workspace, "new.yaml"));

    for (origin, data) in [
        (InputOrigin::Pasted, &b"\x7f"[..]),
        (InputOrigin::Pasted, b"\x1b[3~"),
        (InputOrigin::GroupPaste, b"\x7f"),
        (InputOrigin::Reply, b"\x7f"),
        (InputOrigin::Mouse, b"\x7f"),
        (InputOrigin::Typed, b"ls\r"),
    ] {
        assert_eq!(
            records.route_input(&[old, plain], origin, data),
            vec![(vec![old, plain], data.to_vec())],
            "{origin:?} {data:?}"
        );
    }
    assert!(records
        .route_input(&[], InputOrigin::Typed, b"\x7f")
        .is_empty());
}

/// A session that connects again has the keys its host has now.
#[test]
fn a_reconnected_session_takes_the_keys_its_host_has_now() {
    let (_temp, mut workspace) = workspace();
    let records = SessionRecords::new();
    let session = SessionId(1);
    let record = SessionRecord::for_host(
        &workspace,
        &HostId::new("new.yaml"),
        enodix_core::session::Transport::Ssh,
        "new",
        "new",
    )
    .unwrap();
    assert_eq!(record.keys, KeyMap::default());
    records.record(session, record);

    let mut host = workspace.host(&HostId::new("new.yaml")).unwrap().clone();
    host.settings.backspace = Some(BackspaceKey::ControlH);
    workspace.write_host(&host).unwrap();
    // Until it connects again, it keeps what it opened with.
    assert_eq!(
        records.route_input(&[session], InputOrigin::Typed, b"\x7f"),
        vec![(vec![session], b"\x7f".to_vec())]
    );
    records.reconnected(session, &workspace);
    assert_eq!(
        records.route_input(&[session], InputOrigin::Typed, b"\x7f"),
        vec![(vec![session], b"\x08".to_vec())]
    );

    // A host no longer in the workspace keeps the keys it had.
    records.record(
        SessionId(2),
        SessionRecord::for_host(
            &workspace,
            &HostId::new("Old/sw1.yaml"),
            enodix_core::session::Transport::Ssh,
            "sw1",
            "sw1",
        )
        .unwrap(),
    );
    workspace.delete_host(&HostId::new("Old/sw1.yaml")).unwrap();
    records.reconnected(SessionId(2), &workspace);
    assert_eq!(
        records.route_input(&[SessionId(2)], InputOrigin::Typed, b"\x7f"),
        vec![(vec![SessionId(2)], b"\x08".to_vec())]
    );
}
