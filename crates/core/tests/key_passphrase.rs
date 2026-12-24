//! An encrypted private key with no passphrase stored asks for it (#121):
//! hidden as typed, asked again when wrong (bounded), remembered until the
//! app closes or saved in the profile if the user says so, and left out of
//! jobs unless it was given in this run of the app. Against the in-process
//! test server, with throwaway keys written into temporary folders.

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

use enodix_core::credentials::{ManagedLogin, ProfileAuth, Profiles, SecretReference};
use enodix_core::files::{BrowserEvent, FileBrowsers};
use enodix_core::job::{plan_unattended, JobStep, JobTarget, SkipReason, Unattended};
use enodix_core::session::{
    on_save_key_passphrase, CloseReason, KeyOwner, LoginPrompt, OpenError, SessionEvent,
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth, SshTarget,
    TerminalSize, PASSPHRASE_ATTEMPTS,
};
use enodix_core::workspace::HostId;
use russh::MethodKind;
use support::jobs::{host, profile, Lab};
use support::{
    next_prompt, next_state, output_ending_with, TestSshServer, CODE_QUESTION, ONE_TIME_CODE,
    OTP_USERNAME, PASSWORD, PASSWORD_QUESTION, PROMPT, USERNAME,
};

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
    open_for(manager, server, key, None)
}

/// [`open`], with the key coming from the profile `owner` names.
fn open_for(
    manager: &SessionManager,
    server: &TestSshServer,
    key: &Path,
    owner: Option<KeyOwner>,
) -> (SessionId, SessionEvents) {
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::PrivateKey {
            owner: owner.map(Box::new),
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
    assert_eq!(
        prompt.device, None,
        "the app asks it, not the device (#345)"
    );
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
async fn a_server_that_takes_no_key_asks_its_own_questions_and_not_the_passphrase() {
    // As with a key that needs no passphrase: refused, the login goes on
    // to keyboard-interactive.
    let server = TestSshServer::start_offering(&[MethodKind::KeyboardInteractive]).await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let target = SshTarget {
        username: OTP_USERNAME.into(),
        auth: SshAuth::PrivateKey {
            owner: None,
            key_file: key,
            passphrase: None,
        },
        ..server.target()
    };
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let password = next_prompt(&mut events).await;
    assert!(password.passphrase.is_none(), "{password:?}");
    assert_eq!(password.questions[0].text, PASSWORD_QUESTION);
    manager
        .answer_prompt(id, password.id, vec![PASSWORD.into()])
        .unwrap();
    let code = next_prompt(&mut events).await;
    assert_eq!(code.questions[0].text, CODE_QUESTION);
    manager
        .answer_prompt(id, code.id, vec![ONE_TIME_CODE.into()])
        .unwrap();

    assert_eq!(next_state(&mut events).await, SessionState::Connected);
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

/// Everything the session prints until the shell's prompt, once connected:
/// the notices that come before the connection included.
async fn shown_until_prompt(events: &mut SessionEvents) -> String {
    let mut shown = Vec::new();
    let mut connected = false;
    while !(connected && shown.ends_with(PROMPT)) {
        match tokio::time::timeout(std::time::Duration::from_secs(10), events.next())
            .await
            .expect("the session went quiet")
        {
            Some(SessionEvent::Output(bytes)) => {
                events.acknowledge(bytes.len());
                shown.extend_from_slice(&bytes);
            }
            Some(SessionEvent::State(SessionState::Connected)) => connected = true,
            Some(_) => {}
            None => panic!("the session ended"),
        }
    }
    String::from_utf8_lossy(&shown).into_owned()
}

/// What the saver was asked to save: key file, profile, passphrase.
static SAVED: Mutex<Vec<(PathBuf, String, String)>> = Mutex::new(Vec::new());

/// Installs the saver every test of this file shares (it is one per
/// process): it notes what it is given and refuses a key file whose name
/// starts with `locked`, as a locked vault would.
fn install_saver() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        on_save_key_passphrase(|key, owner, passphrase| {
            if key
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("locked"))
            {
                return Err("the vault is locked".into());
            }
            SAVED.lock().unwrap().push((
                key.to_path_buf(),
                owner.profile.clone(),
                passphrase.to_owned(),
            ));
            Ok(())
        });
    });
}

fn saved_for(key: &Path) -> Vec<(PathBuf, String, String)> {
    SAVED
        .lock()
        .unwrap()
        .iter()
        .filter(|(file, ..)| file == key)
        .cloned()
        .collect()
}

fn owner(profile: &str) -> KeyOwner {
    KeyOwner {
        scope: "scope".into(),
        profile: profile.into(),
    }
}

#[tokio::test]
async fn saving_in_the_profile_hands_the_passphrase_to_the_saver_once_it_opens_the_key() {
    install_saver();
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&server, &temp);
    let manager = support::manager();
    let (id, mut events) = open_for(&manager, &server, &key, Some(owner("keyed")));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    // A wrong one is never saved.
    let first = next_prompt(&mut events).await;
    assert_eq!(
        first.passphrase.as_ref().unwrap().profile.as_deref(),
        Some("keyed")
    );
    answer(&manager, id, &first, "nope", "profile");
    let second = next_prompt(&mut events).await;
    answer(&manager, id, &second, PASSPHRASE, "profile");
    connected(&mut events).await;

    // Into the profile the session used, by name.
    assert_eq!(
        saved_for(&key),
        vec![(key.clone(), "keyed".to_owned(), PASSPHRASE.to_owned())]
    );
}

#[tokio::test]
async fn a_save_that_fails_is_told_in_the_session_without_the_passphrase() {
    install_saver();
    let server = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("locked_key");
    server.write_client_key(&key, Some(PASSPHRASE));
    let manager = support::manager();
    let (id, mut events) = open_for(&manager, &server, &key, Some(owner("keyed")));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "profile");

    // The login goes on; the pane says why nothing was saved.
    let shown = shown_until_prompt(&mut events).await;
    assert!(
        shown.contains("could not be saved in the profile: the vault is locked"),
        "{shown}"
    );
    assert!(!shown.contains(PASSPHRASE), "{shown}");

    // A login with no profile behind it says so too.
    let plain = temp.path().join("plain_key");
    server.write_client_key(&plain, Some(PASSPHRASE));
    let (id, mut events) = open(&manager, &server, &plain);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "profile");
    let shown = shown_until_prompt(&mut events).await;
    assert!(
        shown.contains("does not come from a credential profile"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_save_that_fails_is_told_in_the_files_tab_without_the_passphrase() {
    install_saver();
    let server = TestSshServer::start().await;
    let folder = tempfile::TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("locked_files_key");
    server.write_client_key(&key, Some(PASSPHRASE));
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::PrivateKey {
            owner: Some(Box::new(owner("keyed"))),
            key_file: key,
            passphrase: None,
        },
        ..server.target()
    };
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open("r1", target, support::known_hosts(), None, None);
    async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
        tokio::time::timeout(support::WAIT, events.recv())
            .await
            .expect("the browser went quiet")
            .expect("the browser ended")
    }
    match next(&mut events).await {
        BrowserEvent::Prompt { prompt } => assert!(prompt.passphrase.is_some()),
        other => panic!("expected the passphrase question, got {other:?}"),
    }
    browsers.answer(id, vec![PASSPHRASE.into(), "profile".into()]);

    // The tab is told why nothing was saved, and the login goes on.
    match next(&mut events).await {
        BrowserEvent::Notice { text } => {
            assert!(
                text.contains("could not be saved in the profile: the vault is locked"),
                "{text}"
            );
            assert!(!text.contains(PASSPHRASE), "{text}");
        }
        other => panic!("expected a notice, got {other:?}"),
    }
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
}

#[test]
fn a_saved_passphrase_goes_to_the_profile_the_session_used_and_no_other() {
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
    lab.put(keyed("twin", &key, None));
    lab.put(keyed("elsewhere", &temp.path().join("other"), None));
    lab.put(keyed("stored", &key, Some("already")));
    let profiles = Profiles::new(&lab.store, &lab.workspace);
    let used = KeyOwner {
        scope: lab.workspace.credential_scope(),
        profile: "bare".into(),
    };

    profiles
        .save_key_passphrase(&used, &key, PASSPHRASE)
        .unwrap();

    let passphrase_of = |name: &str| match &profiles.profile(name).unwrap().unwrap().auth {
        ProfileAuth::PrivateKey { passphrase, .. } => passphrase.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(passphrase_of("bare").as_deref(), Some(PASSPHRASE));
    assert_eq!(
        passphrase_of("twin"),
        None,
        "another profile with the same key"
    );
    assert_eq!(passphrase_of("elsewhere"), None);
    assert_eq!(passphrase_of("stored").as_deref(), Some("already"));

    // A profile that no longer uses the key file is refused.
    let moved = KeyOwner {
        profile: "elsewhere".into(),
        ..used.clone()
    };
    assert!(profiles
        .save_key_passphrase(&moved, &key, PASSPHRASE)
        .is_err());
    assert_eq!(passphrase_of("elsewhere"), None);

    // The session's workspace is no longer the open one: nothing is saved,
    // not even into a profile of the same name.
    let other_workspace = KeyOwner {
        scope: "another workspace".into(),
        profile: "twin".into(),
    };
    assert!(profiles
        .save_key_passphrase(&other_workspace, &key, PASSPHRASE)
        .is_err());
    assert_eq!(passphrase_of("twin"), None);
}

/// The enable secret alone is in a secret manager (#177): the key's
/// passphrase is still the profile's own to keep. Not when the manager
/// keeps the passphrase.
#[test]
fn a_passphrase_is_saved_beside_an_enable_secret_a_manager_keeps() {
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    std::fs::write(&key, "x").unwrap();
    let lab = Lab::new(&[]);
    let entry = |entry: &str| SecretReference::Pass {
        entry: entry.into(),
    };
    let managed = |name: &str, secret: Option<SecretReference>| {
        let mut managed = profile(name, USERNAME);
        managed.auth = ProfileAuth::Managed(Box::new(ManagedLogin {
            auth: ProfileAuth::PrivateKey {
                key_file: key.clone(),
                passphrase: None,
            },
            secret,
            enable_secret: Some(entry("lab/enable")),
        }));
        lab.put(managed);
    };
    managed("bare", None);
    managed("kept", Some(entry("lab/passphrase")));
    let profiles = Profiles::new(&lab.store, &lab.workspace);
    let save = |profile: &str| {
        let owner = KeyOwner {
            scope: lab.workspace.credential_scope(),
            profile: profile.into(),
        };
        profiles.save_key_passphrase(&owner, &key, PASSPHRASE)
    };
    let stored = |name: &str| profiles.profile(name).unwrap().unwrap().auth.clone();

    save("bare").unwrap();
    let auth = stored("bare");
    let login = auth.managed().expect("the enable secret stays where it is");
    assert_eq!(login.enable_secret, Some(entry("lab/enable")));
    assert!(
        matches!(&login.auth, ProfileAuth::PrivateKey { passphrase: Some(kept), .. } if kept == PASSPHRASE)
    );

    let told = save("kept").unwrap_err().to_string();
    assert!(
        told.contains("passphrase of kept is kept in pass"),
        "{told}"
    );
    let auth = stored("kept");
    assert!(matches!(
        &auth.managed().unwrap().auth,
        ProfileAuth::PrivateKey {
            passphrase: None,
            ..
        }
    ));
}

#[test]
fn the_targets_of_a_workspace_name_the_profile_each_key_comes_from() {
    let temp = tempfile::TempDir::new().unwrap();
    let key = temp.path().join("id_ed25519");
    std::fs::write(&key, "x").unwrap();
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            "address: 10.0.0.1\ncredential_profile: hop\n".into(),
        ),
        (
            "router.yaml",
            "address: 10.0.0.2\ncredential_profile: own\njump_host: bastion.yaml\n".into(),
        ),
    ]);
    for name in ["hop", "own"] {
        let mut keyed = profile(name, USERNAME);
        keyed.auth = ProfileAuth::PrivateKey {
            key_file: key.clone(),
            passphrase: None,
        };
        lab.put(keyed);
    }
    let target = Profiles::new(&lab.store, &lab.workspace)
        .profile_target(&HostId::new("router.yaml"))
        .unwrap();
    let owner_of = |auth: &SshAuth| match auth {
        SshAuth::PrivateKey { owner, .. } => (**owner.as_ref().unwrap()).clone(),
        other => panic!("{other:?}"),
    };
    let scope = lab.workspace.credential_scope();
    assert_eq!(
        owner_of(&target.auth),
        KeyOwner {
            scope: scope.clone(),
            profile: "own".into()
        }
    );
    assert_eq!(
        owner_of(&target.jump_hosts[0].auth),
        KeyOwner {
            scope,
            profile: "hop".into()
        }
    );
}

/// A router behind a bastion whose profile has an encrypted key.
fn behind_a_keyed_bastion(bastion: &TestSshServer, router: &TestSshServer, key: &Path) -> Lab {
    let lab = Lab::new(&[
        (
            "bastion.yaml",
            host(bastion, "frr", "credential_profile: hop\n"),
        ),
        (
            "router.yaml",
            host(router, "frr", "jump_host: bastion.yaml\n"),
        ),
        ("scripts/show.py", "print('hello')\n".into()),
        ("_snippets.yaml", "Run: echo hi\n".into()),
    ]);
    let mut keyed = profile("hop", USERNAME);
    keyed.auth = ProfileAuth::PrivateKey {
        key_file: key.to_path_buf(),
        passphrase: None,
    };
    lab.put(keyed);
    lab
}

#[tokio::test]
async fn a_jump_hosts_key_asks_naming_the_hop_and_the_answer_reaches_that_hop() {
    install_saver();
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&bastion, &temp);
    let lab = behind_a_keyed_bastion(&bastion, &router, &key);
    let target = Profiles::new(&lab.store, &lab.workspace)
        .profile_target(&HostId::new("router.yaml"))
        .unwrap();
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Ssh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);

    let prompt = next_prompt(&mut events).await;
    assert!(
        prompt.name.starts_with("Jump host bastion.yaml"),
        "{}",
        prompt.name
    );
    let ask = prompt.passphrase.clone().expect("a passphrase question");
    assert_eq!(ask.key_file, key.display().to_string());
    assert_eq!(ask.profile.as_deref(), Some("hop"));
    answer(&manager, id, &prompt, PASSPHRASE, "profile");

    connected(&mut events).await;
    assert_eq!(bastion.forwarded(), 1);
    // Saved for the hop's profile.
    assert_eq!(
        saved_for(&key),
        vec![(key.clone(), "hop".to_owned(), PASSPHRASE.to_owned())]
    );
}

#[tokio::test]
async fn jobs_leave_out_a_host_behind_a_jump_host_whose_key_needs_a_passphrase() {
    let bastion = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let temp = tempfile::TempDir::new().unwrap();
    let key = encrypted_key(&bastion, &temp);
    let lab = behind_a_keyed_bastion(&bastion, &router, &key);
    let target = JobTarget::Hosts {
        ids: vec![HostId::new("router.yaml")],
    };
    let expected = SkipReason::KeyNeedsPassphrase {
        key_file: key.display().to_string(),
        jump_host: Some("bastion.yaml".into()),
        unattended: false,
    };

    // A snippet job reaches the device through the hop.
    let plan = lab.plan(&target, &support::jobs::snippet("Run"));
    assert!(plan.hosts.is_empty(), "{:?}", plan.hosts);
    assert_eq!(plan.skipped[0].reason, expected);

    // So does a script, through its tunnel.
    let plan = lab.plan(
        &target,
        &JobStep::Script {
            path: "scripts/show.py".into(),
        },
    );
    assert!(plan.hosts.is_empty(), "{:?}", plan.hosts);
    assert_eq!(plan.skipped[0].reason, expected);

    // Given in the app, it counts there, and not for a run with nobody to
    // ask, which another process makes (#532).
    let manager = support::manager();
    let (id, mut events) = open(&manager, &bastion, &key);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    answer(&manager, id, &prompt, PASSPHRASE, "session");
    connected(&mut events).await;
    let step = support::jobs::snippet("Run");
    let plan = lab.plan(&target, &step);
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
    let profiles = Profiles::new(&lab.store, &lab.workspace);
    let allowed = Unattended::default();
    let plan = plan_unattended(&lab.workspace, &profiles, &target, &step, None, &allowed).unwrap();
    assert!(plan.hosts.is_empty(), "{:?}", plan.hosts);
    assert_eq!(
        plan.skipped[0].reason,
        SkipReason::KeyNeedsPassphrase {
            key_file: key.display().to_string(),
            jump_host: Some("bastion.yaml".into()),
            unattended: true,
        }
    );
    let said = &plan.skipped[0].message;
    assert!(said.contains("of its jump host bastion.yaml"), "{said}");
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
            key_file: key.display().to_string(),
            jump_host: None,
            unattended: false,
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
