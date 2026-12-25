//! Diffie-Hellman group exchange (#83): the group sizes a session asks for,
//! and what it says when the device sends a group it refuses. With the
//! legacy-crypto switch on it takes 2048-bit groups (the SSH library's
//! floor) and prefers a moderate size; a smaller group is refused with a
//! failure that names the size and what would help.
//!
//! A device that sends too small a group and also offers a fixed one the
//! session takes is connected to once more without the group exchange
//! (#130), offered nothing it was not offered before.

mod support;

use enodix_core::files::FileConnection;
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    offered_algorithms, AlgorithmKind, CloseReason, HostKeyDecision, JumpHost,
    NegotiatedAlgorithms, NegotiationFailure, OpenError, SessionManager, SessionState,
    SessionTarget, SshTarget, TerminalSize,
};
use russh::kex::dh::groups::{DhGroup, DH_GROUP1, DH_GROUP14};
use russh::{kex, Preferred};
use support::algorithms::{FakeDevice, Offer};
use support::{
    known_hosts, manager, next_algorithms, next_host_key_question, next_state, output_ending_with,
    GroupSizes, TestSshServer, PROMPT, WAIT,
};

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

async fn negotiation_fails(target: SshTarget) -> Box<NegotiationFailure> {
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
    let version = failure.version.as_deref().unwrap();
    assert!(version.starts_with("SSH-2.0-"), "{version}");
    assert!(!failure.legacy_crypto_would_help());
    let message = OpenError::Negotiation(failure).to_string();
    assert!(
        message.contains("legacy crypto would not help"),
        "{message}"
    );
}

// ---- Once more, without the group exchange (#130) ----

const GEX_SHA256: &str = "diffie-hellman-group-exchange-sha256";
const GEX_SHA1: &str = "diffie-hellman-group-exchange-sha1";
const GROUP14_SHA256: &str = "diffie-hellman-group14-sha256";
const GROUP14_SHA1: &str = "diffie-hellman-group14-sha1";
const GROUP1_SHA1: &str = "diffie-hellman-group1-sha1";

/// A device that sends `group` in a group exchange, and also offers the
/// `fixed` groups.
async fn device_with_fixed_groups(group: DhGroup, fixed: &[kex::Name]) -> TestSshServer {
    let mut exchanges = vec![kex::DH_GEX_SHA256, kex::DH_GEX_SHA1];
    exchanges.extend_from_slice(fixed);
    let server = TestSshServer::start_with_algorithms(Preferred {
        kex: exchanges.into(),
        ..Preferred::default()
    })
    .await;
    server.quirks().send_group(group);
    server
}

/// Connects, and gives what the device's connection agreed on.
async fn agreed(target: SshTarget) -> NegotiatedAlgorithms {
    let (_manager, mut events) = open(target).await;
    let mut algorithms = next_algorithms(&mut events).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    algorithms.pop().unwrap()
}

/// The two offers `server` got: the second is the first without `left_out`,
/// in the same order and with nothing added.
fn offered_less(server: &TestSshServer, left_out: &[&str]) {
    let offers = server.client_offers();
    let [first, second] = &offers[..] else {
        panic!("expected two connections, got {offers:?}");
    };
    let mut expected = first.clone();
    for name in left_out {
        assert!(first.kex.iter().any(|offered| offered == name), "{name}");
    }
    expected
        .kex
        .retain(|name| !left_out.contains(&name.as_str()));
    assert_eq!(second, &expected);
}

#[tokio::test]
async fn a_device_with_a_small_group_is_reached_with_the_fixed_one_it_also_offers() {
    let server = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G14_SHA1, kex::DH_G1_SHA1]).await;

    let algorithms = agreed(target(server.port(), true)).await;

    assert_eq!(algorithms.key_exchange, GROUP14_SHA1);
    assert_eq!(algorithms.legacy, [GROUP14_SHA1], "marked as outdated");
    // The fixed 1024-bit group is as small as the one refused.
    offered_less(&server, &[GEX_SHA256, GEX_SHA1, GROUP1_SHA1]);
    assert_eq!(server.quirks().password_attempts(), 1, "one login");
    assert_eq!(server.logins(), 1);
}

/// With the switch off as well, and then with modern algorithms alone.
#[tokio::test]
async fn with_legacy_crypto_off_only_a_modern_fixed_group_is_used_instead() {
    let modern = device_with_fixed_groups(
        DH_GROUP14,
        &[kex::DH_G14_SHA256, kex::DH_G14_SHA1, kex::DH_G1_SHA1],
    )
    .await;

    let algorithms = agreed(target(modern.port(), false)).await;

    assert_eq!(algorithms.key_exchange, GROUP14_SHA256);
    assert!(algorithms.legacy.is_empty(), "{algorithms:?}");
    offered_less(&modern, &[GEX_SHA256]);
    let allowed = offered_algorithms(false).key_exchange;
    for name in &modern.client_offer().unwrap().kex {
        let is_extension = name.starts_with("ext-info-") || name.starts_with("kex-strict-");
        assert!(is_extension || allowed.contains(name), "{name}");
    }

    // One it would take only with the switch on is not tried: it says so.
    let old = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G14_SHA1]).await;
    let failure = negotiation_fails(target(old.port(), false)).await;
    assert_eq!(old.connections(), 1);
    assert_eq!(failure.refused_group_size, Some(1024));
    assert!(failure.legacy_crypto_would_help());
    let message = failure.to_string();
    assert!(
        message.contains(
            "turning on legacy crypto for this host would help (it connects with \
             diffie-hellman-group14-sha1 instead)"
        ),
        "{message}"
    );
}

#[tokio::test]
async fn a_small_group_beside_a_fixed_one_as_small_stays_refused() {
    let server = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G1_SHA1]).await;

    let failure = negotiation_fails(target(server.port(), true)).await;

    assert_eq!(failure.refused_group_size, Some(1024));
    assert_eq!(
        failure.unsupported_even_with_legacy_crypto(),
        Some(AlgorithmKind::KeyExchange)
    );
    assert_eq!(server.connections(), 1, "not tried again");
    assert_eq!(server.quirks().password_attempts(), 0);
}

/// A device that answers a fixed group with a small one again is given up.
#[tokio::test]
async fn it_is_tried_once_more_and_no_further() {
    let device = FakeDevice::start_sending_small_groups(Offer {
        kex: vec![GEX_SHA256.into(), GROUP14_SHA1.into()],
        host_key: vec!["ssh-ed25519".into()],
        cipher: vec!["aes128-ctr".into()],
        mac: vec!["hmac-sha2-256".into()],
    })
    .await;

    let (_manager, mut events) = open(target(device.port(), true)).await;

    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::Protocol(_))) => {}
        other => panic!("expected a broken key exchange, got {other:?}"),
    }
    assert_eq!(device.connections(), 2);
}

/// The host key is looked at on the second connection alone.
#[tokio::test]
async fn the_host_key_is_asked_about_once() {
    let server = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G14_SHA1]).await;
    let manager = SessionManager::new(KnownHosts::in_memory());
    let target = SessionTarget::Ssh(target(server.port(), true));
    let (id, mut events) = manager.open(target, SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    next_host_key_question(&mut events).await;
    assert_eq!(server.connections(), 2);
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();

    // Another question would end this.
    next_algorithms(&mut events).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
}

/// Every hop does it, and a file connection too, which then stays open.
#[tokio::test]
async fn a_jump_host_and_a_file_connection_s_device_are_reached_so_too() {
    let bastion = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G14_SHA1]).await;
    let device = device_with_fixed_groups(DH_GROUP1, &[kex::DH_G14_SHA1]).await;
    let folder = tempfile::TempDir::new().unwrap();
    device.serve_sftp(folder.path());
    let hop = target(bastion.port(), true);
    let mut target = target(device.port(), true);
    target.jump_hosts = vec![JumpHost {
        name: "bastion".into(),
        host: hop.host,
        port: hop.port,
        username: hop.username,
        auth: hop.auth,
        legacy_crypto: true,
        connect_timeout: hop.connect_timeout,
        owner: None,
    }];

    let connection =
        tokio::time::timeout(WAIT, FileConnection::open_unattended(target, known_hosts()))
            .await
            .expect("in time")
            .expect("the file connection opened");
    let sftp = connection.start_sftp().await.unwrap();
    sftp.home().await.unwrap();

    let exchanges: Vec<&str> = connection
        .algorithms()
        .iter()
        .map(|hop| hop.key_exchange.as_str())
        .collect();
    assert_eq!(exchanges, [GROUP14_SHA1, GROUP14_SHA1]);
    assert_eq!((bastion.logins(), device.logins()), (1, 1));
    assert_eq!((bastion.connections(), device.connections()), (2, 2));
}
