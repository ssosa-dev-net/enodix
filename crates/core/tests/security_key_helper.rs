//! Asking a security key through OpenSSH's `ssh-sk-helper` (#124), which is
//! how it is done on Linux: against a stand-in for the helper
//! (`support/sk_helper_command.rs`), which reads a request as strictly as
//! OpenSSH does. No test runs the real one.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::session::{
    Authenticator, OpenOptions, SecurityKeyFailure, SecurityKeyRequest, SessionTarget, SshAuth,
    SshSkHelper, SshTarget, TerminalSize,
};
use russh::keys::signature::Verifier;
use russh::keys::ssh_key::Signature;
use support::security_key::{Does, SoftwareKey};
use support::{manager, output_ending_with, TestSshServer, PROMPT, USERNAME, WAIT};
use tempfile::TempDir;
use zeroize::Zeroizing;

const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-test-sk-helper");
const MESSAGE: &[u8] = b"what the server wants signed";

/// The stand-in in a folder of its own, with a security key.
struct Helper {
    key: SoftwareKey,
    folder: TempDir,
}

impl Helper {
    fn new(key: SoftwareKey) -> Self {
        let folder = TempDir::new().unwrap();
        std::fs::copy(STAND_IN, program(folder.path())).unwrap();
        key.write_device(&folder.path().join("device"));
        Self { key, folder }
    }

    fn does(&self, what: &str) {
        std::fs::write(self.folder.path().join("answer.txt"), what).unwrap();
    }

    fn at(&self) -> SshSkHelper {
        SshSkHelper::at(program(self.folder.path()))
    }

    async fn ask(&self, pin: Option<&str>) -> Result<Signature, SecurityKeyFailure> {
        self.ask_within(pin, WAIT).await
    }

    async fn ask_within(
        &self,
        pin: Option<&str>,
        limit: Duration,
    ) -> Result<Signature, SecurityKeyFailure> {
        let request = SecurityKeyRequest::new(
            Arc::new(self.key.private()),
            MESSAGE.to_vec(),
            pin.map(|pin| Zeroizing::new(pin.to_owned())),
            limit,
        );
        tokio::time::timeout(WAIT, self.at().sign(request))
            .await
            .expect("an answer in time")
    }

    /// The stand-in's process, once it has started.
    async fn running(&self) -> u32 {
        let file = self.folder.path().join("running");
        tokio::time::timeout(WAIT, async {
            loop {
                if let Some(id) = std::fs::read_to_string(&file)
                    .ok()
                    .and_then(|id| id.parse().ok())
                {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the helper starts")
    }
}

/// The process is gone, soon.
fn ended(process: u32) {
    let left = support::processes::wait_gone(&[process], WAIT);
    assert!(left.is_empty(), "the helper still runs");
}

fn program(folder: &Path) -> PathBuf {
    folder.join(format!("ssh-sk-helper{}", std::env::consts::EXE_SUFFIX))
}

#[tokio::test]
async fn both_kinds_of_key_sign() {
    for key in [SoftwareKey::ed25519(), SoftwareKey::ecdsa()] {
        let helper = Helper::new(key);
        helper.does("sign");
        let signature = helper.ask(None).await.unwrap();
        helper
            .key
            .public()
            .key_data()
            .verify(MESSAGE, &signature)
            .unwrap();
    }
}

/// The whole way, as on Linux: a login to the test server, which checks the
/// signature.
#[tokio::test]
async fn a_login_goes_through_the_helper() {
    let helper = Helper::new(SoftwareKey::ed25519());
    helper.does("sign");
    helper.key.does(Does::Through(Arc::new(helper.at())));
    let server = TestSshServer::start().await;
    server.quirks().authorize(&helper.key.public());
    let file = helper.folder.path().join("id_ed25519_sk");
    helper.key.write(&file, None);
    let target = SshTarget {
        username: USERNAME.into(),
        auth: SshAuth::PrivateKey {
            key_file: file,
            passphrase: None,
            owner: None,
        },
        ..server.target()
    };
    let manager = manager();
    let (_id, mut events) = manager.open_with(
        SessionTarget::Ssh(target),
        TerminalSize { cols: 80, rows: 24 },
        OpenOptions {
            attended: true,
            ..OpenOptions::default()
        },
    );
    while support::next_state(&mut events).await != enodix_core::session::SessionState::Connected {}
    output_ending_with(&mut events, PROMPT).await;
}

#[tokio::test]
async fn a_pin_reaches_the_helper_when_it_asks_for_one() {
    let helper = Helper::new(SoftwareKey::ed25519());
    helper.does("pin 271828");
    let failure = |answer: Result<_, _>| answer.unwrap_err();
    assert_eq!(
        failure(helper.ask(None).await),
        SecurityKeyFailure::PinNeeded
    );
    assert_eq!(
        failure(helper.ask(Some("000000")).await),
        SecurityKeyFailure::PinRefused
    );
    helper.ask(Some("271828")).await.unwrap();
}

#[tokio::test]
async fn the_helpers_errors_are_told_apart() {
    let helper = Helper::new(SoftwareKey::ed25519());
    helper.does("error 60");
    assert_eq!(
        helper.ask(None).await.unwrap_err(),
        SecurityKeyFailure::NotFound
    );
    helper.does("error 59");
    let failure = helper.ask(None).await.unwrap_err();
    assert!(
        matches!(&failure, SecurityKeyFailure::Unavailable(why) if why.contains("support")),
        "{failure:?}"
    );
    // The one code of a security key that was not touched, and others.
    helper.does("error 4");
    let failure = helper.ask(None).await.unwrap_err().to_string();
    assert!(
        failure.contains("may not have been touched in time"),
        "{failure}"
    );
    helper.does("error 24");
    let failure = helper.ask(None).await.unwrap_err().to_string();
    assert!(
        failure.contains("error 24") && failure.contains("told to fail"),
        "{failure}"
    );
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_is_refused() {
    let helper = Helper::new(SoftwareKey::ed25519());
    let unreadable = [
        "nothing",
        "flood",
        "raw 00",
        // Another version; more than its length; a type there is not; a
        // signature that is none; a string longer than what is there.
        "raw 0000000906000000000000003c",
        "raw 0000000905000000000000003c00",
        "raw 0000000505000000ff",
        "raw 00000009050000000100000000",
        "raw 000000090500000001ffffffff",
    ];
    for does in unreadable {
        helper.does(does);
        let failure = helper.ask(None).await.unwrap_err();
        assert!(
            matches!(&failure, SecurityKeyFailure::Failed(why) if why.contains("no answer")),
            "{does}: {failure:?}"
        );
    }
}

#[tokio::test]
async fn a_helper_that_never_answers_is_ended_with_the_request() {
    let helper = Helper::new(SoftwareKey::ed25519());
    helper.does("hang");
    // Out of time.
    let failure = helper
        .ask_within(None, Duration::from_millis(1500))
        .await
        .unwrap_err();
    assert_eq!(failure, SecurityKeyFailure::TimedOut);
    ended(helper.running().await);
    // Given up.
    std::fs::remove_file(helper.folder.path().join("running")).unwrap();
    let request =
        SecurityKeyRequest::new(Arc::new(helper.key.private()), MESSAGE.to_vec(), None, WAIT);
    let asking = tokio::spawn(helper.at().sign(request));
    let process = helper.running().await;
    asking.abort();
    let _ = asking.await;
    ended(process);
}

#[tokio::test]
async fn a_helper_that_is_not_there_is_named() {
    let folder = TempDir::new().unwrap();
    let program = program(folder.path());
    let request = SecurityKeyRequest::new(
        Arc::new(SoftwareKey::ed25519().private()),
        MESSAGE.to_vec(),
        None,
        WAIT,
    );
    let failure = SshSkHelper::at(&program).sign(request).await.unwrap_err();
    assert!(
        failure.to_string().contains(&program.display().to_string()),
        "{failure}"
    );
}
