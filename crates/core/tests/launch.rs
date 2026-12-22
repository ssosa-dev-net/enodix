//! What the app takes from its command line and environment (#98): the
//! data folder always; the update address only when https or on this
//! computer; the credential store and the web links file only in a run
//! started with `--smoke`. The rules have no build-dependent branch, so
//! these tests hold for a release build as for a debug one.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;

use enodix_core::launch::{
    Launch, CREDENTIAL_STORE_VARIABLE, DATA_DIR_VARIABLE, SMOKE_ARGUMENT, UPDATE_ENDPOINT_VARIABLE,
    WEB_LINKS_TO_VARIABLE,
};
use enodix_core::policy::POLICY_FILE_VARIABLE;
use enodix_core::update::UpdateSource;

/// The launch with `arguments` and the variables `set`, nothing else.
fn launch(arguments: &[&str], set: &[(&str, &str)]) -> Launch {
    let variables: HashMap<String, OsString> = set
        .iter()
        .map(|(name, value)| (name.to_string(), OsString::from(value)))
        .collect();
    Launch::read(arguments, |name| variables.get(name).cloned())
}

/// Every variable a test run sets, as the smoke test sets them.
const ALL: [(&str, &str); 5] = [
    (DATA_DIR_VARIABLE, "data"),
    (CREDENTIAL_STORE_VARIABLE, "memory"),
    (WEB_LINKS_TO_VARIABLE, "links.txt"),
    (POLICY_FILE_VARIABLE, "policy.yaml"),
    (UPDATE_ENDPOINT_VARIABLE, "http://127.0.0.1:9/latest.json"),
];

#[test]
fn without_smoke_what_a_test_run_sets_is_ignored_with_a_warning() {
    let started = launch(&[], &ALL);

    assert!(!started.smoke);
    assert_eq!(started.credential_store, None);
    assert_eq!(started.web_links_to, None);
    assert_eq!(started.policy_file, None);
    for name in [
        CREDENTIAL_STORE_VARIABLE,
        WEB_LINKS_TO_VARIABLE,
        POLICY_FILE_VARIABLE,
    ] {
        assert!(
            started
                .warnings
                .iter()
                .any(|line| line.contains(name) && line.contains(SMOKE_ARGUMENT)),
            "no warning about {name}: {:?}",
            started.warnings
        );
    }
    // The data folder and a loopback update address are kept.
    assert_eq!(started.data_folder, Some(PathBuf::from("data")));
    assert_eq!(
        started.update_endpoint.as_deref(),
        Some("http://127.0.0.1:9/latest.json")
    );
    assert_eq!(started.warnings.len(), 3, "{:?}", started.warnings);
}

#[test]
fn with_smoke_every_variable_is_honoured() {
    let started = launch(&[SMOKE_ARGUMENT], &ALL);

    assert!(started.smoke);
    assert_eq!(started.data_folder, Some(PathBuf::from("data")));
    assert_eq!(started.credential_store.as_deref(), Some("memory"));
    assert_eq!(started.web_links_to, Some(PathBuf::from("links.txt")));
    assert_eq!(started.policy_file, Some(PathBuf::from("policy.yaml")));
    assert_eq!(
        started.update_endpoint.as_deref(),
        Some("http://127.0.0.1:9/latest.json")
    );
    assert!(started.warnings.is_empty(), "{:?}", started.warnings);
}

#[test]
fn smoke_must_be_its_own_argument() {
    for arguments in [&["--smoke=1"][..], &["smoke"], &["--Smoke"], &["-smoke"]] {
        let started = launch(arguments, &ALL);
        assert!(!started.smoke, "{arguments:?}");
        assert_eq!(started.credential_store, None, "{arguments:?}");
    }
    assert!(launch(&["--other", SMOKE_ARGUMENT], &[]).smoke);
}

#[test]
fn nothing_set_means_nothing_overridden_and_no_warning() {
    for arguments in [&[][..], &[SMOKE_ARGUMENT]] {
        let started = launch(arguments, &[]);
        assert_eq!(started.data_folder, None);
        assert_eq!(started.credential_store, None);
        assert_eq!(started.web_links_to, None);
        assert_eq!(started.update_endpoint, None);
        assert!(started.warnings.is_empty());
    }
}

#[test]
fn the_data_folder_is_honoured_without_smoke() {
    let started = launch(&[], &[(DATA_DIR_VARIABLE, "portable/data")]);
    assert_eq!(started.data_folder, Some(PathBuf::from("portable/data")));
    assert!(started.warnings.is_empty());
}

/// A release build's own update address.
const BUILT_IN: &str =
    "https://github.com/ssosa-dev-net/enodix/releases/latest/download/latest.json";

#[test]
fn the_update_address_is_kept_only_when_https_or_on_this_computer() {
    for kept in [
        "https://releases.example.invalid/latest.json",
        "http://127.0.0.1:8080/latest.json",
        "http://[::1]:8080/latest.json",
        "http://localhost:8080/latest.json",
        // The scheme is not case-sensitive; an IPv6 loopback with a port.
        "HTTP://127.0.0.1:8443/x",
        "http://[::1]:8443/x",
    ] {
        for arguments in [&[][..], &[SMOKE_ARGUMENT]] {
            let started = launch(arguments, &[(UPDATE_ENDPOINT_VARIABLE, kept)]);
            assert_eq!(started.update_endpoint.as_deref(), Some(kept));
            assert!(started.warnings.is_empty(), "{kept}");
            // Asked in place of the release's own address.
            let asked = UpdateSource::choose(started.update_endpoint.as_deref(), Some(BUILT_IN));
            assert_eq!(asked, Some(UpdateSource::new(kept).unwrap()), "{kept}");
            assert_ne!(asked.unwrap().url(), BUILT_IN, "{kept}");
        }
    }
    for ignored in [
        "http://192.168.0.1/latest.json",
        "http://releases.example.invalid/latest.json",
        "ftp://releases.example.invalid/latest.json",
        "file:///C:/latest.json",
        "not a url",
        "",
        // Strings that only look like this computer: the host is what
        // counts, not a prefix, a user name or the unspecified address.
        "http://127.0.0.1.evil.com",
        "http://localhost@evil.com",
        "http://0.0.0.0:8443/x",
        "http://localhost.evil/x",
    ] {
        // --smoke changes nothing here: the rule holds for every run.
        for arguments in [&[][..], &[SMOKE_ARGUMENT]] {
            let started = launch(arguments, &[(UPDATE_ENDPOINT_VARIABLE, ignored)]);
            assert_eq!(started.update_endpoint, None, "{ignored}");
            // The release's own address is asked, as if nothing were set.
            let asked = UpdateSource::choose(started.update_endpoint.as_deref(), Some(BUILT_IN));
            assert_eq!(
                asked.as_ref().map(UpdateSource::url),
                Some(BUILT_IN),
                "{ignored}"
            );
            assert_eq!(started.warnings.len(), 1, "{ignored}");
            assert!(
                started.warnings[0].contains(UPDATE_ENDPOINT_VARIABLE),
                "{:?}",
                started.warnings
            );
        }
    }
}
