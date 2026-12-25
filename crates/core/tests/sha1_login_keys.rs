//! RSA login keys that can sign only with SHA-1, as the server does not say
//! that it accepts SHA-2 (#497): every such login still works, and the user
//! is told that a coming release refuses it unless Legacy crypto is on. (What
//! a policy adds is in `policy_enforcement.rs`.)

mod support;

use std::path::PathBuf;
use std::time::Duration;

use enodix_core::credentials::{CredentialProfile, ProfileAuth, Profiles};
use enodix_core::files::{FileConnection, OpeningEvent};
use enodix_core::logging::LogFolder;
use enodix_core::session::{
    CloseReason, NegotiatedAlgorithms, SessionEvent, SessionManager, SessionState, SessionTarget,
    Sha1Login, SshAgent, SshAuth, SshTarget, TerminalSize,
};
use enodix_core::workspace::HostId;
use russh::keys::{load_secret_key, Algorithm, PrivateKey};
use russh::{kex, Preferred};
use support::agent::TestAgent;
use support::jobs::{approved, folder, run, snippet, Lab};
use support::{known_hosts, manager, rsa_client_key, TestSshServer, PROMPT, USERNAME, WAIT};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const WARNING: &str = "did not say that it accepts SHA-2 signatures";

/// Modern but for this: it says that it takes no RSA key with SHA-2.
fn no_sha2() -> Preferred {
    Preferred {
        kex: vec![kex::CURVE25519].into(),
        key: vec![Algorithm::Ed25519].into(),
        ..Preferred::default()
    }
}

fn rsa() -> PrivateKey {
    load_secret_key(rsa_client_key(), None).unwrap()
}

async fn server_without_sha2() -> TestSshServer {
    let server = TestSshServer::start_with_algorithms(no_sha2()).await;
    server.quirks().authorize(rsa().public_key());
    server
}

fn key_file(key_file: PathBuf) -> SshAuth {
    SshAuth::PrivateKey {
        owner: None,
        key_file,
        passphrase: None,
    }
}

fn target(server: &TestSshServer, auth: SshAuth, legacy_crypto: bool) -> SshTarget {
    SshTarget {
        auth,
        legacy_crypto,
        ..support::target_at("127.0.0.1", server.port())
    }
}

/// Opens a session, which must connect: what its connections agreed on, and
/// what its terminal shows up to the first prompt.
async fn connects(
    manager: &SessionManager,
    target: SshTarget,
) -> (Vec<NegotiatedAlgorithms>, String) {
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    let mut agreed = Vec::new();
    let mut shown = Vec::new();
    tokio::time::timeout(WAIT, async {
        while !shown.ends_with(PROMPT) {
            match events.next().await.expect("the session goes on") {
                SessionEvent::Output(bytes) => {
                    events.acknowledge(bytes.len());
                    shown.extend(bytes);
                }
                SessionEvent::Algorithms(algorithms) => agreed = algorithms,
                SessionEvent::State(SessionState::Closed(reason)) => panic!("closed: {reason:?}"),
                _ => {}
            }
        }
    })
    .await
    .expect("connected in time");
    (agreed, String::from_utf8(shown).unwrap())
}

#[tokio::test]
async fn a_key_file_that_signs_with_sha1_logs_in_and_the_user_is_warned() {
    let server = server_without_sha2().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), false),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
    assert!(agreed[0].legacy.is_empty(), "{agreed:?}");
    assert!(shown.contains(&format!("this device {WARNING}")), "{shown}");
    assert!(
        shown.contains("will refuse this login unless Legacy crypto is on"),
        "{shown}"
    );
    assert_eq!(shown.matches(WARNING).count(), 1, "{shown}");
}

#[tokio::test]
async fn so_does_a_key_in_an_agent() {
    let server = server_without_sha2().await;
    let agent = TestAgent::start(&[rsa()]).await;
    let auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));

    let (agreed, shown) = connects(&manager(), target(&server, auth, false)).await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
    assert!(shown.contains(WARNING), "{shown}");
}

/// It goes on working, so there is nothing to do; the header still lists it.
#[tokio::test]
async fn with_legacy_crypto_on_nothing_is_said() {
    let server = server_without_sha2().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), true),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(agreed[0].sha1_login, Some(Sha1Login::Allowed));
    assert!(!shown.contains("SHA-"), "{shown}");
}

#[tokio::test]
async fn an_rsa_key_that_signs_with_sha2_is_no_news() {
    let server = TestSshServer::start().await;

    let (agreed, shown) = connects(
        &manager(),
        target(&server, key_file(rsa_client_key()), false),
    )
    .await;

    assert_eq!(server.quirks().signatures(), ["rsa-sha2-512"]);
    assert_eq!(agreed[0].sha1_login, None);
    assert!(!shown.contains("SHA-"), "{shown}");
}

/// The coming release leaves out the RSA key, and this login goes on as it
/// is: only the key that logs in counts.
#[tokio::test]
async fn an_rsa_key_refused_before_another_logs_in_is_no_news() {
    let server = TestSshServer::start_with_algorithms(no_sha2()).await;
    let stranger = PrivateKey::random(
        &mut rand::rng(),
        Algorithm::Rsa {
            hash: Some(russh::keys::HashAlg::Sha256),
        },
    )
    .unwrap();
    let agent = TestAgent::start(&[stranger, server.client_key().clone()]).await;
    let auth = SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()));

    let (agreed, shown) = connects(&manager(), target(&server, auth, false)).await;

    assert_eq!(server.quirks().signatures(), ["ssh-rsa", "ssh-ed25519"]);
    assert_eq!(agreed[0].sha1_login, None);
    assert!(!shown.contains("SHA-"), "{shown}");
}

/// A router behind a bastion that takes the RSA key with SHA-1 only.
async fn behind_a_bastion() -> (Lab, [TestSshServer; 2]) {
    let bastion = server_without_sha2().await;
    let router = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            support::jobs::host(&bastion, "ios", "credential_profile: rsa\n"),
        ),
        (
            "Site/r1.yaml",
            support::jobs::host(&router, "ios", "jump_host: bastion.yaml\n"),
        ),
        ("_snippets.yaml", "Size: size\n".into()),
    ]);
    lab.put(CredentialProfile {
        name: "rsa".into(),
        username: USERNAME.into(),
        auth: ProfileAuth::PrivateKey {
            key_file: rsa_client_key(),
            passphrase: None,
        },
        enable_secret: None,
    });
    (lab, [bastion, router])
}

/// The jump host is named, and also to a session that goes over its
/// connection later; the device behind it is not.
#[tokio::test]
async fn a_jump_host_is_warned_about_by_name_also_over_a_shared_connection() {
    let (lab, [bastion, _router]) = behind_a_bastion().await;
    let manager = manager();
    let target = || {
        Profiles::new(&lab.store, &lab.workspace)
            .with_shared_jumps(&manager.shared_jumps())
            .profile_target(&HostId::new("Site/r1.yaml"))
            .unwrap()
    };

    let (_first, mut events) = manager.open(SessionTarget::Ssh(target()), SIZE);
    let mut again = manager.open(SessionTarget::Ssh(target()), SIZE).1;
    for events in [&mut events, &mut again] {
        let mut shown = Vec::new();
        let mut agreed = Vec::new();
        tokio::time::timeout(WAIT, async {
            loop {
                match events.next().await.expect("the session goes on") {
                    SessionEvent::Output(bytes) => {
                        events.acknowledge(bytes.len());
                        shown.extend(bytes);
                    }
                    SessionEvent::Algorithms(algorithms) => agreed = algorithms,
                    SessionEvent::State(SessionState::Connected) => return,
                    SessionEvent::State(SessionState::Closed(reason)) => panic!("{reason:?}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("connected in time");
        let shown = String::from_utf8(shown).unwrap();
        assert!(
            shown.contains(&format!("the jump host bastion.yaml {WARNING}")),
            "{shown}"
        );
        assert_eq!(shown.matches(WARNING).count(), 1, "{shown}");
        assert_eq!(agreed[0].sha1_login, Some(Sha1Login::NeedsLegacyCrypto));
        assert_eq!(agreed[1].sha1_login, None);
    }
    assert_eq!(bastion.logins(), 1, "the second went over the first's");
}

/// A job's output is the device's, so nothing is added to it.
#[tokio::test]
async fn a_job_logs_in_too_and_its_output_is_left_alone() {
    let device = TestSshServer::start_device_with_algorithms("r1", no_sha2()).await;
    device.quirks().authorize(rsa().public_key());
    let (lab, _others) = behind_a_bastion().await;
    std::fs::write(
        lab.root().join("Site/r1.yaml"),
        support::jobs::host(
            &device,
            "ios",
            "jump_host: bastion.yaml\ncredential_profile: rsa\n",
        ),
    )
    .unwrap();
    let mut lab = lab;
    lab.reload();

    let plan = lab.plan(&folder("Site"), &snippet("Size"));
    let options = approved(&plan);
    let ran = run(&manager(), plan, options, Duration::from_secs(30)).await;

    let result = ran.result("Site/r1.yaml");
    assert_eq!(device.quirks().signatures(), ["ssh-rsa"]);
    assert_eq!(result.state, enodix_core::job::HostState::Done);
    assert!(!result.output.contains("SHA-"), "{}", result.output);
}

#[tokio::test]
async fn a_file_connection_says_it_as_it_opens() {
    let server = server_without_sha2().await;
    let target = target(&server, key_file(rsa_client_key()), false);

    let mut opening = FileConnection::open(target, known_hosts());

    let mut notices = Vec::new();
    let connection = tokio::time::timeout(WAIT, async {
        loop {
            match opening.next().await.expect("an outcome") {
                OpeningEvent::Notice(text) => notices.push(text),
                OpeningEvent::Opened(connection) => return connection,
                OpeningEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("opened in time");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(WARNING), "{notices:?}");
    assert_eq!(
        connection.algorithms()[0].sha1_login,
        Some(Sha1Login::NeedsLegacyCrypto)
    );
}

/// Whoever did not read it in time finds it in the log.
#[tokio::test]
async fn the_sessions_log_says_it() {
    let server = server_without_sha2().await;
    let lab = Lab::new(&[("r1.yaml", support::jobs::host(&server, "ios", ""))]);
    let logs = LogFolder::new(lab.folder("logs"));
    let id = HostId::new("r1.yaml");
    let manager = manager();
    let (session, mut events) = manager.open_logged(
        SessionTarget::Ssh(target(&server, key_file(rsa_client_key()), false)),
        SIZE,
        logs.host_log(&lab.workspace, &id),
    );
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connecting
    );
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connected
    );
    support::output_ending_with(&mut events, PROMPT).await;

    manager.close(session).unwrap();
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );

    let log = only_log(&lab.folder("logs"));
    assert_eq!(log.matches(WARNING).count(), 1, "{log}");
}

/// The one log file below `folder`.
fn only_log(folder: &std::path::Path) -> String {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "log") {
                found.push(path);
            }
        }
    }
    assert_eq!(found.len(), 1, "{found:?}");
    std::fs::read_to_string(&found[0]).unwrap()
}
