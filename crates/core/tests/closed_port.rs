//! The test support's "port nothing listens on" (#186): connections to it
//! are refused, and no one else can take it meanwhile, so a test that
//! expects a refused connection cannot be fooled by another test binding
//! the port it just released.

mod support;

use std::net::{TcpListener, TcpStream};

#[tokio::test]
async fn a_closed_port_refuses_connections() {
    let port = support::closed_port().await;
    let error = TcpStream::connect(("127.0.0.1", port)).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn a_closed_port_cannot_be_taken_by_another_listener() {
    let port = support::closed_port().await;
    let taken = TcpListener::bind(("127.0.0.1", port));
    assert_eq!(
        taken.unwrap_err().kind(),
        std::io::ErrorKind::AddrInUse,
        "the port was free to take"
    );
}

#[tokio::test]
async fn closed_ports_are_all_different() {
    let mut ports = Vec::new();
    for _ in 0..50 {
        ports.push(support::closed_port().await);
    }
    ports.sort_unstable();
    ports.dedup();
    assert_eq!(ports.len(), 50);
}
