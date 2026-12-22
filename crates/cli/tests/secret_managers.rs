//! The headless binary with a profile whose secrets a secret manager keeps
//! (#177): with the app running the app asks the manager, else the binary
//! runs its client itself and says so. The clients are the core's
//! stand-ins, and every run of the binary here gets a `PATH` that holds
//! them and nothing else, so that none can reach a real one.

use std::ffi::OsStr;
use std::fs;
use std::hash::BuildHasher;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentServer, AuthDraft, CredentialStore, ManagedDraft, MemoryStore,
    ProfileDraft, Profiles, SecretManager,
};
use enodix_core::workspace::Workspace;
use serde_json::Value;
use tempfile::TempDir;

#[cfg(any(windows, target_os = "linux"))]
#[path = "../../core/tests/support/keychain.rs"]
mod keychain_support;
#[allow(dead_code)]
#[path = "../../core/tests/support/secret_managers.rs"]
mod secret_managers;

use secret_managers::{one_password, SecretManagers};

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-cli-test-secret-manager");
const SCOPE: &str = "cli-managers-test";
const OP: SecretManager = SecretManager::OnePassword;
const PASSWORD: &str = "from-the-manager";

/// A workspace of three hosts that use the profile `lab`, a data folder, a
/// keychain prefix of the test's own, and the stand-in clients.
struct Setup {
    _temp: TempDir,
    workspace: PathBuf,
    data: PathBuf,
    keychain_prefix: String,
    managers: SecretManagers,
}

impl Setup {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("Site")).unwrap();
        let write = |path: &str, text: &str| fs::write(workspace.join(path), text).unwrap();
        write("_workspace.yaml", &format!("id: {SCOPE}\n"));
        write(
            "Site/_folder.yaml",
            "credential_profile: lab\nplatform: frr\n",
        );
        write("_snippets.yaml", "Hello: echo hello\n");
        for n in 1..=3 {
            // Nothing answers there, and no test here gets that far.
            write(&format!("Site/r{n}.yaml"), "address: 127.0.0.1\nport: 1\n");
        }
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let random = std::collections::hash_map::RandomState::new().hash_one(temp.path());
        let managers = SecretManagers::new(STAND_IN);
        managers.gives(OP, PASSWORD);
        Self {
            _temp: temp,
            workspace,
            data,
            keychain_prefix: format!("enodix-test-{random:016x}"),
            managers,
        }
    }

    fn ws(&self) -> &str {
        self.workspace.to_str().unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_path(args, self.managers.folder().as_os_str())
    }

    fn run_with_path(&self, args: &[&str], path: &OsStr) -> Output {
        let mut command = Command::new(BINARY);
        command
            .arg("--test-run")
            .args(args)
            .env("PATH", path)
            .env("ENODIX_DATA_DIR", &self.data)
            .env("ENODIX_KEYCHAIN_PREFIX", &self.keychain_prefix)
            .env_remove("ENODIX_JOB_TARGETS");
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    }

    /// Keeps the profile `lab`, its password with 1Password, in `store`.
    fn fill(&self, store: &dyn CredentialStore) {
        let workspace = Workspace::open(&self.workspace).unwrap();
        let draft = ProfileDraft {
            name: "lab".into(),
            username: "admin".into(),
            auth: AuthDraft::Password { password: None },
            enable_secret: None,
        };
        let managed = ManagedDraft {
            secret: Some(one_password("op://lab/core/password")),
            enable_secret: None,
        };
        Profiles::new(store, &workspace)
            .save_managed(None, &draft, &managed)
            .unwrap();
    }

    fn calls(&self) -> usize {
        self.managers.calls(OP).len()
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

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", stderr(output)))
}

/// The app runs: it asks the manager, and the binary starts no client,
/// whatever is on its `PATH`.
#[test]
fn with_the_app_running_the_app_asks_the_manager() {
    let setup = Setup::new();
    let store = MemoryStore::new();
    setup.fill(&store);
    let access = AgentAccess::new();
    access.set_open_workspaces([&Workspace::open(&setup.workspace).unwrap()]);
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    // The app's stand-ins, apart from those on the binary's `PATH`.
    let of_the_app = SecretManagers::new(STAND_IN);
    of_the_app.gives(OP, "from-the-app");
    access.set_secret_lookups(&of_the_app.lookups());
    let _app = AgentServer::start(
        AgentEndpoint::for_data_folder(&setup.data),
        Arc::new(store),
        access,
    )
    .unwrap();

    let output = setup.run(&["credentials", setup.ws(), "Site/r1.yaml"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let answer = json(&output);
    assert_eq!(answer["auth"]["kind"], "password", "{answer}");
    assert_eq!(answer["auth"]["password"], "from-the-app");
    assert_eq!(of_the_app.calls(OP).len(), 1);
    assert_eq!(setup.calls(), 0);
}

/// Removes the test's own keychain entries when dropped.
#[cfg(any(windows, target_os = "linux"))]
struct Keychain(enodix_core::credentials::KeychainStore);

#[cfg(any(windows, target_os = "linux"))]
impl Drop for Keychain {
    fn drop(&mut self) {
        let _ = self.0.remove_all();
    }
}

/// `setup`'s profile in the keychain, under this test's own prefix.
#[cfg(any(windows, target_os = "linux"))]
fn keychain(setup: &Setup) -> Option<Keychain> {
    if !keychain_support::keychain_here() {
        return None;
    }
    keychain_support::sweep_leftovers();
    let store = enodix_core::credentials::KeychainStore::new(setup.keychain_prefix.clone());
    let keychain = Keychain(store);
    setup.fill(&keychain.0);
    Some(keychain)
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn with_the_app_closed_the_binary_asks_once_and_says_so() {
    let setup = Setup::new();
    let Some(_keychain) = keychain(&setup) else {
        return;
    };
    let all = [
        "credentials",
        setup.ws(),
        "--host",
        "Site/r1.yaml",
        "--host",
        "Site/r2.yaml",
        "--host",
        "Site/r3.yaml",
    ];

    let output = setup.run(&all);
    assert!(output.status.success(), "{}", stderr(&output));
    let answer = json(&output);
    let hosts = answer["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 3, "{answer}");
    let text = answer.to_string();
    assert_eq!(text.matches(PASSWORD).count(), 3, "{text}");
    assert!(!text.contains("op://"), "{text}");
    assert_eq!(setup.calls(), 1, "one client for the three hosts");
    let said = "enodix-cli: asking 1Password for the password of the profile lab";
    assert_eq!(stderr(&output).matches(said).count(), 1);
    assert!(!stderr(&output).contains(PASSWORD));

    // Signed out: said for each host, asked once.
    setup
        .managers
        .fails(OP, &format!("{PASSWORD}: you are not currently signed in"));
    let output = setup.run(&all);
    let both = format!("{}{}", json(&output), stderr(&output));
    assert_eq!(both.matches("not signed in").count(), 3, "{both}");
    assert!(!both.contains(PASSWORD), "{both}");
    assert_eq!(setup.calls(), 2);

    // Not on the PATH, and nothing else is run in its place.
    let nowhere = TempDir::new().unwrap();
    let one = ["credentials", setup.ws(), "Site/r1.yaml"];
    let output = setup.run_with_path(&one, nowhere.path().as_os_str());
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("(op) was not found on the PATH"),
        "{}",
        stderr(&output)
    );
}

/// The program the user set in the app is the one the binary runs.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn the_program_set_in_the_preferences_is_used() {
    use enodix_core::preferences::Preferences;

    let setup = Setup::new();
    let Some(_keychain) = keychain(&setup) else {
        return;
    };
    let set = SecretManagers::new(STAND_IN);
    set.gives(OP, "from-the-one-set");
    let mut preferences = Preferences::default();
    preferences.secret_manager_programs.insert(
        OP.key().to_owned(),
        set.program(OP).to_str().unwrap().to_owned(),
    );
    preferences.save(&setup.data).unwrap();
    let output = setup.run(&["credentials", setup.ws(), "Site/r1.yaml"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(json(&output)["auth"]["password"], "from-the-one-set");
    assert_eq!(setup.calls(), 0);
}

/// A scheduled run with nobody there: the plan reviewed is one of the
/// reference, no client runs to plan, and a manager that gives nothing is
/// each host's reason.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_scheduled_run_ends_with_the_managers_reason() {
    let setup = Setup::new();
    let Some(keychain) = keychain(&setup) else {
        return;
    };
    fs::write(
        setup.workspace.join("_jobs.yaml"),
        "Greet:\n  snippet: Hello\n  folder: Site\n",
    )
    .unwrap();
    let plan = ["run", setup.ws(), "Greet", "--plan", "--json"];
    let output = setup.run(&plan);
    assert!(output.status.success(), "{}", stderr(&output));
    let digest = json(&output)["digest"].as_str().unwrap().to_owned();
    assert_eq!(setup.calls(), 0, "a plan asks nobody");

    setup.managers.fails(OP, "[ERROR] 1Password is locked");
    let scheduled = [
        "run",
        setup.ws(),
        "Greet",
        "--scheduled",
        "Nightly",
        "--expect-digest",
        &digest,
        "--json",
    ];
    let output = setup.run(&scheduled);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let summary = json(&output);
    for host in summary["hosts"].as_array().unwrap() {
        assert_eq!(host["state"]["kind"], "failed", "{summary}");
        let reason = host["state"]["reason"].as_str().unwrap();
        assert!(
            reason.starts_with("1Password did not give the password of the profile lab"),
            "{reason}"
        );
    }
    assert_eq!(setup.calls(), 1);

    // Another reference is another login: not what was reviewed.
    let workspace = Workspace::open(&setup.workspace).unwrap();
    let profiles = Profiles::new(&keychain.0, &workspace);
    let draft = ProfileDraft {
        name: "lab".into(),
        username: "admin".into(),
        auth: AuthDraft::Password { password: None },
        enable_secret: None,
    };
    let managed = ManagedDraft {
        secret: Some(one_password("op://lab/other/password")),
        enable_secret: None,
    };
    profiles
        .save_managed(Some("lab"), &draft, &managed)
        .unwrap();
    let output = setup.run(&scheduled);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    assert_eq!(setup.calls(), 1);
}
