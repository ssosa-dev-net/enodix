//! An encrypted private key with no passphrase stored asks for it (#121):
//! hidden as typed, asked again when wrong (bounded), remembered until the
//! app closes or saved in the profile if the user says so, and left out of
//! jobs unless it was given in this run of the app. Against the in-process
//! test server, with throwaway keys written into temporary folders.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use enodix_core::credentials::{CredentialStore, ProfileAuth, Profiles};
use enodix_core::job::{JobStep, JobTarget, SkipReason};
use enodix_core::session::{
    on_save_key_passphrase, CloseReason, LoginPrompt, OpenError, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshAuth, SshTarget, TerminalSize,
    PASSPHRASE_ATTEMPTS,
};
use support::jobs::{host, profile, Lab};
use support::{next_prompt, next_state, output_ending_with, TestSshServer, PROMPT, USERNAME};

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const PASSPHRASE: &str = "open sesame";

/// An encrypted key for `server`, in `temp`.
fn encrypted_key(server: &TestSshServer, temp: &tempfile::TempDir) -> PathBuf {
    let key = temp.path().join("id_ed25519");
    server.write_client_key(&key, Some(PASSPHRASE));
    key
}

fn open(
    manager: &SessionManager,
    server: &TestSshServer,
    key: &Path,
) -> (SessionId, SessionEvents) {
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::PrivateKey {
            key_file: key.to_path_buf(),
            passphrase: None,
        },
        ..server.target()
    };
    manager.open(SessionTarget::Ssh(target), SIZE)
}

/// The answers to a passphrase question: the passphrase, then what to keep.
fn answer(manager: &SessionManager, id: SessionId, prompt: &LoginPrompt, text: &str, keep: &str) {
    manager
        .answer_prompt(id, prompt.id, vec![text.into(), keep.into()])
        .unwrap();
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

#[tokio::test]
async fn a_key_with_no_passphrase_stored_asks_for_it_hidden_and_logs_in() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let prompt = next_prompt(&mut events).await;
    let ask = prompt.passphrase.clone().expect("a passphrase question");
    assert_eq!(ask.key_file, key.display().to_string());
    assert_eq!((ask.attempt, ask.attempts, ask.wrong), (1, 3, false));
    assert!(!prompt.questions[0].echo, "the passphrase is hidden");
    assert!(
        prompt.instructions.contains("Cancel stops") && prompt.instructions.contains("1 of 3"),
        "{}",
        prompt.instructions
    );
    answer(&manager, id, &prompt, PASSPHRASE, "");

    connected(&mut events).await;
}

#[tokio::test]
async fn a_wrong_passphrase_asks_again_and_the_right_one_logs_in() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let first = next_prompt(&mut events).await;
    answer(&manager, id, &first, "nope", "");
    let second = next_prompt(&mut events).await;
    assert_ne!(second.id, first.id);
    let ask = second.passphrase.clone().unwrap();
    assert_eq!((ask.attempt, ask.wrong), (2, true));
    assert!(second.instructions.starts_with("Wrong passphrase."));
    answer(&manager, id, &second, PASSPHRASE, "");

    connected(&mut events).await;
}

#[tokio::test]
async fn an_answer_to_an_earlier_question_is_not_taken_for_the_next() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let first = next_prompt(&mut events).await;
    answer(&manager, id, &first, "nope", "");
    let second = next_prompt(&mut events).await;
    // A second click on the first question, the right passphrase or not.
    answer(&manager, id, &first, PASSPHRASE, "");
    support::still_waiting(&mut events).await;
    answer(&manager, id, &second, PASSPHRASE, "");

    connected(&mut events).await;
}

#[tokio::test]
async fn the_tries_are_bounded() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    for _ in 0..PASSPHRASE_ATTEMPTS {
        let prompt = next_prompt(&mut events).await;
        answer(&manager, id, &prompt, "nope", "");
    }

    let state = next_state(&mut events).await;
    assert!(
        matches!(
            &state,
            SessionState::Closed(CloseReason::Failed(OpenError::PrivateKey { file, reason }))
                if file == &key.display().to_string() && reason.contains("3 times")
        ),
        "{state:?}"
    );
}

#[tokio::test]
async fn cancelling_stops_the_login() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_prompt(&mut events).await;

    manager.close(id).unwrap();

    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(_)
    ));
}

#[tokio::test]
async fn a_passphrase_given_once_is_asked_for_again_next_time() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    for _ in 0..2 {
        let (id, mut events) = open(&manager, &server, &key);
        assert_eq!(next_state(&mut events).await, SessionState::Connecting);
        let prompt = next_prompt(&mut events).await;
        answer(&manager, id, &prompt, PASSPHRASE, "");
        connected(&mut events).await;
    }
}

#[tokio::test]
async fn a_remembered_passphrase_is_used_until_the_app_closes() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "session");
    connected(&mut events).await;

    // Nothing is asked now.
    let (_second, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    connected(&mut events).await;
}

#[tokio::test]
async fn a_remembered_passphrase_that_no_longer_opens_the_key_is_asked_for_again() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "session");
    connected(&mut events).await;

    // The key is changed behind the app's back.
    server.write_client_key(&key, Some("a new passphrase"));
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    assert_eq!(prompt.passphrase.as_ref().unwrap().attempt, 1);
    answer(&manager, id, &prompt, "a new passphrase", "");
    connected(&mut events).await;
}

/// What the saver below was asked to save.
static SAVED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

#[tokio::test]
async fn saving_in_the_profile_hands_the_passphrase_to_the_saver_once_it_opens_the_key() {
    on_save_key_passphrase(|key, passphrase| {
        SAVED
            .lock()
            .unwrap()
            .push((key.to_path_buf(), passphrase.to_owned()));
        true
    });
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    // A wrong one is never saved.
    let first = next_prompt(&mut events).await;
    answer(&manager, id, &first, "nope", "profile");
    let second = next_prompt(&mut events).await;
    answer(&manager, id, &second, PASSPHRASE, "profile");
    connected(&mut events).await;

    let saved = SAVED.lock().unwrap().clone();
    assert_eq!(saved, vec![(key, PASSPHRASE.to_owned())]);
}

#[test]
fn a_saved_passphrase_goes_to_the_profiles_using_the_key_and_no_others() {
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    std::fs::write(&key, "x").unwrap();
    let lab = Lab::new(&[]);
    let keyed = |name: &str, key_file: &Path, passphrase: Option<&str>| {
        let mut keyed = profile(name, USERNAME);
        keyed.auth = ProfileAuth::PrivateKey {
            key_file: key_file.to_path_buf(),
            passphrase: passphrase.map(str::to_owned),
        };
        keyed
    };
    lab.put(keyed("bare", &key, None));
    lab.put(keyed("elsewhere", &temp.path().join("other"), None));
    lab.put(keyed("stored", &key, Some("already")));
    let profiles = Profiles::new(&lab.store, &lab.workspace);

    assert_eq!(profiles.save_key_passphrase(&key, PASSPHRASE).unwrap(), 1);

    let passphrase_of = |name: &str| match profiles.profile(name).unwrap().unwrap().auth {
        ProfileAuth::PrivateKey { passphrase, .. } => passphrase,
        other => panic!("{other:?}"),
    };
    assert_eq!(passphrase_of("bare").as_deref(), Some(PASSPHRASE));
    assert_eq!(passphrase_of("elsewhere"), None);
    assert_eq!(passphrase_of("stored").as_deref(), Some("already"));
    let _ = lab.store.list(&lab.workspace.credential_scope());
}

#[tokio::test]
async fn jobs_leave_the_host_out_until_the_passphrase_is_given_in_this_run_of_the_app() {
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let lab = Lab::new(&[
        (
            "a.yaml",
            host(&server, "frr", "credential_profile: keyed\n"),
        ),
        ("_snippets.yaml", "Run: echo hi\n".into()),
    ]);
    let mut keyed = profile("keyed", USERNAME);
    keyed.auth = ProfileAuth::PrivateKey {
        key_file: key.clone(),
        passphrase: None,
    };
    lab.put(keyed);
    let target = JobTarget::Hosts {
        ids: vec![enodix_core::workspace::HostId::new("a.yaml")],
    };
    let step = support::jobs::snippet("Run");

    let before = lab.plan(&target, &step);
    assert!(before.hosts.is_empty(), "{:?}", before.hosts);
    let [skipped] = before.skipped.as_slice() else {
        panic!("{:?}", before.skipped)
    };
    assert_eq!(
        skipped.reason,
        SkipReason::KeyNeedsPassphrase {
            key_file: key.display().to_string()
        }
    );
    assert!(skipped.message.contains("encrypted"), "{}", skipped.message);

    // The same for a file job.
    let local = temp.path().join("config.txt");
    std::fs::write(&local, "hello").unwrap();
    let send = lab.plan(
        &target,
        &JobStep::SendFile {
            file: local.display().to_string(),
            destination: "/tmp".into(),
            overwrite: false,
        },
    );
    assert!(
        send.skipped
            .iter()
            .all(|host| matches!(host.reason, SkipReason::KeyNeedsPassphrase { .. })),
        "{:?}",
        send.skipped
    );

    // The user gives it in a terminal, to remember.
    let manager = support::manager();
    let (id, mut events) = open(&manager, &server, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "session");
    connected(&mut events).await;

    let after = lab.plan(&target, &step);
    assert!(after.skipped.is_empty(), "{:?}", after.skipped);
    assert_eq!(after.hosts.len(), 1);
}
