//! Diffie-Hellman group exchange (#83): the group sizes a session asks for,
//! and what it says when the device sends a group it refuses. With the
//! legacy-crypto switch on it takes 2048-bit groups (the SSH library's
//! floor) and prefers a moderate size; a smaller group is refused with a
//! failure that names the size and what would help.

mod support;

use enodix_core::session::{
    AlgorithmKind, CloseReason, NegotiationFailure, OpenError, SessionManager, SessionState,
    SessionTarget, SshTarget, TerminalSize,
};
use russh::kex::dh::groups::{DhGroup, DH_GROUP1, DH_GROUP14};
use russh::{kex, Preferred};
use support::{manager, next_state, output_ending_with, GroupSizes, TestSshServer, PROMPT};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A device that does only the group exchange and sends `group` whatever
/// size is asked for. `legacy` adds the SHA-1 exchange, as old devices
/// offer.
async fn device_with_group(group: DhGroup, legacy: bool) -> TestSshServer {
    let mut exchanges = vec![kex::DH_GEX_SHA256];
    if legacy {
        exchanges.push(kex::DH_GEX_SHA1);
    }
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: exchanges.into(),
        ..Preferred::default()
    })
    .await;
    server.quirks().send_group(group);
    server
}

fn target(port: u16, legacy_crypto: bool) -> SshTarget {
    SshTarget {
        port,
        legacy_crypto,
        ..support::target_at("127.0.0.1", 0)
    }
}

async fn open(target: SshTarget) -> (SessionManager, enodix_core::session::SessionEvents) {
    let manager = manager();
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (manager, events)
}

async fn connects(target: SshTarget) {
    let (_manager, mut events) = open(target).await;
    loop {
        match next_state(&mut events).await {
            SessionState::Connected => break,
            SessionState::Closed(reason) => panic!("expected to connect, got {reason:?}"),
            SessionState::Connecting => {}
        }
    }
    output_ending_with(&mut events, PROMPT).await;
}

async fn negotiation_fails(target: SshTarget) -> NegotiationFailure {
    let (_manager, mut events) = open(target).await;
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::Negotiation(failure))) => failure,
        other => panic!("expected a failed negotiation, got {other:?}"),
    }
}

#[tokio::test]
async fn with_legacy_crypto_on_a_2048_bit_group_is_taken() {
    let server = device_with_group(DH_GROUP14, true).await;

    connects(target(server.port(), true)).await;

    assert_eq!(
        server.quirks().asked_group_sizes(),
        Some(GroupSizes {
            min: 2048,
            preferred: 3072,
            max: 8192
        }),
        "the library's floor, and a moderate preferred size"
    );
}

#[tokio::test]
async fn with_legacy_crypto_off_the_sizes_stay_the_library_s() {
    // The server's own choice: 4096 bits.
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: vec![kex::DH_GEX_SHA256].into(),
        ..Preferred::default()
    })
    .await;

    connects(target(server.port(), false)).await;

    assert_eq!(
        server.quirks().asked_group_sizes(),
        Some(GroupSizes {
            min: 3072,
            preferred: 8192,
            max: 8192
        })
    );
}

#[tokio::test]
async fn with_legacy_crypto_off_a_2048_bit_group_says_the_switch_would_help() {
    let server = device_with_group(DH_GROUP14, false).await;

    let failure = negotiation_fails(target(server.port(), false)).await;

    assert_eq!(failure.kind, AlgorithmKind::KeyExchange);
    assert_eq!(failure.refused_group_size, Some(2048));
    assert!(failure.legacy_crypto_would_help());
    assert_eq!(failure.unsupported_even_with_legacy_crypto(), None);
    assert_eq!(
        failure.offered.key_exchange,
        ["diffie-hellman-group-exchange-sha256"]
    );
    let message = OpenError::Negotiation(failure).to_string();
    assert!(
        message.contains("the device sent a 2048-bit group"),
        "{message}"
    );
    assert!(message.contains("at least 3072 bits"), "{message}");
    assert!(
        message.contains("turning on legacy crypto for this host would help"),
        "{message}"
    );
}

#[tokio::test]
async fn a_1024_bit_group_is_refused_even_with_legacy_crypto_on() {
    let server = device_with_group(DH_GROUP1, true).await;

    let failure = negotiation_fails(target(server.port(), true)).await;

    assert_eq!(failure.kind, AlgorithmKind::KeyExchange);
    assert_eq!(failure.refused_group_size, Some(1024));
    assert!(!failure.legacy_crypto_would_help());
    // What the interface offers the system ssh client for.
    assert_eq!(
        failure.unsupported_even_with_legacy_crypto(),
        Some(AlgorithmKind::KeyExchange)
    );
    let message = OpenError::Negotiation(failure).to_string();
    assert!(
        message.contains("the device sent a 1024-bit group"),
        "{message}"
    );
    assert!(message.contains("at least 2048 bits"), "{message}");
    assert!(message.contains("even with legacy crypto on"), "{message}");

    // With the switch off, it would not help either.
    let failure = negotiation_fails(target(server.port(), false)).await;
    assert_eq!(failure.refused_group_size, Some(1024));
    assert!(!failure.legacy_crypto_would_help());
    let message = OpenError::Negotiation(failure).to_string();
    assert!(
        message.contains("legacy crypto would not help"),
        "{message}"
    );
}
