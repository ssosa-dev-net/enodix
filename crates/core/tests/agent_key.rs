//! Agent logins that name their key (#122): the key is tried first, or
//! alone; certificates the agent holds for it still come first; a failure
//! says how many keys were tried. The agents are in-process (`support/
//! agent.rs`), so the user's own agent is never touched.

mod support;

use enodix_core::session::{
    list_agent_keys, AgentError, AgentKeyChoice, CloseReason, OpenError, SessionManager,
    SessionState, SessionTarget, SshAgent, SshAuth, SshTarget, TerminalSize,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use support::agent::TestAgent;
use support::{next_state, TestSshServer, CERT_USERNAME, USERNAME};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn random_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

fn fingerprint(key: &PrivateKey) -> String {
    key.public_key().fingerprint(HashAlg::Sha256).to_string()
}

fn named(agent: &TestAgent, key: &str, only: bool) -> SshAuth {
    SshAuth::AgentKey(
        SshAgent::At(agent.path().to_path_buf()),
        AgentKeyChoice {
            key: key.into(),
            only,
        },
    )
}

/// The state the login ends in.
async fn login(server: &TestSshServer, username: &str, auth: SshAuth) -> SessionState {
    let manager: SessionManager = support::manager();
    let target = SshTarget {
        username: username.into(),
        auth,
        ..server.target()
    };
    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_state(&mut events).await
}

fn failed(error: AgentError) -> SessionState {
    SessionState::Closed(CloseReason::Failed(OpenError::Agent(error)))
}

#[tokio::test]
async fn the_named_key_is_tried_first() {
    let server = TestSshServer::start().await;
    let right = server.client_key().clone();
    let agent = TestAgent::start(&[random_key(), random_key(), right.clone()]).await;

    let state = login(
        &server,
        USERNAME,
        named(&agent, &fingerprint(&right), false),
    )
    .await;

    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&right)]);
}

#[tokio::test]
async fn a_fingerprint_without_its_prefix_names_the_key_too() {
    let server = TestSshServer::start().await;
    let right = server.client_key().clone();
    let agent = TestAgent::start(&[random_key(), right.clone()]).await;
    let bare = fingerprint(&right).trim_start_matches("SHA256:").to_owned();

    let state = login(&server, USERNAME, named(&agent, &bare, true)).await;

    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&right)]);
}

#[tokio::test]
async fn without_a_name_every_key_is_tried_in_the_agents_order() {
    let server = TestSshServer::start().await;
    let first = random_key();
    let second = random_key();
    let agent =
        TestAgent::start(&[first.clone(), second.clone(), server.client_key().clone()]).await;

    // russh's agent lists its keys in an order of its own: the list is
    // the order a login follows, up to the key the server accepts.
    let listed = list_agent_keys(&SshAgent::At(agent.path().to_path_buf()))
        .await
        .unwrap();
    let accepted = fingerprint(server.client_key());
    let mut expected: Vec<String> = Vec::new();
    for key in &listed {
        expected.push(key.fingerprint.clone());
        if key.fingerprint == accepted {
            break;
        }
    }

    let state = login(
        &server,
        USERNAME,
        SshAuth::Agent(SshAgent::At(agent.path().to_path_buf())),
    )
    .await;

    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), expected);
    let _ = (first, second);
}

#[tokio::test]
async fn a_key_is_named_by_its_comment() {
    // The server trusts the certificate and not the plain key: were the
    // plain key tried first, it would show as a second try. The comment
    // "plain" is the key's, not the certificate's.
    let server = TestSshServer::start().await;
    let key = random_key();
    let certificate =
        support::user_certificate(key.public_key(), CERT_USERNAME, support::user_ca());
    let agent = TestAgent::start_with_key_and_certificate(
        &[random_key()],
        key.clone(),
        certificate,
        &[random_key()],
    )
    .await;

    let state = login(&server, CERT_USERNAME, named(&agent, "plain", true)).await;

    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&key)]);
}

#[tokio::test]
async fn keys_sharing_a_comment_are_not_all_offered_by_only_this_key() {
    let server = TestSshServer::start().await;
    let first = random_key();
    let second = random_key();
    let certificate =
        support::user_certificate(first.public_key(), CERT_USERNAME, support::user_ca());
    let agent = TestAgent::start_with_commented_keys(
        &[("work", &first), ("work", &second)],
        &first,
        certificate,
    )
    .await;

    // "work" names the first key held; its certificate is tried first and
    // the server takes it: the second key is never offered.
    let state = login(&server, CERT_USERNAME, named(&agent, "work", true)).await;
    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&first)]);

    // For a user the certificate does not serve, only that key and its
    // certificate are offered, never the other key with the same comment.
    let server = TestSshServer::start().await;
    let state = login(&server, USERNAME, named(&agent, "work", true)).await;
    assert_eq!(state, failed(AgentError::KeysRefused { tried: 2 }));
    assert_eq!(
        server.quirks().keys_tried(),
        [fingerprint(&first), fingerprint(&first)]
    );
}

#[tokio::test]
async fn the_certificate_of_the_named_key_comes_before_the_key_itself() {
    // The server trusts the certificate and not the plain key: were the
    // plain key tried first, it would show as a second try.
    let server = TestSshServer::start().await;
    let key = random_key();
    let certificate =
        support::user_certificate(key.public_key(), CERT_USERNAME, support::user_ca());
    let agent = TestAgent::start_with_key_and_certificate(
        &[random_key(), random_key()],
        key.clone(),
        certificate,
        &[],
    )
    .await;

    let state = login(
        &server,
        CERT_USERNAME,
        named(&agent, &fingerprint(&key), true),
    )
    .await;

    assert_eq!(state, SessionState::Connected);
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&key)]);
}

#[tokio::test]
async fn only_this_key_tries_no_other_and_the_failure_says_so() {
    let server = TestSshServer::start().await;
    let wrong = random_key();
    let agent = TestAgent::start(&[server.client_key().clone(), wrong.clone()]).await;

    let state = login(&server, USERNAME, named(&agent, &fingerprint(&wrong), true)).await;

    assert_eq!(state, failed(AgentError::KeysRefused { tried: 1 }));
    assert_eq!(server.quirks().keys_tried(), [fingerprint(&wrong)]);
    let SessionState::Closed(reason) = state else {
        unreachable!()
    };
    assert_eq!(
        reason.to_string(),
        "the server accepted none of the SSH agent's keys (1 key tried)"
    );
}

#[tokio::test]
async fn a_named_key_the_agent_lacks_fails_before_connecting_when_it_is_the_only_one() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;

    let state = login(&server, USERNAME, named(&agent, "SHA256:nothere", true)).await;

    assert_eq!(
        state,
        failed(AgentError::KeyNotFound {
            key: "SHA256:nothere".into(),
            tried: 0
        })
    );
    assert!(server.quirks().keys_tried().is_empty());
    let SessionState::Closed(reason) = state else {
        unreachable!()
    };
    assert_eq!(
        reason.to_string(),
        "the SSH agent holds no key named SHA256:nothere"
    );
    assert!(reason.offers_password_login());
}

#[tokio::test]
async fn a_named_key_the_agent_lacks_falls_back_to_the_others_and_is_reported_on_failure() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;

    let state = login(&server, USERNAME, named(&agent, "gone", false)).await;
    assert_eq!(state, SessionState::Connected);

    let agent = TestAgent::start(&[random_key(), random_key()]).await;
    let state = login(&server, USERNAME, named(&agent, "gone", false)).await;
    assert_eq!(
        state,
        failed(AgentError::KeyNotFound {
            key: "gone".into(),
            tried: 2
        })
    );
    let SessionState::Closed(reason) = state else {
        unreachable!()
    };
    assert_eq!(
        reason.to_string(),
        "the SSH agent holds no key named gone, and the server accepted none of its 2 keys \
         tried instead"
    );
}

#[tokio::test]
async fn a_failure_says_how_many_keys_were_tried() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[random_key(), random_key(), random_key()]).await;

    let state = login(
        &server,
        USERNAME,
        SshAuth::Agent(SshAgent::At(agent.path().to_path_buf())),
    )
    .await;

    assert_eq!(state, failed(AgentError::KeysRefused { tried: 3 }));
    assert_eq!(server.quirks().keys_tried().len(), 3);
    let SessionState::Closed(reason) = state else {
        unreachable!()
    };
    assert_eq!(
        reason.to_string(),
        "the server accepted none of the SSH agent's keys (3 keys tried)"
    );
}

#[tokio::test]
async fn the_agents_keys_are_listed_with_their_fingerprints_and_comments() {
    let key = random_key();
    let certificate =
        support::user_certificate(key.public_key(), CERT_USERNAME, support::user_ca());
    let other = random_key();
    let agent = TestAgent::start_with_key_and_certificate(
        std::slice::from_ref(&other),
        key.clone(),
        certificate,
        &[],
    )
    .await;

    let keys = list_agent_keys(&SshAgent::At(agent.path().to_path_buf()))
        .await
        .unwrap();

    let listed: Vec<_> = keys
        .iter()
        .map(|k| (k.fingerprint.clone(), k.comment.as_str(), k.certificate))
        .collect();
    assert_eq!(
        listed,
        [
            (fingerprint(&other), "before-0", false),
            (fingerprint(&key), "plain", false),
            (fingerprint(&key), "certificate", true),
        ]
    );
    assert_eq!(keys[0].algorithm, "ssh-ed25519");
}

#[tokio::test]
async fn an_agent_that_is_not_running_cannot_be_listed() {
    let listed = list_agent_keys(&SshAgent::At(support::agent::unused_path())).await;

    assert!(
        matches!(listed, Err(AgentError::NotRunning(_))),
        "{listed:?}"
    );
}
