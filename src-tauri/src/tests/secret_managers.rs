//! Profiles whose secret the team's secret manager keeps (#177), as the
//! interface sees them: saved with a reference and listed with it, the
//! clients of the Preferences, and a session that says why the manager gave
//! nothing. What the lookups do is the core's tests' business; the shell
//! looks for no client here but the one a test names (`Start` in `app`).

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::app::TestApp;

const REFERENCE: &str = "op://lab/core/password";

fn workspace(temp: &TempDir) -> PathBuf {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 127.0.0.1\nport: 1\ncredential_profile: lab\n",
    )
    .unwrap();
    root
}

/// Saves the profile `lab`, its password at [`REFERENCE`].
fn save_lab(app: &TestApp) -> Value {
    app.call(
        "profile_save",
        json!({
            "previous": null,
            "draft": {
                "name": "lab",
                "username": "admin",
                "auth": { "kind": "password", "password": null },
                "enable_secret": null,
            },
            "managed": {
                "secret": { "manager": "one_password", "reference": REFERENCE },
                "enable_secret": null,
            },
        }),
    )
}

/// The client of 1Password, as the Preferences list it.
fn one_password(app: &TestApp) -> Value {
    let listed = app.call("secret_managers_list", json!({}));
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 4);
    assert_eq!(listed[0]["manager"], "one_password");
    listed[0].clone()
}

/// Sets `program` as the client of 1Password in the Preferences.
fn set_program(app: &TestApp, program: &str) {
    let mut preferences = app.call("preferences_get", json!({}));
    preferences["secretManagerPrograms"] = json!({ "one_password": program });
    app.call("preferences_save", json!({ "preferences": preferences }));
}

#[test]
fn a_profile_is_saved_with_its_reference_and_listed_with_it() {
    let temp = TempDir::new().unwrap();
    let app = TestApp::start();
    app.open_workspace(&workspace(&temp));
    let view = save_lab(&app);
    let profile = &view["profiles"][0];
    assert_eq!(profile["auth"]["kind"], "password");
    assert_eq!(profile["managed"]["secret"]["manager"], "one_password");
    assert_eq!(profile["managed"]["secret"]["reference"], REFERENCE);

    // A reference that could be read as an option is refused.
    let refused = app
        .invoke(
            "profile_save",
            json!({
                "previous": "lab",
                "draft": {
                    "name": "lab",
                    "username": "admin",
                    "auth": { "kind": "password", "password": null },
                    "enable_secret": null,
                },
                "managed": {
                    "secret": { "manager": "pass", "entry": "--clip" },
                    "enable_secret": null,
                },
            }),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("dash"), "{refused}");
}

#[test]
fn the_preferences_name_the_client_and_a_session_says_why_it_gave_nothing() {
    let temp = TempDir::new().unwrap();
    let app = TestApp::start();
    app.open_workspace(&workspace(&temp));
    save_lab(&app);
    let failure = |app: &TestApp| {
        let session = app.open_session(json!({ "kind": "host", "id": "r1.yaml" }));
        session.closed().to_string()
    };

    // The app of a test looks nowhere, whatever this computer has.
    let found = one_password(&app);
    assert_eq!(found["path"], Value::Null);
    assert_eq!(found["chosen"], false);
    let told = failure(&app);
    assert!(told.contains("was not found on the PATH"), "{told}");

    set_program(&app, "relative/op.exe");
    let found = one_password(&app);
    assert_eq!(found["chosen"], true);
    assert_eq!(found["path"], Value::Null);
    let problem = found["problem"].as_str().unwrap();
    assert!(problem.contains("not a full path"), "{problem}");

    // A copy of this test program: it does not know the arguments of the
    // client, and ends at once with an error.
    let client = temp
        .path()
        .join(format!("op{}", std::env::consts::EXE_SUFFIX));
    fs::copy(std::env::current_exe().unwrap(), &client).unwrap();
    set_program(&app, client.to_str().unwrap());
    assert_eq!(one_password(&app)["path"], client.to_str().unwrap());
    let changed = app.hears("secret-lookups-changed");
    let told = failure(&app);
    assert!(
        told.contains("1Password did not give the password of the profile lab"),
        "{told}"
    );
    assert!(told.contains("ended with the code"), "{told}");
    changed
        .recv_timeout(Duration::from_secs(10))
        .expect("the window is told who is asked");
    assert_eq!(app.call("secret_lookups_waiting", json!({})), json!([]));
    assert_eq!(app.call("secret_lookup_stop", json!({ "id": 1 })), false);
}
