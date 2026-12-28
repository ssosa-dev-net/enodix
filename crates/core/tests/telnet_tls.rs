//! Telnet over TLS (#133) against the in-process telnet device served over
//! TLS (`support::telnet`, certificates from `support::tls`): a chain to a
//! named CA file, a certificate for another name, a self-signed one the
//! user trusts (once, for good) or not, a changed one, a CA file that
//! trusts only its own authorities and is asked about before it is used
//! (and again when it changes), a remembered certificate a CA file cannot
//! override, CA files on network shares or out of the workspace, a device
//! that speaks only TLS 1.1, a plain telnet port, and the way through a
//! jump host, the certificates and settings of old devices (#498), and
//! pastes into a device that is slow to read (#539).
//! Observed as a user would: the question asked, the state reached, the
//! reason given, and whether the device ever finished a handshake.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::approvals::{Approvals, CaFileKey};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, ProfileError, Profiles,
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
    handshake_failure_alert, self_signed, self_signed_expired, tls_1_1_server_hello, Authority,
    Identity, RsaDevice, StalledDevice, DEVICE_NAMES,
};
use support::{next_host_key_question, next_state, output_ending_with, TestSshServer, WAIT};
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

/// The approval of the CA file `file` as it is now.
fn approval(file: &Path) -> CaFileKey {
    CaFileKey {
        path: file.display().to_string(),
        sha256: CertificateFingerprint::of(&fs::read(file).unwrap()).to_string(),
    }
}

/// As [`manager`], with the CA files `files` approved as they are now.
fn manager_approving(files: &[&Path]) -> (SessionManager, KnownHosts, Approvals) {
    let approvals = Approvals::in_memory();
    for file in files {
        approvals.approve_ca_file(approval(file)).unwrap();
    }
    let known_hosts = KnownHosts::in_memory();
    let manager = SessionManager::new(known_hosts.clone()).with_approvals(approvals.clone());
    (manager, known_hosts, approvals)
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

async fn wait_until(done: impl Fn() -> bool, what: &str) {
    tokio::time::timeout(WAIT, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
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
    let ca_file = target.tls.clone().and_then(|tls| tls.ca_file).unwrap();
    let (manager, _, _) = manager_approving(&[&ca_file]);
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

#[test]
fn a_folder_file_that_cannot_be_read_keeps_tls_where_it_names_it() {
    // The marks a merge leaves behind.
    let merged = |setting: &str| format!("<<<<<<< HEAD\n{setting}\n=======\n>>>>>>> main\n");
    let hosts = [
        ("Site/r1.yaml", "address: 192.0.2.1\nprotocol: telnet\n"),
        (
            "Site/r2.yaml",
            "address: 192.0.2.2\nprotocol: telnet\ntelnet_tls: false\n",
        ),
    ];
    for (setting, tls) in [("telnet_tls: true", true), ("platform: ios", false)] {
        let hosts = hosts.map(|(file, text)| (file, text.to_string()));
        let (temp, mut workspace) = workspace(&hosts);
        let file = temp.path().join("tls/Site/_folder.yaml");
        fs::write(file, merged(setting)).unwrap();
        assert!(workspace.refresh().unwrap());
        assert_eq!(target(&workspace, "Site/r1.yaml").tls.is_some(), tls);
        assert_eq!(target(&workspace, "Site/r2.yaml").tls, None);
        let said = &workspace.problems()[0].message;
        assert_eq!(said.contains("inside TLS"), tls, "{said}");
    }
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused_without_a_question() {
    let root = Authority::new("enodix test root");
    let device = root.device(&["device.example"], &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);

    let (manager, _, _) = manager_approving(&[&ca_file]);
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

/// The names in a certificate no device is reached by are left out, not
/// shown as the library writes them (#498).
#[tokio::test]
async fn an_email_address_in_a_certificate_for_another_name_is_left_out() {
    let root = Authority::new("enodix test root");
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);
    let (manager, _, _) = manager_approving(&[&ca_file]);
    for (names, shown) in [
        (&["device.example"][..], "device.example"),
        (&[][..], "no name or address"),
    ] {
        let device = root.device_with_email(names, "admin@device.example");
        let server = TestTelnetServer::start_tls(device.acceptor()).await;
        assert_eq!(
            refused(&manager, tls_target(&server, Some(&ca_file))).await,
            OpenError::Tls(format!(
                "the device's certificate is not valid (it is for {shown}, not 127.0.0.1), checked against the CA file {}",
                ca_file.display()
            ))
        );
    }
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
    let (manager, _, _) = manager_approving(&[&ca_file]);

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

/// What a workspace names is read only as a file of a sensible size, and never
/// where a link leads to a network share.
#[cfg(unix)]
#[tokio::test]
async fn a_ca_file_that_is_no_plain_file_of_this_computer_is_refused() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let (manager, _) = manager();
    let shared = temp.path().join("shared");
    std::os::unix::fs::symlink("//server.invalid/share", &shared).unwrap();
    let big = temp.path().join("big.pem");
    fs::write(&big, vec![b'a'; 5 * 1024 * 1024]).unwrap();
    for (file, why) in [
        (shared.join("certs/ca.pem"), "network share"),
        ("/dev/zero".into(), "not a plain file"),
        (big, "larger than 4 MB"),
    ] {
        let error = refused(&manager, tls_target(&server, Some(&file))).await;
        assert!(error.to_string().contains(why), "{why}: {error}");
    }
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
            "the device does not offer TLS 1.2 or newer, and older versions are refused. Update \
             the device or its TLS settings, or use its SSH port if it has one"
                .into()
        )
    );
}

/// A device certificate as `openssl req -x509` makes it, with a key of a
/// size in use today: asked about in plain words, trusted, connected (#498).
#[tokio::test]
async fn a_2048_bit_rsa_certificate_is_asked_about_in_plain_words_and_connects() {
    let device = RsaDevice::new(2048, &DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, _) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key.fingerprint, device.fingerprint());
    assert_eq!(
        question.tls.as_deref(),
        Some(
            "it is self-signed, or signed by a certificate authority this computer does not \
             trust; also, it is marked as a certificate authority's own certificate"
        )
    );
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    close(&manager, id, &mut events).await;
}

/// A key too small to check a signature with fails whatever the user
/// answers: refused without a question, also for a certificate remembered
/// before the app looked at the key (#498). Another certificate than the
/// one remembered is a changed one first.
#[tokio::test]
async fn a_1024_bit_rsa_certificate_is_refused_without_a_question() {
    let device = RsaDevice::new(1024, &DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, known_hosts) = manager();
    let too_small = OpenError::Tls(
        "this device's certificate has a 1024-bit RSA key, and the app needs 2048 bits or more. \
         Give the device a new certificate, or use its SSH port if it has one"
            .into(),
    );
    assert_eq!(
        refused(&manager, tls_target(&server, None)).await,
        too_small
    );

    let remember = |fingerprint: &str| {
        let fingerprint = CertificateFingerprint::parse(fingerprint).unwrap();
        known_hosts
            .remember_certificate("127.0.0.1", server.port(), &fingerprint)
            .unwrap();
    };
    remember(&device.fingerprint());
    assert_eq!(
        refused(&manager, tls_target(&server, None)).await,
        too_small
    );

    let before = self_signed(&DEVICE_NAMES).fingerprint();
    remember(&before);
    assert_eq!(
        refused(&manager, tls_target(&server, None)).await,
        OpenError::CertificateChanged {
            host: "127.0.0.1".into(),
            port: server.port(),
            stored: before,
            presented: device.fingerprint(),
        }
    );
    assert_eq!(server.handshakes(), 0);
}

#[tokio::test]
async fn a_device_with_only_old_tls_settings_is_refused_with_what_to_do() {
    let device = RawDevice::sending(vec![(Duration::ZERO, handshake_failure_alert())]).await;
    let (manager, _) = manager();
    let target = TelnetTarget {
        tls: Some(TelnetTls::default()),
        ..device.telnet_target()
    };
    assert_eq!(
        refused(&manager, target).await,
        OpenError::Tls(
            "the device and the app have no TLS settings in common. The device may offer only \
             old ones (RSA key exchange, TLS 1.0 or 1.1), or have a kind of certificate key the \
             app cannot use. Update the device or its TLS settings, or use its SSH port if it has one"
                .into()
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
    assert_eq!(
        reason,
        "the device does not answer in TLS (a plain telnet port?)"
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
    let approvals = Approvals::in_memory();
    approvals
        .approve_ca_file(approval(&workspace.root().join("root.pem")))
        .unwrap();
    let manager = support::manager().with_approvals(approvals);
    let (id, mut events) = connected(&manager, target).await;
    assert_eq!(bastion.forwarded(), 1);
    assert_eq!(server.handshakes(), 1);
    assert!(manager.encrypted(id).unwrap());
    close(&manager, id, &mut events).await;
}

/// A CA file a workspace names is used only once the user approved it:
/// asked about with its path, its authorities and its hash; cancelled, the
/// session fails before any handshake; approved and remembered, it is not
/// asked about again until its contents change (a `git pull`, say).
#[tokio::test]
async fn a_ca_file_is_asked_about_before_it_is_used_and_again_when_it_changes() {
    let root = Authority::new("enodix test root");
    let device = root.device(&DEVICE_NAMES, &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);
    let (manager, _, approvals) = manager_approving(&[]);

    let (id, mut events) = open(&manager, tls_target(&server, Some(&ca_file)));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key.algorithm, "TLS CA file");
    assert_eq!(question.key.fingerprint, approval(&ca_file).sha256);
    let asked = question
        .ca_file
        .as_deref()
        .expect("a question about the CA file");
    assert_eq!(asked.path, ca_file.display().to_string());
    assert_eq!(asked.authorities.len(), 1);
    assert_eq!(asked.authorities[0].subject, "CN=enodix test root");
    assert_eq!(
        asked.authorities[0].fingerprint,
        CertificateFingerprint::of(&root.der()).to_string()
    );
    assert_eq!(server.handshakes(), 0);
    manager
        .decide_host_key(id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::CaFileNotApproved))
    );
    assert!(!approvals.ca_file_approved(&approval(&ca_file)));

    let (id, mut events) = open(&manager, tls_target(&server, Some(&ca_file)));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    close(&manager, id, &mut events).await;
    assert!(approvals.ca_file_approved(&approval(&ca_file)));
    let (id, mut events) = connected(&manager, tls_target(&server, Some(&ca_file))).await;
    close(&manager, id, &mut events).await;

    // Changed contents: asked again; used once, asked again the next time.
    let mut changed = fs::read_to_string(&ca_file).unwrap();
    changed.push_str(&Authority::new("someone else's root").pem());
    fs::write(&ca_file, changed).unwrap();
    for _ in 0..2 {
        let (id, mut events) = open(&manager, tls_target(&server, Some(&ca_file)));
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        let question = next_host_key_question(&mut events).await;
        let asked = question.ca_file.expect("a question about the CA file");
        assert_eq!(
            asked
                .authorities
                .iter()
                .map(|authority| authority.subject.as_str())
                .collect::<Vec<_>>(),
            ["CN=enodix test root", "CN=someone else's root"]
        );
        manager
            .decide_host_key(id, HostKeyDecision::TrustOnce)
            .unwrap();
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        output_ending_with(&mut events, USERNAME_PROMPT).await;
        close(&manager, id, &mut events).await;
    }
    assert!(!approvals.ca_file_approved(&approval(&ca_file)));
}

/// A certificate the user trusted for a host stands whatever a CA file
/// says: another one, even signed by an approved CA file's authority, is
/// refused as changed, never accepted in silence.
#[tokio::test]
async fn a_remembered_certificate_is_not_overridden_by_a_ca_file() {
    let root = Authority::new("enodix test root");
    let before = self_signed(&DEVICE_NAMES);
    let now = root.device(&DEVICE_NAMES, &[]);
    let server = TestTelnetServer::start_tls(now.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);
    let (manager, known_hosts, _) = manager_approving(&[&ca_file]);
    known_hosts
        .remember_certificate(
            "127.0.0.1",
            server.port(),
            &CertificateFingerprint::parse(&before.fingerprint()).unwrap(),
        )
        .unwrap();

    assert_eq!(
        refused(&manager, tls_target(&server, Some(&ca_file))).await,
        OpenError::CertificateChanged {
            host: "127.0.0.1".into(),
            port: server.port(),
            stored: before.fingerprint(),
            presented: now.fingerprint(),
        }
    );
    assert_eq!(server.handshakes(), 0);
}

/// "Trust once" trusts the certificate shown, not the host: a device that
/// presents another one on the connection that follows the answer is
/// refused.
#[tokio::test]
async fn a_certificate_trusted_once_does_not_cover_another_one() {
    let shown = self_signed(&DEVICE_NAMES);
    let other = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(Identity::swapped(&shown, &other)).await;
    let (manager, known_hosts) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key.fingerprint, shown.fingerprint());
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::Tls(format!(
            "the device presented another certificate ({}) when connected again than the one \
             trusted ({}); the connection was refused",
            other.fingerprint(),
            shown.fingerprint()
        ))))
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
async fn an_expired_certificate_from_the_ca_file_is_refused() {
    let root = Authority::new("enodix test root");
    let device = root.device_expired(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);
    let (manager, _, _) = manager_approving(&[&ca_file]);

    let error = refused(&manager, tls_target(&server, Some(&ca_file))).await;
    let OpenError::Tls(reason) = error else {
        panic!("expected a TLS failure, got {error:?}");
    };
    assert!(reason.contains("expired on 2020-01-01"), "{reason}");
    assert_eq!(server.handshakes(), 0);
}

/// With no CA file, a certificate for another name whose chain was left
/// out cannot be told from a self-signed one: it reaches the question, as
/// any certificate no system authority vouches for (`docs/trust.md`).
#[tokio::test]
async fn a_certificate_for_another_name_without_its_chain_reaches_the_question() {
    let root = Authority::new("enodix test root");
    let device = root.device(&["device.example"], &[]);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, _) = manager();

    let (id, mut events) = open(&manager, tls_target(&server, None));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key.algorithm, "TLS certificate");
    assert_eq!(question.key.fingerprint, device.fingerprint());
    manager
        .decide_host_key(id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::CertificateNotTrusted))
    );
}

/// A CA file on a network share is refused before it is opened: opening
/// it would sign in to that server with the user's account.
#[tokio::test]
async fn a_ca_file_on_a_network_share_is_refused_unread() {
    let device = self_signed(&DEVICE_NAMES);
    let server = TestTelnetServer::start_tls(device.acceptor()).await;
    let (manager, _) = manager();
    for shared in [r"\\192.0.2.1\share\ca.pem", "//192.0.2.1/share/ca.pem"] {
        let error = refused(&manager, tls_target(&server, Some(Path::new(shared)))).await;
        let OpenError::Tls(reason) = error else {
            panic!("expected a TLS failure, got {error:?}");
        };
        assert!(
            reason.starts_with(&format!(
                "cannot use the CA file {shared}: it is on a network share"
            )),
            "{reason}"
        );
    }
    assert_eq!(server.handshakes(), 0);
}

/// A workspace's relative CA file stays in the workspace folder: `..` and
/// links that could lead out of it are refused.
#[test]
fn a_ca_file_out_of_the_workspace_is_refused() {
    let (temp, workspace) = workspace(&[
        (
            "up.yaml",
            "address: 192.0.2.1\nprotocol: telnet\ntelnet_tls: true\ntls_ca_file: ../outside.pem\n"
                .into(),
        ),
        (
            "linked.yaml",
            "address: 192.0.2.2\nprotocol: telnet\ntelnet_tls: true\ntls_ca_file: certs/root.pem\n"
                .into(),
        ),
    ]);
    let invalid = |id: &str| match Profiles::new(&MemoryStore::new(), &workspace)
        .telnet_target(&HostId::new(id))
    {
        Err(ProfileError::Invalid(reason)) => reason,
        other => panic!("expected the CA file to be refused, got {other:?}"),
    };
    let reason = invalid("up.yaml");
    assert!(
        reason.ends_with("leads out of the workspace folder"),
        "{reason}"
    );

    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&outside, workspace.root().join("certs"));
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, workspace.root().join("certs"));
    if linked.is_err() {
        // Windows lets only an administrator, or developer mode, make one.
        return;
    }
    let reason = invalid("linked.yaml");
    assert!(reason.contains("goes through a link"), "{reason}");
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

/// Pastes into a device that starts to read only once the connection is
/// full: all of each paste arrives without a further key (#539). Of several
/// lengths, as how much the connection holds differs between systems.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_paste_into_a_slow_device_arrives_without_another_key() {
    let root = Authority::new("enodix test root");
    let identity = root.device(&DEVICE_NAMES, &[]);
    let temp = TempDir::new().unwrap();
    let ca_file = temp.path().join("root.pem");
    root.write_to(&ca_file);
    let (manager, _, _) = manager_approving(&[&ca_file]);
    let plain = RawDevice::sending(Vec::new()).await;

    let mut pastes = Vec::new();
    for length in (1..=16).map(|step| step * 32 * 1024) {
        let device = StalledDevice::start(identity.acceptor()).await;
        let target = TelnetTarget {
            port: device.port(),
            tls: Some(TelnetTls {
                ca_file: Some(ca_file.clone()),
            }),
            ..plain.telnet_target()
        };
        let (id, mut events) = open(&manager, target);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        assert_eq!(next_state(&mut events).await, SessionState::Connected);
        let text: Vec<u8> = (b'a'..=b'z').cycle().take(length).collect();
        manager.write(id, text.clone()).unwrap();
        pastes.push((device, id, events, text));
    }
    // Time for the pastes to fill their connections.
    tokio::time::sleep(Duration::from_millis(300)).await;
    for (device, ..) in &pastes {
        device.let_go();
    }
    for (device, id, mut events, text) in pastes {
        // After the session's opening offers (nine bytes).
        wait_until(
            || device.received().len() >= text.len() + 9,
            &format!("the end of a paste of {} bytes", text.len()),
        )
        .await;
        assert!(device.received()[9..] == text, "the paste arrived altered");
        close(&manager, id, &mut events).await;
    }
}
