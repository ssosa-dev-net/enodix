//! Nothing is remembered across or during a lock (#355): a key passphrase
//! asked for before the vault locked and given after it opens the key for
//! that login only, none is remembered while the vault stays locked, and a
//! lock with the vault off still forgets what was remembered. A locked vault
//! that is started over is off: remembering goes on (#615).
//!
//! In a test binary of its own, one test: the passphrases remembered, and
//! whether remembering is held, are the process's.

mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::credentials::{vault_file, ActiveStore, MemoryStore, VaultLocker};
use enodix_core::session::{
    SessionEvent, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth,
    SshTarget, TerminalSize,
};
use support::{next_prompt, next_state, TestSshServer, USERNAME};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const MASTER: &str = "correct horse battery staple";
const PASSPHRASE: &str = "open sesame";

fn store_at(data: &Path) -> Arc<ActiveStore> {
    fs::create_dir_all(data).unwrap();
    Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(data),
    ))
}

/// The output until the session connects.
async fn connects(events: &mut SessionEvents) -> String {
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    output.extend_from_slice(&bytes);
                }
                Some(SessionEvent::State(SessionState::Connected)) => return,
                Some(SessionEvent::State(SessionState::Closed(reason))) => {
                    panic!("closed: {reason}")
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
    .expect("timed out waiting for the session to connect");
    String::from_utf8_lossy(&output).into_owned()
}

/// Opens a session with `target`, answers its passphrase card with
/// "remember until the app closes" once `between` has run, and returns
/// what it wrote until it connected.
async fn answered_after(
    manager: &SessionManager,
    target: &SshTarget,
    between: impl FnOnce(),
) -> String {
    let (id, mut events): (SessionId, _) = manager.open(SessionTarget::Ssh(target.clone()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    assert!(prompt.passphrase.is_some(), "{prompt:?}");
    between();
    manager
        .answer_prompt(id, prompt.id, vec![PASSPHRASE.into(), "session".into()])
        .unwrap();
    connects(&mut events).await
}

/// Whether a new session to `target` asks for the passphrase.
async fn asks(manager: &SessionManager, target: &SshTarget) -> bool {
    let (_, mut events) = manager.open(SessionTarget::Ssh(target.clone()), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    loop {
        match tokio::time::timeout(Duration::from_secs(20), events.next())
            .await
            .expect("timed out")
        {
            Some(SessionEvent::Prompt(_)) => return true,
            Some(SessionEvent::State(SessionState::Connected)) => return false,
            Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
            Some(_) => {}
            None => panic!("the session ended"),
        }
    }
}

#[tokio::test]
async fn nothing_is_remembered_across_or_during_a_lock() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let store = store_at(&temp.path().join("data"));
    store.turn_on(MASTER, MASTER).unwrap();
    let manager = support::manager();
    let locker = VaultLocker::new(store.clone(), manager.clone());
    let key = temp.path().join("id_ed25519");
    server.write_client_key(&key, Some(PASSPHRASE));
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::PrivateKey {
            owner: None,
            key_file: key.clone(),
            passphrase: None,
        },
        ..server.target()
    };

    // Asked before the lock, given after it: this login only.
    let output = answered_after(&manager, &target, || {
        locker.lock().unwrap();
    })
    .await;
    assert!(
        output.contains("the passphrase is not remembered"),
        "{output}"
    );
    assert!(asks(&manager, &target).await, "nothing was remembered");

    // Asked and given while the vault stays locked: not remembered either.
    answered_after(&manager, &target, || {}).await;
    assert!(
        asks(&manager, &target).await,
        "nothing is remembered while locked"
    );

    // Unlocked: remembered again.
    store.unlock(MASTER).unwrap();
    answered_after(&manager, &target, || {}).await;
    assert!(!asks(&manager, &target).await, "remembered once unlocked");

    // With the vault off, a lock still forgets what was remembered.
    let off = store_at(&temp.path().join("off"));
    let off_locker = VaultLocker::new(off, manager.clone());
    assert!(off_locker.lock().is_err(), "there is no vault to lock");
    assert!(
        asks(&manager, &target).await,
        "forgotten with the vault off"
    );
    // And remembering goes on: no vault holds it back.
    answered_after(&manager, &target, || {}).await;
    assert!(!asks(&manager, &target).await);
    off_locker.set_lock_with_computer(true);
    assert!(!off_locker.computer_locked(), "nothing to lock");
    assert!(
        asks(&manager, &target).await,
        "the computer locking forgets it"
    );

    // A locked vault that is started over is gone, and with it what held
    // remembering back.
    let gone = store_at(&temp.path().join("gone"));
    gone.turn_on(MASTER, MASTER).unwrap();
    gone.lock().unwrap();
    answered_after(&manager, &target, || {}).await;
    assert!(asks(&manager, &target).await, "held while locked");
    gone.start_over().unwrap();
    answered_after(&manager, &target, || {}).await;
    assert!(
        !asks(&manager, &target).await,
        "remembered once the vault is started over"
    );
}
