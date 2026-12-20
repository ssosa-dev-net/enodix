//! A key passphrase remembered until the app closes is asked again after
//! the vault is locked (#96).
//!
//! In a test binary of its own: the passphrases remembered are the
//! process's, and every lock forgets them all
//! (`forget_key_passphrases`). Beside the other lock tests, which run in
//! parallel in one process, any of their locks could come between this
//! test's remembering and its next session, which would then ask.

mod support;

use std::fs;
use std::sync::Arc;

use enodix_core::credentials::{vault_file, ActiveStore, MemoryStore, VaultLocker};
use enodix_core::session::{SessionState, SessionTarget, SshAuth, SshTarget, TerminalSize};
use support::{next_prompt, next_state, output_ending_with, TestSshServer, PROMPT, USERNAME};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const MASTER: &str = "correct horse battery staple";

#[tokio::test]
async fn a_remembered_key_passphrase_is_asked_again_after_a_lock() {
    const PASSPHRASE: &str = "open sesame";
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&data),
    ));
    store.turn_on(MASTER, MASTER).unwrap();
    let manager = support::manager();
    let locker = VaultLocker::new(store, manager.clone());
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
    let open = || manager.open(SessionTarget::Ssh(target.clone()), SIZE);

    let (id, mut events) = open();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    manager
        .answer_prompt(id, prompt.id, vec![PASSPHRASE.into(), "session".into()])
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    // Remembered: the next session asks nothing.
    let (_, mut events) = open();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;

    locker.lock().unwrap();

    let (_, mut events) = open();
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    next_prompt(&mut events).await;
}
