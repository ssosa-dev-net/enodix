//! The headless binary's `logins` and `proxy-login` commands (#387): the
//! approvals the app gives in its card and its Credentials view, given
//! from the command line. The built binary runs against a temporary
//! workspace and data folder, the app closed; logins are read from the
//! keychain under this test's own `enodix-test-*` prefix (removed at the
//! end), or from a vault whose master password is typed on a pseudo
//! terminal.

use std::fs;
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::app_state::resolved_path;
use enodix_core::credentials::LoginPlaces;
use enodix_core::credentials::{
    vault_file, AgentAccess, AgentEndpoint, AgentServer, CredentialProfile, CredentialStore,
    KdfParams, MemoryStore, ProfileAuth, ScopedProfile, ScopedSecret, SecretValue, StoreContents,
    Vault,
};
use enodix_core::workspace::Workspace;
use serde_json::Value;
use tempfile::TempDir;

#[cfg(any(windows, target_os = "linux"))]
#[path = "../../core/tests/support/keychain.rs"]
mod keychain_support;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const SCOPE: &str = "cli-approvals-test";
const PASSWORD: &str = "correct horse battery";
/// A proxy nothing listens on: nothing here connects.
const PROXY: &str = "http://127.0.0.1:9";

struct Setup {
    temp: TempDir,
    workspace: PathBuf,
    data: PathBuf,
    keychain_prefix: String,
}

impl Setup {
    /// `site/r1` uses the password profile `lab`; `proxied` goes through
    /// a proxy with the proxy login `squid`.
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("site")).unwrap();
        fs::write(workspace.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
        fs::write(
            workspace.join("site/r1.yaml"),
            "address: 192.0.2.1\ncredential_profile: lab\n",
        )
        .unwrap();
        fs::write(
            workspace.join("proxied.yaml"),
            format!("address: 192.0.2.7\nproxy: {PROXY}\nproxy_login: squid\n"),
        )
        .unwrap();
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let random: u64 = std::collections::hash_map::RandomState::new().hash_one(temp.path());
        Self {
            temp,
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
            .env("ENODIX_KEYCHAIN_PREFIX", &self.keychain_prefix)
            .env_remove("ENODIX_JOB_TARGETS");
        command
    }

    /// Runs the binary with nobody to ask.
    fn run(&self, args: &[&str]) -> Output {
        let mut command = self.command(args);
        without_terminal(&mut command);
        command.output().expect("the binary starts")
    }

    fn ws(&self) -> &str {
        self.workspace.to_str().unwrap()
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.workspace.join(file), text).unwrap();
    }

    fn create_vault(&self) {
        drop(Vault::create_with(&vault_file(&self.data), PASSWORD, cheap(), contents()).unwrap());
    }

    /// `logins list --json` (with `extra` options): the listing.
    fn listing(&self, extra: &[&str]) -> Value {
        let mut args = vec!["logins", "list", self.ws(), "--json"];
        args.extend_from_slice(extra);
        answered(&self.run(&args))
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

fn contents() -> StoreContents {
    StoreContents {
        profiles: vec![ScopedProfile {
            scope: SCOPE.into(),
            profile: CredentialProfile {
                name: "lab".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: "s3cret-pass".into(),
                },
                enable_secret: None,
            },
        }],
        secrets: vec![
            ScopedSecret {
                scope: SCOPE.into(),
                name: "squid".into(),
                value: SecretValue::new("alice:pw"),
            },
            ScopedSecret {
                scope: SCOPE.into(),
                name: "netbox-token".into(),
                value: SecretValue::new("t0ken"),
            },
        ],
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

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[track_caller]
fn answered(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

/// Fails with status 1, printing nothing, and says `expected`.
#[track_caller]
fn refused(output: &Output, expected: &str) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}{}",
        stderr(output),
        stdout(output)
    );
    assert!(output.stdout.is_empty(), "{}", stdout(output));
    let message = stderr(output);
    assert!(message.contains(expected), "{message}");
}

fn digest(listing: &Value) -> String {
    listing["digest"].as_str().unwrap().to_owned()
}

/// The keychain under the test's prefix, emptied when dropped.
#[cfg(any(windows, target_os = "linux"))]
struct Keychain(enodix_core::credentials::KeychainStore);

#[cfg(any(windows, target_os = "linux"))]
impl Drop for Keychain {
    fn drop(&mut self) {
        let _ = self.0.remove_all();
    }
}

/// The keychain filled for `setup`, or none when there is none to test
/// against (the test is then skipped).
#[cfg(any(windows, target_os = "linux"))]
fn keychain(setup: &Setup) -> Option<Keychain> {
    if !keychain_support::keychain_here() {
        return None;
    }
    keychain_support::sweep_leftovers();
    let keychain = Keychain(enodix_core::credentials::KeychainStore::new(
        setup.keychain_prefix.clone(),
    ));
    fill(&keychain.0);
    Some(keychain)
}

/// A host file added outside the app waits; `logins list` shows it, with
/// control and invisible characters made visible, and the listing's
/// digest; with nobody to ask `logins accept` takes only that digest, and
/// refuses one taken before a change. Once confirmed, the login is handed
/// out.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn waiting_logins_are_confirmed_only_as_listed() {
    let setup = Setup::new();
    let Some(_keychain) = keychain(&setup) else {
        return;
    };
    let ws = setup.ws();
    // The workspace as first seen is taken as it is.
    let first = setup.listing(&[]);
    assert_eq!(first["waiting"], serde_json::json!([]), "{first}");
    assert_eq!(first["format"], 1);
    assert_eq!(first["workspace"]["id"], SCOPE);

    // A pulled change adds a host whose name hides a right-to-left mark.
    setup.write(
        "site/ev\u{202E}il.yaml",
        "address: 203.0.113.9\ncredential_profile: lab\n",
    );
    let evil = "site/ev\u{202E}il.yaml";
    refused(
        &setup.run(&["credentials", ws, evil]),
        "or with enodix-cli logins accept",
    );
    let listing = setup.listing(&[]);
    let waiting = listing["waiting"].as_array().unwrap();
    assert_eq!(waiting.len(), 1, "{listing}");
    // Every string escaped as the text is.
    assert_eq!(waiting[0]["host"], "site/ev\\u{202e}il.yaml");
    assert_eq!(waiting[0]["name"], "ev\\u{202e}il");
    assert_eq!(waiting[0]["way"], "ssh");
    assert_eq!(waiting[0]["profile"], "lab");
    assert_eq!(waiting[0]["proxy_login"], Value::Null);
    assert_eq!(waiting[0]["was"], Value::Null);
    assert_eq!(waiting[0]["now"]["address"], "203.0.113.9");
    assert_eq!(waiting[0]["now"]["port"], 22);
    let text = waiting[0]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "ev\\u{202e}il at 203.0.113.9 is new on this computer: the login of the profile lab has not gone to it from here before"
    );
    // The text listing too, with the same digest.
    let plain = setup.run(&["logins", "list", ws]);
    assert_eq!(plain.status.code(), Some(0), "{}", stderr(&plain));
    let shown = stdout(&plain);
    assert!(shown.contains("1 login waits for a yes:"), "{shown}");
    assert!(
        shown.contains("  - site/ev\\u{202e}il.yaml: ev\\u{202e}il at 203.0.113.9"),
        "{shown}"
    );
    assert!(!shown.contains('\u{202E}'), "{shown}");
    assert!(
        shown.contains(&format!("digest: {}", digest(&listing))),
        "{shown}"
    );

    // Nobody to ask, no digest: never a blanket yes.
    refused(
        &setup.run(&["logins", "accept", ws]),
        "nobody can be asked here",
    );
    refused(
        &setup.run(&["logins", "accept", ws, "--expect-digest", "00ff"]),
        "the logins that wait are not the ones listed with that digest",
    );
    // Changed after the listing: its digest no longer confirms anything.
    setup.write(evil, "address: 203.0.113.10\ncredential_profile: lab\n");
    refused(
        &setup.run(&["logins", "accept", ws, "--expect-digest", &digest(&listing)]),
        "nothing was confirmed",
    );
    refused(&setup.run(&["credentials", ws, evil]), "203.0.113.10");

    // A narrowed listing has its own digest, and needs the same narrowing.
    let narrowed = setup.listing(&["--profile", "LAB"]);
    assert_eq!(narrowed["waiting"].as_array().unwrap().len(), 1);
    let other = setup.listing(&["--profile", "keys"]);
    assert_eq!(other["waiting"], serde_json::json!([]));
    assert_ne!(digest(&other), digest(&narrowed));
    refused(
        &setup.run(&["logins", "accept", ws, "--expect-digest", &digest(&other)]),
        "not the ones listed",
    );
    // Nothing waits under that narrowing: nothing to confirm.
    let none = setup.run(&[
        "logins",
        "accept",
        ws,
        "--profile",
        "keys",
        "--expect-digest",
        &digest(&other),
    ]);
    assert_eq!(none.status.code(), Some(0), "{}", stderr(&none));
    assert!(stdout(&none).contains("nothing to confirm"));
    refused(&setup.run(&["credentials", ws, evil]), "203.0.113.10");
    let full = setup.listing(&[]);
    let accepted = setup.run(&["logins", "accept", ws, "--expect-digest", &digest(&full)]);
    assert_eq!(accepted.status.code(), Some(0), "{}", stderr(&accepted));
    assert_eq!(stdout(&accepted), "confirmed 1 login\n");
    assert_eq!(
        answered(&setup.run(&["credentials", ws, evil]))["auth"]["password"],
        "s3cret-pass"
    );
    assert_eq!(setup.listing(&[])["waiting"], serde_json::json!([]));
    let again = setup.run(&["logins", "accept", ws, "--expect-digest", &digest(&full)]);
    refused(&again, "not the ones listed");
}

/// Only a marked secret goes to a proxy: `proxy-login mark` marks it (with
/// nobody to ask, only with --yes), its first use then waits like any
/// login and is confirmed by digest, and `unmark` takes the mark away.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_proxy_login_is_marked_and_its_first_use_confirmed() {
    let setup = Setup::new();
    let Some(_keychain) = keychain(&setup) else {
        return;
    };
    let ws = setup.ws();
    let list = answered(&setup.run(&["proxy-login", "list", ws, "--json"]));
    assert_eq!(
        list,
        serde_json::json!({
            "format": 1,
            "secrets": [
                {"name": "netbox-token", "proxy_login": false, "used_by": []},
                {"name": "squid", "proxy_login": false, "used_by": [
                    {"host": "proxied.yaml", "proxy": PROXY}
                ]},
            ]
        })
    );
    // Unmarked: never listed as waiting, never sent.
    assert_eq!(setup.listing(&[])["waiting"], serde_json::json!([]));

    refused(
        &setup.run(&["proxy-login", "mark", ws, "squid"]),
        "nobody can be asked here: give --yes",
    );
    refused(
        &setup.run(&["proxy-login", "mark", ws, "nothing-stored", "--yes"]),
        "there is no secret called nothing-stored",
    );
    let marked = setup.run(&["proxy-login", "mark", ws, "squid", "--yes"]);
    assert_eq!(marked.status.code(), Some(0), "{}", stderr(&marked));
    assert!(stdout(&marked).starts_with("squid is a proxy login on this computer"));
    let list = answered(&setup.run(&["proxy-login", "list", ws, "--json"]));
    assert_eq!(list["secrets"][1]["proxy_login"], true);

    // Its first use at the proxy waits.
    let listing = setup.listing(&["--proxy-login", "SQUID"]);
    let waiting = listing["waiting"].as_array().unwrap();
    assert_eq!(waiting.len(), 1, "{listing}");
    assert_eq!(waiting[0]["way"], "proxy");
    assert_eq!(waiting[0]["host"], Value::Null);
    assert_eq!(waiting[0]["proxy_login"], "squid");
    assert_eq!(waiting[0]["profile"], Value::Null);
    assert!(waiting[0]["text"]
        .as_str()
        .unwrap()
        .starts_with("the proxy login squid has not gone to a proxy from this computer before"));
    let accepted = setup.run(&[
        "logins",
        "accept",
        ws,
        "--proxy-login",
        "squid",
        "--expect-digest",
        &digest(&listing),
    ]);
    assert_eq!(accepted.status.code(), Some(0), "{}", stderr(&accepted));
    assert_eq!(setup.listing(&[])["waiting"], serde_json::json!([]));

    // Unmarked: it is not a proxy login, and marking it again asks again.
    let unmarked = setup.run(&["proxy-login", "unmark", ws, "squid"]);
    assert_eq!(unmarked.status.code(), Some(0), "{}", stderr(&unmarked));
    let list = answered(&setup.run(&["proxy-login", "list", ws, "--json"]));
    assert_eq!(list["secrets"][1]["proxy_login"], false);
    assert_eq!(
        setup
            .run(&["proxy-login", "mark", ws, "squid", "--yes"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        setup.listing(&[])["waiting"].as_array().unwrap().len(),
        1,
        "the first use asks again"
    );
}

/// Listing reads only: a host that checks the workspace out at a new path
/// for each build is not tied to one of them by a list. The folder
/// becomes the workspace's approved one when an approval is written.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn listing_ties_no_folder_and_an_approval_does() {
    let setup = Setup::new();
    let Some(_keychain) = keychain(&setup) else {
        return;
    };
    let checkout = setup.temp.path().join("build-2");
    fs::create_dir_all(checkout.join("site")).unwrap();
    for file in ["_workspace.yaml", "site/r1.yaml", "proxied.yaml"] {
        fs::copy(setup.workspace.join(file), checkout.join(file)).unwrap();
    }
    let checkout = checkout.to_str().unwrap();
    let ws = setup.ws();
    for root in [ws, checkout, ws] {
        let listed = setup.run(&["logins", "list", root]);
        assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
        let listed = setup.run(&["proxy-login", "list", root]);
        assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    }
    let kept = fs::read_to_string(setup.data.join("login-places.json")).unwrap_or_default();
    assert!(!kept.contains("\"folder\""), "a list kept a folder: {kept}");
    assert_eq!(
        answered(&setup.run(&["credentials", checkout, "site/r1.yaml"]))["username"],
        "admin"
    );

    // An approval written at the first checkout ties the identifier to it.
    let marked = setup.run(&["proxy-login", "mark", ws, "squid", "--yes"]);
    assert_eq!(marked.status.code(), Some(0), "{}", stderr(&marked));
    refused(
        &setup.run(&["logins", "list", checkout]),
        "this folder is not approved on this computer",
    );
}

/// Never in a script job, never while the app runs (it gives these
/// approvals itself, and both write the same file), and never at a folder
/// not approved for the workspace on this computer.
#[test]
fn approvals_are_refused_in_a_job_while_the_app_runs_and_at_an_unapproved_folder() {
    let setup = Setup::new();
    let ws = setup.ws();
    let commands: Vec<Vec<&str>> = vec![
        vec!["logins", "list", ws],
        vec!["logins", "accept", ws, "--expect-digest", "00"],
        vec!["proxy-login", "list", ws],
        vec!["proxy-login", "mark", ws, "squid", "--yes"],
        vec!["proxy-login", "unmark", ws, "squid"],
    ];
    for args in &commands {
        let mut command = setup.command(args);
        command.env("ENODIX_JOB_TARGETS", setup.data.join("targets.json"));
        without_terminal(&mut command);
        refused(
            &command.output().unwrap(),
            "this runs for a script job, and gives no approvals",
        );
    }

    {
        let store = MemoryStore::new();
        fill(&store);
        let _app = AgentServer::start(
            AgentEndpoint::for_data_folder(&setup.data),
            Arc::new(store),
            AgentAccess::open_to(SCOPE),
        )
        .unwrap();
        for args in &commands {
            refused(
                &setup.run(args),
                "is running on this computer: give this approval there",
            );
        }
    }
    assert!(!setup.data.join("login-places.json").exists());

    // Once a folder is the workspace's (as the app takes the first it
    // opens), a copy elsewhere with the same identifier is not approved.
    let opened = Workspace::open(resolved_path(&setup.workspace)).unwrap();
    LoginPlaces::in_data_folder(&setup.data)
        .note_folder(&opened)
        .unwrap();
    let copy = setup.temp.path().join("copy");
    fs::create_dir_all(&copy).unwrap();
    fs::write(copy.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
    let copy = copy.to_str().unwrap();
    for args in [
        vec!["logins", "list", copy],
        vec!["logins", "accept", copy, "--expect-digest", "00"],
        vec!["proxy-login", "list", copy],
        vec!["proxy-login", "mark", copy, "squid", "--yes"],
        vec!["proxy-login", "unmark", copy, "squid"],
    ] {
        refused(
            &setup.run(&args),
            "this folder is not approved on this computer for the workspace cli-approvals-test",
        );
    }
}

#[test]
fn a_command_line_it_does_not_understand() {
    let setup = Setup::new();
    let ws = setup.ws();
    for args in [
        &["logins"][..],
        &["logins", "show", ws],
        &["logins", "list"],
        &["logins", "list", ws, "extra"],
        &["logins", "list", ws, "--expect-digest", "00"],
        &["logins", "list", ws, "--yes"],
        &["logins", "accept", ws, "--json"],
        &["logins", "accept", ws, "--yes"],
        &["logins", "accept", ws, "--all"],
        &["logins", "accept", ws, "--expect-digest"],
        &[
            "logins",
            "accept",
            ws,
            "--expect-digest",
            "a",
            "--expect-digest",
            "b",
        ],
        &["logins", "list", ws, "--profile"],
        &["proxy-login"],
        &["proxy-login", "mark", ws],
        &["proxy-login", "unmark", ws, "squid", "--yes"],
        &["proxy-login", "list", ws, "--profile", "lab"],
        &["proxy-login", "mark", ws, "squid", "--yes=1"],
    ] {
        let output = setup.run(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    let help = setup.run(&["--help"]);
    let help = stdout(&help);
    for line in [
        "logins list <workspace folder>",
        "logins accept <workspace folder>",
        "proxy-login mark <workspace folder> <secret> [--yes]",
        "proxy-login unmark <workspace folder> <secret>",
    ] {
        assert!(help.contains(line), "{line}: {help}");
    }
}

/// On a terminal, `logins accept` shows what waits there and confirms it
/// only after a typed yes; any other answer confirms nothing. The vault's
/// master password is asked on the same terminal.
#[test]
fn on_a_terminal_accept_shows_the_logins_and_asks() {
    let setup = Setup::new();
    setup.create_vault();
    let ws = setup.ws().to_owned();
    // Seen first (from the terminal: the vault needs its password).
    let mut terminal = Terminal::start(&setup, &["logins", "list", &ws]);
    terminal.wait_for("Master password of enodix's vault: ", 1);
    terminal.type_text(&format!("{PASSWORD}\r"));
    assert_eq!(terminal.exit_code(), 0, "{}", terminal.text());
    assert!(terminal.text().contains("No login waits for a yes."));

    setup.write(
        "site/new.yaml",
        "address: 198.51.100.5\ncredential_profile: lab\n",
    );
    let mut terminal = Terminal::start(&setup, &["logins", "accept", &ws]);
    terminal.wait_for("Master password of enodix's vault: ", 1);
    terminal.type_text(&format!("{PASSWORD}\r"));
    terminal.wait_for("Type yes to confirm: ", 1);
    let screen = terminal.text();
    assert!(screen.contains("1 login waits for a yes:"), "{screen}");
    assert!(
        screen.contains("new at 198.51.100.5 is new on this computer"),
        "{screen}"
    );
    terminal.type_text("y\r");
    assert_eq!(terminal.exit_code(), 1, "{}", terminal.text());
    assert!(terminal.text().contains("nothing was confirmed"));

    let mut terminal = Terminal::start(&setup, &["logins", "accept", &ws]);
    terminal.wait_for("Master password of enodix's vault: ", 1);
    terminal.type_text(&format!("{PASSWORD}\r"));
    terminal.wait_for("Type yes to confirm: ", 1);
    terminal.type_text("yes\r");
    assert_eq!(terminal.exit_code(), 0, "{}", terminal.text());
    assert!(terminal.text().contains("confirmed 1 login"));

    let mut terminal = Terminal::start(&setup, &["logins", "list", &ws]);
    terminal.wait_for("Master password of enodix's vault: ", 1);
    terminal.type_text(&format!("{PASSWORD}\r"));
    assert_eq!(terminal.exit_code(), 0, "{}", terminal.text());
    assert!(terminal.text().contains("No login waits for a yes."));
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
        command.env_remove("ENODIX_JOB_TARGETS");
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

    fn text(&self) -> String {
        plain(&self.screen.lock().unwrap())
    }

    /// Waits until the screen shows `expected` `count` times in all.
    fn wait_for(&mut self, expected: &str, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            // A pseudo console may ask where the cursor is first.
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

    fn exit_code(&mut self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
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
