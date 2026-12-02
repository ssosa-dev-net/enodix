//! A paste is planned and checked in the encoding the open session writes
//! in (#116, the second review of #215): not the host's encoding in the
//! workspace now, which an edit changes while the session keeps writing in
//! the one it connected with, and never for a local session or a second
//! channel, which always write UTF-8.

mod support;

use std::fs;

use enodix_core::paste::{PasteGate, PasteRefused, PasteRules, SessionNow};
use enodix_core::session::{
    Encoding, LocalTarget, OpenOptions, SessionEvents, SessionId, SessionManager, SessionRecord,
    SessionRecords, SessionState, SessionTarget, TerminalSize, Transport,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{next_state, TestSshServer};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// `›` (U+203A) is the byte 0x9B in windows-1252: CSI, a C1 control.
const C1_IN_1252: &str = "c1mark \u{203a}\n";

/// A workspace whose one host `r1.yaml` has `encoding`.
fn workspace(encoding: &str) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    write_host(&temp, encoding);
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn write_host(temp: &TempDir, encoding: &str) {
    fs::write(
        temp.path().join("r1.yaml"),
        format!("address: 127.0.0.1\nencoding: {encoding}\n"),
    )
    .unwrap();
}

fn r1() -> HostId {
    HostId::new("r1.yaml")
}

/// The record a session to `r1.yaml` over `transport` gets when it opens.
fn record(
    records: &SessionRecords,
    session: SessionId,
    workspace: &Workspace,
    transport: Transport,
) {
    let record = SessionRecord::for_host(workspace, &r1(), transport, "r1", "r1").unwrap();
    records.record(session, record);
}

fn options(encoding: Encoding) -> OpenOptions {
    OpenOptions {
        encoding,
        ..OpenOptions::default()
    }
}

/// An SSH session to `server`, connected, writing in `encoding`.
async fn connected(
    manager: &SessionManager,
    server: &TestSshServer,
    encoding: Encoding,
) -> (SessionId, SessionEvents) {
    let (id, mut events) =
        manager.open_with(SessionTarget::Ssh(server.target()), SIZE, options(encoding));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (id, events)
}

/// The reviewer's `s3`: the host is windows-1252 when the session opens,
/// then edited to utf-8 with the session still open. The session still
/// writes windows-1252, so `›` still goes out as 0x9B and the paste still
/// asks.
#[tokio::test]
async fn a_host_edited_while_its_session_is_open_keeps_the_sessions_encoding_for_pastes() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let records = SessionRecords::new();
    let gate = PasteGate::new();
    let (temp, before) = workspace("windows-1252");
    let (id, _events) = connected(&manager, &server, Encoding::Windows1252).await;
    record(&records, id, &before, Transport::Ssh);

    let now = SessionNow::of(&manager, &records, id, Some(&before));
    assert_eq!(now.safety.encoding, Encoding::Windows1252);
    let planned = gate.plan(id, C1_IN_1252, now.clone(), PasteRules::OFF);
    assert!(planned.plan.controls && planned.plan.confirm, "{planned:?}");

    write_host(&temp, "utf-8");
    let after = Workspace::open(temp.path()).unwrap();
    let now = SessionNow::of(&manager, &records, id, Some(&after));
    assert_eq!(now.safety.encoding, Encoding::Windows1252);
    let planned = gate.plan(id, C1_IN_1252, now.clone(), PasteRules::OFF);
    assert!(planned.plan.controls && planned.plan.confirm, "{planned:?}");
    // Not sent before the yes.
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            id,
            "c1mark \u{203a}\r".as_bytes(),
            None,
            now
        ),
        Err(PasteRefused::NotApproved)
    );
    manager.close(id).unwrap();
}

/// The reviewer's `b7`: the host says ISO-8859-1 but the session writes
/// UTF-8. A plan for `show ?` is in UTF-8, so `show 漢` (`?` in ISO-8859-1)
/// is not its line.
#[tokio::test]
async fn the_planned_line_is_compared_in_the_sessions_encoding() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let records = SessionRecords::new();
    let gate = PasteGate::new();
    let (_temp, workspace) = workspace("iso-8859-1");
    let (id, _events) = connected(&manager, &server, Encoding::Utf8).await;
    record(&records, id, &workspace, Transport::Ssh);

    let now = SessionNow::of(&manager, &records, id, Some(&workspace));
    assert_eq!(now.safety.encoding, Encoding::Utf8);
    let planned = gate.plan(id, "show ?\n", now.clone(), PasteRules::OFF);
    assert!(!planned.plan.confirm);
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            id,
            "show 漢\r".as_bytes(),
            None,
            now.clone()
        ),
        Err(PasteRefused::NotThePlannedLine)
    );
    assert_eq!(
        gate.pasted(Some(&planned.token), id, b"show ?\r", None, now),
        Ok(())
    );
    manager.close(id).unwrap();
}

/// A second channel writes UTF-8 whatever its session's host says: `›`
/// is no control there, and a character windows-1252 lacks is no
/// refusal.
#[tokio::test]
async fn a_second_channel_pastes_in_utf_8() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let records = SessionRecords::new();
    let gate = PasteGate::new();
    let (_temp, workspace) = workspace("windows-1252");
    let (id, _events) = connected(&manager, &server, Encoding::Windows1252).await;
    record(&records, id, &workspace, Transport::Ssh);
    let (channel, _channel_events) = manager.open_channel(id, SIZE).unwrap();
    assert!(records.copy(id, channel));

    let now = SessionNow::of(&manager, &records, channel, Some(&workspace));
    assert_eq!(now.safety.encoding, Encoding::Utf8);
    let planned = gate.plan(channel, "echo \u{203a} 漢\n", now, PasteRules::OFF);
    assert!(!planned.plan.controls, "{planned:?}");
    assert!(planned.plan.unencodable.is_empty(), "{planned:?}");
    // The session itself still writes windows-1252.
    let now = SessionNow::of(&manager, &records, id, Some(&workspace));
    assert_eq!(now.safety.encoding, Encoding::Windows1252);
    manager.close(id).unwrap();
}

/// A local session writes UTF-8 whatever its record says (the system's ssh
/// client to a windows-1252 host is a local session with that host's
/// record).
#[tokio::test]
async fn a_local_session_pastes_in_utf_8() {
    let manager = support::manager();
    let records = SessionRecords::new();
    let gate = PasteGate::new();
    let (_temp, workspace) = workspace("windows-1252");
    let target = LocalTarget {
        program: "enodix-test-no-such-shell".into(),
        args: Vec::new(),
        folder: None,
        environment: Default::default(),
    };
    let (id, events) = manager.open_with(
        SessionTarget::Local(target),
        SIZE,
        options(Encoding::Windows1252),
    );
    drop(events);
    record(&records, id, &workspace, Transport::Local);
    assert_eq!(
        records.get(id).unwrap().safety.encoding,
        Encoding::Windows1252
    );

    let now = SessionNow::of(&manager, &records, id, Some(&workspace));
    assert_eq!(now.safety.encoding, Encoding::Utf8);
    let planned = gate.plan(id, C1_IN_1252, now.clone(), PasteRules::OFF);
    assert!(!planned.plan.controls, "{planned:?}");
}
