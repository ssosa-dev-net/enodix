//! A locked keyring on Linux (#97 review): every keychain call is refused
//! at once with a reason that says to unlock it in the desktop, nothing
//! asks for a password, nothing waits, and nothing is written.
//!
//! The test locks the session's default collection, so it runs only in a
//! throwaway GNOME Keyring it can unlock again: `ENODIX_TEST_KEYRING_PASSWORD`
//! (the keyring's password) and `ENODIX_GNOME_KEYRING` (the daemon to run,
//! `gnome-keyring-daemon` if unset) are set by CI and `npm run test:linux`,
//! never on a desktop. It is the only test in this binary, so no other
//! test sees the keyring locked. Entries are named under a random
//! `enodix-test-*` prefix.
#![cfg(target_os = "linux")]

mod support;

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, KeychainStore, ProfileAuth, SecretValue, StoreError,
};
use secret_service::blocking::SecretService;
use secret_service::EncryptionType;
use support::keychain::{keychain_here, TEST_PREFIX};

const PASSWORD_VARIABLE: &str = "ENODIX_TEST_KEYRING_PASSWORD";
const DAEMON_VARIABLE: &str = "ENODIX_GNOME_KEYRING";
const SCOPE: &str = "/enodix-test/locked";

/// Unlocks the default collection again when dropped, pass or fail: the
/// daemon replaced by one started with the password.
struct Locked {
    password: String,
}

impl Locked {
    fn lock(password: String) -> Self {
        let service = SecretService::connect(EncryptionType::Dh).unwrap();
        let collection = service.get_default_collection().unwrap();
        collection.lock().unwrap();
        assert!(collection.is_locked().unwrap());
        Self { password }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let daemon =
            std::env::var(DAEMON_VARIABLE).unwrap_or_else(|_| "gnome-keyring-daemon".into());
        let mut child = Command::new(daemon)
            .args(["--replace", "--unlock", "--components=secrets"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(self.password.as_bytes());
        let _ = child.wait();
        // The new daemon takes the bus name a moment after it starts.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let unlocked = SecretService::connect(EncryptionType::Dh)
                .and_then(|service| service.get_default_collection()?.is_locked())
                .is_ok_and(|locked| !locked);
            if unlocked {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("the test keyring was not unlocked again");
    }
}

fn profile() -> CredentialProfile {
    CredentialProfile {
        name: "core".into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: "pw".into(),
        },
        enable_secret: None,
    }
}

/// Every item under `prefix`, found through a connection of its own.
fn items_under(prefix: &str) -> usize {
    let service = SecretService::connect(EncryptionType::Dh).unwrap();
    let found = service
        .search_items(std::collections::HashMap::from([("service", prefix)]))
        .unwrap();
    found.unlocked.len() + found.locked.len()
}

#[test]
fn a_locked_keyring_refuses_every_call_at_once_and_asks_nothing() {
    let Ok(password) = std::env::var(PASSWORD_VARIABLE) else {
        eprintln!("{PASSWORD_VARIABLE} is not set: no throwaway keyring to lock, skipped");
        return;
    };
    if !keychain_here() {
        return;
    }
    let suffix: u64 = rand::random();
    let prefix = format!("{TEST_PREFIX}{suffix:016x}");
    let store = KeychainStore::new(prefix.clone());
    // The connection is made while the keyring is open, as in an app that
    // was started before it was locked.
    assert_eq!(KeychainStore::unavailable(), None);
    assert_eq!(store.get(SCOPE, "core").unwrap(), None);

    {
        let _locked = Locked::lock(password);
        type Call<'a> = Box<dyn Fn() -> Result<(), StoreError> + 'a>;
        let calls: [(&str, Call); 8] = [
            ("put", Box::new(|| store.put(SCOPE, &profile()))),
            ("get", Box::new(|| store.get(SCOPE, "core").map(drop))),
            ("list", Box::new(|| store.list(SCOPE).map(drop))),
            ("delete", Box::new(|| store.delete(SCOPE, "core").map(drop))),
            (
                "put_secret",
                Box::new(|| store.put_secret(SCOPE, "token", &SecretValue::new("s3cret"))),
            ),
            (
                "secret_names",
                Box::new(|| store.secret_names(SCOPE).map(drop)),
            ),
            ("contents", Box::new(|| store.contents().map(drop))),
            ("count_all", Box::new(|| store.count_all().map(drop))),
        ];
        for (name, call) in calls {
            let started = Instant::now();
            let error = call().expect_err(name);
            assert!(
                error.to_string().contains("the keyring is locked"),
                "{name}: {error}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "{name} took {:?}",
                started.elapsed()
            );
        }
    }

    // Unlocked again: nothing was written meanwhile.
    assert_eq!(items_under(&prefix), 0);
}
