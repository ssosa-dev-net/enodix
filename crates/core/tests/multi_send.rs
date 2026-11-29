//! Multi-send (#35): one call writes the same input to several sessions,
//! as typed in a tab of the multi-send group. Observed as what each
//! in-process device echoes or receives: every connected member gets the
//! bytes in order, a closed or still connecting member is skipped and
//! reported, and a session outside the list gets nothing. Only typed
//! input fans out (#123): a paste, the terminal's replies and mouse reports
//! reach their own device, and a group paste's line reaches its member only
//! while it is one.

mod support;

use std::sync::Arc;
use std::time::Duration;

use enodix_core::layout::{InputOrigin, TabId, WindowId, Windows};
use enodix_core::session::{
    Fanout, OutputOptions, SerialParameters, SerialTarget, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize,
};
use support::serial::VirtualSerialPorts;
use support::telnet::{TestTelnetServer, PASSWORD_PROMPT, TELNET_PROMPT, USERNAME_PROMPT};
use support::{
    known_hosts, next_state, output_ending_with, target_at, unacknowledged_output, SilentServer,
    TestSshServer, CTRL_C, INTERRUPTED, PASSWORD, PROMPT, USERNAME,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Opens a session and waits until it is connected.
async fn connected(manager: &SessionManager, target: SessionTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (id, events)
}

/// An SSH session to `server`, up to its first prompt.
async fn ssh_shell(manager: &SessionManager, server: &TestSshServer) -> (SessionId, SessionEvents) {
    let (id, mut events) = connected(manager, SessionTarget::Ssh(server.target())).await;
    output_ending_with(&mut events, PROMPT).await;
    (id, events)
}

/// A telnet session to `server`, logged in up to its prompt.
async fn telnet_shell(
    manager: &SessionManager,
    server: &TestTelnetServer,
) -> (SessionId, SessionEvents) {
    let (id, mut events) = connected(manager, SessionTarget::Telnet(server.target())).await;
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    manager
        .write(id, format!("{USERNAME}\r").into_bytes())
        .unwrap();
    output_ending_with(&mut events, PASSWORD_PROMPT).await;
    manager
        .write(id, format!("{PASSWORD}\r").into_bytes())
        .unwrap();
    output_ending_with(&mut events, TELNET_PROMPT).await;
    (id, events)
}

/// Types `text` into `members` one key at a time, as multi-send does, and
/// returns what each call reported.
fn type_keys(manager: &SessionManager, members: &[SessionId], text: &[u8]) -> Vec<Fanout> {
    text.iter()
        .map(|&key| manager.write_to_each(members, &[key]))
        .collect()
}

/// What the scripted SSH shell sends back for a typed line.
fn transcript(typed: &str, output: &[u8]) -> Vec<u8> {
    [typed.as_bytes(), b"\r\n", output, PROMPT].concat()
}

/// Waits long enough to see that `events` brings no output.
async fn no_output(events: &mut SessionEvents) {
    let received = unacknowledged_output(events, Duration::from_millis(300)).await;
    assert_eq!(String::from_utf8_lossy(&received), "");
}

#[tokio::test]
async fn keys_typed_in_the_group_reach_every_member_in_order() {
    let servers = [
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
    ];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let (c, mut c_events) = ssh_shell(&manager, &servers[2]).await;
    let members = [a, b, c];

    let reports = type_keys(&manager, &members, b"size\r");

    for report in reports {
        assert_eq!(report.written, members);
        assert_eq!(report.skipped, Vec::<SessionId>::new());
    }
    let expected = transcript("size", b"80x24\r\n");
    for events in [&mut a_events, &mut b_events, &mut c_events] {
        assert_eq!(output_ending_with(events, PROMPT).await, expected);
    }
}

#[tokio::test]
async fn control_keys_reach_every_member() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;

    type_keys(&manager, &[a, b], &[b'x', b'y', CTRL_C]);

    let expected = [b"xy".as_slice(), INTERRUPTED, PROMPT].concat();
    assert_eq!(output_ending_with(&mut a_events, PROMPT).await, expected);
    assert_eq!(output_ending_with(&mut b_events, PROMPT).await, expected);
}

#[tokio::test]
async fn a_session_outside_the_members_receives_nothing() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (member, mut member_events) = ssh_shell(&manager, &servers[0]).await;
    let (_outside, mut outside_events) = ssh_shell(&manager, &servers[1]).await;

    type_keys(&manager, &[member], b"size\r");

    output_ending_with(&mut member_events, PROMPT).await;
    no_output(&mut outside_events).await;
}

#[tokio::test]
async fn a_closed_member_is_skipped_and_reported_and_receives_again_after_reconnecting() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    manager.close(b).unwrap();
    assert!(matches!(
        next_state(&mut b_events).await,
        SessionState::Closed(_)
    ));

    let report = manager.write_to_each(&[a, b], b"size\r");

    assert_eq!(report.written, vec![a]);
    assert_eq!(report.skipped, vec![b]);
    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );

    let mut b_events = manager.reconnect(b, SIZE).unwrap();
    assert_eq!(next_state(&mut b_events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut b_events).await, SessionState::Connected);
    output_ending_with(&mut b_events, PROMPT).await;

    let report = manager.write_to_each(&[a, b], b"size\r");

    assert_eq!(report.written, vec![a, b]);
    for events in [&mut a_events, &mut b_events] {
        assert_eq!(
            output_ending_with(events, PROMPT).await,
            transcript("size", b"80x24\r\n")
        );
    }
}

#[tokio::test]
async fn a_member_still_connecting_or_unknown_is_skipped_and_the_others_still_receive() {
    let server = TestSshServer::start().await;
    let silent = SilentServer::start().await;
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &server).await;
    let (connecting, mut connecting_events) = manager.open(
        SessionTarget::Ssh(target_at("127.0.0.1", silent.port())),
        SIZE,
    );
    assert_eq!(
        next_state(&mut connecting_events).await,
        SessionState::Connecting
    );
    let unknown = SessionId(9_999);

    let report = manager.write_to_each(&[connecting, unknown, a], b"size\r");

    assert_eq!(report.written, vec![a]);
    assert_eq!(report.skipped, vec![connecting, unknown]);
    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}

#[tokio::test]
async fn ssh_telnet_and_serial_sessions_can_all_be_members() {
    let ssh = TestSshServer::start().await;
    let telnet = TestTelnetServer::start().await;
    let ports = VirtualSerialPorts::new();
    let console = ports.add("COM3", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let (ssh_id, mut ssh_events) = ssh_shell(&manager, &ssh).await;
    let (telnet_id, mut telnet_events) = telnet_shell(&manager, &telnet).await;
    let (serial_id, _serial_events) = connected(
        &manager,
        SessionTarget::Serial(SerialTarget {
            port: "COM3".into(),
            parameters: SerialParameters::default(),
        }),
    )
    .await;
    let members = [ssh_id, telnet_id, serial_id];

    for report in type_keys(&manager, &members, b"size\r") {
        assert_eq!(report.written, members);
    }

    assert_eq!(
        output_ending_with(&mut ssh_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
    let telnet_output = output_ending_with(&mut telnet_events, TELNET_PROMPT).await;
    assert!(
        String::from_utf8_lossy(&telnet_output).starts_with("size\r\n80x24\r\n"),
        "telnet device showed {:?}",
        String::from_utf8_lossy(&telnet_output)
    );
    assert_eq!(console.received_ending_with(b"size\r").await, b"size\r");
}

// What reaches the group's devices, by where the input came from (#123).

/// Tabs of the main window showing `sessions`, in order.
fn tabs_showing(windows: &mut Windows, sessions: &[SessionId]) -> Vec<TabId> {
    let mut layout = windows.layout_mut(WindowId::MAIN).unwrap();
    let tabs: Vec<TabId> = sessions.iter().map(|_| layout.open_tab()).collect();
    drop(layout);
    for (&tab, &session) in tabs.iter().zip(sessions) {
        windows
            .attach_session(WindowId::MAIN, tab, session)
            .unwrap();
    }
    tabs
}

/// Sends `data` from `session` as the shell does: to the sessions the
/// group routes input of that origin to.
fn send(
    manager: &SessionManager,
    windows: &Windows,
    session: SessionId,
    origin: InputOrigin,
    data: &[u8],
) -> Fanout {
    manager.write_to_each(&windows.input_targets(session, origin), data)
}

#[tokio::test]
async fn a_paste_begun_before_its_tab_joined_the_group_reaches_only_its_own_device() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let mut windows = Windows::new();
    let [a_tab, b_tab] = tabs_showing(&mut windows, &[a, b])[..] else {
        unreachable!()
    };
    windows.join_group(WindowId::MAIN, b_tab).unwrap();

    // The paste's first line goes; the tab joins; its next line goes.
    send(&manager, &windows, a, InputOrigin::Pasted, b"show one\r");
    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("show one", b"")
    );
    windows.join_group(WindowId::MAIN, a_tab).unwrap();
    send(&manager, &windows, a, InputOrigin::Pasted, b"show two\r");

    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("show two", b"")
    );
    no_output(&mut b_events).await;
}

#[tokio::test]
async fn replies_and_mouse_reports_from_a_member_reach_only_its_own_device() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let mut windows = Windows::new();
    for tab in tabs_showing(&mut windows, &[a, b]) {
        windows.join_group(WindowId::MAIN, tab).unwrap();
    }

    // A cursor position report, then an SGR mouse click, then Enter typed:
    // the scripted shell echoes what it received.
    send(&manager, &windows, a, InputOrigin::Reply, b"R1");
    send(&manager, &windows, a, InputOrigin::Mouse, b"M2");
    send(&manager, &windows, a, InputOrigin::Typed, b"\r");

    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("R1M2", b"")
    );
    // The other member got only the typed Enter.
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("", b"")
    );
}

#[tokio::test]
async fn a_member_closing_in_the_middle_of_a_group_paste_gets_no_more_and_the_others_get_every_line(
) {
    let servers = [
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
    ];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let (c, mut c_events) = ssh_shell(&manager, &servers[2]).await;
    let mut windows = Windows::new();
    let [a_tab, b_tab, c_tab] = tabs_showing(&mut windows, &[a, b, c])[..] else {
        unreachable!()
    };
    for tab in [a_tab, b_tab, c_tab] {
        windows.join_group(WindowId::MAIN, tab).unwrap();
    }
    let planned = windows.group_paste_members(WindowId::MAIN, a_tab).unwrap();
    let sessions: Vec<SessionId> = planned.members.iter().map(|(_, s)| *s).collect();
    windows
        .group_paste_targets(WindowId::MAIN, a_tab, planned.revision, &sessions)
        .unwrap();

    // Each member's first line, through its own terminal.
    for &member in &sessions {
        send(
            &manager,
            &windows,
            member,
            InputOrigin::GroupPaste,
            b"line one\r",
        );
    }
    for events in [&mut a_events, &mut b_events, &mut c_events] {
        assert_eq!(
            output_ending_with(events, PROMPT).await,
            transcript("line one", b"")
        );
    }
    // b's tab closes (and with it its session) before the next line.
    windows
        .layout_mut(WindowId::MAIN)
        .unwrap()
        .close_tab(b_tab)
        .unwrap();
    manager.close(b).unwrap();
    assert!(matches!(
        next_state(&mut b_events).await,
        SessionState::Closed(_)
    ));
    let reports: Vec<Fanout> = sessions
        .iter()
        .map(|&member| {
            send(
                &manager,
                &windows,
                member,
                InputOrigin::GroupPaste,
                b"line two\r",
            )
        })
        .collect();

    assert_eq!(reports[1].written, Vec::<SessionId>::new());
    for events in [&mut a_events, &mut c_events] {
        assert_eq!(
            output_ending_with(events, PROMPT).await,
            transcript("line two", b"")
        );
    }
}

#[tokio::test]
async fn a_member_leaving_in_the_middle_of_a_group_paste_gets_no_more_of_it() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let mut windows = Windows::new();
    let [a_tab, b_tab] = tabs_showing(&mut windows, &[a, b])[..] else {
        unreachable!()
    };
    windows.join_group(WindowId::MAIN, a_tab).unwrap();
    windows.join_group(WindowId::MAIN, b_tab).unwrap();
    for member in [a, b] {
        send(
            &manager,
            &windows,
            member,
            InputOrigin::GroupPaste,
            b"line one\r",
        );
    }
    for events in [&mut a_events, &mut b_events] {
        output_ending_with(events, PROMPT).await;
    }

    windows.leave_group(WindowId::MAIN, b_tab).unwrap();
    for member in [a, b] {
        send(
            &manager,
            &windows,
            member,
            InputOrigin::GroupPaste,
            b"line two\r",
        );
    }

    assert_eq!(
        output_ending_with(&mut a_events, PROMPT).await,
        transcript("line two", b"")
    );
    no_output(&mut b_events).await;
}

#[tokio::test]
async fn a_serial_break_in_a_member_goes_to_its_own_line_only() {
    let ports = VirtualSerialPorts::new();
    let first = ports.add("COM3", "USB Serial Port");
    let second = ports.add("COM4", "USB Serial Port");
    let manager = SessionManager::with_serial_ports(
        known_hosts(),
        OutputOptions::default(),
        Arc::new(ports.clone()),
    );
    let serial = |port: &str| {
        SessionTarget::Serial(SerialTarget {
            port: port.into(),
            parameters: SerialParameters::default(),
        })
    };
    let (a, _a_events) = connected(&manager, serial("COM3")).await;
    let (b, _b_events) = connected(&manager, serial("COM4")).await;
    let mut windows = Windows::new();
    for tab in tabs_showing(&mut windows, &[a, b]) {
        windows.join_group(WindowId::MAIN, tab).unwrap();
    }

    manager.send_break(a).unwrap();
    // Typed after it, so that the first line has seen the break once this
    // arrives.
    send(&manager, &windows, a, InputOrigin::Typed, b"x");

    assert_eq!(first.received_ending_with(b"x").await, b"x");
    assert_eq!(second.received_ending_with(b"x").await, b"x");
    assert_eq!(first.breaks().len(), 1);
    assert_eq!(second.breaks().len(), 0);
}

#[tokio::test]
async fn a_member_that_connects_in_the_middle_of_a_line_waits_for_the_next_one() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    manager.close(b).unwrap();
    assert!(matches!(
        next_state(&mut b_events).await,
        SessionState::Closed(_)
    ));

    // "no " is typed while b is away ...
    let early = type_keys(&manager, &[a, b], b"no ");
    assert!(early.iter().all(|r| r.written == [a] && r.skipped == [b]));
    // ... and b is back before the rest.
    let mut b_events = manager.reconnect(b, SIZE).unwrap();
    assert_eq!(next_state(&mut b_events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut b_events).await, SessionState::Connected);
    output_ending_with(&mut b_events, PROMPT).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), [b]);

    let rest = type_keys(&manager, &[a, b], b"size\r");
    // Not one key of the rest of the line went to b, and the tab is told it
    // is waiting until the line is over.
    assert!(rest.iter().all(|r| r.written == [a] && r.skipped == [b]));
    let seen = output_ending_with(&mut a_events, PROMPT).await;
    assert!(
        String::from_utf8_lossy(&seen).starts_with("no size"),
        "{seen:?}"
    );
    no_output(&mut b_events).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), Vec::<SessionId>::new());

    // The next line reaches both.
    let next = type_keys(&manager, &[a, b], b"size\r");
    assert!(next.iter().all(|r| r.written == [a, b]));
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}

#[tokio::test]
async fn a_member_that_joins_in_the_middle_of_a_line_waits_for_the_next_one() {
    let servers = [
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
    ];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let (joined, mut joined_events) = ssh_shell(&manager, &servers[2]).await;

    type_keys(&manager, &[a, b], b"si");
    // The third tab joins the group halfway.
    let rest = type_keys(&manager, &[a, b, joined], b"ze\r");
    assert!(rest
        .iter()
        .all(|r| r.written == [a, b] && r.skipped == [joined]));
    for events in [&mut a_events, &mut b_events] {
        assert_eq!(
            output_ending_with(events, PROMPT).await,
            transcript("size", b"80x24\r\n")
        );
    }
    no_output(&mut joined_events).await;

    let next = type_keys(&manager, &[a, b, joined], b"size\r");
    assert!(next.iter().all(|r| r.written == [a, b, joined]));
    assert_eq!(
        output_ending_with(&mut joined_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}

#[tokio::test]
async fn a_pause_with_nothing_typed_or_a_ctrl_c_starts_a_new_line() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager().with_group_line_pause(Duration::from_millis(400));
    let (a, _a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    manager.close(b).unwrap();
    let _ = next_state(&mut b_events).await;
    type_keys(&manager, &[a, b], b"no ");
    let mut b_events = closed_and_back_after_close(&manager, b).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), [b]);

    // A pause: the line is over, and the member is told so.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), Vec::<SessionId>::new());
    let report = manager.write_to_each(&[a, b], b"size\r");
    assert_eq!(report.written, vec![a, b]);
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );

    // Ctrl-C ends a line as well.
    manager.close(b).unwrap();
    let _ = next_state(&mut b_events).await;
    type_keys(&manager, &[a, b], b"no ");
    let mut b_events = closed_and_back_after_close(&manager, b).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), [b]);
    let report = manager.write_to_each(&[a, b], &[CTRL_C]);
    assert_eq!(report.skipped, vec![b]);
    let report = manager.write_to_each(&[a, b], b"size\r");
    assert_eq!(report.written, vec![a, b]);
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}

/// `b` was closed: reconnects it and waits until it is connected.
async fn closed_and_back_after_close(manager: &SessionManager, b: SessionId) -> SessionEvents {
    let mut events = manager.reconnect(b, SIZE).unwrap();
    loop {
        if next_state(&mut events).await == SessionState::Connected {
            break;
        }
    }
    output_ending_with(&mut events, PROMPT).await;
    events
}

/// Reconnects the closed `b` and waits until it is connected again.
async fn back_again(manager: &SessionManager, b: SessionId) -> SessionEvents {
    let mut events = manager.reconnect(b, SIZE).unwrap();
    loop {
        if next_state(&mut events).await == SessionState::Connected {
            break;
        }
    }
    output_ending_with(&mut events, PROMPT).await;
    events
}

#[tokio::test]
async fn a_member_that_drops_in_the_middle_of_a_line_and_reconnects_waits_like_a_new_one() {
    let servers = [TestSshServer::start().await, TestSshServer::start().await];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;

    // Both are in the line when "no " is typed.
    let early = type_keys(&manager, &[a, b], b"no ");
    assert!(early.iter().all(|r| r.written == [a, b]));
    // b drops (the link went away), and comes back before the line is over.
    manager.close(b).unwrap();
    loop {
        if matches!(next_state(&mut b_events).await, SessionState::Closed(_)) {
            break;
        }
    }
    let skipped = manager.write_to_each(&[a, b], b"i");
    assert_eq!((skipped.written, skipped.skipped), (vec![a], vec![b]));
    let mut b_events = back_again(&manager, b).await;
    assert_eq!(manager.waiting_for_line(&[a, b]), [b]);

    let rest = type_keys(&manager, &[a, b], b"p\r");
    assert!(rest.iter().all(|r| r.written == [a] && r.skipped == [b]));
    let seen = output_ending_with(&mut a_events, PROMPT).await;
    assert!(
        String::from_utf8_lossy(&seen).starts_with("no ip"),
        "{seen:?}"
    );
    no_output(&mut b_events).await;

    let next = type_keys(&manager, &[a, b], b"size\r");
    assert!(next.iter().all(|r| r.written == [a, b]));
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}

#[tokio::test]
async fn input_to_one_session_never_lets_a_waiting_member_in() {
    let servers = [
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
        TestSshServer::start().await,
    ];
    let manager = support::manager();
    let (a, mut a_events) = ssh_shell(&manager, &servers[0]).await;
    let (b, mut b_events) = ssh_shell(&manager, &servers[1]).await;
    let (c, mut c_events) = ssh_shell(&manager, &servers[2]).await;
    // A tab outside the group.
    let (outside, _outside_events) = ssh_shell(&manager, &servers[3]).await;
    manager.close(b).unwrap();
    let _ = next_state(&mut b_events).await;
    type_keys(&manager, &[a, b, c], b"no ");
    let mut b_events = back_again(&manager, b).await;
    assert_eq!(manager.waiting_for_line(&[a, b, c]), [b]);

    // What the shell sends to one session: a terminal's reply, a mouse
    // report, an empty write, a paste's line ending in Enter.
    for bytes in [&b""[..], b"\x1b[0n", b"\r", b"\n"] {
        manager.write_to_sessions(&[outside], bytes);
        manager.write_to_each(&[outside], bytes);
        assert_eq!(manager.waiting_for_line(&[a, b, c]), [b], "{bytes:?}");
    }
    // The line goes on as it was: a typed route of a split key (a Backspace
    // two hosts take differently) is decided once for the group, then
    // written route by route.
    let allowed = manager.group_line(&[a, b, c], b"x");
    assert_eq!(allowed, [a, c]);
    manager.write_to_sessions(&[a], b"x");
    manager.write_to_sessions(&[c], b"x");
    assert_eq!(manager.waiting_for_line(&[a, b, c]), [b]);
    let allowed = manager.group_line(&[a, b, c], b"\r");
    assert_eq!(allowed, [a, c]);
    manager.write_to_sessions(&allowed, b"\r");
    assert_eq!(
        manager.waiting_for_line(&[a, b, c]),
        Vec::<SessionId>::new()
    );
    for events in [&mut a_events, &mut c_events] {
        let seen = output_ending_with(events, PROMPT).await;
        assert!(String::from_utf8_lossy(&seen).contains("no x"), "{seen:?}");
    }
    no_output(&mut b_events).await;

    // The next line reaches b.
    let next = type_keys(&manager, &[a, b, c], b"size\r");
    assert!(next.iter().all(|r| r.written == [a, b, c]));
    assert_eq!(
        output_ending_with(&mut b_events, PROMPT).await,
        transcript("size", b"80x24\r\n")
    );
}
