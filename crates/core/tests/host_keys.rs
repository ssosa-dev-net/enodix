//! Host-key checking: trust on first use, remembered keys, and changed keys,
//! against in-process test servers with different host keys. The known keys
//! live in a temporary data folder, as the app keeps them in the per-user
//! application data folder.

mod support;

use std::time::{Duration, Instant};

use enodix_core::known_hosts::{
    HostKey, HostKeyStatus, KnownHosts, KnownHostsError, FILE_NAME, LOCK_FILE_NAME,
};
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostKeyQuestion, OpenError, QuestionId, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize,
};
use russh::keys::{Algorithm, PrivateKey};
use support::{
    next_host_key_question, next_state, output_ending_with, still_waiting, TestSshServer, PROMPT,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

async fn open(manager: &SessionManager, server: &TestSshServer) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(SessionTarget::Ssh(server.target()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (id, events)
}

/// Waits for the session to connect and its shell to print a prompt.
async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

fn known_hosts_text(data: &TempDir) -> String {
    std::fs::read_to_string(data.path().join(FILE_NAME)).unwrap()
}

#[tokio::test]
async fn the_first_connection_shows_the_key_type_and_fingerprint() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));

    let (_id, mut events) = open(&manager, &server).await;
    let question = next_host_key_question(&mut events).await;

    assert_ne!(question.id, QuestionId::default());
    assert_eq!(
        question,
        HostKeyQuestion {
            // Given over the whole app (#98): not known beforehand.
            id: question.id,
            host: "127.0.0.1".into(),
            port: server.port(),
            key: HostKey {
                algorithm: "ssh-ed25519".into(),
                fingerprint: server
                    .host_key()
                    .fingerprint(russh::keys::HashAlg::Sha256)
                    .to_string(),
            },
            stored: Vec::new(),
            certificate: None,
            moved: None,
            unvouched: false,
            cannot_remember: None,
            ca_file: None,
            tls: None,
            proxy_command: None,
            anti_idle: None,
        }
    );
    assert!(question.key.fingerprint.starts_with("SHA256:"));
    assert!(!question.changed());
}

#[tokio::test]
async fn a_key_accepted_and_remembered_is_not_asked_about_again() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    connected(&mut events).await;

    // The key is in the data folder, in OpenSSH's known_hosts format.
    let text = known_hosts_text(&data);
    assert!(
        text.starts_with(&format!("[127.0.0.1]:{} ssh-ed25519 ", server.port())),
        "{text}"
    );

    // A later launch reads it back and connects without asking.
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    let (_id, mut events) = open(&manager, &server).await;
    connected(&mut events).await;
}

#[tokio::test]
async fn a_key_accepted_once_connects_but_is_asked_about_next_time() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();
    connected(&mut events).await;
    assert!(!data.path().join(FILE_NAME).exists());

    let (_id, mut events) = open(&manager, &server).await;
    assert!(!next_host_key_question(&mut events).await.changed());
}

#[tokio::test]
async fn cancelling_on_first_use_refuses_the_connection_and_remembers_nothing() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let manager = SessionManager::new(known_hosts.clone());

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::Cancel)
        .unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::HostKeyNotTrusted))
    );
    assert_eq!(
        known_hosts
            .check("127.0.0.1", server.port(), server.host_key())
            .unwrap(),
        HostKeyStatus::Unknown
    );
}

#[tokio::test]
async fn closing_while_the_host_key_question_waits_ends_the_session() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager.close(id).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );
    assert!(!data.path().join(FILE_NAME).exists());
}

/// Connects to `server` once and remembers its key.
async fn remember(manager: &SessionManager, server: &TestSshServer) {
    let (id, mut events) = open(manager, server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    connected(&mut events).await;
    manager.close(id).unwrap();
}

#[tokio::test]
async fn a_changed_key_blocks_the_connection_and_shows_both_fingerprints() {
    let mut server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let manager = SessionManager::new(known_hosts.clone());
    remember(&manager, &server).await;
    let old_key = server.host_key().clone();

    // Another server, with another key, answers on the same address.
    server.replace_with_new_host_key().await;
    assert_ne!(server.host_key().key_data(), old_key.key_data());
    let (id, mut events) = open(&manager, &server).await;
    let question = next_host_key_question(&mut events).await;

    assert!(question.changed());
    assert_eq!(question.key, HostKey::of(server.host_key()));
    assert_eq!(question.stored, vec![HostKey::of(&old_key)]);
    assert_ne!(question.key.fingerprint, question.stored[0].fingerprint);

    // Nothing proceeds without a decision: no state change, no output.
    let waited = tokio::time::timeout(std::time::Duration::from_millis(300), events.next()).await;
    assert!(waited.is_err(), "the session went on undecided: {waited:?}");

    manager
        .decide_host_key(id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::HostKeyChanged))
    );
    // The stored key stays.
    assert_eq!(
        known_hosts
            .check("127.0.0.1", server.port(), &old_key)
            .unwrap(),
        HostKeyStatus::Trusted
    );
}

#[tokio::test]
async fn a_changed_key_accepted_once_keeps_the_stored_key() {
    let mut server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    remember(&manager, &server).await;
    server.replace_with_new_host_key().await;

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustOnce)
        .unwrap();
    connected(&mut events).await;

    let (_id, mut events) = open(&manager, &server).await;
    assert!(next_host_key_question(&mut events).await.changed());
}

#[tokio::test]
async fn replacing_a_changed_key_stores_the_new_one_only() {
    let mut server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let manager = SessionManager::new(known_hosts.clone());
    remember(&manager, &server).await;
    let old_key = server.host_key().clone();
    server.replace_with_new_host_key().await;

    let (id, mut events) = open(&manager, &server).await;
    next_host_key_question(&mut events).await;
    manager
        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    connected(&mut events).await;

    // The next connection does not ask, and the old key is gone.
    let (_id, mut events) = open(&manager, &server).await;
    connected(&mut events).await;
    assert_eq!(known_hosts_text(&data).lines().count(), 1);
    assert!(matches!(
        known_hosts
            .check("127.0.0.1", server.port(), &old_key)
            .unwrap(),
        HostKeyStatus::Changed { .. }
    ));
}

#[tokio::test]
async fn an_unreadable_known_hosts_file_fails_the_connection_instead_of_asking() {
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    // A folder where the file should be: it cannot be read.
    std::fs::create_dir(data.path().join(FILE_NAME)).unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));

    let (_id, mut events) = open(&manager, &server).await;

    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::KnownHosts(reason))) => {
            assert!(reason.contains(FILE_NAME), "{reason}");
        }
        other => panic!("expected a known-hosts failure, got {other:?}"),
    }
}

fn random_key() -> russh::keys::PublicKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone()
}

#[test]
fn keys_are_per_host_and_port_and_host_names_ignore_case() {
    let known_hosts = KnownHosts::in_memory();
    let key = random_key();
    known_hosts
        .remember("Router1.Example.net", 22, &key)
        .unwrap();

    assert_eq!(
        known_hosts.check("router1.example.net", 22, &key).unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts
            .check("router1.example.net", 2222, &key)
            .unwrap(),
        HostKeyStatus::Unknown
    );
    assert_eq!(
        known_hosts.check("router2.example.net", 22, &key).unwrap(),
        HostKeyStatus::Unknown
    );
    let other = random_key();
    assert_eq!(
        known_hosts
            .check("router1.example.net", 22, &other)
            .unwrap(),
        HostKeyStatus::Changed {
            stored: vec![HostKey::of(&key)]
        }
    );
}

#[test]
fn a_damaged_entry_for_the_host_is_an_error_not_an_unknown_host() {
    let data = TempDir::new().unwrap();
    std::fs::write(
        data.path().join(FILE_NAME),
        "[10.0.0.2]:830 ssh-ed25519 AAAA-truncated\n",
    )
    .unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let key = random_key();

    let error = known_hosts.check("10.0.0.2", 830, &key).unwrap_err();
    assert!(error.to_string().contains("[10.0.0.2]:830"), "{error}");
    // Other hosts are not affected.
    assert_eq!(
        known_hosts.check("10.0.0.3", 830, &key).unwrap(),
        HostKeyStatus::Unknown
    );
}

#[test]
fn the_file_uses_the_openssh_format_and_keeps_lines_it_does_not_change() {
    let data = TempDir::new().unwrap();
    let file = data.path().join(FILE_NAME);
    let other = random_key().to_openssh().unwrap();
    let old = random_key();
    let original = format!(
        "# kept\n\
         switch1,10.0.0.1 {other}\n\
         router1,[10.0.0.2]:830 {old_line}\n\
         |1|hashed= {other}\n\
         not a key\n",
        old_line = old.to_openssh().unwrap(),
    );
    std::fs::write(&file, &original).unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());

    // Port 22 is written as the bare name, like OpenSSH; others in brackets.
    assert_eq!(
        known_hosts
            .check("10.0.0.1", 22, &other.parse().unwrap())
            .unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts.check("10.0.0.2", 830, &old).unwrap(),
        HostKeyStatus::Trusted
    );

    let new = random_key();
    known_hosts.remember("10.0.0.2", 830, &new).unwrap();

    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        vec![
            "# kept".to_owned(),
            format!("switch1,10.0.0.1 {other}"),
            // The other name on that line keeps the old key.
            format!("router1 {}", old.to_openssh().unwrap()),
            format!("|1|hashed= {other}"),
            "not a key".to_owned(),
            format!("[10.0.0.2]:830 {}", new.to_openssh().unwrap()),
        ]
    );
    assert_eq!(
        known_hosts.check("10.0.0.2", 830, &new).unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts.check("router1", 22, &old).unwrap(),
        HostKeyStatus::Trusted
    );
}

/// Remembering a key takes the host's old entries out of their lines. What
/// is left of a line never comes to say what it did not say before (#601).
#[test]
fn remembering_a_host_gives_nothing_else_a_meaning_it_did_not_have() {
    let (key, other) = (random_key(), random_key());
    let text = other.to_openssh().unwrap();
    for line in [
        "r1.lab, r2.lab",
        "r1.lab,\tr2.lab",
        "r1.lab,\u{feff}r2.lab",
        "r1.lab,,\u{feff},#, r2.lab",
        "r1.lab,@cert-authority *",
        "r1.lab,@revoked *",
        "r1.lab,#",
        " \u{feff}\u{feff} r3.lab",
    ] {
        let data = TempDir::new().unwrap();
        std::fs::write(data.path().join(FILE_NAME), format!("{line} {text}\n")).unwrap();
        let known_hosts = KnownHosts::in_data_folder(data.path());
        let said = |host: &str| {
            (
                known_hosts.check(host, 22, &other).unwrap(),
                known_hosts.certificate_authorities(host, 22).unwrap(),
                known_hosts.revoked(host, 22).unwrap(),
            )
        };
        let before = ["r2.lab", "r3.lab", "x.lab"].map(said);
        // The key of a line that says more than its hosts cannot be read.
        for _ in 0..2 {
            known_hosts.remember("r1.lab", 22, &key).unwrap();
            assert_eq!(["r2.lab", "r3.lab", "x.lab"].map(said), before, "{line:?}");
        }
        assert_eq!(
            known_hosts.check("r1.lab", 22, &key),
            Ok(HostKeyStatus::Trusted),
            "{line:?}"
        );
    }
}

/// The hosts that share the line of a host that is remembered stay.
#[test]
fn the_other_hosts_of_a_line_keep_their_key_whatever_is_between_them() {
    let (key, other) = (random_key(), random_key());
    let data = TempDir::new().unwrap();
    std::fs::write(
        data.path().join(FILE_NAME),
        format!("r1.lab,,#,r2.lab,r3.lab {}\n", other.to_openssh().unwrap()),
    )
    .unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    known_hosts.remember("r1.lab", 22, &key).unwrap();
    for host in ["r2.lab", "r3.lab"] {
        assert_eq!(
            known_hosts.check(host, 22, &other),
            Ok(HostKeyStatus::Trusted)
        );
    }
}

/// A host name that cannot be one entry of the file (a comma would make the
/// line name two hosts, so trusting a key for `core1,x` would trust it for
/// `core1` too) is refused, and nothing is trusted for either name.
#[test]
fn a_host_name_that_would_name_other_hosts_in_the_file_is_not_remembered() {
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone();
    for host in [
        "core1,x", "core1 x", "core1\tx", "*", "core?", "!core1", "#core1", "@revoked", "|1|hash",
        "core1\n",
    ] {
        let refused = known_hosts.remember(host, 22, &key);
        assert!(refused.is_err(), "{host:?} was remembered");
    }
    for host in ["core1", "x", "core"] {
        assert_eq!(
            known_hosts.check(host, 22, &key).unwrap(),
            HostKeyStatus::Unknown,
            "{host}"
        );
    }
    assert!(!data.path().join(FILE_NAME).exists() || known_hosts_text(&data).trim().is_empty());

    known_hosts.remember("core1", 22, &key).unwrap();
    known_hosts.remember("fe80::1", 2222, &key).unwrap();
    assert_eq!(
        known_hosts.check("CORE1", 22, &key).unwrap(),
        HostKeyStatus::Trusted
    );
}

/// `name` hashed as `ssh-keygen -H` and `HashKnownHosts yes` write it:
/// `|1|salt|hash`, the HMAC-SHA1 of the name under a random salt, both
/// base64.
fn hashed(name: &str) -> String {
    use base64ct::{Base64, Encoding};
    use hmac::{KeyInit, Mac};
    use rand::RngExt;
    let salt: [u8; 20] = rand::rng().random();
    let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(&salt).unwrap();
    mac.update(name.as_bytes());
    let hash = mac.finalize().into_bytes();
    format!(
        "|1|{}|{}",
        Base64::encode_string(&salt),
        Base64::encode_string(&hash)
    )
}

/// A file copied from `~/.ssh/known_hosts` with hashed names: the key under
/// a hashed name is trusted, another key for that host is a change (not a
/// first use), and remembering a new key replaces it.
#[test]
fn an_entry_under_a_hashed_name_counts_as_the_entry_of_its_host() {
    let data = TempDir::new().unwrap();
    let file = data.path().join(FILE_NAME);
    let key = random_key();
    let other_port = random_key();
    std::fs::write(
        &file,
        format!(
            "{} {}\n{} {}\n",
            hashed("router1.lab"),
            key.to_openssh().unwrap(),
            hashed("[router1.lab]:2222"),
            other_port.to_openssh().unwrap(),
        ),
    )
    .unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());

    assert_eq!(
        known_hosts.check("Router1.lab", 22, &key).unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts.check("router1.lab", 2222, &other_port).unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts.trusted("router1.lab", 22).unwrap(),
        vec![key.clone()]
    );
    let presented = random_key();
    assert_eq!(
        known_hosts.check("router1.lab", 22, &presented).unwrap(),
        HostKeyStatus::Changed {
            stored: vec![HostKey::of(&key)]
        }
    );
    assert_eq!(
        known_hosts.check("router2.lab", 22, &key).unwrap(),
        HostKeyStatus::Unknown
    );

    known_hosts.remember("router1.lab", 22, &presented).unwrap();
    assert_eq!(
        known_hosts.check("router1.lab", 22, &presented).unwrap(),
        HostKeyStatus::Trusted
    );
    assert_eq!(
        known_hosts.check("router1.lab", 22, &key).unwrap(),
        HostKeyStatus::Changed {
            stored: vec![HostKey::of(&presented)]
        }
    );
    // The other port's hashed entry is kept.
    assert_eq!(
        known_hosts.check("router1.lab", 2222, &other_port).unwrap(),
        HostKeyStatus::Trusted
    );
}

/// A damaged key under a hashed name for the host fails the check, as a
/// damaged plain entry does.
#[test]
fn a_damaged_entry_under_a_hashed_name_is_an_error() {
    let data = TempDir::new().unwrap();
    std::fs::write(
        data.path().join(FILE_NAME),
        format!("{} ssh-ed25519 AAAA-truncated\n", hashed("10.0.0.2")),
    )
    .unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let key = random_key();
    assert!(known_hosts.check("10.0.0.2", 22, &key).is_err());
    assert_eq!(
        known_hosts.check("10.0.0.3", 22, &key).unwrap(),
        HostKeyStatus::Unknown
    );
}

/// Against a server: a hashed entry for its address and port means no
/// question; a hashed entry with another key is shown as a change.
#[tokio::test]
async fn a_server_under_a_hashed_name_connects_and_a_changed_key_is_a_change() {
    let mut server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let name = format!("[127.0.0.1]:{}", server.port());
    std::fs::write(
        data.path().join(FILE_NAME),
        format!(
            "{} {}\n",
            hashed(&name),
            server.host_key().to_openssh().unwrap()
        ),
    )
    .unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    let (id, mut events) = open(&manager, &server).await;
    connected(&mut events).await;
    manager.close(id).unwrap();

    let old_key = server.host_key().clone();
    server.replace_with_new_host_key().await;
    let (_id, mut events) = open(&manager, &server).await;
    let question = next_host_key_question(&mut events).await;
    assert!(question.changed());
    assert_eq!(question.stored, vec![HostKey::of(&old_key)]);
}

/// Copies of the app (and of `enodix-cli`) share the file: keys remembered
/// at the same moment from several of them are all kept.
#[test]
fn keys_remembered_at_once_by_several_copies_are_all_kept() {
    const COPIES: usize = 8;
    const HOSTS: usize = 12;
    let data = TempDir::new().unwrap();
    let key = random_key();
    std::thread::scope(|scope| {
        for copy in 0..COPIES {
            let (folder, key) = (data.path(), &key);
            scope.spawn(move || {
                // Each its own store, as each copy of the app has.
                let known_hosts = KnownHosts::in_data_folder(folder);
                for host in 0..HOSTS {
                    known_hosts
                        .remember(&format!("copy{copy}-host{host}"), 22, key)
                        .unwrap();
                }
            });
        }
    });
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let mut lost = Vec::new();
    for copy in 0..COPIES {
        for host in 0..HOSTS {
            let host = format!("copy{copy}-host{host}");
            if known_hosts.check(&host, 22, &key).unwrap() != HostKeyStatus::Trusted {
                lost.push(host);
            }
        }
    }
    assert!(lost.is_empty(), "lost: {lost:?}");
}

/// Another copy of the app that hangs while saving holds the lock: a save
/// here gives up after its lock wait with an error saying why, rather than
/// stalling every session of this copy, and leaves the file as it was.
/// The wait given up on lets go of the lock as soon as it gets it, so once
/// the hung copy lets go, saving works again at once.
#[test]
fn a_save_gives_up_when_another_copy_holds_the_lock_too_long() {
    const WAIT: Duration = Duration::from_millis(500);
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder_with_lock_wait(data.path(), WAIT);
    let key = random_key();
    known_hosts.remember("r1.lab", 22, &key).unwrap();
    let before = std::fs::read(data.path().join(FILE_NAME)).unwrap();

    // The hung copy: its own handle on the lock file, locked.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(data.path().join(LOCK_FILE_NAME))
        .unwrap();
    held.lock().unwrap();

    let started = Instant::now();
    let error = known_hosts.remember("r2.lab", 22, &key).unwrap_err();
    let waited = started.elapsed();
    match &error {
        KnownHostsError::Write { reason, .. } => assert!(
            reason.contains("cannot lock the file")
                && reason.contains("could not get the lock within 0.5 s"),
            "{reason}"
        ),
        other => panic!("not a write error: {other:?}"),
    }
    assert!(waited >= WAIT, "gave up after {waited:?}");
    assert!(waited < WAIT + Duration::from_secs(5), "waited {waited:?}");
    assert_eq!(std::fs::read(data.path().join(FILE_NAME)).unwrap(), before);
    // A check is not held up once the save has given up.
    assert_eq!(
        known_hosts.check("r1.lab", 22, &key).unwrap(),
        HostKeyStatus::Trusted
    );

    held.unlock().unwrap();
    drop(held);
    // Within the short wait: the abandoned waiter does not keep the lock.
    known_hosts.remember("r2.lab", 22, &key).unwrap();
    assert_eq!(
        known_hosts.check("r2.lab", 22, &key).unwrap(),
        HostKeyStatus::Trusted
    );
}

/// The default lock wait is one normal contention never reaches: four
/// copies saving without a pause while a fifth reads a host already known.
/// The reader never sees it as unknown (the Windows rename window) and
/// never gets an error, no save gives up, and no save is lost: each copy
/// saves hosts of its own, so the file ends with every one of them. The
/// file stays small (a few hundred lines), so the test is quick. A copy
/// whose save fails counts as done (`Done` on drop), and the reader stops
/// at a deadline, so a broken lock fails the test instead of hanging it.
#[test]
fn a_reader_never_sees_a_known_host_as_unknown_while_others_save() {
    const COPIES: usize = 4;
    const SAVES: usize = 60;
    const DEADLINE: Duration = Duration::from_secs(120);
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts a copy as done when it ends, by a panic too.
    struct Done<'a>(&'a AtomicUsize);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let data = TempDir::new().unwrap();
    let key = random_key();
    KnownHosts::in_data_folder(data.path())
        .remember("steady.lab", 22, &key)
        .unwrap();
    let saving = AtomicUsize::new(COPIES);
    let started = Instant::now();
    std::thread::scope(|scope| {
        for copy in 0..COPIES {
            let (folder, key, saving) = (data.path(), &key, &saving);
            scope.spawn(move || {
                let _done = Done(saving);
                let known_hosts = KnownHosts::in_data_folder(folder);
                for n in 0..SAVES {
                    known_hosts
                        .remember(&format!("w{copy}-{n}"), 22, key)
                        .unwrap();
                }
            });
        }
        let reader = KnownHosts::in_data_folder(data.path());
        let mut bad = Vec::new();
        let mut reads = 0;
        while saving.load(Ordering::SeqCst) > 0 {
            assert!(
                started.elapsed() < DEADLINE,
                "the copies were still saving after {DEADLINE:?}"
            );
            match reader.check("steady.lab", 22, &key) {
                Ok(HostKeyStatus::Trusted) => {}
                other => bad.push(format!("{other:?}")),
            }
            reads += 1;
        }
        assert!(
            bad.is_empty(),
            "{} bad reads of {reads}, first {:?}",
            bad.len(),
            bad.first()
        );
    });
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let lost: Vec<String> = (0..COPIES)
        .flat_map(|copy| (0..SAVES).map(move |n| format!("w{copy}-{n}")))
        .filter(|host| known_hosts.check(host, 22, &key).unwrap() != HostKeyStatus::Trusted)
        .collect();
    assert!(lost.is_empty(), "lost: {lost:?}");
}

/// `[a]:2222` at port 22 would be written as the entry of `a` at port
/// 2222: a name with brackets is refused, so the two never share a key.
/// IPv6 addresses keep their colons.
#[test]
fn a_name_in_brackets_is_not_remembered_as_the_entry_of_another_port() {
    let known_hosts = KnownHosts::in_memory();
    let key = random_key();
    for host in ["[a]:2222", "[a]", "a]", "[a", "[fe80::1]"] {
        assert!(
            known_hosts.remember(host, 22, &key).is_err(),
            "{host:?} was remembered"
        );
    }
    assert_eq!(
        known_hosts.check("a", 2222, &key).unwrap(),
        HostKeyStatus::Unknown
    );
    known_hosts.remember("fe80::1", 22, &key).unwrap();
    known_hosts.remember("fe80::1", 2222, &key).unwrap();
    assert_eq!(
        known_hosts.check("FE80::1", 2222, &key).unwrap(),
        HostKeyStatus::Trusted
    );
}

/// A device with an RSA key the user trusts that gains an Ed25519 key (an
/// upgrade) offers both: the session asks for the type already stored, as
/// OpenSSH does, so the trusted key is presented and nothing is asked.
#[tokio::test]
async fn a_device_that_gains_a_key_type_presents_the_type_already_trusted() {
    let rsa = russh::keys::load_secret_key(support::rsa_client_key(), None).unwrap();
    let rsa_public = rsa.public_key().clone();
    let server = TestSshServer::start_tuned(move |config| config.keys.push(rsa)).await;
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    known_hosts
        .remember("127.0.0.1", server.port(), &rsa_public)
        .unwrap();
    let manager = SessionManager::new(known_hosts);

    let (_id, mut events) = open(&manager, &server).await;
    connected(&mut events).await;
}

/// With nothing stored, the same device presents its best key type.
#[tokio::test]
async fn a_device_with_two_key_types_first_shows_its_best_one() {
    let rsa = russh::keys::load_secret_key(support::rsa_client_key(), None).unwrap();
    let server = TestSshServer::start_tuned(move |config| config.keys.push(rsa)).await;
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    let (_id, mut events) = open(&manager, &server).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key, HostKey::of(server.host_key()));
    assert_eq!(question.key.algorithm, "ssh-ed25519");
}

/// A decision on the first connection's question that reaches the core
/// once a reconnect has asked again (a double click on the old card, an
/// automatic reconnect meanwhile) does not trust the new connection's key:
/// question ids are never given twice (#98), and the decision names the
/// old one.
#[tokio::test]
async fn a_host_key_decision_from_before_a_reconnect_does_not_trust_the_new_connection_s_key() {
    let server = TestSshServer::start().await;
    let manager = SessionManager::new(KnownHosts::in_memory());
    let (id, mut events) = open(&manager, &server).await;
    let old = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(id, old.id, HostKeyDecision::Cancel)
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::HostKeyNotTrusted))
    );

    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let new = next_host_key_question(&mut events).await;
    assert_ne!(new.id, old.id);
    manager
        .decide_host_key_question(id, old.id, HostKeyDecision::TrustOnce)
        .unwrap();
    still_waiting(&mut events).await;

    manager
        .decide_host_key_question(id, new.id, HostKeyDecision::TrustOnce)
        .unwrap();
    connected(&mut events).await;
}

/// Two sessions never share a question id either: one's decision cannot
/// answer the other's question.
#[tokio::test]
async fn two_sessions_questions_have_different_ids() {
    let server = TestSshServer::start().await;
    let manager = SessionManager::new(KnownHosts::in_memory());
    let (first, mut first_events) = open(&manager, &server).await;
    let (second, mut second_events) = open(&manager, &server).await;
    let one = next_host_key_question(&mut first_events).await;
    let other = next_host_key_question(&mut second_events).await;
    assert_ne!(one.id, other.id);

    manager
        .decide_host_key_question(second, one.id, HostKeyDecision::TrustOnce)
        .unwrap();
    still_waiting(&mut second_events).await;
    manager
        .decide_host_key_question(second, other.id, HostKeyDecision::TrustOnce)
        .unwrap();
    connected(&mut second_events).await;
    manager
        .decide_host_key_question(first, one.id, HostKeyDecision::TrustOnce)
        .unwrap();
    connected(&mut first_events).await;
}
