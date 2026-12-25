//! For the tests that need a port where nobody answers.

/// A loopback port nothing listens on, and that nothing else can take: the
/// socket is bound and kept, never made to listen, so connections to it are
/// refused while the test runs (binding port 0 and dropping the listener
/// leaves the port free for another test to take, #186).
pub fn closed_port() -> u16 {
    use socket2::{Domain, Protocol, Socket, Type};
    static HELD: std::sync::Mutex<Vec<Socket>> = std::sync::Mutex::new(Vec::new());
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).unwrap();
    socket
        .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let port = socket.local_addr().unwrap().as_socket().unwrap().port();
    HELD.lock().unwrap().push(socket);
    port
}
