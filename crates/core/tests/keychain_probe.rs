//! The Secret Service looked for again (#356): a keychain that was not
//! there when the app first looked (the desktop's keyring not answering
//! yet) is used once it is, without a restart.
//!
//! The test points the session bus at a socket that is not there, so the
//! first look fails, then puts the bus back and looks again. It is the only
//! test in this binary, so no other test sees the bus missing. The second
//! half needs a Secret Service (as `keychain_here` says: CI and
//! `npm run test:linux` start one); entries are named under a random
//! `enodix-test-*` prefix.
#![cfg(target_os = "linux")]

mod support;

use enodix_core::credentials::{CredentialProfile, CredentialStore, KeychainStore, ProfileAuth};
use support::keychain::{keychain_here, TEST_PREFIX};

const BUS_VARIABLE: &str = "DBUS_SESSION_BUS_ADDRESS";
const SCOPE: &str = "/enodix-test/probe";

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

/// Puts the session bus back and removes everything under the test's
/// prefix when dropped, pass or fail.
struct Cleanup {
    bus: Option<std::ffi::OsString>,
    store: KeychainStore,
}

impl Cleanup {
    fn bus_back(&self) {
        match &self.bus {
            Some(bus) => std::env::set_var(BUS_VARIABLE, bus),
            None => std::env::remove_var(BUS_VARIABLE),
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.bus_back();
        KeychainStore::look_again();
        if KeychainStore::unavailable().is_none() {
            let _ = self.store.remove_all();
        }
    }
}

#[test]
fn a_keychain_not_answering_at_first_is_used_once_it_answers() {
    let cleanup = Cleanup {
        bus: std::env::var_os(BUS_VARIABLE),
        store: KeychainStore::new(format!("{TEST_PREFIX}{:016x}", rand::random::<u64>())),
    };
    let store = &cleanup.store;
    let nowhere = tempfile::TempDir::new().unwrap();
    std::env::set_var(
        BUS_VARIABLE,
        format!("unix:path={}", nowhere.path().join("no-bus").display()),
    );

    let missing = KeychainStore::unavailable();
    assert!(missing.is_some(), "a keychain on a bus that is not there");
    assert!(store.put(SCOPE, &profile()).is_err());

    // The bus is back. Without being told, the failure is kept a while: a
    // store call does not wait for a new look each time.
    cleanup.bus_back();
    assert_eq!(KeychainStore::unavailable(), missing);

    // Told (the Credentials view opened), it looks again at once.
    KeychainStore::look_again();
    if !keychain_here() {
        return;
    }
    assert_eq!(KeychainStore::unavailable(), None);
    store.put(SCOPE, &profile()).unwrap();
    assert_eq!(store.get(SCOPE, "core").unwrap(), Some(profile()));
    // `cleanup` removes it.
}
