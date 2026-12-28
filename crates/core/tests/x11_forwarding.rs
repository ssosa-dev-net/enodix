//! X11 forwarding (#687): the windows of the device's programs, shown by an
//! X server here. The X server is the test process's own (see
//! `support/x_server.rs`), as is the device, whose side of an X11 connection
//! the tests play.
//!
//! What it must hold whatever the device does: no connection reaches the X
//! server without the cookie made for this session, a limited one is
//! untrusted there, and the X server's own cookie never leaves.

mod support;

use std::path::Path;
use std::time::Duration;

use enodix_core::approvals::KeptApprovals;
use enodix_core::credentials::Profiles;
use enodix_core::job::{HostState, JobOptions};
use enodix_core::session::{
    HostSession, HostWay, JumpHost, OpenOptions, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshTarget, TerminalSize, X11Approvals,
    X11Decision, X11Display, X11Kind, X11Question, X11_CONNECTIONS_MAX, X11_FORWARDING_FILE,
};
use enodix_core::workspace::HostId;
use russh::server::Msg;
use russh::ChannelStream;
use support::jobs::{folder, host, profile, run, snippet, Lab};
use support::x_server::{
    asks_for_security, no_operation, setup, XClient, XServer, COOKIE_PROTOCOL,
};
use support::{
    next_state, output_ending_with, Misbehaviour, Stage, TestSshServer, X11Answer, PROMPT,
    USERNAME, WAIT,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// Forwards without asking: for the tests of what is carried.
fn unasked(display: X11Display) -> OpenOptions {
    OpenOptions {
        forward_x11_without_asking: true,
        x11_display: display,
        ..OpenOptions::default()
    }
}

/// Opens a session that forwards X11 of `kind`, and gives what its terminal
/// showed until the first prompt.
async fn connected(
    manager: &SessionManager,
    target: SshTarget,
    kind: X11Kind,
    display: X11Display,
) -> (SessionId, SessionEvents, String) {
    let target = SshTarget {
        x11_forwarding: Some(kind),
        ..target
    };
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, unasked(display));
    let shown = shown_until_prompt(&mut events).await;
    (id, events, shown)
}

/// What the terminal shows until the prompt, whatever states come first.
async fn shown_until_prompt(events: &mut SessionEvents) -> String {
    let shown = async {
        let mut shown = Vec::new();
        while !shown.ends_with(PROMPT) {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => shown.extend(&bytes[..]),
                SessionEvent::State(SessionState::Closed(why)) => panic!("closed: {why}"),
                SessionEvent::X11Forwarding(_) => panic!("the user is asked"),
                _ => {}
            }
        }
        String::from_utf8_lossy(&shown).into_owned()
    };
    tokio::time::timeout(WAIT, shown).await.expect("in time")
}

/// The next change of what is forwarded.
async fn next_x11(events: &mut SessionEvents) -> Option<X11Kind> {
    let next = async {
        loop {
            if let SessionEvent::X11(kind) = events.next().await.expect("the session goes on") {
                return kind;
            }
        }
    };
    tokio::time::timeout(WAIT, next).await.expect("in time")
}

/// The cookie the device was given last.
fn given(server: &TestSshServer) -> Vec<u8> {
    let asked = server.quirks().x11_asked();
    let cookie = &asked.last().expect("asked for X11").cookie;
    (0..cookie.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&cookie[at..at + 2], 16).unwrap())
        .collect()
}

/// A program on the device: its connection to the display there.
async fn program(server: &TestSshServer) -> Result<ChannelStream<Msg>, russh::Error> {
    let client = server.client();
    Ok(client
        .channel_open_x11("127.0.0.1", 40123)
        .await?
        .into_stream())
}

/// Reads the X server's answer to a setup: whether it let the program in.
async fn let_in(program: &mut ChannelStream<Msg>) -> bool {
    let answer = async {
        let mut head = [0; 8];
        program.read_exact(&mut head).await.unwrap();
        let mut rest = vec![0; usize::from(u16::from_le_bytes([head[6], head[7]])) * 4];
        program.read_exact(&mut rest).await.unwrap();
        head[0] == 1
    };
    tokio::time::timeout(WAIT, answer).await.expect("in time")
}

/// Whether the X server trusts the program, as the program can tell.
async fn trusted(program: &mut ChannelStream<Msg>) -> bool {
    program.write_all(&asks_for_security()).await.unwrap();
    let mut reply = [0; 32];
    let read = program.read_exact(&mut reply);
    tokio::time::timeout(WAIT, read)
        .await
        .expect("in time")
        .unwrap();
    reply[8] == 1
}

async fn ends(program: &mut ChannelStream<Msg>) {
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(WAIT, program.read_to_end(&mut rest))
        .await
        .expect("the connection ends");
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let waited = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    assert!(
        tokio::time::timeout(WAIT, waited).await.is_ok(),
        "in time: {what}"
    );
}

#[tokio::test]
async fn a_limited_program_shows_its_windows_and_is_not_trusted() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, _events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    assert_eq!(manager.x11_forwarded(id).unwrap(), Some(X11Kind::Limited));

    let mut program = program(&server).await.unwrap();
    program
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();

    assert!(let_in(&mut program).await);
    assert!(!trusted(&mut program).await);
    // The device's cookie is no good at the X server, nor the other way.
    assert_ne!(given(&server), display.cookie());
    let cookies: Vec<_> = display.clients().into_iter().map(|c| c.cookie).collect();
    assert!(!cookies.contains(&given(&server)));
}

#[tokio::test]
async fn a_full_program_is_trusted_and_the_device_never_has_the_cookie() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, mut events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;
    assert_eq!(manager.x11_forwarded(id).unwrap(), Some(X11Kind::Full));

    let mut program = program(&server).await.unwrap();
    program
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();

    assert!(let_in(&mut program).await);
    assert!(trusted(&mut program).await);
    assert_ne!(given(&server), display.cookie());

    // Each connection of the session has a cookie of its own.
    let first = given(&server);
    manager.close(id).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    let mut events = manager.reconnect(id, SIZE).unwrap();
    shown_until_prompt(&mut events).await;
    assert_ne!(given(&server), first);
}

#[tokio::test]
async fn a_program_without_the_cookie_never_reaches_the_x_server() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;
    let before = display.clients().len();
    let right = given(&server);
    let mut wrong = right.clone();
    wrong[15] ^= 1;

    for bytes in [
        setup(COOKIE_PROTOCOL, &wrong),
        setup(COOKIE_PROTOCOL, &right[..15]),
        setup(COOKIE_PROTOCOL, &[&right[..], &[0]].concat()),
        setup("XDM-AUTHORIZATION-1", &right),
        setup(COOKIE_PROTOCOL, display.cookie()),
        setup("", b""),
    ] {
        let mut program = program(&server).await.unwrap();
        program.write_all(&bytes).await.unwrap();
        assert!(!let_in(&mut program).await);
        ends(&mut program).await;
    }
    // Nor does what is no setup at all, or one too long.
    let mut long = setup(COOKIE_PROTOCOL, &right);
    long[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
    for bytes in [b"GET / HTTP/1.1\r\n\r\n".to_vec(), long] {
        let mut program = program(&server).await.unwrap();
        program.write_all(&bytes).await.unwrap();
        ends(&mut program).await;
    }
    assert_eq!(display.clients().len(), before);
}

#[tokio::test]
async fn what_a_program_sends_with_its_setup_arrives_after_it_and_in_order() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    let start = setup(COOKIE_PROTOCOL, &given(&server));
    let sent = |clients: Vec<XClient>| {
        let with_some = clients.into_iter().filter(|c| !c.sent.is_empty());
        with_some.map(|c| c.sent).collect::<Vec<_>>()
    };

    // All in one piece.
    let requests = [no_operation(2, 1), no_operation(9, 2)].concat();
    let mut one = program(&server).await.unwrap();
    one.write_all(&[&start[..], &requests].concat())
        .await
        .unwrap();
    assert!(let_in(&mut one).await);
    one.write_all(&no_operation(3, 3)).await.unwrap();
    let whole = [requests, no_operation(3, 3)].concat();
    until("the requests", || {
        sent(display.clients()) == [whole.clone()]
    })
    .await;

    // The setup in the smallest ones.
    let mut other = program(&server).await.unwrap();
    for byte in start {
        other.write_all(&[byte]).await.unwrap();
    }
    assert!(let_in(&mut other).await);
    assert!(!trusted(&mut other).await);

    // Once the program ends its side, so does the X server.
    one.shutdown().await.unwrap();
    ends(&mut one).await;
}

#[tokio::test]
async fn a_lot_of_drawing_goes_through() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    let mut program = program(&server).await.unwrap();
    program
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();
    assert!(let_in(&mut program).await);

    let request = no_operation(u16::MAX, 5);
    for _ in 0..16 {
        program.write_all(&request).await.unwrap();
    }

    until("4 MB of requests", || {
        let clients = display.clients();
        clients.iter().any(|c| c.sent.len() == request.len() * 16)
    })
    .await;
}

#[tokio::test]
async fn a_device_that_was_not_asked_opens_no_x11_channel() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, mut events) = manager.open_with(
        SessionTarget::Ssh(server.target()),
        SIZE,
        unasked(display.display()),
    );
    shown_until_prompt(&mut events).await;

    assert!(program(&server).await.is_err());

    assert_eq!(server.quirks().x11_asked(), []);
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);

    // A target that asks forwards nothing unless the caller says so.
    let target = SshTarget {
        x11_forwarding: Some(X11Kind::Full),
        ..server.target()
    };
    let options = OpenOptions {
        x11_display: display.display(),
        ..OpenOptions::default()
    };
    let (_id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    shown_until_prompt(&mut events).await;
    assert!(program(&server).await.is_err());
    assert_eq!(server.quirks().x11_asked(), []);
    assert_eq!(display.clients().len(), 0);
}

#[tokio::test]
async fn no_server_opens_a_channel_that_is_for_clients_to_open() {
    // russh would take each of them.
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    let client = server.client();

    assert!(client.channel_open_session().await.is_err());
    let forwarded = client.channel_open_direct_tcpip("127.0.0.1", 22, "127.0.0.1", 1);
    assert!(forwarded.await.is_err());
    let forwarded = client.channel_open_direct_streamlocal("/tmp/socket");
    assert!(forwarded.await.is_err());
    let forwarded = client.channel_open_forwarded_streamlocal("/tmp/socket");
    assert!(forwarded.await.is_err());
    assert!(program(&server).await.is_ok());
}

#[tokio::test]
async fn a_jump_host_gets_no_x11() {
    let (bastion, device) = (TestSshServer::start().await, TestSshServer::start().await);
    let display = XServer::start().await;
    let first = bastion.target();
    let target = SshTarget {
        jump_hosts: vec![JumpHost {
            name: "bastion".into(),
            host: first.host,
            port: first.port,
            username: first.username,
            auth: first.auth,
            legacy_crypto: false,
            connect_timeout: first.connect_timeout,
            owner: None,
        }],
        ..device.target()
    };
    let manager = support::manager();
    let (_id, _events, _) = connected(&manager, target, X11Kind::Limited, display.display()).await;

    assert_eq!(bastion.quirks().x11_asked(), []);
    assert!(program(&bastion).await.is_err());
    assert!(program(&device).await.is_ok());
}

#[tokio::test]
async fn limited_is_never_made_full_where_the_x_server_cannot_limit() {
    let server = TestSshServer::start().await;
    let display = XServer::start().await.without_security();
    let manager = support::manager();

    let (id, _events, shown) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    assert!(
        shown.contains("cannot limit what a program does"),
        "{shown}"
    );
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert_eq!(server.quirks().x11_asked(), []);

    // Asked for full, it is.
    let (id, _events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;
    assert_eq!(manager.x11_forwarded(id).unwrap(), Some(X11Kind::Full));
}

#[tokio::test]
async fn a_connection_the_x_server_would_trust_is_not_given_to_a_limited_program() {
    // One that lets everybody of the computer in takes a cookie it does not
    // know (any more) for none, and the program is trusted.
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, mut events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    display.forget_cookies();
    let mut program = program(&server).await.unwrap();
    let requests = no_operation(2, 1);
    program
        .write_all(&[setup(COOKIE_PROTOCOL, &given(&server)), requests].concat())
        .await
        .unwrap();

    assert!(!let_in(&mut program).await);
    output_ending_with(
        &mut events,
        b"does not limit the programs it is told to ---\x1b[0m\r\n",
    )
    .await;
    assert!(display.clients().iter().all(|c| c.sent.is_empty()));

    // Seen before connecting too.
    let (_id, _events, shown) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    assert!(shown.contains("does not limit"), "{shown}");
}

#[tokio::test]
async fn without_an_x_server_the_session_opens_and_says_so() {
    let server = TestSshServer::start().await;
    let nobody = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = nobody.local_addr().unwrap();
    drop(nobody);
    let manager = support::manager();
    let display = X11Display::At {
        address,
        cookie: None,
    };

    let (id, _events, shown) =
        connected(&manager, server.target(), X11Kind::Limited, display).await;

    assert!(
        shown.contains(&format!(
            "X11 is not forwarded: no X server answers at {address}"
        )),
        "{shown}"
    );
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert_eq!(server.quirks().x11_asked(), []);
}

#[tokio::test]
async fn an_x_server_that_does_not_let_the_app_in_is_said_so() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let X11Display::At { address, .. } = display.display() else {
        unreachable!()
    };
    let wrong = X11Display::At {
        address,
        cookie: Some(vec![1; 16]),
    };

    let (_id, _events, shown) = connected(&manager, server.target(), X11Kind::Full, wrong).await;

    assert!(shown.contains("did not let the app in"), "{shown}");
}

#[tokio::test]
async fn a_device_that_refuses_x11_gives_a_shell_all_the_same() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    server.quirks().answer_x11(X11Answer::No);
    let manager = support::manager();

    let (id, _events, shown) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    assert!(shown.contains("the device refused it"), "{shown}");
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert!(program(&server).await.is_err());
}

#[tokio::test]
async fn a_device_that_passes_over_x11_gives_a_shell_all_the_same() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    server.quirks().answer_x11(X11Answer::Nothing);
    let manager = support::manager();

    let (id, _events, shown) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    assert!(
        shown.contains("did not answer when asked for it"),
        "{shown}"
    );
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert!(program(&server).await.is_err());
}

/// A no to X11, and a shell that takes longer than the second answer is
/// waited for: a device that asks its login server first.
#[tokio::test]
async fn a_shell_that_starts_late_after_a_no_to_x11_starts() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    server.quirks().answer_x11(X11Answer::No);
    server.quirks().misbehave_at(
        Stage::ShellRequest,
        Misbehaviour::Pause(Duration::from_secs(7)),
    );
    let manager = support::manager();

    let (_id, _events, shown) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    assert!(shown.contains("the device refused it"), "{shown}");
}

#[tokio::test]
async fn a_short_connect_timeout_is_enough_for_a_device_that_passes_over_x11() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    server.quirks().answer_x11(X11Answer::Nothing);
    let target = SshTarget {
        connect_timeout: Duration::from_secs(4),
        ..server.target()
    };
    let manager = support::manager();

    let (_id, _events, shown) =
        connected(&manager, target, X11Kind::Limited, display.display()).await;

    assert!(
        shown.contains("did not answer when asked for it"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_session_carries_only_so_many_programs() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;

    let mut open = Vec::new();
    for _ in 0..X11_CONNECTIONS_MAX {
        open.push(program(&server).await.unwrap());
    }
    assert!(program(&server).await.is_err());

    // One that ends makes room.
    let mut one = open.pop().unwrap();
    one.shutdown().await.unwrap();
    ends(&mut one).await;
    let again = async {
        while program(&server).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(WAIT, again).await.expect("a place");
}

#[tokio::test]
async fn stopping_closes_the_windows_and_the_device_opens_no_more() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, mut events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    let mut program_here = program(&server).await.unwrap();
    program_here
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();
    assert!(let_in(&mut program_here).await);

    manager.stop_x11(id).unwrap();

    ends(&mut program_here).await;
    assert_eq!(next_x11(&mut events).await, None);
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert!(program(&server).await.is_err());
    until("the X server's side", || {
        display.clients().iter().all(|client| client.gone)
    })
    .await;
    // The terminal goes on, and another shell on it gets none either.
    let copy = second_shell(&manager, id).await;
    assert_eq!(manager.x11_forwarded(copy).unwrap(), None);
    assert_eq!(server.quirks().x11_asked().len(), 1);

    // Nor does a reconnect, which the device can bring about.
    let mut events = reconnected(&manager, id, &mut events).await;
    let shown = shown_until_prompt(&mut events).await;
    assert!(shown.contains("it was stopped in this tab"), "{shown}");
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert_eq!(server.quirks().x11_asked().len(), 1);
}

/// A device whose channels never have room for what they are sent.
async fn full_device() -> TestSshServer {
    TestSshServer::start_tuned(|config| config.window_size = 0).await
}

/// All the X11 connections a session may have, each showing `cookie`.
async fn all_programs(server: &TestSshServer, cookie: &[u8]) -> Vec<ChannelStream<Msg>> {
    let mut open = Vec::new();
    for _ in 0..X11_CONNECTIONS_MAX {
        let mut program = program(server).await.unwrap();
        program
            .write_all(&setup(COOKIE_PROTOCOL, cookie))
            .await
            .unwrap();
        open.push(program);
    }
    open
}

#[tokio::test]
async fn a_device_that_takes_nothing_keeps_no_place_after_its_session() {
    let (server, display) = (full_device().await, XServer::start().await);
    let honest = TestSshServer::start().await;
    let manager = support::manager();
    let mut held = Vec::new();
    // Every place there is, over two sessions. Each program is let in by the
    // X server, whose answer the device then has no room for.
    for session in 1..=2 {
        let (id, mut events, _) =
            connected(&manager, server.target(), X11Kind::Full, display.display()).await;
        held.push(all_programs(&server, &given(&server)).await);
        until("the X server to have let them in", || {
            let clients = display.clients();
            clients.iter().filter(|it| it.trusted.is_some()).count() > session * X11_CONNECTIONS_MAX
        })
        .await;
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
    }

    let (_id, _events, _) =
        connected(&manager, honest.target(), X11Kind::Full, display.display()).await;
    let open = all_programs(&honest, &given(&honest)).await;
    assert_eq!(open.len(), X11_CONNECTIONS_MAX);
}

#[tokio::test]
async fn a_device_that_takes_nothing_does_not_hold_a_place_for_long() {
    let (server, display) = (full_device().await, XServer::start().await);
    let manager = support::manager();
    let (_id, _events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;
    let _held = all_programs(&server, &[7; 16]).await;

    let again = async {
        while program(&server).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    // It is given 10 seconds.
    tokio::time::timeout(WAIT * 2, again)
        .await
        .expect("a place");
}

#[tokio::test]
async fn a_program_that_holds_the_x_server_again_and_again_ends_the_forwarding() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, _events, _) =
        connected(&manager, server.target(), X11Kind::Full, display.display()).await;
    let mut program = program(&server).await.unwrap();
    program
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();
    assert!(let_in(&mut program).await);

    let stopped = async {
        while manager.x11_forwarded(id).unwrap().is_some() {
            // Less than the 10 seconds after which one hold is enough.
            display.hold(true);
            tokio::time::sleep(Duration::from_secs(7)).await;
            display.hold(false);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    };
    tokio::time::timeout(WAIT * 5, stopped)
        .await
        .expect("stopped");
}

#[tokio::test]
async fn a_program_that_holds_the_x_server_ends_the_forwarding() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, mut events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;
    let mut program = program(&server).await.unwrap();
    program
        .write_all(&setup(COOKIE_PROTOCOL, &given(&server)))
        .await
        .unwrap();
    assert!(let_in(&mut program).await);

    display.hold(true);

    // Longer than the usual wait: it is given 10 seconds to answer.
    let mut rest = Vec::new();
    let ended = tokio::time::timeout(WAIT * 3, program.read_to_end(&mut rest)).await;
    assert!(ended.is_ok());
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert_eq!(next_x11(&mut events).await, None);
    output_ending_with(&mut events, b"or a program holds it ---\x1b[0m\r\n").await;
}

/// Another terminal on the connection of the session `id`.
async fn second_shell(manager: &SessionManager, id: SessionId) -> SessionId {
    let (first, mut events) = manager.open_channel(id, SIZE).unwrap();
    shown_until_prompt(&mut events).await;
    // A job's own: it has nothing forwarded.
    assert_eq!(manager.x11_forwarded(first).unwrap(), None);
    let (copy, mut events) = manager.duplicate(first, SIZE).unwrap();
    shown_until_prompt(&mut events).await;
    tokio::spawn(async move { while events.next().await.is_some() {} });
    copy
}

#[tokio::test]
async fn another_terminal_on_the_connection_has_what_the_first_has() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let manager = support::manager();
    let (id, _events, _) = connected(
        &manager,
        server.target(),
        X11Kind::Limited,
        display.display(),
    )
    .await;

    let copy = second_shell(&manager, id).await;

    assert_eq!(manager.x11_forwarded(copy).unwrap(), Some(X11Kind::Limited));
    let asked = server.quirks().x11_asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0], asked[1]);
    assert_eq!(server.logins(), 1);

    // A duplicate on a connection of its own has its own cookie.
    let (other, mut events) = manager.duplicate(id, SIZE).unwrap();
    shown_until_prompt(&mut events).await;
    assert_eq!(
        manager.x11_forwarded(other).unwrap(),
        Some(X11Kind::Limited)
    );
    assert_ne!(server.quirks().x11_asked()[2], asked[0]);
}

#[tokio::test]
async fn a_job_on_a_host_that_forwards_x11_forwards_none() {
    let device = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&device, "frr", "x11_forwarding: full\n")),
    ]);
    lab.put(profile("lab", USERNAME));
    let plan = lab.plan(&folder(""), &snippet("Show"));

    let ran = run(
        &support::manager(),
        plan,
        JobOptions::default(),
        Duration::from_secs(30),
    )
    .await;

    let r1 = ran.result("r1.yaml");
    assert_eq!(r1.state, HostState::Done, "{}", r1.output);
    assert_eq!(device.quirks().x11_asked(), []);
}

// --- The user says yes for a workspace host ---

fn lab_with(server: &TestSshServer, kind: &str) -> Lab {
    let lab = Lab::new(&[(
        "r1.yaml",
        host(server, "frr", &format!("x11_forwarding: {kind}\n")),
    )]);
    lab.put(profile("lab", USERNAME));
    lab
}

fn manager_in(data: &Path) -> SessionManager {
    support::manager().with_x11_approvals(X11Approvals::in_data_folder(data))
}

fn session_to_r1(lab: &Lab) -> HostSession {
    Profiles::new(&lab.store, &lab.workspace)
        .host_session(&HostId::new("r1.yaml"), HostWay::Ssh { typed: None })
        .unwrap()
}

fn open(manager: &SessionManager, lab: &Lab, display: &XServer) -> (SessionId, SessionEvents) {
    // Not even a caller that says so leaves the question out.
    manager.open_host(session_to_r1(lab), SIZE, unasked(display.display()))
}

async fn question(events: &mut SessionEvents) -> X11Question {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    match tokio::time::timeout(WAIT, events.next()).await {
        Ok(Some(SessionEvent::X11Forwarding(question))) => question,
        other => panic!("expected the X11 question, got {other:?}"),
    }
}

async fn reconnected(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) -> SessionEvents {
    manager.close(id).unwrap();
    while !matches!(next_state(events).await, SessionState::Closed(_)) {}
    manager.reconnect(id, SIZE).unwrap()
}

#[tokio::test]
async fn a_workspace_host_asks_before_anything_reaches_the_device() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let lab = lab_with(&server, "limited");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());

    let (id, mut events) = open(&manager, &lab, &display);

    let asked = question(&mut events).await;
    assert_eq!(
        asked,
        X11Question {
            id: asked.id,
            name: "r1".into(),
            host: "127.0.0.1".into(),
            port: server.port(),
            through: Vec::new(),
            kind: X11Kind::Limited,
        }
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.connections(), 0);

    // No: the tab keeps to it, its reconnects too, and nothing is kept.
    manager
        .decide_x11_forwarding_question(id, asked.id, X11Decision::WithoutForwarding)
        .unwrap();
    shown_until_prompt(&mut events).await;
    let mut events = reconnected(&manager, id, &mut events).await;
    shown_until_prompt(&mut events).await;
    assert_eq!(server.quirks().x11_asked(), []);
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
    assert!(!data.path().join(X11_FORWARDING_FILE).exists());
}

#[tokio::test]
async fn an_answer_to_an_earlier_question_forwards_nothing() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let lab = lab_with(&server, "full");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open(&manager, &lab, &display);
    let before = question(&mut events).await;
    let mut events = reconnected(&manager, id, &mut events).await;
    let now = question(&mut events).await;
    assert_ne!(before.id, now.id);

    let late = X11Decision::ForwardThisSession;
    manager
        .decide_x11_forwarding_question(id, before.id, late)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.connections(), 0);

    manager
        .decide_x11_forwarding_question(id, now.id, X11Decision::WithoutForwarding)
        .unwrap();
    shown_until_prompt(&mut events).await;
    assert_eq!(server.quirks().x11_asked(), []);
}

#[tokio::test]
async fn always_is_kept_for_limited_until_it_is_taken_back() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let lab = lab_with(&server, "limited");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open(&manager, &lab, &display);
    question(&mut events).await;
    manager
        .decide_x11_forwarding(id, X11Decision::AlwaysForward)
        .unwrap();
    shown_until_prompt(&mut events).await;
    assert_eq!(manager.x11_forwarded(id).unwrap(), Some(X11Kind::Limited));

    // Another tab, of an app started anew, does not ask.
    let later = manager_in(data.path());
    let (other, mut others) = open(&later, &lab, &display);
    shown_until_prompt(&mut others).await;
    assert_eq!(later.x11_forwarded(other).unwrap(), Some(X11Kind::Limited));

    // It says nothing of full.
    let full = lab_with(&server, "full");
    let (_, mut asked) = open(&later, &full, &display);
    assert_eq!(question(&mut asked).await.kind, X11Kind::Full);

    assert_eq!(
        KeptApprovals::in_data_folder(data.path())
            .take_back_all()
            .taken,
        1
    );
    let mut events = reconnected(&manager, id, &mut events).await;
    question(&mut events).await;
}

#[tokio::test]
async fn full_is_asked_in_each_tab_even_after_always() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let lab = lab_with(&server, "full");
    let data = TempDir::new().unwrap();
    let manager = manager_in(data.path());
    let (id, mut events) = open(&manager, &lab, &display);
    question(&mut events).await;
    manager
        .decide_x11_forwarding(id, X11Decision::AlwaysForward)
        .unwrap();
    shown_until_prompt(&mut events).await;
    assert_eq!(manager.x11_forwarded(id).unwrap(), Some(X11Kind::Full));
    assert!(!data.path().join(X11_FORWARDING_FILE).exists());

    // Its reconnect keeps the answer; another tab asks.
    let mut events = reconnected(&manager, id, &mut events).await;
    shown_until_prompt(&mut events).await;
    let (_, mut others) = open(&manager, &lab, &display);
    question(&mut others).await;
    // A duplicate is one.
    let (_, mut copy) = manager.duplicate(id, SIZE).unwrap();
    question(&mut copy).await;
}

#[tokio::test]
async fn a_duplicate_goes_by_the_answer_for_limited_until_it_is_stopped() {
    let (server, display) = (TestSshServer::start().await, XServer::start().await);
    let lab = lab_with(&server, "limited");
    let manager = support::manager();
    let (id, mut events) = open(&manager, &lab, &display);
    question(&mut events).await;
    manager
        .decide_x11_forwarding(id, X11Decision::ForwardThisSession)
        .unwrap();
    shown_until_prompt(&mut events).await;

    let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    shown_until_prompt(&mut copied).await;
    assert_eq!(manager.x11_forwarded(copy).unwrap(), Some(X11Kind::Limited));

    manager.stop_x11(id).unwrap();
    let (_, mut copied) = manager.duplicate(id, SIZE).unwrap();
    question(&mut copied).await;
}

#[tokio::test]
async fn a_host_whose_x_server_is_missing_is_not_asked_about() {
    let server = TestSshServer::start().await;
    let display = XServer::start().await.without_security();
    let lab = lab_with(&server, "limited");
    let manager = support::manager();

    let (id, mut events) = open(&manager, &lab, &display);

    // `shown_until_prompt` fails on a question.
    let shown = shown_until_prompt(&mut events).await;
    assert!(shown.contains("X11 is not forwarded"), "{shown}");
    assert_eq!(manager.x11_forwarded(id).unwrap(), None);
}
