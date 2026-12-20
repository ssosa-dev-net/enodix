//! Login tests: SSH agent and keyboard-interactive authentication against
//! the in-process test server. The agents are in-process too (see
//! `support/agent.rs`), holding throwaway keys; the user's own agent and
//! keys are never touched.

mod support;

use enodix_core::session::{
    AgentError, AskingDevice, CloseReason, LoginPrompt, LoginQuestion, OpenError, QuestionId,
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAgent,
    SshAuth, SshTarget, TerminalSize, MAX_DEVICE_INSTRUCTIONS, MAX_DEVICE_LINES, MAX_DEVICE_NAME,
    MAX_DEVICE_QUESTION, MAX_DEVICE_QUESTIONS,
};
use russh::keys::{Algorithm, PrivateKey};
use russh::MethodKind;
use support::agent::TestAgent;
use support::{
    next_prompt, next_state, output_ending_with, rsa_client_key, still_waiting, TestSshServer,
    ASKED_USERNAME, CERT_USERNAME, CODE_INSTRUCTIONS, CODE_NAME, CODE_QUESTION,
    EXPIRED_INSTRUCTIONS, EXPIRED_NAME, EXPIRED_USERNAME, INTERACTIVE_ONLY_USERNAME,
    KEY_THEN_PASSWORD_USERNAME, NEW_PASSWORD, NEW_PASSWORD_QUESTION, ONE_TIME_CODE, OTP_USERNAME,
    PASSWORD, PASSWORD_QUESTION, PROMPT, USERNAME,
};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn open(
    manager: &SessionManager,
    server: &TestSshServer,
    username: &str,
    auth: SshAuth,
) -> (SessionId, SessionEvents) {
    let target = SshTarget {
        username: username.into(),
        auth,
        ..server.target()
    };
    manager.open(SessionTarget::Ssh(target), SIZE)
}

/// The state that follows `Connecting` for a login that asks nothing.
async fn state_after_connecting(
    server: &TestSshServer,
    username: &str,
    auth: SshAuth,
) -> SessionState {
    let manager = support::manager();
    let (_id, mut events) = open(&manager, server, username, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let state = next_state(&mut events).await;
    if state == SessionState::Connected {
        output_ending_with(&mut events, PROMPT).await;
    }
    state
}

fn agent_at(agent: &TestAgent) -> SshAuth {
    SshAuth::Agent(SshAgent::At(agent.path().to_path_buf()))
}

fn random_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

fn agent_failure(error: AgentError) -> SessionState {
    SessionState::Closed(CloseReason::Failed(OpenError::Agent(error)))
}

#[tokio::test]
async fn a_key_held_by_the_agent_logs_in() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;

    let state = state_after_connecting(&server, USERNAME, agent_at(&agent)).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn an_rsa_key_held_by_the_agent_logs_in() {
    let server = TestSshServer::start().await;
    let rsa = russh::keys::load_secret_key(rsa_client_key(), None).unwrap();
    let agent = TestAgent::start(&[rsa]).await;

    let state = state_after_connecting(&server, USERNAME, agent_at(&agent)).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn the_agent_key_the_server_accepts_is_found_among_others() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[random_key(), random_key(), server.client_key().clone()]).await;

    let state = state_after_connecting(&server, USERNAME, agent_at(&agent)).await;

    assert_eq!(state, SessionState::Connected);
}

#[cfg(windows)]
#[tokio::test]
async fn a_key_held_by_pageant_logs_in() {
    let server = TestSshServer::start().await;
    let Some(_pageant) = TestAgent::start_as_pageant(&[server.client_key().clone()]).await else {
        eprintln!("skipped: Pageant is running, and the test does not use the user's agent");
        return;
    };

    let state = state_after_connecting(&server, USERNAME, SshAuth::Agent(SshAgent::Pageant)).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn an_agent_that_is_not_running_is_reported_before_connecting() {
    // No server: the agent is asked first, so nothing goes over the network.
    let path = support::agent::unused_path();
    let manager = support::manager();
    let target = SshTarget {
        auth: SshAuth::Agent(SshAgent::At(path.clone())),
        ..support::target_at("127.0.0.1", 9)
    };

    let (_id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);

    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let state = next_state(&mut events).await;
    let SessionState::Closed(reason) = &state else {
        panic!("expected the session to close, got {state:?}");
    };
    assert!(
        matches!(
            reason,
            CloseReason::Failed(OpenError::Agent(AgentError::NotRunning(_)))
        ),
        "got {reason:?}"
    );
    assert!(reason.offers_password_login());
    assert_eq!(
        reason.to_string(),
        format!(
            "no SSH agent is running (the agent at {}: not running)",
            path.display()
        )
    );
}

#[tokio::test]
async fn an_agent_without_keys_is_reported() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[]).await;

    let state = state_after_connecting(&server, USERNAME, agent_at(&agent)).await;

    assert_eq!(state, agent_failure(AgentError::NoKeys));
    assert_eq!(
        format!("{}", OpenError::Agent(AgentError::NoKeys)),
        "the SSH agent holds no keys"
    );
}

#[tokio::test]
async fn an_agent_whose_keys_the_server_refuses_is_reported() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[random_key()]).await;

    let state = state_after_connecting(&server, USERNAME, agent_at(&agent)).await;

    assert_eq!(state, agent_failure(AgentError::KeysRefused { tried: 1 }));
    let SessionState::Closed(reason) = state else {
        unreachable!()
    };
    assert!(reason.offers_password_login());
    assert_eq!(
        reason.to_string(),
        "the server accepted none of the SSH agent's keys (1 key tried)"
    );
}

#[tokio::test]
async fn a_refused_agent_is_reported_even_where_the_server_could_ask_questions() {
    // The server offers keyboard-interactive to this user, but the agent
    // was what the profile asked for: its failure is the news.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[random_key()]).await;

    let state = state_after_connecting(&server, OTP_USERNAME, agent_at(&agent)).await;

    assert_eq!(state, agent_failure(AgentError::KeysRefused { tried: 1 }));
}

#[tokio::test]
async fn a_wrong_password_fails_without_turning_into_a_question() {
    // Keyboard-interactive is tried after the refusal, but its only
    // question is the password again: the stored one answers it, the user
    // is asked nothing, and each method is tried once.
    let server = TestSshServer::start().await;

    let state =
        state_after_connecting(&server, OTP_USERNAME, SshAuth::Password("wrong".into())).await;

    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
    assert_eq!(server.quirks().password_attempts(), 1);
    assert!(server.quirks().interactive_attempts() <= 1);
}

#[tokio::test]
async fn a_refused_password_goes_on_to_keyboard_interactive() {
    // The password method always refuses this user; keyboard-interactive
    // asks for the password, which the stored one answers, and then a
    // code, which only the user can give.
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        INTERACTIVE_ONLY_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(unnamed(next_prompt(&mut events).await), code_prompt());
    manager.answer(id, vec![ONE_TIME_CODE.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    assert_eq!(server.quirks().password_attempts(), 1);
    assert_eq!(server.quirks().interactive_attempts(), 1);
}

#[tokio::test]
async fn a_wrong_password_is_tried_once_by_each_method() {
    // Refused by both: one attempt each, never a second password one, and
    // no question for the user, since only the password was asked.
    let server = TestSshServer::start().await;

    let state = state_after_connecting(
        &server,
        INTERACTIVE_ONLY_USERNAME,
        SshAuth::Password("wrong".into()),
    )
    .await;

    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
    assert_eq!(server.quirks().password_attempts(), 1);
    assert_eq!(server.quirks().interactive_attempts(), 1);
}

#[tokio::test]
async fn an_expired_password_is_shown_as_that_and_a_new_one_answers() {
    // The password method refuses an expired password; over
    // keyboard-interactive the server says so and asks for a new one,
    // which the stored password cannot answer: the user is asked.
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        EXPIRED_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(
        unnamed(next_prompt(&mut events).await),
        LoginPrompt {
            id: QuestionId::default(),
            name: EXPIRED_NAME.into(),
            instructions: EXPIRED_INSTRUCTIONS.into(),
            questions: vec![LoginQuestion {
                text: NEW_PASSWORD_QUESTION.into(),
                echo: false,
            }],
            passphrase: None,
            device: Some(test_server()),
            sent_to: Some(test_server()),
        }
    );
    manager.answer(id, vec![NEW_PASSWORD.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    assert_eq!(server.quirks().password_attempts(), 1);
    assert_eq!(server.quirks().interactive_attempts(), 1);
}

#[tokio::test]
async fn other_failures_do_not_offer_a_password_login() {
    let server = TestSshServer::start().await;

    let state = state_after_connecting(&server, USERNAME, SshAuth::Password("wrong".into())).await;

    let SessionState::Closed(reason) = state else {
        panic!("expected the session to close, got {state:?}");
    };
    assert_eq!(reason, CloseReason::Failed(OpenError::AuthenticationFailed));
    assert!(!reason.offers_password_login());
}

/// A prompt as the user is shown it, its id left out: ids are given
/// over the whole app (#98), so a test cannot know them beforehand.
fn unnamed(prompt: LoginPrompt) -> LoginPrompt {
    LoginPrompt {
        id: QuestionId::default(),
        ..prompt
    }
}

/// The test server, as a question it writes names it.
fn test_server() -> AskingDevice {
    AskingDevice {
        host: "127.0.0.1".into(),
        jump_host: None,
    }
}

/// The code round's prompt, as the user is shown it ([`unnamed`]).
fn code_prompt() -> LoginPrompt {
    LoginPrompt {
        id: QuestionId::default(),
        name: CODE_NAME.into(),
        instructions: CODE_INSTRUCTIONS.into(),
        questions: vec![LoginQuestion {
            text: CODE_QUESTION.into(),
            echo: true,
        }],
        passphrase: None,
        device: Some(test_server()),
        sent_to: Some(test_server()),
    }
}

#[tokio::test]
async fn a_one_time_code_asked_after_the_password_is_shown_and_answered() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        OTP_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(unnamed(next_prompt(&mut events).await), code_prompt());
    manager.answer(id, vec![ONE_TIME_CODE.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn every_round_of_keyboard_interactive_questions_reaches_the_user() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    // A key the server refuses: the server then offers keyboard-interactive,
    // which asks for the password and then for a code.
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    TestSshServer::start().await.write_client_key(&key, None);
    let auth = SshAuth::PrivateKey {
        owner: None,
        key_file: key,
        passphrase: None,
    };
    let (id, mut events) = open(&manager, &server, OTP_USERNAME, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let first = next_prompt(&mut events).await;
    assert_eq!(
        first.questions,
        vec![LoginQuestion {
            text: PASSWORD_QUESTION.into(),
            echo: false,
        }]
    );
    manager.answer(id, vec![PASSWORD.into()]).unwrap();
    // Each round is a question of its own, with its own id (#98).
    let second = next_prompt(&mut events).await;
    assert!(
        second.id.0 > first.id.0,
        "{:?} after {:?}",
        second.id,
        first.id
    );
    assert_eq!(unnamed(second), code_prompt());
    manager.answer(id, vec![ONE_TIME_CODE.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn a_wrong_answer_fails_authentication() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        OTP_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_prompt(&mut events).await;

    manager.answer(id, vec!["000000".into()]).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
    // One wrong code is one failed login: the app asked nothing more and
    // tried nothing again, which a lockout policy counts (#85).
    assert_eq!(server.quirks().password_attempts(), 1);
    assert_eq!(server.quirks().interactive_attempts(), 1);
}

#[tokio::test]
async fn closing_while_a_question_waits_ends_the_session() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        OTP_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_prompt(&mut events).await;

    manager.close(id).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::ClosedLocally)
    );
}

#[tokio::test]
async fn a_server_that_only_offers_keyboard_interactive_gets_the_password_without_asking() {
    let server = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        OTP_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    // The password question was answered with the target's password; only
    // the code is left to the user.
    assert_eq!(unnamed(next_prompt(&mut events).await), code_prompt());
    manager.answer(id, vec![ONE_TIME_CODE.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
}

/// The password question asked after a key the server accepted as a first
/// step ([`unnamed`]).
fn password_prompt() -> LoginPrompt {
    LoginPrompt {
        id: QuestionId::default(),
        name: String::new(),
        instructions: String::new(),
        questions: vec![LoginQuestion {
            text: PASSWORD_QUESTION.into(),
            echo: false,
        }],
        passphrase: None,
        // The app asks it: the server only refused to go on without it.
        device: None,
        // Its answer still goes to the server.
        sent_to: Some(test_server()),
    }
}

/// A key profile for the server's client key, in `temp`.
fn key_file_auth(server: &TestSshServer, temp: &tempfile::TempDir) -> SshAuth {
    let key = temp.path().join("id_ed25519");
    server.write_client_key(&key, None);
    SshAuth::PrivateKey {
        owner: None,
        key_file: key,
        passphrase: None,
    }
}

#[tokio::test]
async fn a_server_that_wants_a_password_after_the_key_asks_for_it() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let temp = tempfile::TempDir::new().unwrap();
    let auth = key_file_auth(&server, &temp);
    let (id, mut events) = open(&manager, &server, KEY_THEN_PASSWORD_USERNAME, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(unnamed(next_prompt(&mut events).await), password_prompt());
    manager.answer(id, vec![PASSWORD.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn a_password_after_an_agent_key_is_asked_for_too() {
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        KEY_THEN_PASSWORD_USERNAME,
        agent_at(&agent),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(unnamed(next_prompt(&mut events).await), password_prompt());
    manager.answer(id, vec![PASSWORD.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
}

#[tokio::test]
async fn a_wrong_password_after_the_key_fails_authentication() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let temp = tempfile::TempDir::new().unwrap();
    let auth = key_file_auth(&server, &temp);
    let (id, mut events) = open(&manager, &server, KEY_THEN_PASSWORD_USERNAME, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_prompt(&mut events).await;

    manager.answer(id, vec!["wrong".into()]).unwrap();

    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
}

#[tokio::test]
async fn a_refused_key_is_not_followed_by_a_password_question() {
    // The key is not the one the server knows: no first step, so the
    // password method offered is not a second one, and nothing is asked.
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    TestSshServer::start().await.write_client_key(&key, None);
    let auth = SshAuth::PrivateKey {
        owner: None,
        key_file: key,
        passphrase: None,
    };

    let state = state_after_connecting(&server, KEY_THEN_PASSWORD_USERNAME, auth).await;

    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
}

/// A key file of the server's client key in `temp`, with `certificate`
/// beside it if given.
fn key_with_certificate(
    server: &TestSshServer,
    temp: &tempfile::TempDir,
    certificate: Option<&russh::keys::Certificate>,
) -> SshAuth {
    let key_file = temp.path().join("id_ed25519");
    server.write_client_key(&key_file, None);
    if let Some(certificate) = certificate {
        support::write_certificate_beside(&key_file, certificate);
    }
    SshAuth::PrivateKey {
        owner: None,
        key_file,
        passphrase: None,
    }
}

#[tokio::test]
async fn a_key_file_with_its_certificate_beside_it_logs_in_by_the_certificate() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let certificate = support::user_certificate(
        server.client_key().public_key(),
        CERT_USERNAME,
        support::user_ca(),
    );
    let auth = key_with_certificate(&server, &temp, Some(&certificate));

    let state = state_after_connecting(&server, CERT_USERNAME, auth).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn a_certificate_accepted_as_a_first_step_is_followed_by_the_password() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let temp = tempfile::TempDir::new().unwrap();
    // A key the server does not know: only its certificate can be the
    // first step.
    let key = random_key();
    let key_file = temp.path().join("id_ed25519");
    let text = key
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .unwrap();
    std::fs::write(&key_file, text.as_bytes()).unwrap();
    let certificate = support::user_certificate(
        key.public_key(),
        KEY_THEN_PASSWORD_USERNAME,
        support::user_ca(),
    );
    support::write_certificate_beside(&key_file, &certificate);
    let auth = SshAuth::PrivateKey {
        owner: None,
        key_file,
        passphrase: None,
    };
    let (id, mut events) = open(&manager, &server, KEY_THEN_PASSWORD_USERNAME, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    assert_eq!(unnamed(next_prompt(&mut events).await), password_prompt());
    manager.answer(id, vec![PASSWORD.into()]).unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn without_its_certificate_the_key_alone_is_refused_where_only_certificates_count() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let auth = key_with_certificate(&server, &temp, None);

    let state = state_after_connecting(&server, CERT_USERNAME, auth).await;

    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
}

#[tokio::test]
async fn a_certificate_the_server_does_not_trust_falls_back_to_the_key() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    // Signed by an authority the server does not know.
    let stranger = random_key();
    let certificate =
        support::user_certificate(server.client_key().public_key(), USERNAME, &stranger);
    let auth = key_with_certificate(&server, &temp, Some(&certificate));

    let state = state_after_connecting(&server, USERNAME, auth).await;

    // USERNAME knows the key itself.
    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn a_certificate_beside_the_key_file_that_is_for_another_key_is_not_used() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let other = random_key();
    let certificate =
        support::user_certificate(other.public_key(), CERT_USERNAME, support::user_ca());
    let auth = key_with_certificate(&server, &temp, Some(&certificate));

    let state = state_after_connecting(&server, CERT_USERNAME, auth).await;

    assert_eq!(
        state,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );
}

#[tokio::test]
async fn a_certificate_held_by_the_agent_logs_in() {
    let server = TestSshServer::start().await;
    let key = random_key();
    let certificate =
        support::user_certificate(key.public_key(), CERT_USERNAME, support::user_ca());
    let agent = TestAgent::start_with_certificate(key, certificate).await;

    let state = state_after_connecting(&server, CERT_USERNAME, agent_at(&agent)).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn a_security_key_held_by_the_agent_logs_in() {
    // As a YubiKey's key in OpenSSH's agent: the agent lists an
    // sk-ssh-ed25519@openssh.com key and signs as the device does; the
    // server knows only the security key.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start_as_security_key(server.client_key().clone()).await;

    let state =
        state_after_connecting(&server, support::SECURITY_KEY_USERNAME, agent_at(&agent)).await;

    assert_eq!(state, SessionState::Connected);
}

#[tokio::test]
async fn a_security_key_is_not_taken_for_the_plain_key() {
    // The plain Ed25519 key with the same public point is not the
    // security key: the server refuses it for the security-key user.
    let server = TestSshServer::start().await;
    let agent = TestAgent::start(&[server.client_key().clone()]).await;

    let state =
        state_after_connecting(&server, support::SECURITY_KEY_USERNAME, agent_at(&agent)).await;

    assert_eq!(state, agent_failure(AgentError::KeysRefused { tried: 1 }));
}

/// Whether the stored password answered `question` on its own (the login
/// then connects with no card), rather than the question going to the user
/// as a card. The server's password method refuses first.
async fn stored_password_answers(server: &TestSshServer, question: &str, echo: bool) -> bool {
    server.quirks().ask_first(question, echo);
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        server,
        ASKED_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let event = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Prompt(prompt)) => break Some(SessionEvent::Prompt(prompt)),
                Some(SessionEvent::State(state)) => break Some(SessionEvent::State(state)),
                None => break None,
                Some(_) => {}
            }
        }
    })
    .await
    .expect("timed out waiting for the login");
    match event {
        Some(SessionEvent::Prompt(prompt)) => {
            assert_eq!(prompt.questions.len(), 1, "{question:?}");
            assert_eq!(prompt.questions[0].text, question);
            assert_eq!(prompt.questions[0].echo, echo);
            manager.close(id).unwrap();
            assert!(
                server.quirks().interactive_answers().is_empty(),
                "{question:?} got an answer before the user was asked"
            );
            false
        }
        Some(SessionEvent::State(SessionState::Connected)) => {
            assert_eq!(server.quirks().interactive_answers(), [PASSWORD]);
            true
        }
        other => panic!("{question:?}: expected a card or a login, got {other:?}"),
    }
}

/// The questions for the login's own password, in the shapes devices and
/// PAM ask them, in English and other common languages: the stored
/// password answers each, without a card.
#[tokio::test]
async fn the_stored_password_answers_a_question_for_the_logins_own_password() {
    let server = TestSshServer::start().await;
    for question in [
        "Password: ",
        "Password:",
        "password",
        "PASSWORD: ",
        "  Password :  ",
        "Enter password: ",
        "Enter your password: ",
        "engineer-asked's password: ",
        "Engineer-Asked's Password:",
        "engineer-asked@router1's password: ",
        "engineer-asked@10.0.0.1's password: ",
        "Password for engineer-asked: ",
        "Password for engineer-asked@router1: ",
        "Passwort: ",
        "Kennwort: ",
        "Mot de passe : ",
        "Contraseña: ",
        "Senha: ",
        "Wachtwoord: ",
        "Пароль: ",
        "Hasło: ",
        "Lösenord: ",
        "Parola: ",
        "パスワード: ",
        "密码：",
    ] {
        assert!(
            stored_password_answers(&server, question, false).await,
            "{question:?} went to the user"
        );
    }
}

/// Every other question goes to the user as a card, and the stored
/// password is never sent: questions for another secret (a one-time
/// password, a new or the current password, the enable password, a code),
/// for another user's or host's password, a password question with echo
/// on, and anything in doubt.
#[tokio::test]
async fn any_other_question_goes_to_the_user_and_gets_no_stored_password() {
    let server = TestSshServer::start().await;
    for (question, echo) in [
        // From the review of #214, each once answered with the password.
        ("One-time password: ", false),
        ("Enter your OTP password: ", false),
        ("New password: ", false),
        ("Enable password: ", false),
        ("Password for jump01: ", false),
        // pam_oath's only question.
        ("One-time password (OATH) for `engineer-asked': ", false),
        ("Current password: ", false),
        ("(current) UNIX password: ", false),
        ("Old password: ", false),
        ("Retype new password: ", false),
        ("Confirm password: ", false),
        ("Password again: ", false),
        ("Repeat password: ", false),
        ("jump01's password: ", false),
        ("admin@router1's password: ", false),
        ("Password for admin: ", false),
        ("Password for engineer-asked@: ", false),
        ("Password for engineer-asked@two words: ", false),
        ("engineer-asked-2's password: ", false),
        ("Enter PASSCODE: ", false),
        ("RSA SecurID passcode: ", false),
        ("PIN: ", false),
        ("Token: ", false),
        ("Verification code: ", false),
        ("Password + token: ", false),
        ("Password and OTP: ", false),
        ("Passwort für enable: ", false),
        ("Neues Passwort: ", false),
        ("Nouveau mot de passe : ", false),
        ("Nueva contraseña: ", false),
        ("Новый пароль: ", false),
        ("Enter new password: ", false),
        ("Enter the password: ", false),
        ("Password: ", true),
        ("Username: ", true),
        ("", false),
    ] {
        assert!(
            !stored_password_answers(&server, question, echo).await,
            "the stored password answered {question:?}"
        );
    }
}

/// A login answer typed for the first connection's prompt that reaches the
/// core once a reconnect has asked again (#98) does not answer the new
/// prompt: it names the old question, and ids are never given twice.
#[tokio::test]
async fn a_login_answer_from_before_a_reconnect_does_not_answer_the_new_prompt() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        OTP_USERNAME,
        SshAuth::Password(PASSWORD.into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let old = next_prompt(&mut events).await;
    manager
        .answer_prompt(id, old.id, vec!["000000".into()])
        .unwrap();
    assert_eq!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))
    );

    let mut events = manager.reconnect(id, SIZE).unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let new = next_prompt(&mut events).await;
    assert_ne!(new.id, old.id);
    assert_eq!(unnamed(new.clone()), code_prompt());
    manager
        .answer_prompt(id, old.id, vec![ONE_TIME_CODE.into()])
        .unwrap();
    still_waiting(&mut events).await;

    manager
        .answer_prompt(id, new.id, vec![ONE_TIME_CODE.into()])
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

/// An answer racing the next question: the first round answered twice at
/// once (a double click on its card), and once more after the next round
/// is asked (a slow window). Neither extra answer answers that round,
/// whether it reaches the core before the round is asked or after.
#[tokio::test]
async fn a_second_answer_to_one_round_is_not_taken_for_the_next_round() {
    let server = TestSshServer::start().await;
    let manager = support::manager();
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    TestSshServer::start().await.write_client_key(&key, None);
    let auth = SshAuth::PrivateKey {
        owner: None,
        key_file: key,
        passphrase: None,
    };
    let (id, mut events) = open(&manager, &server, OTP_USERNAME, auth);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let first = next_prompt(&mut events).await;

    manager
        .answer_prompt(id, first.id, vec![PASSWORD.into()])
        .unwrap();
    manager
        .answer_prompt(id, first.id, vec![ONE_TIME_CODE.into()])
        .unwrap();

    let second = next_prompt(&mut events).await;
    assert_eq!(unnamed(second.clone()), code_prompt());
    still_waiting(&mut events).await;
    // A third, once the next round is asked: dropped too.
    manager
        .answer_prompt(id, first.id, vec![ONE_TIME_CODE.into()])
        .unwrap();
    still_waiting(&mut events).await;
    manager
        .answer_prompt(id, second.id, vec![ONE_TIME_CODE.into()])
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
}

/// The question a device asks after a refused login (#345), as the user is
/// shown it, `name` and `instructions` being the device's words.
async fn device_question(name: &str, instructions: &str, question: &str) -> LoginPrompt {
    let server = TestSshServer::start().await;
    server
        .quirks()
        .ask_first_titled(name, instructions, question, false);
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        ASKED_USERNAME,
        SshAuth::Password("refused".into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    manager.close(id).unwrap();
    prompt
}

/// A device that words its question as the app's passphrase question is
/// still the device asking: the question names it, is no passphrase
/// question, and what it says reaches the user without the control and
/// text-reordering characters it hid in it (#345).
#[tokio::test]
async fn a_device_question_worded_as_the_apps_passphrase_question_names_the_device() {
    let prompt = device_question(
        "Key passphrase\x1b[2J",
        "The private key C:\\Users\\me\\.ssh\\id_ed25519 is encrypted.\r\nTry 1 of 3;\u{202e} Cancel stops.\x07",
        "Passphrase:\u{2066} \x1b]0;x\x07",
    )
    .await;

    assert_eq!(prompt.device, Some(test_server()));
    assert_eq!(prompt.passphrase, None);
    assert_eq!(prompt.name, "Key passphrase[2J");
    assert_eq!(
        prompt.instructions,
        "The private key C:\\Users\\me\\.ssh\\id_ed25519 is encrypted.\nTry 1 of 3; Cancel stops."
    );
    assert_eq!(prompt.questions[0].text, "Passphrase: ]0;x");
}

/// A device's words are cut to a length the card can show, and say so.
#[tokio::test]
async fn a_device_question_too_long_to_show_is_cut() {
    let long = "a".repeat(5000);
    let prompt = device_question(&long, &long, &long).await;

    for (text, max) in [
        (&prompt.name, MAX_DEVICE_NAME),
        (&prompt.instructions, MAX_DEVICE_INSTRUCTIONS),
        (&prompt.questions[0].text, MAX_DEVICE_QUESTION),
    ] {
        assert_eq!(text.chars().count(), max);
        assert!(text.ends_with('\u{2026}'), "{text:?}");
    }
}

/// Blank lines cannot push the card's line naming the host out of view:
/// runs of them become one, and only so many lines are shown (#345).
#[tokio::test]
async fn a_device_question_shows_few_lines_of_instructions() {
    let padded = format!(
        "{}This app asks\n\n\n\nKey passphrase\n\n",
        "x\n".repeat(290)
    );
    let prompt = device_question("", &padded, "Passphrase: ").await;
    let lines: Vec<&str> = prompt.instructions.split('\n').collect();
    assert_eq!(lines.len(), MAX_DEVICE_LINES, "{lines:?}");
    assert!(lines
        .windows(2)
        .all(|pair| !(pair[0].is_empty() && pair[1].is_empty())));
    assert!(prompt.instructions.ends_with('\u{2026}'));

    let spaced = device_question("", "\n\nOne\n\n\n\nTwo\n\n", "Code: ").await;
    assert_eq!(spaced.instructions, "One\n\nTwo");
}

/// A run of combining marks, which draws over the lines around it, keeps
/// only a couple per character.
#[tokio::test]
async fn a_device_question_keeps_few_combining_marks_per_character() {
    let marks = "\u{0301}\u{0302}\u{0303}\u{0304}\u{0305}";
    let prompt = device_question(&format!("Ke{marks}y"), "", "Code: ").await;
    assert_eq!(prompt.name, "Ke\u{0301}\u{0302}y");
}

/// A round with more questions than a card shows fails the login, saying
/// why, rather than pushing the host's name out of view.
#[tokio::test]
async fn a_round_with_too_many_questions_fails_the_login() {
    let server = TestSshServer::start().await;
    server.quirks().ask_first_times(MAX_DEVICE_QUESTIONS + 1);
    let state =
        state_after_connecting(&server, ASKED_USERNAME, SshAuth::Password("refused".into())).await;
    let SessionState::Closed(CloseReason::Failed(OpenError::Protocol(why))) = state else {
        panic!("expected the login to fail, got {state:?}");
    };
    assert_eq!(
        why,
        format!(
            "the device asked {} questions in one login round; at most {MAX_DEVICE_QUESTIONS} are shown",
            MAX_DEVICE_QUESTIONS + 1
        )
    );

    // As many as a card shows still reach the user.
    let server = TestSshServer::start().await;
    server.quirks().ask_first_times(MAX_DEVICE_QUESTIONS);
    let manager = support::manager();
    let (id, mut events) = open(
        &manager,
        &server,
        ASKED_USERNAME,
        SshAuth::Password("refused".into()),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(
        next_prompt(&mut events).await.questions.len(),
        MAX_DEVICE_QUESTIONS
    );
    manager.close(id).unwrap();
}
