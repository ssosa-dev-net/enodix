//! Port forwards over a terminal session's connection (#21): local ones
//! (`ssh -L`) and dynamic ones (SOCKS5, `ssh -D`), against the in-process
//! test server, which carries `direct-tcpip` channels to a TCP service on
//! the loopback address. Also the `forwards` setting of the workspace.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::session::{
    ForwardKind, ForwardState, ForwardStatus, OpenOptions, PortForward, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshTarget, TerminalSize,
    SOCKS_HANDSHAKE_TIMEOUT,
};
use enodix_core::workspace::{ForwardSetting, HostId, Origin, Settings, Workspace};
use support::tcp::TcpService;
use support::{next_state, TestSshServer, PASSWORD, USERNAME};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WAIT: Duration = Duration::from_secs(10);

fn forward(name: &str, text: &str) -> PortForward {
    PortForward::parse(name, text).unwrap()
}

/// Opens a session to `target` with `forwards`, once it has connected.
async fn open(
    manager: &SessionManager,
    target: SshTarget,
    forwards: Vec<PortForward>,
) -> (SessionId, SessionEvents) {
    let options = OpenOptions {
        forwards,
        ..OpenOptions::default()
    };
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target), SIZE, options);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    (id, events)
}

/// The next report of the forwards, output taken on the way.
async fn next_forwards(events: &mut SessionEvents) -> Vec<ForwardStatus> {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Forwards(forwards)) => return forwards,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(SessionEvent::State(SessionState::Closed(reason))) => {
                    panic!("the session closed ({reason}) while waiting for its forwards")
                }
                Some(_) => {}
                None => panic!("the events ended while waiting for the forwards"),
            }
        }
    })
    .await
    .expect("timed out waiting for the forwards")
}

/// The port a forward listens on, which must be listening.
fn listening(status: &ForwardStatus) -> u16 {
    match &status.state {
        ForwardState::Listening { address, port } => {
            assert_eq!(address, "127.0.0.1");
            *port
        }
        other => panic!("{} is not listening: {other:?}", status.name),
    }
}

/// The forwards of `id`, by the manager.
fn statuses(manager: &SessionManager, id: SessionId) -> Vec<ForwardStatus> {
    manager.forwards(id).unwrap()
}

/// Reads the banner line an echo service sends, through `socket`.
async fn banner(socket: &mut TcpStream) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(WAIT, async {
        while socket.read(&mut byte).await.unwrap() == 1 {
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
    })
    .await
    .expect("timed out reading the banner");
    String::from_utf8(line).unwrap()
}

/// What `socket` reads until the other side closes it.
async fn until_closed(socket: &mut TcpStream) -> Vec<u8> {
    let mut rest = Vec::new();
    tokio::time::timeout(WAIT, socket.read_to_end(&mut rest))
        .await
        .expect("the connection stayed open")
        .ok();
    rest
}

/// How the connection of `socket` ends, what it still sends left aside.
async fn how_it_ends(socket: &mut TcpStream) -> std::io::Result<()> {
    let mut buffer = [0; 1024];
    tokio::time::timeout(WAIT, async {
        while socket.read(&mut buffer).await? > 0 {}
        Ok(())
    })
    .await
    .expect("the connection stayed open")
}

/// The connection of `socket` is reset, so that what it got does not pass
/// for all there was.
async fn is_reset(socket: &mut TcpStream) {
    let end = how_it_ends(socket).await;
    assert_eq!(
        end.expect_err("an ordinary end").kind(),
        std::io::ErrorKind::ConnectionReset
    );
}

/// Echoes `text` through `socket`.
async fn echoes(socket: &mut TcpStream, text: &[u8]) {
    socket.write_all(text).await.unwrap();
    let mut back = vec![0; text.len()];
    tokio::time::timeout(WAIT, socket.read_exact(&mut back))
        .await
        .expect("timed out waiting for the echo")
        .unwrap();
    assert_eq!(back, text);
}

/// A SOCKS5 connection through `port` to `host` (a name, or an IPv4
/// address) and `to`: the reply code.
async fn socks(port: u16, host: &str, to: u16) -> (TcpStream, u8) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(&[5, 1, 0]).await.unwrap();
    let mut chosen = [0u8; 2];
    socket.read_exact(&mut chosen).await.unwrap();
    assert_eq!(chosen, [5, 0], "no authentication");
    let mut request = vec![5, 1, 0];
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(address) => {
            request.push(1);
            request.extend_from_slice(&address.octets());
        }
        Err(_) => {
            request.push(3);
            request.push(host.len() as u8);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&to.to_be_bytes());
    socket.write_all(&request).await.unwrap();
    let mut reply = [0u8; 10];
    tokio::time::timeout(WAIT, socket.read_exact(&mut reply))
        .await
        .expect("timed out waiting for the SOCKS reply")
        .unwrap();
    assert_eq!(reply[0], 5);
    (socket, reply[1])
}

#[tokio::test]
async fn a_local_forward_reaches_a_service_as_the_device_does() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web gui").await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let (id, _events) = open(&manager, server.target(), vec![forward("gui", &spec)]).await;

    // Listening before the session counts as connected.
    let reported = statuses(&manager, id);
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].name, "gui");
    assert_eq!(reported[0].spec, spec);
    let port = listening(&reported[0]);

    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(banner(&mut socket).await, "web gui");
    echoes(&mut socket, b"GET / HTTP/1.0\r\n").await;
    // A second connection at once, on the same forward.
    let mut second = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(banner(&mut second).await, "web gui");
    assert_eq!(server.forwarded(), 2);
    // Through the session's connection: nothing logged in again.
    assert_eq!(server.logins(), 1);
    assert_eq!(server.connections_open(), 1);
}

/// A download that the device sends faster than the program reads it arrives
/// whole, and only then ends (#517).
#[tokio::test]
async fn a_program_that_reads_slowly_gets_all_of_it() {
    const SENT: usize = 24 * 1024 * 1024;
    let server = TestSshServer::start().await;
    let service = TcpService::file(SENT).await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let (id, _events) = open(&manager, server.target(), vec![forward("gui", &spec)]).await;
    let port = listening(&statuses(&manager, id)[0]);

    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // Meanwhile the device sends all it can.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut buffer = vec![0; 256 * 1024];
    let mut got = 0;
    loop {
        let read = tokio::time::timeout(WAIT, socket.read(&mut buffer))
            .await
            .expect("the rest never came")
            .unwrap();
        if read == 0 {
            break;
        }
        got += read;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(got, SENT);
    assert_eq!(statuses(&manager, id)[0].last_failure, None);
}

/// A service that has nothing more to say, and says so, still gets what the
/// program sends (#517).
#[tokio::test]
async fn a_service_that_ends_its_sending_half_gets_what_the_program_sends() {
    const SENT: usize = 10_000_000;
    let server = TestSshServer::start().await;
    let service = TcpService::take().await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let (id, _events) = open(&manager, server.target(), vec![forward("log", &spec)]).await;
    let port = listening(&statuses(&manager, id)[0]);

    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(until_closed(&mut socket).await, b"");
    socket.write_all(&vec![b'x'; SENT]).await.unwrap();
    socket.shutdown().await.unwrap();
    tokio::time::timeout(WAIT, async {
        while service.received() < SENT {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("it got {} bytes", service.received()));
    assert_eq!(service.received(), SENT);
}

/// A program that goes away while what it sent waits for a device that takes
/// no more leaves no connection behind, though the device still sends
/// (#517).
#[tokio::test]
async fn a_program_that_goes_away_while_its_upload_waits_ends_the_connection() {
    // Takes one byte of each channel, and never makes room for another.
    let server = TestSshServer::start_tuned(|config| config.window_size = 1).await;
    let service = TcpService::ticks().await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let (id, _events) = open(&manager, server.target(), vec![forward("log", &spec)]).await;
    let port = listening(&statuses(&manager, id)[0]);

    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(banner(&mut socket).await, "tick");
    socket.write_all(&[b'x'; 64 * 1024]).await.unwrap();
    // While its program is there, it stays.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.quirks().forwards_open(), 1);
    drop(socket);
    tokio::time::timeout(Duration::from_secs(30), async {
        while server.quirks().forwards_open() > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the connection was kept though its program has gone");
}

/// A program still being sent something sees its connection reset, not
/// ended, when the connection to the device is lost, or the forward or its
/// session ends (#592).
#[tokio::test]
async fn a_download_that_is_cut_off_does_not_look_complete() {
    let server = TestSshServer::start().await;
    let service = TcpService::ticks().await;
    let manager = support::manager();
    let to = service.port();
    let forwards = vec![
        forward("gui", &format!("L 0:127.0.0.1:{to}")),
        forward("proxy", "D 0"),
    ];
    let (id, _events) = open(&manager, server.target(), forwards.clone()).await;
    let gui = listening(&statuses(&manager, id)[0]);
    let mut local = TcpStream::connect(("127.0.0.1", gui)).await.unwrap();
    assert_eq!(banner(&mut local).await, "tick");
    let proxy = listening(&statuses(&manager, id)[1]);
    let (mut dynamic, reply) = socks(proxy, "127.0.0.1", to).await;
    assert_eq!(reply, 0);
    assert_eq!(banner(&mut dynamic).await, "tick");

    // The forward stopped; the other goes on.
    assert_eq!(manager.stop_forward(id, "gui").await, Ok(true));
    is_reset(&mut local).await;
    assert_eq!(banner(&mut dynamic).await, "tick");

    // The connection lost.
    server.sever_connections();
    is_reset(&mut dynamic).await;

    // The session closed.
    let (id, _events) = open(&manager, server.target(), forwards).await;
    let gui = listening(&statuses(&manager, id)[0]);
    let mut local = TcpStream::connect(("127.0.0.1", gui)).await.unwrap();
    assert_eq!(banner(&mut local).await, "tick");
    manager.close(id).unwrap();
    is_reset(&mut local).await;
}

/// What the device ended itself is complete, and ends as such, though the
/// connection is lost before the program has read it (#592).
#[tokio::test]
async fn a_complete_download_ends_in_the_ordinary_way_though_the_connection_is_lost() {
    const SENT: usize = 1000;
    let server = TestSshServer::start().await;
    let file = TcpService::file(SENT).await;
    let take = TcpService::take().await;
    let manager = support::manager();
    let forwards = vec![
        forward("file", &format!("L 0:127.0.0.1:{}", file.port())),
        forward("take", &format!("L 0:127.0.0.1:{}", take.port())),
    ];
    let (id, _events) = open(&manager, server.target(), forwards).await;
    let ports: Vec<u16> = statuses(&manager, id).iter().map(listening).collect();
    // Its program has nothing more to say, and is told of the end last.
    let mut asked = TcpStream::connect(("127.0.0.1", ports[0])).await.unwrap();
    asked.shutdown().await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(WAIT, asked.read_to_end(&mut answer))
        .await
        .expect("the answer did not end")
        .unwrap();
    assert_eq!(answer.len(), SENT);
    // These programs have not ended their own half when it is lost.
    let mut whole = TcpStream::connect(("127.0.0.1", ports[0])).await.unwrap();
    let mut half = TcpStream::connect(("127.0.0.1", ports[1])).await.unwrap();
    how_it_ends(&mut half).await.unwrap();
    // The last of the file, and its end, are there to be read.
    tokio::time::timeout(WAIT, async {
        while whole.peek(&mut [0; SENT]).await.unwrap() < SENT {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the file did not arrive");
    tokio::time::sleep(Duration::from_millis(500)).await;

    server.sever_connections();
    tokio::time::timeout(WAIT, async {
        while !manager.forwards(id).unwrap_or_default().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the forwards did not end");
    let mut got = Vec::new();
    whole.read_to_end(&mut got).await.unwrap();
    assert_eq!(got.len(), SENT);
    how_it_ends(&mut half).await.unwrap();
}

#[tokio::test]
async fn a_dynamic_forward_is_a_socks5_proxy_through_the_device() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("api").await;
    let manager = support::manager();
    let (id, mut events) = open(&manager, server.target(), vec![forward("proxy", "D 0")]).await;
    let reported = statuses(&manager, id);
    assert_eq!(reported[0].spec, "D 0");
    let port = listening(&reported[0]);

    // By address, and by name (resolved by the device).
    for host in ["127.0.0.1", "localhost"] {
        let (mut socket, reply) = socks(port, host, service.port()).await;
        assert_eq!(reply, 0, "succeeded for {host}");
        assert_eq!(banner(&mut socket).await, "api");
        echoes(&mut socket, b"ping").await;
    }
    assert_eq!(server.forwarded(), 2);

    // A destination the device cannot reach: refused, and said so.
    let closed = support::closed_port().await;
    let (mut socket, reply) = socks(port, "127.0.0.1", closed).await;
    assert_eq!(reply, 5, "connection refused");
    assert!(until_closed(&mut socket).await.is_empty());
    let reported = next_forwards(&mut events).await;
    let failure = reported[0].last_failure.as_deref().unwrap();
    assert!(
        failure.contains(&format!("could not reach 127.0.0.1 port {closed}")),
        "{failure}"
    );
    // The proxy goes on.
    assert!(reported[0].is_listening());
}

#[tokio::test]
async fn a_socks_client_that_asks_for_something_else_is_answered_no() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, _events) = open(&manager, server.target(), vec![forward("proxy", "D 0")]).await;
    let port = listening(&statuses(&manager, id)[0]);

    // A BIND request (2): not supported.
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(&[5, 1, 0]).await.unwrap();
    let mut chosen = [0u8; 2];
    socket.read_exact(&mut chosen).await.unwrap();
    socket
        .write_all(&[5, 2, 0, 1, 127, 0, 0, 1, 0, 80])
        .await
        .unwrap();
    let rest = until_closed(&mut socket).await;
    assert_eq!(rest[..2], [5, 7]);

    // Only a username and password on offer: no acceptable method.
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(&[5, 1, 2]).await.unwrap();
    assert_eq!(until_closed(&mut socket).await, [5, 0xff]);
    assert_eq!(server.forwarded(), 0);
}

#[tokio::test]
async fn a_socks_client_that_says_nothing_is_closed_after_a_while() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("api").await;
    let manager = support::manager();
    let (id, _events) = open(&manager, server.target(), vec![forward("proxy", "D 0")]).await;
    let port = listening(&statuses(&manager, id)[0]);

    // One silent, one that stops after a byte of its greeting.
    let mut silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut halfway = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    halfway.write_all(&[5]).await.unwrap();
    let started = std::time::Instant::now();
    for socket in [&mut silent, &mut halfway] {
        let mut rest = Vec::new();
        tokio::time::timeout(
            SOCKS_HANDSHAKE_TIMEOUT + WAIT,
            socket.read_to_end(&mut rest),
        )
        .await
        .expect("still open after the handshake timeout")
        .ok();
        assert!(rest.is_empty());
    }
    assert!(started.elapsed() >= SOCKS_HANDSHAKE_TIMEOUT - Duration::from_millis(500));
    // A client that does speak still gets through.
    let (mut socket, reply) = socks(port, "127.0.0.1", service.port()).await;
    assert_eq!(reply, 0);
    assert_eq!(banner(&mut socket).await, "api");
}

#[tokio::test]
async fn a_device_that_refuses_forwarding_says_so_in_words() {
    let server = TestSshServer::start().await;
    server.quirks().refuse_forwarding();
    let service = TcpService::echo("web gui").await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let forwards = vec![forward("gui", &spec), forward("proxy", "D 0")];
    let (id, mut events) = open(&manager, server.target(), forwards).await;
    let reported = statuses(&manager, id);
    let (gui, proxy) = (listening(&reported[0]), listening(&reported[1]));

    let mut socket = TcpStream::connect(("127.0.0.1", gui)).await.unwrap();
    assert!(until_closed(&mut socket).await.is_empty());
    let reported = next_forwards(&mut events).await;
    assert_eq!(
        reported[0].last_failure.as_deref(),
        Some(
            format!(
                "the device could not reach 127.0.0.1 port {} (it does not allow forwarding)",
                service.port()
            )
            .as_str()
        )
    );
    assert_eq!(reported[1].last_failure, None);

    let (_socket, reply) = socks(proxy, "127.0.0.1", service.port()).await;
    assert_eq!(reply, 2, "not allowed by the ruleset");
    let reported = next_forwards(&mut events).await;
    assert!(reported[1]
        .last_failure
        .as_deref()
        .unwrap()
        .ends_with("(it does not allow forwarding)"));
    assert_eq!(service.accepted(), 0);
}

#[tokio::test]
async fn a_forward_can_be_stopped_and_the_session_goes_on() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web gui").await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let forwards = vec![forward("gui", &spec), forward("proxy", "D 0")];
    let (id, mut events) = open(&manager, server.target(), forwards).await;
    let reported = statuses(&manager, id);
    let gui = listening(&reported[0]);
    let mut carried = TcpStream::connect(("127.0.0.1", gui)).await.unwrap();
    assert_eq!(banner(&mut carried).await, "web gui");
    assert_eq!(
        manager.all_forwards(),
        vec![(id, statuses(&manager, id))],
        "every open forward, by session"
    );

    assert_eq!(manager.stop_forward(id, "gui").await, Ok(true));
    let reported = next_forwards(&mut events).await;
    assert_eq!(reported[0].state, ForwardState::Stopped);
    assert!(reported[1].is_listening());
    // It listens no more, and what it carried has ended.
    assert!(TcpStream::connect(("127.0.0.1", gui)).await.is_err());
    assert!(until_closed(&mut carried).await.is_empty());
    // Once only; an unknown one is not there to stop.
    assert_eq!(manager.stop_forward(id, "gui").await, Ok(false));
    assert_eq!(manager.stop_forward(id, "nothing").await, Ok(false));

    // The terminal is still there.
    manager.write(id, b"show clock\r".to_vec()).unwrap();
    support::output_ending_with(&mut events, &server.prompt()).await;
}

/// Waits until `count` connections are open on the device.
async fn open_on_the_device(server: &TestSshServer, count: usize) {
    tokio::time::timeout(WAIT, async {
        while server.quirks().forwards_open() != count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} open", server.quirks().forwards_open()));
}

/// Stopping a forward ends its connections on the device too, though the
/// session goes on: one that is open, and one the device opens only later
/// (#626).
#[tokio::test]
async fn a_stopped_forward_leaves_no_connection_open_on_the_device() {
    let server = TestSshServer::start().await;
    let service = TcpService::ticks().await;
    let manager = support::manager();
    let to = service.port();
    let forwards = vec![
        forward("open", &format!("L 0:127.0.0.1:{to}")),
        forward("proxy", "D 0"),
        forward("late", &format!("L 0:127.0.0.1:{to}")),
    ];
    let (id, mut events) = open(&manager, server.target(), forwards).await;
    let reported = statuses(&manager, id);

    let mut download = TcpStream::connect(("127.0.0.1", listening(&reported[0])))
        .await
        .unwrap();
    assert_eq!(banner(&mut download).await, "tick");
    let (_through_proxy, reply) = socks(listening(&reported[1]), "127.0.0.1", to).await;
    assert_eq!(reply, 0);
    open_on_the_device(&server, 2).await;
    assert_eq!(manager.stop_forward(id, "open").await, Ok(true));
    open_on_the_device(&server, 1).await;
    assert_eq!(manager.stop_forward(id, "proxy").await, Ok(true));
    open_on_the_device(&server, 0).await;

    server
        .quirks()
        .confirm_forwards_after(Duration::from_millis(600));
    let _asking = TcpStream::connect(("127.0.0.1", listening(&reported[2])))
        .await
        .unwrap();
    open_on_the_device(&server, 1).await;
    assert_eq!(manager.stop_forward(id, "late").await, Ok(true));
    open_on_the_device(&server, 0).await;

    // The session is still there.
    manager.write(id, b"show clock\r".to_vec()).unwrap();
    support::output_ending_with(&mut events, &server.prompt()).await;
}

/// Nor do those that the device opens just as the forward is stopped: some
/// were given to nobody, and closed by nobody (#626). Chance decides which
/// are, so there are many, a few times over.
#[tokio::test(flavor = "multi_thread")]
async fn connections_opened_as_their_forward_stops_are_closed_on_the_device() {
    const MANY: usize = 40;
    let server = TestSshServer::start().await;
    let service = TcpService::ticks().await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let rounds: Vec<String> = (0..12).map(|round| format!("round {round}")).collect();
    let forwards = rounds.iter().map(|name| forward(name, &spec)).collect();
    let (id, _events) = open(&manager, server.target(), forwards).await;
    server
        .quirks()
        .confirm_forwards_after(Duration::from_millis(100));

    for status in statuses(&manager, id) {
        let port = listening(&status);
        let confirmed = server.forwarded();
        let mut programs = Vec::new();
        for _ in 0..MANY {
            programs.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
        }
        tokio::time::timeout(WAIT, async {
            while server.forwarded() == confirmed {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the device opened none");
        assert_eq!(manager.stop_forward(id, &status.name).await, Ok(true));
        // All that were asked for have an answer by then.
        tokio::time::sleep(Duration::from_millis(200)).await;
        open_on_the_device(&server, 0).await;
    }
}

/// A connection the device opens once its program has gone, or once the
/// forward no longer waits for it, is closed there as well (#626).
#[tokio::test]
async fn a_connection_opened_for_nobody_is_closed_on_the_device() {
    let server = TestSshServer::start().await;
    let service = TcpService::ticks().await;
    let manager = support::manager();
    let mut target = server.target();
    target.connect_timeout = Duration::from_secs(2);
    let forwards = vec![
        forward("proxy", "D 0"),
        forward("late", &format!("L 0:127.0.0.1:{}", service.port())),
    ];
    let (id, _events) = open(&manager, target, forwards).await;
    let reported = statuses(&manager, id);

    let quirks = server.quirks();
    quirks.confirm_forwards_after(Duration::from_millis(400));
    let port = listening(&reported[0]);
    let mut program = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    program.write_all(&[5, 1, 0]).await.unwrap();
    program.read_exact(&mut [0; 2]).await.unwrap();
    let mut request = vec![5, 1, 0, 1, 127, 0, 0, 1];
    request.extend_from_slice(&service.port().to_be_bytes());
    program.write_all(&request).await.unwrap();
    open_on_the_device(&server, 1).await;
    // It breaks off: its connection is reset.
    program.set_zero_linger().unwrap();
    drop(program);
    open_on_the_device(&server, 0).await;

    // Past the connect timeout.
    quirks.confirm_forwards_after(Duration::from_millis(2500));
    let port = listening(&reported[1]);
    let mut program = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    open_on_the_device(&server, 1).await;
    assert!(until_closed(&mut program).await.is_empty());
    open_on_the_device(&server, 0).await;
}

#[tokio::test]
async fn forwards_end_with_the_session_and_open_again_on_reconnect() {
    let server = TestSshServer::start().await;
    let service = TcpService::echo("web gui").await;
    let manager = support::manager();
    let spec = format!("L 0:127.0.0.1:{}", service.port());
    let (id, mut events) = open(&manager, server.target(), vec![forward("gui", &spec)]).await;
    let port = listening(&statuses(&manager, id)[0]);

    manager.close(id).unwrap();
    assert_eq!(next_forwards(&mut events).await, Vec::new());
    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(_)
    ));
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert!(manager.all_forwards().is_empty());

    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let port = listening(&statuses(&manager, id)[0]);
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(banner(&mut socket).await, "web gui");
}

#[tokio::test]
async fn a_port_in_use_fails_that_forward_alone() {
    let server = TestSshServer::start().await;
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let manager = support::manager();
    let forwards = vec![
        forward("taken", &format!("D {port}")),
        forward("free", "D 0"),
    ];
    let (id, _events) = open(&manager, server.target(), forwards).await;
    let reported = statuses(&manager, id);
    assert_eq!(
        reported[0].state,
        ForwardState::Failed {
            reason: format!("cannot listen on 127.0.0.1:{port}: the port is already in use")
        }
    );
    assert!(reported[1].is_listening());
}

#[tokio::test]
async fn a_duplicate_and_a_second_channel_forward_nothing() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, _events) = open(&manager, server.target(), vec![forward("proxy", "D 0")]).await;
    assert!(statuses(&manager, id)[0].is_listening());

    let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
    assert_eq!(next_state(&mut copied).await, SessionState::Connecting);
    assert_eq!(next_state(&mut copied).await, SessionState::Connected);
    assert!(statuses(&manager, copy).is_empty());

    let (channel, mut second) = manager.open_channel(id, SIZE).unwrap();
    assert_eq!(next_state(&mut second).await, SessionState::Connecting);
    assert_eq!(next_state(&mut second).await, SessionState::Connected);
    assert!(statuses(&manager, channel).is_empty());
    assert_eq!(manager.all_forwards().len(), 1);
}

// Through jump hosts, from the workspace.

fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("forwards");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    (temp, workspace)
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    let profile = CredentialProfile {
        name: "lab".into(),
        username: USERNAME.into(),
        auth: ProfileAuth::Password {
            password: PASSWORD.into(),
        },
        enable_secret: None,
    };
    store.put(&workspace.credential_scope(), &profile).unwrap();
    store
}

#[tokio::test]
async fn a_host_behind_a_jump_host_forwards_from_the_device() {
    let bastion = TestSshServer::start().await;
    let device = TestSshServer::start_device("leaf1").await;
    let service = TcpService::echo("leaf1 gui").await;
    let (_temp, workspace) = workspace(&[
        (
            "_folder.yaml",
            format!(
                "credential_profile: lab\nforwards:\n  gui: L 0:127.0.0.1:{}\n",
                service.port()
            ),
        ),
        (
            "bastion.yaml",
            format!("address: 127.0.0.1\nport: {}\n", bastion.port()),
        ),
        (
            "leaf1.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\njump_host: bastion.yaml\n",
                device.port()
            ),
        ),
    ]);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let store = store(&workspace);
    let id = HostId::new("leaf1.yaml");
    let target = Profiles::new(&store, &workspace)
        .profile_target(&id)
        .unwrap();
    let forwards = workspace.resolve_host(&id).unwrap().port_forwards();
    let manager = support::manager();
    let (id, _events) = open(&manager, target, forwards).await;
    let port = listening(&statuses(&manager, id)[0]);

    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert_eq!(banner(&mut socket).await, "leaf1 gui");
    // The bastion carried the session; the device carried the forward.
    assert_eq!(bastion.forwarded(), 1);
    assert_eq!(device.forwarded(), 1);
}

#[test]
fn forwards_are_inherited_by_name_and_can_be_turned_off() {
    let (_temp, workspace) = workspace(&[
        (
            "_folder.yaml",
            "forwards:\n  gui: L 8443:10.0.0.1:443\n  proxy: D 1080\n".into(),
        ),
        (
            "site/_folder.yaml",
            "forwards:\n  gui: L 9443:10.0.0.2:443\n".into(),
        ),
        ("site/r1.yaml", "address: 10.0.0.2\n".into()),
        (
            "site/r2.yaml",
            "address: 10.0.0.3\nforwards:\n  proxy: \"off\"\n  netconf: \"-L [::1]:8830:localhost:830\"\n".into(),
        ),
    ]);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let specs = |id: &str| -> Vec<(String, String)> {
        workspace
            .resolve_host(&HostId::new(id))
            .unwrap()
            .port_forwards()
            .iter()
            .map(|f| (f.name.clone(), f.spec()))
            .collect()
    };
    assert_eq!(
        specs("site/r1.yaml"),
        [
            ("proxy".to_string(), "D 1080".to_string()),
            ("gui".to_string(), "L 9443:10.0.0.2:443".to_string()),
        ]
    );
    assert_eq!(
        specs("site/r2.yaml"),
        [
            ("gui".to_string(), "L 9443:10.0.0.2:443".to_string()),
            (
                "netconf".to_string(),
                "L [::1]:8830:localhost:830".to_string()
            ),
        ]
    );
    let netconf = &workspace
        .resolve_host(&HostId::new("site/r2.yaml"))
        .unwrap()
        .port_forwards()[1];
    assert_eq!(netconf.bind.to_string(), "::1");
    assert_eq!(
        netconf.kind,
        ForwardKind::Local {
            host: "localhost".into(),
            port: 830
        }
    );
}

#[test]
fn a_forward_that_cannot_be_read_is_a_problem_of_its_file() {
    let (_temp, workspace) = workspace(&[(
        "r1.yaml",
        "address: 10.0.0.1\nforwards:\n  gui: L 8443:10.0.0.1\n".into(),
    )]);
    let problems = format!("{:?}", workspace.problems());
    assert!(problems.contains("forward `gui`"), "{problems}");
    assert!(problems.contains("is not a local forward"), "{problems}");
    // The host still loads, without that forward.
    let r1 = workspace.resolve_host(&HostId::new("r1.yaml")).unwrap();
    assert!(r1.port_forwards().is_empty());
}

#[test]
fn a_forward_that_cannot_be_used_leaves_the_rest_of_its_folder_settings() {
    // #126: one odd forward in a folder's settings (an IPv6 zone, a name
    // with characters no host name has, a port out of range) is left out
    // alone, named among the problems; the folder's jump host, credential
    // profile and proxy still count for every host below it, as do its
    // other forwards.
    for odd in [
        "L 8443:fe80::1%eth0:443",
        "L 8443:bücher.example:443",
        "L 8443:user@host:443",
        "L 8443:a/b:443",
        "L 8443:*:443",
        "R 8080:fe80::1%eth0:80",
        "R 8080:host:0",
        "L 70000:10.0.0.1:443",
    ] {
        let (_temp, workspace) = workspace(&[
            (
                "lab/_folder.yaml",
                format!(
                    "jump_host: bastion.yaml\ncredential_profile: lab\n\
                     proxy: socks5://127.0.0.1:1080\nforwards:\n  odd: {odd}\n  \
                     proxy: D 1080\n"
                ),
            ),
            ("lab/r1.yaml", "address: 10.0.0.1\n".into()),
            ("lab/sub/r2.yaml", "address: 10.0.0.2\n".into()),
            ("bastion.yaml", "address: 10.0.0.9\n".into()),
        ]);
        let problems: Vec<String> = workspace
            .problems()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(problems.len(), 1, "{odd}: {problems:?}");
        assert!(problems[0].contains("lab/_folder.yaml"), "{problems:?}");
        assert!(problems[0].contains("forward `odd`"), "{problems:?}");
        for id in ["lab/r1.yaml", "lab/sub/r2.yaml"] {
            let host = workspace.resolve_host(&HostId::new(id)).unwrap();
            let settings = &host.settings;
            assert_eq!(
                settings.jump_host.as_ref().map(|s| s.value.as_str()),
                Some("bastion.yaml"),
                "{odd}: {id}"
            );
            assert_eq!(
                settings
                    .credential_profile
                    .as_ref()
                    .map(|s| s.value.as_str()),
                Some("lab"),
                "{odd}: {id}"
            );
            assert!(settings.proxy.is_some(), "{odd}: {id}");
            let specs: Vec<String> = host.port_forwards().iter().map(|f| f.spec()).collect();
            assert_eq!(specs, ["D 1080"], "{odd}: {id}");
        }
    }
}

#[test]
fn a_forward_that_cannot_be_used_leaves_the_rest_of_its_host_settings() {
    // #126, as for a folder: one odd forward in a host file is left out
    // alone, named among the problems; the host's other settings and other
    // forwards still count.
    let (_temp, workspace) = workspace(&[
        (
            "r1.yaml",
            "address: 10.0.0.1\njump_host: bastion.yaml\ncredential_profile: lab\n\
             forwards:\n  odd: L 8443:a/b:443\n  proxy: D 1080\n"
                .into(),
        ),
        ("bastion.yaml", "address: 10.0.0.9\n".into()),
    ]);
    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("r1.yaml"), "{problems:?}");
    assert!(problems[0].contains("forward `odd`"), "{problems:?}");
    let host = workspace.resolve_host(&HostId::new("r1.yaml")).unwrap();
    assert_eq!(
        host.settings.jump_host.as_ref().map(|s| s.value.as_str()),
        Some("bastion.yaml")
    );
    assert_eq!(
        host.settings
            .credential_profile
            .as_ref()
            .map(|s| s.value.as_str()),
        Some("lab")
    );
    let specs: Vec<String> = host.port_forwards().iter().map(|f| f.spec()).collect();
    assert_eq!(specs, ["D 1080"]);
}

#[test]
fn a_forward_that_cannot_be_used_still_shadows_one_of_its_name_further_up() {
    // #126: a nearer forward that is left out never lets a farther one of
    // the same name take its place; that name stays off for every host
    // below until it is fixed. In a folder's settings and in a host file.
    let (_temp, workspace) = workspace(&[
        (
            "_folder.yaml",
            "forwards:\n  gui: L 8443:10.0.0.1:443\n  proxy: D 1080\n  \
             back: R 8080:localhost:80\n"
                .into(),
        ),
        (
            "lab/_folder.yaml",
            "forwards:\n  gui: L 8443:a/b:443\n".into(),
        ),
        ("lab/r1.yaml", "address: 10.0.0.1\n".into()),
        ("lab/sub/r2.yaml", "address: 10.0.0.2\n".into()),
        (
            "r3.yaml",
            "address: 10.0.0.3\nforwards:\n  proxy: D 70000\n".into(),
        ),
        ("r4.yaml", "address: 10.0.0.4\n".into()),
    ]);
    let names = |id: &str| -> Vec<String> {
        workspace
            .resolve_host(&HostId::new(id))
            .unwrap()
            .port_forwards()
            .iter()
            .map(|f| f.name.clone())
            .collect()
    };
    assert_eq!(names("lab/r1.yaml"), ["proxy", "back"]);
    assert_eq!(names("lab/sub/r2.yaml"), ["proxy", "back"]);
    assert_eq!(names("r3.yaml"), ["gui", "back"]);
    assert_eq!(names("r4.yaml"), ["gui", "proxy", "back"]);
    let folder: Vec<String> = workspace
        .resolve_folder("lab")
        .unwrap()
        .forwards
        .iter()
        .map(|f| f.value.name.clone())
        .collect();
    assert_eq!(folder, ["proxy", "back"]);
    let problems = format!("{:?}", workspace.problems());
    assert!(problems.contains("forward `gui`"), "{problems}");
    assert!(problems.contains("forward `proxy`"), "{problems}");
}

#[test]
fn editing_forwards_keeps_one_that_cannot_be_used_in_the_file() {
    // #126: the editor never sees a forward left out as unusable, so saving
    // the others (in a folder's settings or a host file) keeps it in the
    // file as written, still named among the problems; setting one of its
    // name replaces it.
    let (temp, mut workspace) = workspace(&[
        (
            "lab/_folder.yaml",
            "forwards:\n  odd: L 8443:a/b:443\n  proxy: D 1080\n".into(),
        ),
        (
            "lab/r1.yaml",
            "address: 10.0.0.1\nforwards:\n  bad: R 8080:host:0\n  gui: L 8443:10.0.0.1:443\n"
                .into(),
        ),
    ]);
    let folder_file = temp.path().join("forwards/lab/_folder.yaml");
    let host_file = temp.path().join("forwards/lab/r1.yaml");
    let id = HostId::new("lab/r1.yaml");
    let problems = |workspace: &Workspace| format!("{:?}", workspace.problems());

    // The folder's forwards edited: `proxy` changed, `web` added.
    let mut settings = workspace.folder("lab").unwrap().settings.clone();
    assert_eq!(settings.forwards, [ForwardSetting::new("proxy", "D 1080")]);
    settings.forwards = vec![
        ForwardSetting::new("proxy", "D 1081"),
        ForwardSetting::new("web", "L 8080:10.0.0.1:80"),
    ];
    workspace.write_folder_settings("lab", &settings).unwrap();
    let text = fs::read_to_string(&folder_file).unwrap();
    assert!(text.contains("odd: L 8443:a/b:443"), "{text}");
    assert!(text.contains("proxy: D 1081"), "{text}");
    assert!(text.contains("web: L 8080:10.0.0.1:80"), "{text}");
    let reopened = Workspace::open(workspace.root()).unwrap();
    assert!(problems(&reopened).contains("forward `odd`"));

    // Every forward the editor shows removed: the unusable one stays.
    workspace
        .write_folder_settings("lab", &Settings::default())
        .unwrap();
    let text = fs::read_to_string(&folder_file).unwrap();
    assert!(
        text.contains("forwards:\n  odd: L 8443:a/b:443\n"),
        "{text}"
    );
    assert!(!text.contains("proxy"), "{text}");

    // The host's forwards edited: `bad` stays as written.
    let mut host = workspace.host(&id).unwrap().clone();
    host.settings.forwards = vec![ForwardSetting::new("gui", "L 9443:10.0.0.1:443")];
    workspace.write_host(&host).unwrap();
    let text = fs::read_to_string(&host_file).unwrap();
    assert!(text.contains("bad: R 8080:host:0"), "{text}");
    assert!(text.contains("gui: L 9443:10.0.0.1:443"), "{text}");
    let reopened = Workspace::open(workspace.root()).unwrap();
    assert!(problems(&reopened).contains("forward `bad`"));

    // A forward of its name set in the editor replaces it, and the problem
    // goes.
    let mut host = workspace.host(&id).unwrap().clone();
    host.settings
        .forwards
        .push(ForwardSetting::new("bad", "R 8080:localhost:80"));
    workspace.write_host(&host).unwrap();
    let text = fs::read_to_string(&host_file).unwrap();
    assert!(text.contains("bad: R 8080:localhost:80"), "{text}");
    assert!(!text.contains("host:0"), "{text}");
    let reopened = Workspace::open(workspace.root()).unwrap();
    assert!(!problems(&reopened).contains("forward `bad`"));
}

#[test]
fn a_forward_from_the_workspace_listens_on_loopback_only() {
    for (bind, says) in [
        ("*", "every address (`*`)"),
        ("0.0.0.0", "every address (`*`)"),
        ("192.168.1.10", "192.168.1.10"),
        ("[::]", "::"),
    ] {
        let (_temp, loaded) = workspace(&[(
            "r1.yaml",
            format!("address: 10.0.0.1\nforwards:\n  proxy: D {bind}:1080\n"),
        )]);
        let problems = format!("{:?}", loaded.problems());
        assert!(
            problems.contains(&format!("would listen on {says}")),
            "{bind}: {problems}"
        );
        assert!(problems.contains("127.0.0.1 or ::1 only"), "{problems}");
    }
    // Loopback, written any way, is fine.
    let (_temp, loaded) = workspace(&[(
        "r1.yaml",
        "address: 10.0.0.1\nforwards:\n  a: D 1080\n  b: D localhost:1081\n  c: D 127.0.0.1:1082\n  d: D [::1]:1083\n"
            .into(),
    )]);
    assert!(loaded.problems().is_empty(), "{:?}", loaded.problems());
    let forwards = loaded
        .resolve_host(&HostId::new("r1.yaml"))
        .unwrap()
        .port_forwards();
    assert_eq!(forwards.len(), 4);

    // Nor can the app write one.
    let (_temp, mut editing) = workspace(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let settings = Settings {
        forwards: vec![ForwardSetting::new("proxy", "D *:1080")],
        ..Settings::default()
    };
    let error = editing
        .write_folder_settings("", &settings)
        .unwrap_err()
        .to_string();
    assert!(error.contains("would listen on every address"), "{error}");
}

#[test]
fn forwards_are_edited_like_web_links() {
    let (temp, mut workspace) = workspace(&[("r1.yaml", "address: 10.0.0.1\n".into())]);
    let file = temp.path().join("forwards/_folder.yaml");
    let settings = Settings {
        forwards: vec![
            ForwardSetting::new(" gui ", " L 8443:10.0.0.1:443 "),
            ForwardSetting::new("", ""),
        ],
        ..Settings::default()
    };
    workspace.write_folder_settings("", &settings).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("forwards:\n  gui: L 8443:10.0.0.1:443\n"),
        "{text}"
    );
    let r1 = workspace.resolve_host(&HostId::new("r1.yaml")).unwrap();
    assert_eq!(r1.port_forwards()[0].spec(), "L 8443:10.0.0.1:443");

    for (forwards, says) in [
        (vec![ForwardSetting::new("gui", "L 1")], "forward `gui`"),
        (
            vec![
                ForwardSetting::new("a", "D 1080"),
                ForwardSetting::new("a", "D 1081"),
            ],
            "appears twice",
        ),
        (vec![ForwardSetting::new("", "D 1080")], "has no name"),
    ] {
        let settings = Settings {
            forwards,
            ..Settings::default()
        };
        let error = workspace
            .write_folder_settings("", &settings)
            .unwrap_err()
            .to_string();
        assert!(error.contains(says), "{error}");
    }

    workspace
        .write_folder_settings("", &Settings::default())
        .unwrap();
    let text = fs::read_to_string(&file).unwrap_or_default();
    assert!(!text.contains("forwards"), "{text}");
}

#[test]
fn a_hosts_forwards_are_added_changed_and_removed_in_its_file() {
    // As the host editor saves them (#126): the host's own forwards in its
    // file, a folder's inherited, `off` dropping an inherited one here.
    let (temp, mut workspace) = workspace(&[
        ("lab/_folder.yaml", "forwards:\n  proxy: D 1080\n".into()),
        ("lab/r1.yaml", "address: 10.0.0.1\n".into()),
    ]);
    let id = HostId::new("lab/r1.yaml");
    let file = temp.path().join("forwards/lab/r1.yaml");
    let save = |workspace: &mut Workspace, forwards: Vec<ForwardSetting>| {
        let mut host = workspace.host(&id).unwrap().clone();
        host.settings.forwards = forwards;
        workspace.write_host(&host)
    };

    save(
        &mut workspace,
        vec![ForwardSetting::new("gui", "L 8443:10.0.0.1:443")],
    )
    .unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("forwards:\n  gui: L 8443:10.0.0.1:443\n"),
        "{text}"
    );
    let r1 = workspace.resolve_host(&id).unwrap();
    let applied: Vec<(String, Origin)> = r1
        .settings
        .forwards
        .iter()
        .map(|f| (f.value.name.clone(), f.origin.clone()))
        .collect();
    assert_eq!(
        applied,
        [
            ("proxy".into(), Origin::Folder { path: "lab".into() }),
            ("gui".into(), Origin::Host)
        ]
    );
    // A fresh open reads what was written.
    assert_eq!(
        Workspace::open(workspace.root())
            .unwrap()
            .host(&id)
            .unwrap()
            .settings
            .forwards,
        [ForwardSetting::new("gui", "L 8443:10.0.0.1:443")]
    );

    // Changed, and the inherited one turned off here.
    save(
        &mut workspace,
        vec![
            ForwardSetting::new("gui", "L 9443:10.0.0.1:443"),
            ForwardSetting::new("proxy", "off"),
        ],
    )
    .unwrap();
    let specs: Vec<String> = workspace
        .resolve_host(&id)
        .unwrap()
        .port_forwards()
        .iter()
        .map(|f| f.spec())
        .collect();
    assert_eq!(specs, ["L 9443:10.0.0.1:443"]);

    // A forward the format cannot hold is refused, and the file kept.
    let before = fs::read_to_string(&file).unwrap();
    for (forward, says) in [
        (
            ForwardSetting::new("gui", "L 8443:10.0.0.1:0"),
            "1 to 65535",
        ),
        (
            ForwardSetting::new("gui", "L 8443:a/b:443"),
            "not a host name",
        ),
        (ForwardSetting::new("gui", "D *:1080"), "every address"),
        (ForwardSetting::new("a\tb", "D 1080"), "control character"),
    ] {
        let error = save(&mut workspace, vec![forward.clone()])
            .unwrap_err()
            .to_string();
        assert!(error.contains(says), "{forward:?}: {error}");
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), before);

    // Removed: the key goes, the folder's comes back.
    save(&mut workspace, Vec::new()).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("forwards"), "{text}");
    let specs: Vec<String> = workspace
        .resolve_host(&id)
        .unwrap()
        .port_forwards()
        .iter()
        .map(|f| f.spec())
        .collect();
    assert_eq!(specs, ["D 1080"]);
}
