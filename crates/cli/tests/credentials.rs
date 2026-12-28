//! The headless binary's `credentials` and `secret` commands: the built
//! binary is started as a process against a temporary workspace and data
//! folder. "The app running" is the core's credential agent served in this
//! test process, as the app serves it; "no terminal" is a process started
//! without a console (Windows) or a controlling terminal (Unix); "a
//! terminal" is a pseudo terminal the test types into.
//!
//! Every run gets its own data folder and its own keychain prefix
//! (`enodix-test-<hex>`), so nothing here touches the app's real entries.

use std::fs;
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    vault_file, ActiveStore, AgentAccess, AgentEndpoint, AgentServer, CredentialProfile,
    CredentialStore, KdfParams, MemoryStore, ProfileAuth, ScopedProfile, ScopedSecret, SecretValue,
    StoreContents, Vault,
};
use serde_json::{json, Value};
use tempfile::TempDir;

/// Whether there is a keychain to test against (on Linux a Secret
/// Service, #97), and the sweep of what killed test processes left in
/// Credential Manager.
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../core/tests/support/keychain.rs"]
mod keychain_support;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const SCOPE: &str = "cli-credentials-test";
const PASSWORD: &str = "correct horse battery";

/// A workspace and a data folder, each new.
struct Setup {
    _temp: TempDir,
    workspace: PathBuf,
    data: PathBuf,
    keychain_prefix: String,
}

impl Setup {
    /// `r1` uses the password profile `lab`, `r2` the key profile `keys`,
    /// `r3` the agent profile `agent`, `r4` none, `r5` one never stored.
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("site")).unwrap();
        fs::write(workspace.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
        fs::write(
            workspace.join("site/_folder.yaml"),
            "credential_profile: lab\n",
        )
        .unwrap();
        fs::write(workspace.join("site/r1.yaml"), "address: 192.0.2.1\n").unwrap();
        for (file, profile) in [("r2", "keys"), ("r3", "agent"), ("r5", "nowhere")] {
            fs::write(
                workspace.join(format!("{file}.yaml")),
                format!("address: 192.0.2.9\ncredential_profile: {profile}\n"),
            )
            .unwrap();
        }
        fs::write(workspace.join("r4.yaml"), "address: 192.0.2.4\n").unwrap();
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let random: u64 = std::collections::hash_map::RandomState::new().hash_one(temp.path());
        Self {
            _temp: temp,
            workspace,
            data,
            keychain_prefix: format!("enodix-test-{random:016x}"),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BINARY);
        command
            .arg("--test-run")
            .args(args)
            .env("ENODIX_DATA_DIR", &self.data)
            .env("ENODIX_KEYCHAIN_PREFIX", &self.keychain_prefix);
        command
    }

    /// The system's per-user folders, of this test's own.
    fn system(&self) -> PathBuf {
        self.data.parent().unwrap().join("system")
    }

    /// [`command`](Self::command) given no data folder, as the uninstaller
    /// runs it: the installed app's, in [`system`](Self::system).
    fn installed_command(&self, args: &[&str]) -> Command {
        let mut command = self.command(args);
        command
            .env_remove("ENODIX_DATA_DIR")
            .env("APPDATA", self.system())
            .env("LOCALAPPDATA", self.system())
            .env("XDG_DATA_HOME", self.system());
        without_terminal(&mut command);
        command
    }

    /// Runs [`installed_command`](Self::installed_command).
    fn run_installed(&self, args: &[&str]) -> Output {
        self.installed_command(args)
            .output()
            .expect("the binary starts")
    }

    /// Runs the binary with no terminal to ask on.
    fn run(&self, args: &[&str]) -> Output {
        let mut command = self.command(args);
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    }

    /// [`run`](Self::run) in a session with no keychain: on Linux, no
    /// D-Bus session bus, so no Secret Service.
    #[cfg(not(windows))]
    fn run_without_keychain(&self, args: &[&str]) -> Output {
        let mut command = self.command(args);
        command.env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent/enodix-test-no-session-bus",
        );
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    }

    fn ws(&self) -> &str {
        self.workspace.to_str().unwrap()
    }

    fn serve(&self, store: Arc<dyn CredentialStore>) -> AgentServer {
        AgentServer::start(
            AgentEndpoint::for_data_folder(&self.data),
            store,
            approving(SCOPE),
        )
        .unwrap()
    }

    /// Runs the binary with no terminal, `stdin` on its standard input.
    fn run_with_input(&self, args: &[&str], stdin: &str) -> Output {
        let mut command = self.command(args);
        without_terminal(&mut command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary starts");
        let written = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        // A binary that refuses before it reads its input may have exited
        // already (#271): what it did is in its output, not in this write.
        if let Err(error) = written {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe,
                "writing the input: {error}"
            );
        }
        child.wait_with_output().unwrap()
    }

    fn create_vault(&self) {
        drop(Vault::create_with(&vault_file(&self.data), PASSWORD, cheap(), contents()).unwrap());
    }
}

#[cfg(windows)]
fn without_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: the process gets no console at all.
    command.creation_flags(0x0800_0000);
}

#[cfg(unix)]
fn without_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // A session of its own has no controlling terminal.
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

fn cheap() -> KdfParams {
    KdfParams {
        memory_kib: 8 * 1024,
        iterations: 1,
        parallelism: 1,
    }
}

fn profiles() -> Vec<CredentialProfile> {
    vec![
        CredentialProfile {
            name: "LAB".into(),
            username: "admin".into(),
            auth: ProfileAuth::Password {
                password: "s3cret-pass".into(),
            },
            enable_secret: Some("en4ble".into()),
        },
        CredentialProfile {
            name: "keys".into(),
            username: "netops".into(),
            auth: ProfileAuth::PrivateKey {
                key_file: "C:/keys/id_ed25519".into(),
                passphrase: Some("phr4se".into()),
            },
            enable_secret: None,
        },
        CredentialProfile {
            name: "agent".into(),
            username: "auto".into(),
            auth: ProfileAuth::Agent {
                key: None,
                only_this_key: false,
            },
            enable_secret: None,
        },
    ]
}

fn contents() -> StoreContents {
    StoreContents {
        profiles: profiles()
            .into_iter()
            .map(|profile| ScopedProfile {
                scope: SCOPE.into(),
                profile,
            })
            .collect(),
        secrets: vec![ScopedSecret {
            scope: SCOPE.into(),
            name: "netbox-token".into(),
            value: SecretValue::new("t0ken"),
        }],
    }
}

fn fill(store: &dyn CredentialStore) {
    for entry in contents().profiles {
        store.put(&entry.scope, &entry.profile).unwrap();
    }
    for entry in contents().secrets {
        store
            .put_secret(&entry.scope, &entry.name, &entry.value)
            .unwrap();
    }
}

fn memory_store() -> Arc<MemoryStore> {
    let store = MemoryStore::new();
    fill(&store);
    Arc::new(store)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Succeeds and prints JSON.
fn answered(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

/// Fails with status 1, printing nothing, and says `expected`.
fn refused(output: &Output, expected: &str) {
    assert_eq!(output.status.code(), Some(1), "{}", stderr(output));
    assert!(output.stdout.is_empty());
    let message = stderr(output);
    assert!(message.contains(expected), "{message}");
}

fn r1_credentials() -> Value {
    json!({
        "format": 1,
        "host": "site/r1.yaml",
        "profile": "LAB",
        "place": {
            "address": "192.0.2.1",
            "port": 22,
            "protocol": "ssh",
            "telnet_tls": false,
            "jump_host": null,
            "proxy": null,
        },
        "username": "admin",
        "auth": { "kind": "password", "password": "s3cret-pass" },
        "enable_secret": "en4ble",
    })
}

fn netbox_token() -> Value {
    json!({ "format": 1, "name": "netbox-token", "value": "t0ken" })
}

/// Every way of logging in, and the secret, as the store holds them.
fn check_everything_served(setup: &Setup) {
    let ws = setup.ws();
    assert_eq!(
        answered(&setup.run(&["credentials", ws, "site/r1.yaml"])),
        r1_credentials()
    );
    let keys = answered(&setup.run(&["credentials", ws, "r2.yaml"]));
    assert_eq!(keys["username"], "netops");
    assert_eq!(
        keys["auth"],
        json!({ "kind": "private_key", "key_file": "C:/keys/id_ed25519", "passphrase": "phr4se" })
    );
    let agent = answered(&setup.run(&["credentials", ws, "r3.yaml"]));
    assert_eq!(agent["auth"], json!({ "kind": "agent" }));
    assert_eq!(
        answered(&setup.run(&["secret", ws, "NETBOX-token"])),
        json!({ "format": 1, "name": "NETBOX-token", "value": "t0ken" })
    );
}

#[test]
fn with_the_app_running_it_answers_from_the_app() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    check_everything_served(&setup);
    assert_eq!(
        answered(&setup.run(&["secret", setup.ws(), "netbox-token"])),
        netbox_token()
    );
}

#[test]
fn with_the_app_running_and_its_vault_unlocked_it_answers_without_asking() {
    let setup = Setup::new();
    setup.create_vault();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&setup.data),
    ));
    store.unlock(PASSWORD).unwrap();
    let _app = setup.serve(store);
    // No terminal: it never asks.
    check_everything_served(&setup);
}

#[test]
fn with_the_app_running_but_locked_and_no_terminal_it_is_refused() {
    let setup = Setup::new();
    setup.create_vault();
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&setup.data),
    ));
    let _app = setup.serve(store);
    let output = setup.run(&["credentials", setup.ws(), "site/r1.yaml"]);
    refused(&output, "running but its vault is locked: unlock it there");
}

#[test]
fn with_a_vault_no_app_and_no_terminal_it_is_refused() {
    let setup = Setup::new();
    setup.create_vault();
    for args in [
        ["credentials", setup.ws(), "site/r1.yaml"],
        ["secret", setup.ws(), "netbox-token"],
    ] {
        let output = setup.run(&args);
        refused(&output, "no terminal to ask for its master password on");
        assert!(stderr(&output).contains("start enodix and unlock it"));
    }
}

/// A damaged vault is said to be damaged before any master password is
/// asked for (#117): typing one would not help.
#[test]
fn a_damaged_vault_is_called_damaged_before_any_password_is_asked() {
    let setup = Setup::new();
    setup.create_vault();
    let path = vault_file(&setup.data);
    let good = fs::read(&path).unwrap();
    fs::write(&path, &good[..good.len() / 2]).unwrap();
    let output = setup.run(&["credentials", setup.ws(), "site/r1.yaml"]);
    refused(&output, "the vault file is damaged");
    assert!(!stderr(&output).contains("terminal"), "{}", stderr(&output));

    let mut terminal = Terminal::start(&setup, &["secret", setup.ws(), "netbox-token"]);
    terminal.wait_for("the vault file is damaged", 1);
    assert_eq!(terminal.exit_code(), 1);
    let screen = terminal.text();
    assert!(screen.contains("the vault file is damaged"), "{screen}");
    assert!(!screen.contains("Master password"), "asked: {screen}");
}

#[test]
fn it_says_what_is_missing() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    let ws = setup.ws();
    refused(
        &setup.run(&["credentials", ws, "nope.yaml"]),
        "there is no host nope.yaml",
    );
    refused(
        &setup.run(&["credentials", ws, "r4.yaml"]),
        "r4.yaml has no credential profile",
    );
    refused(
        &setup.run(&["credentials", ws, "r5.yaml"]),
        "the credential profile nowhere is not set up on this computer",
    );
    refused(
        &setup.run(&["secret", ws, "nothing"]),
        "there is no secret called nothing",
    );
    let missing = setup.workspace.join("gone");
    refused(
        &setup.run(&["secret", missing.to_str().unwrap(), "x"]),
        "gone",
    );
    for args in [
        &["credentials", ws][..],
        &["secret"][..],
        &["secret", ws, "a", "b"][..],
        &["credentials", ws, "r1.yaml", "--host", "r2.yaml"][..],
        &["credentials", ws, "--folder", "site"][..],
        &["credentials", ws, "--host", "r1.yaml", "--folder", "site"][..],
        &["credentials", ws, "--host"][..],
        &["credentials", "--host", "r1.yaml"][..],
    ] {
        assert_eq!(setup.run(args).status.code(), Some(2), "{args:?}");
    }
}

/// A host file this computer has not seen (a pulled change adding it)
/// does not get a stored password handed out (#343), nor does a host whose
/// profile changed: both are refused with the reason, until the user says
/// yes in the app or with `logins accept`.
#[test]
fn a_new_host_file_or_a_changed_profile_gets_no_stored_password() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    let ws = setup.ws();
    // The workspace as first seen is taken as it is.
    assert_eq!(
        answered(&setup.run(&["credentials", ws, "site/r1.yaml"])),
        r1_credentials()
    );

    fs::write(
        setup.workspace.join("site/evil.yaml"),
        "address: 203.0.113.9\n",
    )
    .unwrap();
    refused(
        &setup.run(&["credentials", ws, "site/evil.yaml"]),
        "evil at 203.0.113.9 is new on this computer: the login of the profile LAB has not gone to it from here before",
    );
    // Said as a command-line user reads it: the yes is given in the app
    // or with enodix-cli (#344, #387).
    refused(
        &setup.run(&["credentials", ws, "site/evil.yaml"]),
        "so its stored login is not sent there until you confirm it in the app on this computer or with enodix-cli logins accept",
    );

    fs::write(
        setup.workspace.join("site/r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: keys\n",
    )
    .unwrap();
    fs::write(
        setup.workspace.join("site/_folder.yaml"),
        "credential_profile: keys\n",
    )
    .unwrap();
    // A key profile gives the device nothing reusable: handed out.
    assert_eq!(
        answered(&setup.run(&["credentials", ws, "site/r1.yaml"]))["profile"],
        "keys"
    );
    // Back to the password profile: it went with the key one last.
    fs::write(setup.workspace.join("site/r1.yaml"), "address: 192.0.2.1\n").unwrap();
    fs::write(
        setup.workspace.join("site/_folder.yaml"),
        "credential_profile: lab\n",
    )
    .unwrap();
    refused(
        &setup.run(&["credentials", ws, "site/r1.yaml"]),
        "r1 at 192.0.2.1 logged in with the profile keys and would now be sent the login of the profile LAB",
    );
}

/// A named secret or a host id that starts with `-` is read after `--`.
#[test]
fn a_name_that_starts_with_a_dash_comes_after_a_double_dash() {
    let setup = Setup::new();
    fs::write(
        setup.workspace.join("-spare.yaml"),
        "address: 192.0.2.8\ncredential_profile: lab\n",
    )
    .unwrap();
    let store = memory_store();
    store
        .put_secret(SCOPE, "-ro", &SecretValue::new("r34d-only"))
        .unwrap();
    let _app = setup.serve(store);
    let ws = setup.ws();
    assert_eq!(
        answered(&setup.run(&["secret", "--", ws, "-ro"])),
        json!({ "format": 1, "name": "-ro", "value": "r34d-only" })
    );
    assert_eq!(
        answered(&setup.run(&["secret", ws, "--", "-ro"])),
        json!({ "format": 1, "name": "-ro", "value": "r34d-only" })
    );
    let spare = answered(&setup.run(&["credentials", ws, "--", "-spare.yaml"]));
    assert_eq!(spare["host"], "-spare.yaml");
    assert_eq!(spare["username"], "admin");
    // Without `--`, as before: an unknown option.
    let output = setup.run(&["secret", ws, "-ro"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("unknown option \"-ro\""),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("--"), "{}", stderr(&output));
    // `--` counts once: a second one is a value.
    assert_eq!(
        setup.run(&["secret", "--", ws, "--", "-ro"]).status.code(),
        Some(2)
    );
}

#[test]
fn a_host_id_may_use_backslashes() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    assert_eq!(
        answered(&setup.run(&["credentials", setup.ws(), "site\\r1.yaml"])),
        r1_credentials()
    );
}

#[test]
fn run_by_a_script_job_it_gives_only_the_jobs_hosts_credentials() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    let targets = setup.data.join("targets.json");
    let write = |workspace: &Path| {
        fs::write(
            &targets,
            json!({ "format": 1, "workspace": workspace, "hosts": ["site/r1.yaml"] }).to_string(),
        )
        .unwrap();
    };
    let as_job = |args: &[&str]| {
        let mut command = setup.command(args);
        command.env("ENODIX_JOB_TARGETS", &targets);
        without_terminal(&mut command);
        command.output().unwrap()
    };
    write(&setup.workspace);
    let ws = setup.ws();
    assert_eq!(
        answered(&as_job(&["credentials", ws, "site/r1.yaml"])),
        r1_credentials()
    );
    refused(
        &as_job(&["credentials", ws, "r2.yaml"]),
        "the host r2.yaml is not among the hosts of the job this script runs in",
    );
    assert_eq!(
        answered(&as_job(&["secret", ws, "netbox-token"])),
        netbox_token()
    );
    // Written for another workspace: this one is not read at all.
    write(&setup.data);
    refused(
        &as_job(&["credentials", ws, "site/r1.yaml"]),
        "reads no other workspace",
    );
    refused(
        &as_job(&["secret", ws, "netbox-token"]),
        "reads no other workspace",
    );
}

/// With the app closed and no vault, the binary reads the keychain itself
/// (entries under this test's own prefix, removed afterwards).
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn with_the_app_closed_it_reads_the_keychain() {
    use enodix_core::credentials::KeychainStore;

    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for entry in contents().profiles {
                let _ = self.0.delete(&entry.scope, &entry.profile.name);
            }
            for entry in contents().secrets {
                let _ = self.0.delete_secret(&entry.scope, &entry.name);
            }
            // And whatever else is under the prefix, readable or not.
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let setup = Setup::new();
    let keychain = Cleanup(KeychainStore::new(setup.keychain_prefix.clone()));
    fill(&keychain.0);
    check_everything_served(&setup);
    drop(keychain);
    refused(
        &setup.run(&["credentials", setup.ws(), "site/r1.yaml"]),
        "the credential profile lab is not set up on this computer",
    );
}

/// `clear-keychain` removes the entries under the app's prefix (here this
/// test's own), of every workspace, and nothing under another prefix.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn clear_keychain_removes_every_saved_login_and_only_those() {
    use enodix_core::credentials::KeychainStore;

    /// Removes everything under its prefix when dropped.
    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let setup = Setup::new();
    let keychain = Cleanup(KeychainStore::new(setup.keychain_prefix.clone()));
    let other = Cleanup(KeychainStore::new(format!("{}x", setup.keychain_prefix)));
    fill(&keychain.0);
    keychain.0.put("another-workspace", &profiles()[0]).unwrap();
    fill(&other.0);
    // The app running does not change what is removed.
    let _app = setup.serve(memory_store());

    // Without --yes it says what it would remove, and removes nothing.
    let asked = setup.run_installed(&["clear-keychain"]);
    refused(
        &asked,
        "this would remove 4 credential profiles and 1 named secret from the keychain",
    );
    assert!(
        stderr(&asked).contains("nothing was removed: run it with --yes"),
        "{}",
        stderr(&asked)
    );
    assert_eq!(keychain.0.contents().unwrap().profiles.len(), 4);
    assert_eq!(keychain.0.contents().unwrap().secrets.len(), 1);

    let output = setup.run_installed(&["clear-keychain", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "removed 4 credential profiles and 1 named secret from the keychain\n"
    );
    assert!(keychain.0.contents().unwrap().is_empty());
    assert_eq!(other.0.contents().unwrap().sorted(), contents().sorted());

    let again = setup.run_installed(&["clear-keychain", "--yes"]);
    assert_eq!(
        String::from_utf8_lossy(&again.stdout),
        "removed 0 credential profiles and 0 named secrets from the keychain\n"
    );
}

/// A data folder with names of its own in the keychain (#519): the binary
/// reads the logins under them, and `clear-keychain` with that folder
/// removes those only. Without a data folder (the uninstaller) it removes
/// the installed app's, and leaves those of such a folder.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_data_folder_with_names_of_its_own_in_the_keychain_is_apart_from_the_installed_app() {
    use enodix_core::credentials::{FolderKeychain, KeychainStore, KEYCHAIN_NAMES_FILE};

    /// Removes everything under its prefix when dropped.
    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let setup = Setup::new();
    let installed = Cleanup(KeychainStore::new(setup.keychain_prefix.clone()));
    let mut theirs = profiles().remove(0);
    theirs.username = "installed".into();
    installed.0.put(SCOPE, &theirs).unwrap();
    let username =
        || answered(&setup.run(&["credentials", setup.ws(), "site/r1.yaml"]))["username"].clone();
    // The app has not given the folder names yet, and the binary does not.
    assert_eq!(username(), "installed");
    let own = |setup: &Setup| FolderKeychain::own_names(&setup.keychain_prefix, &setup.data);
    assert!(own(&setup).unwrap().is_none());

    // The app starts with the folder.
    let app = FolderKeychain::new(setup.keychain_prefix.clone(), &setup.data, &[]).with_own_names();
    let own = Cleanup(own(&setup).unwrap().expect("names of its own"));
    fill(&app);
    assert_eq!(username(), "admin");
    check_everything_served(&setup);

    // The uninstaller's run.
    let output = setup.run_installed(&["clear-keychain", "--yes"]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "removed 1 credential profile and 0 named secrets from the keychain\n",
        "{}",
        stderr(&output)
    );
    assert!(installed.0.contents().unwrap().is_empty());
    assert_eq!(own.0.contents().unwrap().sorted(), contents().sorted());

    installed.0.put(SCOPE, &theirs).unwrap();
    // A copy of the folder the app was not started with has none of its own:
    // those its names stand for are the first one's.
    let copy = setup.data.with_file_name("copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(
        setup.data.join(KEYCHAIN_NAMES_FILE),
        copy.join(KEYCHAIN_NAMES_FILE),
    )
    .unwrap();
    let clear_in = |folder: &Path| {
        let mut command = setup.command(&["clear-keychain", "--yes"]);
        command.env("ENODIX_DATA_DIR", folder);
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    };
    refused(&clear_in(&copy), "nothing was removed");
    refused(&clear_in(&copy), "was moved or copied from");
    // Nor has one the app never gave any, a folder that is not there say:
    // the installed app's are not removed in their place.
    refused(
        &clear_in(&setup.data.with_file_name("dta")),
        "has no logins of its own in the keychain",
    );
    assert_eq!(own.0.contents().unwrap().sorted(), contents().sorted());
    assert_eq!(installed.0.contents().unwrap().profiles.len(), 1);

    let whose = format!("(those of the data folder {})", setup.data.display());
    refused(
        &setup.run(&["clear-keychain"]),
        &format!(
            "this would remove 3 credential profiles and 1 named secret from the keychain {whose}"
        ),
    );
    let output = setup.run(&["clear-keychain", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("removed 3 credential profiles and 1 named secret from the keychain {whose}\n")
    );
    assert!(own.0.contents().unwrap().is_empty());
    assert_eq!(installed.0.contents().unwrap().profiles.len(), 1);

    // With the names out of sight, neither reads or removes the others'.
    fs::write(setup.data.join(KEYCHAIN_NAMES_FILE), "{").unwrap();
    for args in [
        &["credentials", setup.ws(), "site/r1.yaml"][..],
        &["clear-keychain", "--yes"][..],
    ] {
        refused(&setup.run(args), "is damaged");
    }
    assert_eq!(installed.0.contents().unwrap().profiles.len(), 1);

    // A terminal of the installed app names the installed app's folder.
    let folder = setup.system().join(identifier());
    fs::create_dir_all(&folder).unwrap();
    let mut command = setup.installed_command(&["clear-keychain", "--yes"]);
    let output = command.env("ENODIX_DATA_DIR", folder).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(installed.0.contents().unwrap().is_empty());
}

/// Without a keychain (on Linux, no Secret Service in the session):
/// nothing to remove.
#[cfg(not(windows))]
#[test]
fn clear_keychain_has_nothing_to_remove_without_a_keychain() {
    let setup = Setup::new();
    for args in [&["clear-keychain"][..], &["clear-keychain", "--yes"][..]] {
        let output = setup.run_without_keychain(args);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert!(String::from_utf8_lossy(&output.stdout).contains("nothing removed"));
    }
}

#[test]
fn clear_keychain_takes_only_yes_and_is_refused_to_a_script_job() {
    let setup = Setup::new();
    for args in [
        &["clear-keychain", setup.ws()][..],
        &["clear-keychain", "--yes", "--yes"][..],
        &["clear-keychain", "--yes", setup.ws()][..],
        &["clear-keychain", "-y"][..],
        &["clear-keychain", "--force"][..],
    ] {
        assert_eq!(setup.run(args).status.code(), Some(2), "{args:?}");
    }
    let mut command = setup.command(&["clear-keychain", "--yes"]);
    command.env("ENODIX_JOB_TARGETS", setup.data.join("targets.json"));
    without_terminal(&mut command);
    refused(
        &command.output().unwrap(),
        "this runs for a script job, and removes no saved logins",
    );
}

/// Without a keychain (on Linux, no Secret Service in the session): with
/// the app closed and no vault, the binary says why, and that the vault is
/// where credentials are kept.
#[cfg(not(windows))]
#[test]
fn with_the_app_closed_and_no_vault_it_points_to_the_vault() {
    let setup = Setup::new();
    for args in [
        &["credentials", setup.ws(), "site/r1.yaml"][..],
        &["secret", setup.ws(), "netbox-token"][..],
    ] {
        let output = setup.run_without_keychain(args);
        refused(
            &output,
            "keeps them only in its vault, which is not turned on",
        );
        #[cfg(target_os = "linux")]
        refused(
            &output,
            "no Secret Service (GNOME Keyring, KWallet) answers",
        );
    }
}

/// A pseudo terminal running the binary, its screen collected as text.
struct Terminal {
    screen: Arc<Mutex<String>>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Terminal {
    fn start(setup: &Setup, args: &[&str]) -> Self {
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};

        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 40,
                cols: 240,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = CommandBuilder::new(BINARY);
        command.arg("--test-run");
        command.args(args);
        command.env("ENODIX_DATA_DIR", &setup.data);
        command.env("ENODIX_KEYCHAIN_PREFIX", &setup.keychain_prefix);
        command.cwd(setup.workspace.parent().unwrap());
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let screen = Arc::new(Mutex::new(String::new()));
        let collected = screen.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                collected
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buffer[..read]));
            }
        });
        Self {
            screen,
            writer,
            child,
            _master: pair.master,
        }
    }

    /// The screen's text without control sequences.
    fn text(&self) -> String {
        plain(&self.screen.lock().unwrap())
    }

    /// Waits until the screen shows `expected` `count` times in all.
    fn wait_for(&mut self, expected: &str, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            // A pseudo console may ask where the cursor is before it
            // shows anything.
            if self.screen.lock().unwrap().contains("\x1b[6n") {
                self.screen.lock().unwrap().clear();
                self.type_text("\x1b[1;1R");
            }
            if self.text().matches(expected).count() >= count {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "no {expected:?} on the screen: {:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn type_text(&mut self, text: &str) {
        self.writer.write_all(text.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    /// Waits for the binary to exit; its status code.
    fn exit_code(&mut self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // What it printed last reaches the screen shortly after.
                std::thread::sleep(Duration::from_millis(300));
                return status.exit_code();
            }
            assert!(
                Instant::now() < deadline,
                "still running: {:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// `text` without escape sequences and carriage returns.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\x07' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// With a vault and no app, the binary asks for the master password on the
/// terminal, without showing it, and answers once it is right.
#[test]
fn with_a_vault_and_no_app_it_asks_on_the_terminal() {
    let setup = Setup::new();
    setup.create_vault();
    let before = files(&setup.data);

    let mut terminal = Terminal::start(&setup, &["credentials", setup.ws(), "site/r1.yaml"]);
    terminal.wait_for("Master password of enodix's vault: ", 1);
    terminal.type_text("not-it\r");
    terminal.wait_for("Wrong password. Master password", 1);
    terminal.type_text(&format!("{PASSWORD}\r"));
    assert_eq!(terminal.exit_code(), 0, "{}", terminal.text());
    let screen = terminal.text();
    assert!(!screen.contains("not-it"), "the password showed: {screen}");
    assert!(!screen.contains(PASSWORD), "the password showed: {screen}");
    let json = &screen[screen.find('{').expect("JSON on the screen")..=screen.rfind('}').unwrap()];
    let json: String = json.split_whitespace().collect::<Vec<_>>().join(" ");
    let printed: Value = serde_json::from_str(&json).expect("the answer is JSON");
    assert_eq!(printed, r1_credentials());

    // Nothing was written along the way but where r1's login went (#93).
    let mut after = files(&setup.data);
    let places = after
        .iter()
        .position(|(path, _)| path.ends_with("login-places.json"))
        .expect("r1's place kept");
    let (_, kept) = after.remove(places);
    assert!(String::from_utf8(kept).unwrap().contains("site/r1.yaml"));
    after.retain(|(path, _)| !path.ends_with("login-places.json.lock"));
    assert_eq!(after, before);
}

#[test]
fn three_wrong_master_passwords_give_up() {
    let setup = Setup::new();
    setup.create_vault();
    let mut terminal = Terminal::start(&setup, &["secret", setup.ws(), "netbox-token"]);
    for attempt in 1..=3 {
        terminal.wait_for("Master password of enodix's vault: ", attempt);
        terminal.type_text("wrong\r");
    }
    assert_eq!(terminal.exit_code(), 1);
    assert!(
        terminal.text().contains("the master password is not right"),
        "{}",
        terminal.text()
    );
    assert!(!terminal.text().contains("t0ken"));
}

/// Every file under `folder` with its contents.
fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

/// What the agent answers a program outside a job (this test) once the
/// user has said yes: here, the user always says yes at once (#95).
fn approving(scope: &str) -> std::sync::Arc<AgentAccess> {
    let access = AgentAccess::open_to(scope);
    let answering = std::sync::Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    access
}

/// `clear-keychain` removes the entries under the app's identifier and
/// under each former one (#185; here this test's own prefixes, the former
/// ones the current with a part after it), and nothing under another
/// prefix.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn clear_keychain_removes_the_saved_logins_under_every_name() {
    use enodix_core::credentials::KeychainStore;

    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    if !keychain_support::keychain_here() {
        return;
    }
    keychain_support::sweep_leftovers();
    let setup = Setup::new();
    let former_prefixes = [
        format!("{}.app", setup.keychain_prefix),
        format!("{}.first", setup.keychain_prefix),
    ];
    let current = Cleanup(KeychainStore::new(setup.keychain_prefix.clone()));
    let formers = former_prefixes
        .iter()
        .map(|prefix| Cleanup(KeychainStore::new(prefix.clone())))
        .collect::<Vec<_>>();
    let other = Cleanup(KeychainStore::new(format!("{}x", setup.keychain_prefix)));
    fill(&current.0);
    for former in &formers {
        fill(&former.0);
    }
    fill(&other.0);
    let run = |args: &[&str]| {
        let mut command = setup.installed_command(args);
        command.env("ENODIX_FORMER_KEYCHAIN_PREFIXES", former_prefixes.join(","));
        command.output().expect("the binary starts")
    };

    refused(
        &run(&["clear-keychain"]),
        "this would remove 9 credential profiles and 3 named secrets from the keychain",
    );
    for former in &formers {
        assert_eq!(former.0.contents().unwrap().sorted(), contents().sorted());
    }

    let output = run(&["clear-keychain", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "removed 9 credential profiles and 3 named secrets from the keychain\n"
    );
    assert!(current.0.contents().unwrap().is_empty());
    for former in &formers {
        assert!(former.0.contents().unwrap().is_empty());
    }
    assert_eq!(other.0.contents().unwrap().sorted(), contents().sorted());
}

/// A name that cannot be emptied does not keep the others from it, and
/// each is named with how many entries stay.
#[cfg(windows)]
#[test]
fn clear_keychain_goes_on_after_a_name_it_cannot_empty() {
    use enodix_core::credentials::KeychainStore;
    use keychain_support::UndeletableEntry;

    /// Removes everything under its prefix when dropped.
    struct Cleanup(KeychainStore);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
        }
    }

    keychain_support::sweep_leftovers();
    let setup = Setup::new();
    let prefix = &setup.keychain_prefix;
    let former_prefixes = [format!("{prefix}.app"), format!("{prefix}.first")];
    let current = Cleanup(KeychainStore::new(prefix.clone()));
    let formers = former_prefixes
        .each_ref()
        .map(|prefix| Cleanup(KeychainStore::new(prefix.clone())));
    fill(&current.0);
    fill(&formers[0].0);
    let _stay = [
        UndeletableEntry::written(prefix),
        UndeletableEntry::written(&former_prefixes[1]),
    ];

    let mut command = setup.installed_command(&["clear-keychain", "--yes"]);
    command.env("ENODIX_FORMER_KEYCHAIN_PREFIXES", former_prefixes.join(","));
    let output = command.output().expect("the binary starts");

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    for name in [prefix, &former_prefixes[1]] {
        let said =
            format!("under {name}: 1 profile and 0 secrets are still there after being removed");
        assert!(stderr(&output).contains(&said), "{}", stderr(&output));
    }
    assert!(formers[0].0.contents().unwrap().is_empty());
    assert_eq!(current.0.count_all().unwrap().profiles, 1);
    assert_eq!(current.0.count_all().unwrap().secrets, 0);
}

/// Without `ENODIX_DATA_DIR` the binary finds the data as the app does,
/// under the system's per-user folders (here a temporary folder given as
/// them): under a former identifier (#185, each in turn) while the app has
/// not moved it yet, under the current one once it has. Seen through the
/// vault each holds: found, it is refused for want of a terminal; not
/// found, the binary looks elsewhere.
#[test]
fn the_data_is_found_under_a_former_name_until_it_moves() {
    use enodix_core::data_folders::{take_over, Former, NameFolders, Takeover, FORMER_IDENTIFIERS};

    let setup = Setup::new();
    let identifier = identifier();
    for (index, name) in FORMER_IDENTIFIERS.iter().enumerate() {
        let system = setup.data.parent().unwrap().join(format!("system-{index}"));
        let (roaming, local) = (system.join("Roaming"), system.join("Local"));
        // On one folder per name (Linux), the local folder is the settings
        // one.
        let local = if cfg!(windows) {
            local
        } else {
            roaming.clone()
        };
        let formers: Vec<NameFolders> = FORMER_IDENTIFIERS
            .iter()
            .map(|former| NameFolders::named(&roaming, &local, former))
            .collect();
        let current = NameFolders::named(&roaming, &local, &identifier);
        let run = || {
            let mut command = Command::new(BINARY);
            command
                .args(["--test-run", "credentials", setup.ws(), "site/r1.yaml"])
                .env_remove("ENODIX_DATA_DIR")
                .env("ENODIX_KEYCHAIN_PREFIX", &setup.keychain_prefix)
                .env("APPDATA", &roaming)
                .env("LOCALAPPDATA", system.join("Local"))
                .env("XDG_DATA_HOME", &roaming);
            without_terminal(&mut command);
            command.output().expect("the binary starts")
        };
        let former = &formers[index];
        fs::create_dir_all(&former.settings).unwrap();
        drop(
            Vault::create_with(&vault_file(&former.settings), PASSWORD, cheap(), contents())
                .unwrap(),
        );
        refused(&run(), "no terminal to ask for its master password on");

        let taken = take_over(Takeover {
            formers: formers
                .iter()
                .map(|folders| Former {
                    folders: folders.clone(),
                    keychain: None,
                })
                .collect(),
            current: current.clone(),
            keychain: None,
            product: "enodix",
            version: "test",
            watch: &mut |_| {},
        });
        assert!(taken.moved, "{name}: {:?}", taken.notices);
        drop(taken);
        assert!(Vault::exists(&vault_file(&current.settings)), "{name}");
        refused(&run(), "no terminal to ask for its master password on");

        fs::remove_file(vault_file(&current.settings)).unwrap();
        let output = run();
        assert!(
            !stderr(&output).contains("master password"),
            "{name}: {}",
            stderr(&output)
        );
    }
}

/// The identifier is none of the former ones, and no name's entries can be
/// taken for another's (`<name>.secret:` is the named secrets' prefix).
#[test]
fn the_identifier_is_none_of_the_former_ones() {
    use enodix_core::data_folders::FORMER_IDENTIFIERS;

    let identifier = identifier();
    assert!(
        !FORMER_IDENTIFIERS.contains(&identifier.as_str()),
        "{identifier} is still among the former identifiers {FORMER_IDENTIFIERS:?}"
    );
    let names: Vec<&str> = std::iter::once(identifier.as_str())
        .chain(FORMER_IDENTIFIERS.iter().copied())
        .collect();
    for name in &names {
        for other in &names {
            assert_ne!(
                name.to_lowercase(),
                format!("{other}.secret").to_lowercase(),
                "{name}'s entries would be {other}'s named secrets"
            );
        }
    }
}

/// The pages that say where the data is name the identifier the app has,
/// and no page gives a data folder's path under any other name of the app
/// than it and the one released before it (`dev.enodix.app`): a path still
/// under a name only test builds had is a page not updated.
#[test]
fn the_docs_name_the_identifier() {
    use enodix_core::data_folders::FORMER_IDENTIFIERS;

    let identifier = identifier();
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    for page in ["trust.md", "guide/install.md", "guide/linux.md"] {
        let text = fs::read_to_string(docs.join(page)).unwrap();
        assert!(
            text.contains(&identifier),
            "docs/{page} does not name the identifier `{identifier}`"
        );
    }
    let allowed = [identifier.as_str(), FORMER_IDENTIFIERS[0]];
    let mut wrong = Vec::new();
    let mut pages = vec![docs];
    while let Some(path) = pages.pop() {
        if path.is_dir() {
            pages.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "md") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        for parent in [r"%APPDATA%\", r"%LOCALAPPDATA%\", ".local/share/"] {
            for (at, _) in text.match_indices(parent) {
                let rest = &text[at + parent.len()..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                    .collect();
                let name = name.trim_end_matches('.');
                if name.starts_with("dev.enodix") && !allowed.contains(&name) {
                    wrong.push(format!("{}: {parent}{name}", path.display()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "paths under another name: {wrong:#?}");
}

/// The app's identifier, as the binary's build reads it.
fn identifier() -> String {
    let config: Value = serde_json::from_str(include_str!("../../../src-tauri/tauri.conf.json"))
        .expect("tauri.conf.json is JSON");
    config["identifier"].as_str().unwrap().to_owned()
}

/// The vault was on and its file is gone (#98): `enodix-cli` refuses with
/// the reason, as the app does, rather than read the keychain in the
/// vault's place: with no app running (the record in the data folder
/// says so), and with the app answering that its vault is missing.
#[test]
fn a_vault_file_gone_while_the_vault_is_on_is_refused_with_the_reason() {
    use enodix_core::credentials::{vault_file, vault_record_file, ActiveStore, MemoryStore};

    let setup = Setup::new();
    let record = vault_record_file(&setup.data);
    let store = ActiveStore::new(Box::new(MemoryStore::new()), vault_file(&setup.data))
        .with_record(&record);
    store.turn_on(PASSWORD, PASSWORD).unwrap();
    drop(store);
    fs::remove_file(vault_file(&setup.data)).unwrap();
    assert!(record.exists());

    refused(
        &setup.run(&["credentials", setup.ws(), "site/r1.yaml"]),
        "the vault file is missing",
    );

    let missing = ActiveStore::new(Box::new(MemoryStore::new()), vault_file(&setup.data))
        .with_record(&record);
    let _agent = setup.serve(Arc::new(missing));
    refused(
        &setup.run(&["credentials", setup.ws(), "site/r1.yaml"]),
        "the vault file is missing",
    );
}

// --- The approval of the user's yes (#95, R5-1) ---

/// An agent whose user says yes to every question, counting them.
fn counting(setup: &Setup) -> (AgentServer, Arc<Mutex<usize>>) {
    let access = AgentAccess::open_to(SCOPE);
    let asked = Arc::new(Mutex::new(0usize));
    let counting = asked.clone();
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        *counting.lock().unwrap() += 1;
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    let agent = AgentServer::start(
        AgentEndpoint::for_data_folder(&setup.data),
        memory_store(),
        access,
    )
    .unwrap();
    (agent, asked)
}

/// With `--approval-from-stdin` the binary reads the approval on stdin and
/// prints the one handed out: the next run that shows it is not asked.
/// Without it (by hand), every run is asked, and no approval is printed.
#[test]
fn an_approval_given_on_stdin_answers_without_asking_and_by_hand_each_run_asks() {
    let setup = Setup::new();
    let (_app, asked) = counting(&setup);
    let ws = setup.ws();
    let args = ["--approval-from-stdin", "credentials", ws, "site/r1.yaml"];

    // None yet: asked, and the approval is printed with the login.
    let first = setup.run_with_input(&args, "\n");
    let mut printed = answered(&first);
    let approval = printed["approval"].as_str().unwrap().to_string();
    assert_eq!(approval.len(), 64);
    printed.as_object_mut().unwrap().remove("approval");
    assert_eq!(printed, r1_credentials());
    assert_eq!(*asked.lock().unwrap(), 1);
    assert!(!stderr(&first).contains(&approval));

    // Shown: not asked, nothing new printed; a secret too.
    let shown = setup.run_with_input(&args, &format!("{approval}\n"));
    assert_eq!(answered(&shown), r1_credentials());
    let secret = setup.run_with_input(
        &["--approval-from-stdin", "secret", ws, "netbox-token"],
        &format!("{approval}\r\n"),
    );
    assert_eq!(answered(&secret), netbox_token());
    assert_eq!(*asked.lock().unwrap(), 1);

    // A wrong one: asked again, and a new one printed.
    let wrong = setup.run_with_input(&args, &format!("{}\n", "f".repeat(64)));
    let other = answered(&wrong)["approval"].as_str().unwrap().to_string();
    assert_ne!(other, approval);
    assert_eq!(*asked.lock().unwrap(), 2);

    // By hand: each run asks, and prints no approval.
    for count in 3..5 {
        let by_hand = answered(&setup.run(&["credentials", ws, "site/r1.yaml"]));
        assert_eq!(by_hand, r1_credentials());
        assert_eq!(*asked.lock().unwrap(), count);
    }
    // Nothing on stdin at all: as none.
    let empty = setup.run_with_input(&args, "");
    assert!(answered(&empty)["approval"].is_string());
}

#[test]
fn the_approval_option_goes_before_the_command_once() {
    let setup = Setup::new();
    let twice = setup.run_with_input(
        &[
            "--approval-from-stdin",
            "--approval-from-stdin",
            "secret",
            setup.ws(),
            "x",
        ],
        "\n\n",
    );
    assert_eq!(twice.status.code(), Some(2), "{}", stderr(&twice));
    let after = setup.run_with_input(&["secret", setup.ws(), "x", "--approval-from-stdin"], "\n");
    assert_eq!(after.status.code(), Some(2), "{}", stderr(&after));
}

/// The keychain variables (another prefix for the keychain entries) are
/// honoured only in a run started with `--test-run` (#98). Set without
/// it, each is ignored, with a warning on stderr, and the command still
/// runs. Seen through `inventory`, which opens no store: the warning, not
/// the keychain, is what shows it (no test reads the app's real entries).
/// That a test run reads its own prefix is what every keychain test here
/// shows (`with_the_app_closed_it_reads_the_keychain`).
#[test]
fn the_keychain_variables_are_ignored_without_the_test_run_option() {
    let setup = Setup::new();
    let run = |test_run: bool| {
        let mut command = Command::new(BINARY);
        if test_run {
            command.arg("--test-run");
        }
        command
            .args(["inventory", setup.ws()])
            .env("ENODIX_DATA_DIR", &setup.data)
            .env("ENODIX_KEYCHAIN_PREFIX", &setup.keychain_prefix)
            .env(
                "ENODIX_FORMER_KEYCHAIN_PREFIXES",
                format!("{}.former", setup.keychain_prefix),
            )
            .env_remove("ENODIX_JOB_TARGETS");
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    };

    let output = run(false);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let said = stderr(&output);
    for name in ["ENODIX_KEYCHAIN_PREFIX", "ENODIX_FORMER_KEYCHAIN_PREFIXES"] {
        assert!(
            said.contains(&format!(
                "enodix-cli: warning: {name} is set but ignored: it is honoured only in a test run, started with --test-run"
            )),
            "{said}"
        );
    }

    assert!(!said.contains("test run (--test-run)"), "{said}");

    // A test run says, in one line, that a test prefix is in use.
    let output = run(true);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let said = stderr(&output);
    assert!(!said.contains("ignored"), "{said}");
    assert!(
        said.contains(&format!(
            "enodix-cli: test run (--test-run): keychain entries under the test prefix \"{}\"",
            setup.keychain_prefix
        )),
        "{said}"
    );
}

/// `clear-keychain` with a keychain variable set but no `--test-run`
/// refuses (status 2), rather than removing the app's own entries in place
/// of those the variable names, and before any store opens. Neither run
/// here could remove anything if it did not refuse: one has no `--yes`,
/// the other runs for a script job (refused with status 1 after the
/// variables' check).
#[test]
fn clear_keychain_refuses_an_ignored_keychain_variable() {
    let setup = Setup::new();
    for (variables, named) in [
        (
            &["ENODIX_KEYCHAIN_PREFIX"][..],
            "ENODIX_KEYCHAIN_PREFIX is set",
        ),
        (
            &["ENODIX_FORMER_KEYCHAIN_PREFIXES"][..],
            "ENODIX_FORMER_KEYCHAIN_PREFIXES is set",
        ),
        (
            &["ENODIX_KEYCHAIN_PREFIX", "ENODIX_FORMER_KEYCHAIN_PREFIXES"][..],
            "ENODIX_KEYCHAIN_PREFIX and ENODIX_FORMER_KEYCHAIN_PREFIXES are set",
        ),
    ] {
        for (args, job) in [
            (&["clear-keychain"][..], false),
            (&["clear-keychain", "--yes"][..], true),
        ] {
            let mut command = Command::new(BINARY);
            command
                .args(args)
                .env("ENODIX_DATA_DIR", &setup.data)
                .env_remove("ENODIX_KEYCHAIN_PREFIX")
                .env_remove("ENODIX_FORMER_KEYCHAIN_PREFIXES")
                .env_remove("ENODIX_JOB_TARGETS");
            for variable in variables {
                command.env(variable, &setup.keychain_prefix);
            }
            if job {
                command.env("ENODIX_JOB_TARGETS", setup.data.join("targets.json"));
            }
            without_terminal(&mut command);
            let output = command.output().expect("the binary starts");
            let said = stderr(&output);
            assert_eq!(
                output.status.code(),
                Some(2),
                "{args:?} {variables:?}: {said}"
            );
            assert!(output.stdout.is_empty(), "{args:?} {variables:?}");
            assert!(said.contains(named), "{said}");
            assert!(
                said.contains("only in a test run (started with --test-run)"),
                "{said}"
            );
            assert!(said.contains("it removed nothing"), "{said}");
            assert!(!said.contains("warning"), "{said}");
        }
    }
}

/// `--test-run` goes before the command, in either order with
/// `--approval-from-stdin` (the Python bridge's tests put it first), and
/// once.
#[test]
fn the_test_run_option_goes_before_the_command_once() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    let run = |args: &[&str]| {
        let mut command = Command::new(BINARY);
        command
            .args(args)
            .env("ENODIX_DATA_DIR", &setup.data)
            .env("ENODIX_KEYCHAIN_PREFIX", &setup.keychain_prefix)
            .env_remove("ENODIX_JOB_TARGETS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        without_terminal(&mut command);
        let mut child = command.spawn().expect("the binary starts");
        let _ = child.stdin.take().unwrap().write_all(b"\n");
        child.wait_with_output().unwrap()
    };
    let ws = setup.ws();
    for options in [
        ["--test-run", "--approval-from-stdin"],
        ["--approval-from-stdin", "--test-run"],
    ] {
        let output = run(&[&options[..], &["secret", ws, "netbox-token"]].concat());
        let mut printed = answered(&output);
        printed.as_object_mut().unwrap().remove("approval");
        assert_eq!(printed, netbox_token(), "{options:?}");
        assert!(!stderr(&output).contains("ignored"), "{}", stderr(&output));
    }
    let twice = run(&["--test-run", "--test-run", "secret", ws, "netbox-token"]);
    assert_eq!(twice.status.code(), Some(2), "{}", stderr(&twice));
    assert!(
        stderr(&twice).contains("--test-run given twice"),
        "{}",
        stderr(&twice)
    );
    let after = run(&["secret", ws, "netbox-token", "--test-run"]);
    assert_eq!(after.status.code(), Some(2), "{}", stderr(&after));
}

// --- The batched form (#395) ---

/// `credentials <ws> --host <id>...` prints the answer of each host, in
/// the order given and once each: its login (as the one-host form prints
/// it) or why it is refused, and one refused host does not stop the
/// others. The app is asked once for them all.
#[test]
fn the_batched_form_answers_each_host_by_itself() {
    let setup = Setup::new();
    let (_app, asked) = counting(&setup);
    let ws = setup.ws();
    let output = setup.run_with_input(
        &[
            "--approval-from-stdin",
            "credentials",
            ws,
            "--host",
            "site\\r1.yaml",
            "--host=r4.yaml",
            "--host",
            "r2.yaml",
            "--host",
            "r5.yaml",
            "--host",
            "site/r1.yaml",
        ],
        "\n",
    );
    let mut printed = answered(&output);
    assert!(printed["approval"].is_string());
    printed.as_object_mut().unwrap().remove("approval");
    assert_eq!(*asked.lock().unwrap(), 1);
    let hosts = printed["hosts"].as_array().unwrap();
    let ids: Vec<&str> = hosts.iter().map(|h| h["host"].as_str().unwrap()).collect();
    assert_eq!(ids, ["site/r1.yaml", "r4.yaml", "r2.yaml", "r5.yaml"]);
    assert_eq!(printed["format"], 1);
    assert_eq!(hosts[0]["login"], r1_credentials());
    assert_eq!(hosts[0]["refused"], Value::Null);
    assert_eq!(hosts[1]["login"], Value::Null);
    assert_eq!(hosts[1]["refused"], "r4.yaml has no credential profile");
    assert_eq!(hosts[2]["login"]["username"], "netops");
    assert_eq!(
        hosts[3]["refused"],
        "the credential profile nowhere is not set up on this computer"
    );
    // A host id that starts with `-`, after `=`.
    fs::write(
        setup.workspace.join("-spare.yaml"),
        "address: 192.0.2.8\ncredential_profile: keys\n",
    )
    .unwrap();
    let spare = answered(&setup.run(&["credentials", ws, "--host=-spare.yaml"]));
    assert_eq!(spare["hosts"][0]["host"], "-spare.yaml");
}

/// Two hosts that share a profile: each is checked by itself (#395). When
/// a pull moves r2 to a new address, r2 waits for a yes, and is refused
/// with the reason while r1 still gets the login.
#[test]
fn two_hosts_of_one_profile_are_each_checked_and_the_moved_one_is_refused() {
    let setup = Setup::new();
    let _app = setup.serve(memory_store());
    fs::write(setup.workspace.join("site/r2.yaml"), "address: 192.0.2.2\n").unwrap();
    let ws = setup.ws();
    let both = [
        "credentials",
        ws,
        "--host",
        "site/r1.yaml",
        "--host",
        "site/r2.yaml",
    ];
    let first = answered(&setup.run(&both));
    for host in first["hosts"].as_array().unwrap() {
        assert_eq!(host["login"]["profile"], "LAB", "{host}");
    }
    fs::write(
        setup.workspace.join("site/r2.yaml"),
        "address: 203.0.113.9\n",
    )
    .unwrap();
    let after = answered(&setup.run(&both));
    let hosts = after["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["login"], r1_credentials());
    assert_eq!(hosts[1]["login"], Value::Null);
    let reason = hosts[1]["refused"].as_str().unwrap();
    assert!(reason.contains("203.0.113.9"), "{reason}");
    assert!(reason.contains("enodix-cli logins accept"), "{reason}");
    // The one-host form says the same.
    refused(
        &setup.run(&["credentials", ws, "site/r2.yaml"]),
        "203.0.113.9",
    );
}

/// An unknown host, a host outside the script job's, or an app that says
/// no fails the whole run (status 1), printing nothing.
#[test]
fn the_batched_form_fails_whole_on_an_unknown_host_or_a_refused_store() {
    let setup = Setup::new();
    let ws = setup.ws();
    {
        let _app = setup.serve(memory_store());
        refused(
            &setup.run(&[
                "credentials",
                ws,
                "--host",
                "site/r1.yaml",
                "--host",
                "nope.yaml",
            ]),
            "there is no host nope.yaml",
        );
        let targets = setup.data.join("targets.json");
        fs::write(
            &targets,
            json!({ "format": 1, "workspace": setup.workspace, "hosts": ["site/r1.yaml"] })
                .to_string(),
        )
        .unwrap();
        let mut command = setup.command(&[
            "credentials",
            ws,
            "--host",
            "site/r1.yaml",
            "--host",
            "r2.yaml",
        ]);
        command.env("ENODIX_JOB_TARGETS", &targets);
        without_terminal(&mut command);
        refused(
            &command.output().unwrap(),
            "the host r2.yaml is not among the hosts of the job this script runs in",
        );
        let mut command =
            setup.command(&["credentials", ws, "--host", "r2.yaml", "--host", "r3.yaml"]);
        command.env("ENODIX_JOB_TARGETS", &targets);
        without_terminal(&mut command);
        refused(
            &command.output().unwrap(),
            "the hosts r2.yaml, r3.yaml are not among the hosts of the job this script runs in",
        );
    }
    let access = AgentAccess::open_to(SCOPE);
    let asked = Arc::new(Mutex::new(0usize));
    let counting = asked.clone();
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        *counting.lock().unwrap() += 1;
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, false);
        }
        true
    });
    let _app = AgentServer::start(
        AgentEndpoint::for_data_folder(&setup.data),
        memory_store(),
        access,
    )
    .unwrap();
    refused(
        &setup.run(&[
            "credentials",
            ws,
            "--host",
            "site/r1.yaml",
            "--host",
            "r2.yaml",
        ]),
        "the app refused to give it out",
    );
    assert_eq!(*asked.lock().unwrap(), 1);
}
