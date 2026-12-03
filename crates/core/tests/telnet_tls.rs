//! Telnet over TLS (#133) against the in-process telnet device served over
//! TLS (`support::telnet`, certificates from `support::tls`): a chain to a
//! named CA file, a certificate for another name, a self-signed one the
//! user trusts (once, for good) or not, a changed one, a CA file that
//! trusts only its own authorities, a device that speaks only TLS 1.1, a
//! plain telnet port, and the way through a jump host. Observed as a user
//! would: the question asked, the state reached, the reason given, and
//! whether the device ever finished a handshake.

mod support;

use std::fs;
use std::time::Duration;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::known_hosts::{CertificateFingerprint, KnownHosts, CERTIFICATES_FILE_NAME};
use enodix_core::session::{
    CloseReason, HostKeyDecision, OpenError, SessionEvents, SessionId, SessionManager,
    SessionState, SessionTarget, TelnetTarget, TelnetTls, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use support::raw::RawDevice;
use support::telnet::{TestTelnetServer, USERNAME_PROMPT};
use support::tls::{
    self_signed, self_signed_expired, tls_1_1_server_hello, Authority, DEVICE_NAMES,
};
use support::{next_host_key_question, next_state, output_ending_with, TestSshServer};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

/// A workspace made of `files` (relative path, text), and its folder.
fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("tls");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

/// The target the workspace's host `id` connects with.
fn target(workspace: &Workspace, id: &str) -> TelnetTarget {
    Profiles::new(&MemoryStore::new(), workspace)
        .telnet_target(&HostId::new(id))
        .unwrap()
}

/// A target for `server` over TLS, checked against `ca_file` if given.
fn tls_target(server: &TestTelnetServer, ca_file: Option<&std::path::Path>) -> TelnetTarget {
    TelnetTarget {
        tls: Some(TelnetTls {
            ca_file: ca_file.map(std::path::Path::to_path_buf),
        }),
        ..server.target()
    }
}

/// A manager whose trusted keys and certificates are its own.
fn manager() -> (SessionManager, KnownHosts) {
    let known_hosts = KnownHosts::in_memory();
    (SessionManager::new(known_hosts.clone()), known_hosts)
}

fn open(manager: &SessionManager, target: TelnetTarget) -> (SessionId, SessionEvents) {
    manager.open(SessionTarget::Telnet(target), SIZE)
}

/// Opens a session that connects without a question, up to the device's
/// first login question.
async fn connected(manager: &SessionManager, target: TelnetTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = open(manager, target);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    (id, events)
}

/// Opens a session that fails without a question; the reason.
async fn refused(manager: &SessionManager, target: TelnetTarget) -> OpenError {
    let (_id, mut events) = open(manager, target);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn close(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.close(id).unwrap();
    assert_eq!(
        next_state(events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );
}

#[tokio::test]
async fn a_chain_to_the_ca_file_connects_and_logs_in_with_the_name_checked() {
    let root = Authority::new("enodix test root");
    let intermediate = root.intermediate("enodix test intermediate");
    let device = intermediate.device(&DEVICE_NAMES, &[&intermediate]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (_temp, workspace) = workspace(&[(
        "console.yaml",
        format!(
            "address: 127.0.0.1\nport: {}\nprotocol: telnet\ntelnet_tls: true\ntls_ca_file: certs/root.pem\n",
            server.port()
        ),
    )]);
    root.write_to(&{
        let folder = workspace.root().join("certs");
        fs::create_dir_all(&folder).unwrap();
        folder.join("root.pem")
    });

    let target = target(&workspace, "console.yaml");
    // The CA file is read from the workspace folder.
    assert_eq!(
        target.tls,
        Some(TelnetTls {
            ca_file: Some(workspace.root().join("certs/root.pem"))
        })
    );
    let (manager, _) = manager();
    let (id, mut events) = connected(&manager, target).await;
    assert!(
        manager.encrypted(id).unwrap(),
        "telnet over TLS is encrypted"
    );
    assert_eq!(server.handshakes(), 1);
    close(&manager, id, &mut events).await;
}

#[test]
fn telnet_over_tls_defaults_to_port_992_and_a_raw_host_never_uses_it() {
    let (_temp, workspace) = workspace(&[
        ("_folder.yaml", "telnet_tls: true\n".into()),
        (
            "console.yaml",
            "address: 192.0.2.1\nprotocol: telnet\n".into(),
        ),
        (
            "plain.yaml",
            "address: 192.0.2.2\nprotocol: telnet\ntelnet_tls: false\n".into(),
        ),
        (
            "raw.yaml",
            "address: 192.0.2.3\nprotocol: raw\nport: 7001\n".into(),
        ),
    ]);
    let console = target(&workspace, "console.yaml");
    assert_eq!(console.port, 992);
    assert_eq!(console.tls, Some(TelnetTls { ca_file: None }));
    let plain = target(&workspace, "plain.yaml");
    assert_eq!((plain.port, plain.tls), (23, None));
    let raw = Profiles::new(&MemoryStore::new(), &workspace)
        .raw_target(&HostId::new("raw.yaml"))
        .unwrap();
    assert_eq!(raw.tls, None);
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused_without_a_question() {
    let root = Authority::new("enodix test root");
    let device = root.device(&["device.example"], &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);

    let (manager, _) = manager();
    let error = refused(&manager, tls_target(&server, Some(&ca_file))).await;
    assert_eq!(
        error,
        OpenError::Tls(format!(
            "the device's certificate is not valid (it is for device.example, not 127.0.0.1), checked against the CA file {}",
            ca_file.display()
        ))
    );
    assert_eq!(server.handshakes(), 0);
}

#[tokio::test]
async fn a_self_signed_certificate_is_asked_about_and_cancel_refuses_it() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, known_hosts) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(
        (question.host.as_str(), question.port),
        ("127.0.0.1", server.port())
    );
    assert_eq!(question.key.algorithm, "TLS certificate");
    assert_eq!(question.key.fingerprint, device.fingerprint());
    assert!(question.stored.is_empty());
    assert_eq!(
        question.tls.as_deref(),
        Some(
            "it is self-signed, or signed by a certificate authority this computer does not trust"
        )
    );
    // Nothing of telnet went over the refused handshake.
    assert_eq!(server.handshakes(), 0);

    manager
        .decide_host_key(id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::CertificateNotTrusted))
    );
    assert_eq!(server.handshakes(), 0);
    assert_eq!(
        known_hosts
            .trusted_certificate("127.0.0.1", server.port())
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_remembered_certificate_connects_again_without_a_question() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, known_hosts) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    assert_eq!(server.handshakes(), 1);
    assert_eq!(
        known_hosts
            .trusted_certificate("127.0.0.1", server.port())
            .unwrap(),
        CertificateFingerprint::parse(&device.fingerprint())
    );
    close(&manager, id, &mut events).await;

    let (id, mut events) = connected(&manager, tls_target(&server, None)).await;
    assert_eq!(server.handshakes(), 2);
    close(&manager, id, &mut events).await;
}

/// A console server's self-signed certificate that expired: the question
/// says so, and the certificate trusted stands as it is, as a host key
/// does, whatever its dates.
#[tokio::test]
async fn an_expired_self_signed_certificate_is_asked_about_with_its_date() {
    let device = self_signed_expired(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, _) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(
        question.tls.as_deref(),
        Some(
            "it is self-signed, or signed by a certificate authority this computer does not \
             trust; also, it expired on 2020-01-01"
        )
    );
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    close(&manager, id, &mut events).await;
    let (id, mut events) = connected(&manager, tls_target(&server, None)).await;
    close(&manager, id, &mut events).await;
}

#[tokio::test]
async fn a_certificate_trusted_once_is_asked_about_next_time() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, known_hosts) = manager();

    for _ in 0..2 {
        let (id, mut events) = open(&manager, tls_target(&server, None));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        let question = next_host_key_question(&mut events).await;
        assert_eq!(question.key.fingerprint, device.fingerprint());
        manager
            .decide_host_key(id, HostKeyDecision::TrustOnce)
            .unwrap();
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, USERNAME_PROMPT).await;
        close(&manager, id, &mut events).await;
    }
    assert_eq!(server.handshakes(), 2);
    assert_eq!(
        known_hosts
            .trusted_certificate("127.0.0.1", server.port())
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_changed_certificate_is_refused_without_a_question() {
    let before = self_signed(&DEVICE_NAMES);
    let now = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(now.acceptor()).await;
    let (manager, known_hosts) = manager();
    known_hosts
        .remember_certificate(
            "127.0.0.1",
            server.port(),
            &CertificateFingerprint::parse(&before.fingerprint()).unwrap(),
        )
        .unwrap();

    let error = refused(&manager, tls_target(&server, None)).await;
    assert_eq!(
        error,
        OpenError::CertificateChanged {
            host: "127.0.0.1".into(),
            port: server.port(),
            stored: before.fingerprint(),
            presented: now.fingerprint(),
        }
    );
    let advice = error.advice().unwrap();
    assert!(
        advice.contains(&format!("[127.0.0.1]:{}", server.port()))
            && advice.contains(CERTIFICATES_FILE_NAME),
        "{advice}"
    );
    assert_eq!(server.handshakes(), 0);
}

#[tokio::test]
async fn a_ca_file_trusts_only_its_own_authorities() {
    let named = Authority::new("the authority named");
    let other = Authority::new("another authority");
    let device = other.device(&DEVICE_NAMES, &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("named.pem");
    named.write_to(&ca_file);
    // Not even a certificate the user trusted before counts then.
    let (manager, known_hosts) = manager();
    known_hosts
        .remember_certificate(
            "127.0.0.1",
            server.port(),
            &CertificateFingerprint::parse(&device.fingerprint()).unwrap(),
        )
        .unwrap();

    let error = refused(&manager, tls_target(&server, Some(&ca_file))).await;
    assert_eq!(
        error,
        OpenError::Tls(format!(
            "the device's certificate is not valid (it is signed by a certificate authority that is not trusted), checked against the CA file {}",
            ca_file.display()
        ))
    );
    assert_eq!(server.handshakes(), 0);
}

#[tokio::test]
async fn a_ca_file_that_cannot_be_read_is_reported() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let (manager, _) = manager();

    let missing = temp.path().join("missing.pem");
    let error = refused(&manager, tls_target(&server, Some(&missing))).await;
    let OpenError::Tls(reason) = error else {
        panic!("expected a TLS failure, got {error:?}");
    };
    assert!(
        reason.starts_with(&format!("cannot use the CA file {}: ", missing.display())),
        "{reason}"
    );

    let empty = temp.path().join("empty.pem");
    fs::write(&empty, "not a certificate\n").unwrap();
    assert_eq!(
        refused(&manager, tls_target(&server, Some(&empty))).await,
        OpenError::Tls(format!(
            "cannot use the CA file {}: it holds no certificate that can be read",
            empty.display()
        ))
    );
    assert_eq!(server.handshakes(), 0);
}

#[tokio::test]
async fn a_device_that_speaks_only_tls_1_1_is_refused() {
    let device = RawDevice::sending(vec![(Duration::ZERO, tls_1_1_server_hello())]).await;
    let (manager, _) = manager();
    let target = TelnetTarget {
        tls: Some(TelnetTls::default()),
        ..device.telnet_target()
    };
    assert_eq!(
        refused(&manager, target).await,
        OpenError::Tls(
            "the device does not offer TLS 1.2 or newer, and older versions are refused".into()
        )
    );
}

#[tokio::test]
async fn a_plain_telnet_port_is_not_taken_for_tls() {
    let server = TestTelnetServer::start().await;
    let (manager, _) = manager();
    let error = refused(&manager, tls_target(&server, None)).await;
    let OpenError::Tls(reason) = error else {
        panic!("expected a TLS failure, got {error:?}");
    };
    assert!(
        reason.starts_with("the device does not answer in TLS (a plain telnet port?)"),
        "{reason}"
    );
}

/// Through a jump host, TLS runs inside the channel to the device, and the
/// name checked is the device's (`localhost`), not the jump host's
/// (`127.0.0.1`).
#[tokio::test]
async fn tls_goes_through_a_jump_host_with_the_device_name_checked() {
    let root = Authority::new("enodix test root");
    let device = root.device(&["localhost"], &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let bastion = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[
        (
            "bastion.yaml",
            format!(
                "address: 127.0.0.1\nport: {}\nprotocol: ssh\ncredential_profile: bastion\n",
                bastion.port()
            ),
        ),
        (
            "console.yaml",
            format!(
                "address: localhost\nport: {}\nprotocol: telnet\ntelnet_tls: true\ntls_ca_file: root.pem\njump_host: bastion.yaml\n",
                server.port()
            ),
        ),
    ]);
    root.write_to(&workspace.root().join("root.pem"));
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "bastion".into(),
                username: support::USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: support::PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let target = Profiles::new(&store, &workspace)
        .telnet_target(&HostId::new("console.yaml"))
        .unwrap();
    assert_eq!(target.jump_hosts.len(), 1);

    // The bastion's host key is trusted as every test server's is.
    let manager = support::manager();
    let (id, mut events) = connected(&manager, target).await;
    assert_eq!(bastion.forwarded(), 1);
    assert_eq!(server.handshakes(), 1);
    assert!(manager.encrypted(id).unwrap());
    close(&manager, id, &mut events).await;
}

#[test]
fn remembered_certificates_are_kept_in_their_own_file() {
    let temp = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(temp.path());
    let first = CertificateFingerprint::of(b"first certificate");
    let second = CertificateFingerprint::of(b"second certificate");
    known_hosts
        .remember_certificate("Console1.Lab", 992, &first)
        .unwrap();
    known_hosts
        .remember_certificate("other", 2001, &first)
        .unwrap();
    // Trusting another one for the same host and port replaces it.
    known_hosts
        .remember_certificate("console1.lab", 992, &second)
        .unwrap();

    let file = temp.path().join(CERTIFICATES_FILE_NAME);
    assert_eq!(known_hosts.certificates_file(), Some(file.clone()));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!("[other]:2001 {first}\n[console1.lab]:992 {second}\n")
    );
    // OpenSSH's file is left alone.
    assert!(!temp.path().join("known_hosts").exists());
    // Another copy of the app reads them.
    let again = KnownHosts::in_data_folder(temp.path());
    assert_eq!(
        again.trusted_certificate("CONSOLE1.lab", 992).unwrap(),
        Some(second)
    );
    assert_eq!(again.trusted_certificate("console1.lab", 23).unwrap(), None);

    // A line that cannot be read fails the check rather than hiding a
    // changed certificate.
    fs::write(&file, "# kept\n[console1.lab]:992 SHA256:not-a-hash\n").unwrap();
    assert!(again.trusted_certificate("console1.lab", 992).is_err());
}
