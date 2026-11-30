//! A server that misbehaves in the key exchange (#98, russh 0.65.3's fix
//! of GHSA-66vf-xq4p-pg7q): its host key, or the hash of its signature, is
//! not of the algorithm the two sides negotiated. The client must refuse it
//! before asking the user to trust anything: a key of another type, or a
//! SHA-1 signature where SHA-2 was agreed, is a downgrade.
//!
//! The server is written here by hand, up to the key exchange's reply
//! (nothing after it is encrypted): curve25519-sha256 (RFC 8731), the
//! exchange hash of RFC 4253 §8. A control case, signed as it should be,
//! shows the exchange is right: there the client asks about the key.

mod support;

use std::time::Duration;

use curve25519_dalek::montgomery::MontgomeryPoint;
use enodix_core::session::{CloseReason, OpenError, SessionEvent, SessionTarget, TerminalSize};
use russh::keys::ssh_encoding::Encode;
use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::ssh_key::Signature;
use russh::keys::{HashAlg, PrivateKey};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const SERVER_VERSION: &str = "SSH-2.0-Hostile";
const KEXINIT: u8 = 20;
const KEX_ECDH_INIT: u8 = 30;
const KEX_ECDH_REPLY: u8 = 31;

/// What the server presents and how it signs the exchange.
struct Hostile {
    /// The host key algorithms it offers (the client picks among them).
    offers: &'static str,
    /// The key it presents and signs with.
    key: PrivateKey,
    /// For an RSA key, the hash of its signature (`None`: SHA-1, ssh-rsa).
    rsa_hash: Option<Option<HashAlg>>,
}

/// An Ed25519 host key (from a fixed seed: no key generation in a test).
fn ed25519_key() -> PrivateKey {
    PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]))
}

/// The tests' RSA key (a fixture).
fn rsa_key() -> PrivateKey {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/keys/rsa_client"
    );
    PrivateKey::read_openssh_file(std::path::Path::new(path)).unwrap()
}

/// What the client did: asked about a host key, or closed (and why); and
/// whether it accepted the key exchange (it sends `NEWKEYS` once the
/// server's signature has been checked).
#[derive(Debug)]
struct Outcome {
    session: Session,
    accepted_exchange: bool,
}

#[derive(Debug)]
enum Session {
    AskedAboutKey,
    Closed(CloseReason),
}

const NEWKEYS: u8 = 21;

/// Serves one connection the way `hostile` says, and opens a session to it.
async fn connect_to(hostile: Hostile) -> Outcome {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        // The client's end may go as soon as it has refused.
        serve(socket, hostile).await.unwrap_or(None)
    });
    let manager = support::manager();
    let (_id, mut events) = manager.open(
        SessionTarget::Ssh(support::target_at("127.0.0.1", port)),
        SIZE,
    );
    let session = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.next().await {
                Some(SessionEvent::HostKey(_)) => return Session::AskedAboutKey,
                Some(SessionEvent::State(enodix_core::session::SessionState::Closed(reason))) => {
                    return Session::Closed(reason)
                }
                Some(_) => {}
                None => panic!("the session's events ended"),
            }
        }
    })
    .await
    .expect("the client neither asked nor closed");
    let next = tokio::time::timeout(Duration::from_secs(20), server)
        .await
        .expect("the server did not end")
        .unwrap();
    Outcome {
        session,
        accepted_exchange: next == Some(NEWKEYS),
    }
}

/// Serves the key exchange; returns the type of the client's next packet
/// after the server's reply, if it sent one.
async fn serve(socket: tokio::net::TcpStream, hostile: Hostile) -> std::io::Result<Option<u8>> {
    let (read, mut write) = socket.into_split();
    let mut read = BufReader::new(read);
    write
        .write_all(format!("{SERVER_VERSION}\r\n").as_bytes())
        .await?;
    let mut client_version = String::new();
    read.read_line(&mut client_version).await?;
    let client_version = client_version.trim_end().to_owned();

    let client_kexinit = read_packet(&mut read).await?;
    assert_eq!(client_kexinit[0], KEXINIT);
    let server_kexinit = kexinit(hostile.offers);
    write_packet(&mut write, &server_kexinit).await?;

    let init = read_packet(&mut read).await?;
    assert_eq!(init[0], KEX_ECDH_INIT);
    let client_public: [u8; 32] = read_string(&init[1..]).try_into().unwrap();
    let secret = [0x42; 32];
    let server_public = MontgomeryPoint::mul_base_clamped(secret).to_bytes();
    let shared = MontgomeryPoint(client_public)
        .mul_clamped(secret)
        .to_bytes();

    let host_key = hostile.key.public_key().to_bytes().unwrap();
    let mut hashed = Vec::new();
    for part in [
        client_version.as_bytes(),
        SERVER_VERSION.as_bytes(),
        &client_kexinit,
        &server_kexinit,
        &host_key,
        &client_public,
        &server_public,
    ] {
        put_string(&mut hashed, part);
    }
    put_mpint(&mut hashed, &shared);
    let exchange_hash = Sha256::digest(&hashed);

    let signature: Signature = match (hostile.rsa_hash, hostile.key.key_data()) {
        (Some(hash), KeypairData::Rsa(keypair)) => {
            signature::Signer::try_sign(&(keypair, hash), exchange_hash.as_slice()).unwrap()
        }
        _ => signature::Signer::try_sign(&hostile.key, exchange_hash.as_slice()).unwrap(),
    };
    let mut signature_blob = Vec::new();
    signature.encode(&mut signature_blob).unwrap();

    let mut reply = vec![KEX_ECDH_REPLY];
    put_string(&mut reply, &host_key);
    put_string(&mut reply, &server_public);
    put_string(&mut reply, &signature_blob);
    write_packet(&mut write, &reply).await?;
    // The client gives up, or, accepting the exchange, sends NEWKEYS.
    Ok(read_packet(&mut read).await.ok().map(|packet| packet[0]))
}

/// The server's KEXINIT: curve25519-sha256 only, `host_keys` for the host
/// key, and one of each else the client supports.
fn kexinit(host_keys: &str) -> Vec<u8> {
    let mut payload = vec![KEXINIT];
    payload.extend_from_slice(&[0x5a; 16]);
    for list in [
        "curve25519-sha256",
        host_keys,
        "chacha20-poly1305@openssh.com",
        "chacha20-poly1305@openssh.com",
        "hmac-sha2-256",
        "hmac-sha2-256",
        "none",
        "none",
        "",
        "",
    ] {
        put_string(&mut payload, list.as_bytes());
    }
    payload.push(0);
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload
}

fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// `bytes` as an unsigned big-endian number, in SSH's mpint form.
fn put_mpint(out: &mut Vec<u8>, bytes: &[u8]) {
    let trimmed: Vec<u8> = bytes.iter().copied().skip_while(|&b| b == 0).collect();
    let mut number = Vec::new();
    if trimmed.first().is_some_and(|&b| b & 0x80 != 0) {
        number.push(0);
    }
    number.extend_from_slice(&trimmed);
    put_string(out, &number);
}

fn read_string(bytes: &[u8]) -> Vec<u8> {
    let len = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    bytes[4..4 + len].to_vec()
}

/// One unencrypted packet's payload.
async fn read_packet(read: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<Vec<u8>> {
    let mut length = [0; 4];
    read.read_exact(&mut length).await?;
    let mut packet = vec![0; u32::from_be_bytes(length) as usize];
    read.read_exact(&mut packet).await?;
    let padding = packet[0] as usize;
    Ok(packet[1..packet.len() - padding].to_vec())
}

async fn write_packet(
    write: &mut (impl AsyncWriteExt + Unpin),
    payload: &[u8],
) -> std::io::Result<()> {
    // The whole packet a multiple of 8, with at least 4 bytes of padding.
    let mut padding = 8 - (5 + payload.len()) % 8;
    if padding < 4 {
        padding += 8;
    }
    let mut packet = Vec::new();
    packet.extend_from_slice(&((1 + payload.len() + padding) as u32).to_be_bytes());
    packet.push(padding as u8);
    packet.extend_from_slice(payload);
    packet.extend(std::iter::repeat_n(0, padding));
    write.write_all(&packet).await
}

/// The control: an Ed25519 key, offered and used as negotiated. The client
/// accepts the exchange (its signature checks out), so the exchange above
/// is computed right.
#[tokio::test]
async fn a_server_signing_as_negotiated_is_accepted() {
    let outcome = connect_to(Hostile {
        offers: "ssh-ed25519",
        key: ed25519_key(),
        rsa_hash: None,
    })
    .await;
    assert!(outcome.accepted_exchange, "{outcome:?}");
}

/// Ed25519 negotiated, an RSA key presented and the exchange signed with
/// it: refused before any question (0.65.1 accepted the exchange: it sent
/// `NEWKEYS`).
#[tokio::test]
async fn a_host_key_of_another_type_than_negotiated_is_refused() {
    let outcome = connect_to(Hostile {
        offers: "ssh-ed25519",
        key: rsa_key(),
        rsa_hash: Some(Some(HashAlg::Sha512)),
    })
    .await;
    refused(&outcome);
}

/// rsa-sha2-512 negotiated (no legacy algorithms), the exchange signed with
/// SHA-1 (ssh-rsa): refused before any question, as SHA-1 was not agreed.
#[tokio::test]
async fn a_sha1_signature_where_sha2_was_negotiated_is_refused() {
    let outcome = connect_to(Hostile {
        offers: "rsa-sha2-512",
        key: rsa_key(),
        rsa_hash: Some(None),
    })
    .await;
    refused(&outcome);
}

/// The same with SHA-2, as negotiated: the client accepts the exchange, so
/// it is the hash that the case above refuses.
#[tokio::test]
async fn an_rsa_signature_as_negotiated_is_accepted() {
    let outcome = connect_to(Hostile {
        offers: "rsa-sha2-512",
        key: rsa_key(),
        rsa_hash: Some(Some(HashAlg::Sha512)),
    })
    .await;
    assert!(outcome.accepted_exchange, "{outcome:?}");
}

/// Refused in the key exchange: no question asked, no NEWKEYS sent, and
/// the refusal said as a host-key problem that can mean someone in the
/// middle, not as a broken device ("Wrong server signature", #234's
/// review).
fn refused(outcome: &Outcome) {
    assert!(!outcome.accepted_exchange, "{outcome:?}");
    match &outcome.session {
        Session::Closed(CloseReason::Failed(error @ OpenError::HostKeySignature)) => {
            let said = error.to_string();
            assert!(said.contains("host key"), "{said}");
            assert!(said.contains("not valid"), "{said}");
            assert!(said.contains("not of the algorithm agreed"), "{said}");
            assert!(said.contains("someone in the middle"), "{said}");
            assert!(!said.contains("Wrong server signature"), "{said}");
            let advice = error.advice().expect("advice for a host-key signature");
            assert!(advice.contains("Legacy crypto"), "{advice}");
            assert!(!error.allows_auto_reconnect());
        }
        other => panic!("expected a host-key signature refusal, got {other:?}"),
    }
}
