//! What the Backspace and Delete keys send (#100): two settings inherited
//! like the terminal type, and the keys rewritten on their way to the
//! device.

#[path = "support/as_listed.rs"]
mod as_listed;

use as_listed::AsListed;
use std::fs;

use enodix_core::keys::KeyMap;
use enodix_core::layout::InputOrigin;
use enodix_core::session::{SessionId, SessionRecord, SessionRecords, TerminalType, Transport};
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
    records.reconnected(session, Transport::Ssh, &workspace);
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
    workspace
        .delete_listed_host(&HostId::new("Old/sw1.yaml"))
        .unwrap();
    records.reconnected(SessionId(2), Transport::Ssh, &workspace);
    assert_eq!(
        records.route_input(&[SessionId(2)], InputOrigin::Typed, b"\x7f"),
        vec![(vec![SessionId(2)], b"\x08".to_vec())]
    );
}

// The keys of the announced terminal types (#109). The sequences are from
// terminfo (`infocmp -x vt100`, `linux`, `ansi`; ncurses 6.5).

fn keys_for(terminal: TerminalType) -> KeyMap {
    KeyMap {
        terminal: Some(terminal),
        ..KeyMap::default()
    }
}

fn sent(terminal: TerminalType, typed: &[u8]) -> Vec<u8> {
    keys_for(terminal)
        .translate(InputOrigin::Typed, typed)
        .into_owned()
}

/// What xterm.js sends for F1 to F12, in order.
const XTERM_FUNCTION: [&[u8]; 12] = [
    b"\x1bOP",
    b"\x1bOQ",
    b"\x1bOR",
    b"\x1bOS",
    b"\x1b[15~",
    b"\x1b[17~",
    b"\x1b[18~",
    b"\x1b[19~",
    b"\x1b[20~",
    b"\x1b[21~",
    b"\x1b[23~",
    b"\x1b[24~",
];

#[test]
fn xterm_types_keep_what_the_terminal_sends() {
    for terminal in [TerminalType::Xterm256Color, TerminalType::Xterm] {
        for key in XTERM_FUNCTION.iter().copied().chain([
            &b"\x1b[H"[..],
            b"\x1bOH",
            b"\x1b[F",
            b"\x1bOF",
            b"\x1b[2~",
            b"\x1b[3~",
            b"\x1b[5~",
            b"\x1b[6~",
            b"\x1b[1;5P",
            b"\x1b[15;2~",
            b"\x1b[1;3H",
            b"\x1b[A",
            b"\x1bOA",
            b"\x1b[1;5A",
        ]) {
            assert_eq!(sent(terminal, key), key, "{terminal:?} {key:?}");
        }
    }
}

#[test]
fn vt100_sends_what_its_terminfo_has() {
    let t = TerminalType::Vt100;
    let expect: [&[u8]; 12] = [
        b"\x1bOP",
        b"\x1bOQ",
        b"\x1bOR",
        b"\x1bOS",
        b"\x1bOt",
        b"\x1bOu",
        b"\x1bOv",
        b"\x1bOl",
        b"\x1bOw",
        b"\x1bOx",
        b"\x1b[23~",
        b"\x1b[24~",
    ];
    for (key, expect) in XTERM_FUNCTION.iter().zip(expect) {
        assert_eq!(sent(t, key), expect, "{key:?}");
    }
    // A modifier is dropped: the VT100 has none.
    assert_eq!(sent(t, b"\x1b[1;2P"), b"\x1bOP");
    assert_eq!(sent(t, b"\x1b[15;5~"), b"\x1bOt");
    // Keys it has no entry for send what the terminal does.
    for key in [
        &b"\x1b[H"[..],
        b"\x1bOH",
        b"\x1b[1;5H",
        b"\x1b[F",
        b"\x1bOF",
        b"\x1b[2~",
        b"\x1b[5~",
        b"\x1b[6~",
    ] {
        assert_eq!(sent(t, key), key, "{key:?}");
    }
    // Delete is still a key of the `delete_key` setting; the cursor keys
    // follow DECCKM as the terminal does.
    assert_eq!(sent(t, b"\x1b[3~"), b"\x1b[3~");
    assert_eq!(sent(t, b"\x1b[3;5~"), b"\x1b[3~");
    assert_eq!(sent(t, b"\x1b[A"), b"\x1b[A");
    assert_eq!(sent(t, b"\x1bOA"), b"\x1bOA");
}

#[test]
fn vt100_keypad_in_application_mode() {
    let t = TerminalType::Vt100;
    // The interface sends xterm's application keypad sequences while the
    // device wants them: ESC O p to y are 0 to 9, M is Enter, l the comma,
    // m the minus, n the period (terminfo kc1, ka1, kent...).
    for (typed, expect) in [
        (&b"\x1bOp"[..], &b"\x1bOp"[..]),
        (b"\x1bOy", b"\x1bOy"),
        (b"\x1bOM", b"\x1bOM"),
        (b"\x1bOm", b"\x1bOm"),
        (b"\x1bOn", b"\x1bOn"),
        (b"\x1bOl", b"\x1bOl"),
        // The PC keypad plus is the comma key of the VT100.
        (b"\x1bOk", b"\x1bOl"),
        // The VT100 keypad has no *, / or =.
        (b"\x1bOj", b"*"),
        (b"\x1bOo", b"/"),
        (b"\x1bOX", b"="),
    ] {
        assert_eq!(sent(t, typed), expect, "{typed:?}");
    }
}

#[test]
fn the_other_types_send_the_keypad_as_characters() {
    for terminal in [
        TerminalType::Xterm256Color,
        TerminalType::Xterm,
        TerminalType::Linux,
        TerminalType::Ansi,
    ] {
        for (typed, expect) in [
            (&b"\x1bOp"[..], &b"0"[..]),
            (b"\x1bOu", b"5"),
            (b"\x1bOy", b"9"),
            (b"\x1bOj", b"*"),
            (b"\x1bOk", b"+"),
            (b"\x1bOm", b"-"),
            (b"\x1bOn", b"."),
            (b"\x1bOo", b"/"),
            (b"\x1bOM", b"\r"),
        ] {
            assert_eq!(sent(terminal, typed), expect, "{terminal:?} {typed:?}");
        }
    }
}

#[test]
fn linux_sends_what_its_terminfo_has() {
    let t = TerminalType::Linux;
    let expect: [&[u8]; 12] = [
        b"\x1b[[A",
        b"\x1b[[B",
        b"\x1b[[C",
        b"\x1b[[D",
        b"\x1b[[E",
        b"\x1b[17~",
        b"\x1b[18~",
        b"\x1b[19~",
        b"\x1b[20~",
        b"\x1b[21~",
        b"\x1b[23~",
        b"\x1b[24~",
    ];
    for (key, expect) in XTERM_FUNCTION.iter().zip(expect) {
        assert_eq!(sent(t, key), expect, "{key:?}");
    }
    for (typed, expect) in [
        (&b"\x1b[H"[..], &b"\x1b[1~"[..]),
        (b"\x1bOH", b"\x1b[1~"),
        (b"\x1b[F", b"\x1b[4~"),
        (b"\x1bOF", b"\x1b[4~"),
        (b"\x1b[2~", b"\x1b[2~"),
        (b"\x1b[3~", b"\x1b[3~"),
        (b"\x1b[5~", b"\x1b[5~"),
        (b"\x1b[6~", b"\x1b[6~"),
        // Modifiers are dropped.
        (b"\x1b[1;5P", b"\x1b[[A"),
        (b"\x1b[1;2H", b"\x1b[1~"),
        (b"\x1b[5;5~", b"\x1b[5~"),
        (b"\x1b[3;3~", b"\x1b[3~"),
        // The cursor keys are the terminal's.
        (b"\x1b[A", b"\x1b[A"),
        (b"\x1bOB", b"\x1bOB"),
    ] {
        assert_eq!(sent(t, typed), expect, "{typed:?}");
    }
}

#[test]
fn ansi_sends_what_its_terminfo_has() {
    let t = TerminalType::Ansi;
    // No function keys in the terminfo: what the terminal does.
    for key in XTERM_FUNCTION {
        assert_eq!(sent(t, key), key, "{key:?}");
    }
    for (typed, expect) in [
        (&b"\x1b[H"[..], &b"\x1b[H"[..]),
        (b"\x1bOH", b"\x1b[H"),
        (b"\x1b[1;5H", b"\x1b[H"),
        (b"\x1b[2~", b"\x1b[L"),
        (b"\x1b[F", b"\x1b[F"),
        (b"\x1bOF", b"\x1bOF"),
        (b"\x1b[5~", b"\x1b[5~"),
        (b"\x1b[6~", b"\x1b[6~"),
        (b"\x1b[3~", b"\x1b[3~"),
        // No application cursor mode.
        (b"\x1bOA", b"\x1b[A"),
        (b"\x1bOB", b"\x1b[B"),
        (b"\x1bOC", b"\x1b[C"),
        (b"\x1bOD", b"\x1b[D"),
        (b"\x1b[A", b"\x1b[A"),
    ] {
        assert_eq!(sent(t, typed), expect, "{typed:?}");
    }
}

#[test]
fn only_a_typed_lone_special_key_is_translated() {
    let vt100 = keys_for(TerminalType::Vt100);
    for origin in [
        InputOrigin::Pasted,
        InputOrigin::GroupPaste,
        InputOrigin::Reply,
        InputOrigin::Mouse,
    ] {
        assert_eq!(
            vt100.translate(origin, b"\x1b[H").as_ref(),
            b"\x1b[H",
            "{origin:?}"
        );
    }
    // Typed text, or a key and more, is not a key.
    for typed in [
        &b"\x1b[Hx"[..],
        b"x\x1bOP",
        b"\x1b[99~",
        b"\x1b[1;P",
        b"\x1b[;5P",
        b"\x1b[~",
    ] {
        assert_eq!(
            vt100.translate(InputOrigin::Typed, typed).as_ref(),
            typed,
            "{typed:?}"
        );
    }
}

#[test]
fn a_session_that_announces_no_type_sends_what_the_terminal_does() {
    let none = keys_for(TerminalType::Vt100).without_terminal();
    for key in [&b"\x1bOP"[..], b"\x1b[H", b"\x1b[5~"] {
        assert_eq!(
            none.translate(InputOrigin::Typed, key).as_ref(),
            key,
            "{key:?}"
        );
    }
    // The keypad's application sequences (sent while the device wants
    // them) are the plain characters: a local shell or a serial console
    // has no application keypad here.
    for (typed, expect) in [
        (&b"\x1bOp"[..], &b"0"[..]),
        (b"\x1bOq", b"1"),
        (b"\x1bOM", b"\r"),
        (b"\x1bOk", b"+"),
    ] {
        assert_eq!(
            none.translate(InputOrigin::Typed, typed).as_ref(),
            expect,
            "{typed:?}"
        );
    }
}

#[test]
fn the_delete_key_setting_applies_after_the_terminal_type() {
    let linux = KeyMap {
        delete_key: DeleteKey::Delete,
        ..keys_for(TerminalType::Linux)
    };
    assert_eq!(
        linux.translate(InputOrigin::Typed, b"\x1b[3;5~").as_ref(),
        b"\x7f"
    );
    assert_eq!(
        linux.translate(InputOrigin::Typed, b"\x1b[5~").as_ref(),
        b"\x1b[5~"
    );
}

/// Typed in a tab of the multi-send group, a key goes to every member: each
/// one gets what its own terminal type has, and what the terminal sends
/// when its type has no entry for the key.
#[test]
fn each_target_of_a_key_gets_what_its_own_terminal_type_has() {
    let records = SessionRecords::new();
    let (xterm, vt100, linux, ansi) = (SessionId(1), SessionId(2), SessionId(3), SessionId(4));
    for (id, terminal) in [
        (xterm, TerminalType::Xterm256Color),
        (vt100, TerminalType::Vt100),
        (linux, TerminalType::Linux),
        (ansi, TerminalType::Ansi),
    ] {
        records.record(
            id,
            SessionRecord {
                keys: keys_for(terminal),
                ..SessionRecord::new("x", "x")
            },
        );
    }
    let all = [xterm, vt100, linux, ansi];

    // Home: the VT100 member has no entry and gets the terminal's.
    assert_eq!(
        records.route_input(&all, InputOrigin::Typed, b"\x1b[H"),
        vec![
            (vec![xterm, vt100, ansi], b"\x1b[H".to_vec()),
            (vec![linux], b"\x1b[1~".to_vec()),
        ]
    );
    // F1: the xterm, VT100 and ANSI members get the same bytes together.
    assert_eq!(
        records.route_input(&all, InputOrigin::Typed, b"\x1bOP"),
        vec![
            (vec![xterm, vt100, ansi], b"\x1bOP".to_vec()),
            (vec![linux], b"\x1b[[A".to_vec()),
        ]
    );
    // A paste of the same bytes is never translated.
    assert_eq!(
        records.route_input(&all, InputOrigin::GroupPaste, b"\x1b[H"),
        vec![(all.to_vec(), b"\x1b[H".to_vec())]
    );
}

#[test]
fn a_host_sends_the_keys_of_its_terminal_type_over_ssh_and_telnet_only() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("old.yaml"),
        "address: 10.0.0.1\nterminal_type: linux\n",
    )
    .unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();
    let id = HostId::new("old.yaml");
    let records = SessionRecords::new();
    for (session, transport) in [
        (SessionId(1), Transport::Ssh),
        (SessionId(2), Transport::Telnet),
        (SessionId(3), Transport::Serial),
        (SessionId(4), Transport::Local),
    ] {
        records.record(
            session,
            SessionRecord::for_host(&workspace, &id, transport, "old", "old").unwrap(),
        );
    }
    let routes = records.route_input(
        &[SessionId(1), SessionId(2), SessionId(3), SessionId(4)],
        InputOrigin::Typed,
        b"\x1bOP",
    );
    assert_eq!(
        routes,
        vec![
            (vec![SessionId(1), SessionId(2)], b"\x1b[[A".to_vec()),
            (vec![SessionId(3), SessionId(4)], b"\x1bOP".to_vec()),
        ]
    );

    // Connecting again takes the type the host has then; a session that
    // announces none still announces none.
    let mut host = workspace.host(&id).unwrap().clone();
    host.settings.terminal_type = Some(TerminalType::Ansi);
    workspace.write_host(&host).unwrap();
    records.reconnected(SessionId(1), Transport::Ssh, &workspace);
    records.reconnected(SessionId(3), Transport::Serial, &workspace);
    assert_eq!(
        records.route_input(&[SessionId(1)], InputOrigin::Typed, b"\x1b[H"),
        vec![(vec![SessionId(1)], b"\x1b[H".to_vec())]
    );
    assert_eq!(
        records.route_input(&[SessionId(1)], InputOrigin::Typed, b"\x1bOA"),
        vec![(vec![SessionId(1)], b"\x1b[A".to_vec())]
    );
    assert_eq!(
        records.route_input(&[SessionId(3)], InputOrigin::Typed, b"\x1bOP"),
        vec![(vec![SessionId(3)], b"\x1bOP".to_vec())]
    );
}
