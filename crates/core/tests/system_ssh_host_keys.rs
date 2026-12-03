//! The system ssh tab's host key (#129): the client is given the keys the
//! app trusts for the host and its revocations, with strict checking; a
//! host the app has no key for is asked about first, with the key the
//! client fetched, and a key the user did not say yes to never reaches the
//! client's file.
//!
//! On Unix a stand-in client (a shell script) does what the real one does
//! with the files it is given: the key fetch writes the key it is told to
//! into its file, and the session prints the file it was given, so what the
//! real client would check against is observed through a real session.
//! Where a real `ssh` is installed, it fetches the key of an in-process
//! test server; it is never let log in (no agent, no identity of the
//! user's: the fetch uses none, and the session is never reached).

mod support;

use std::time::Duration;

use enodix_core::known_hosts::{HostKey, KnownHosts, FILE_NAME};
use enodix_core::session::{
    system_ssh_target, ClientAlgorithms, CloseReason, HostKeyDecision, OpenError, SessionEvents,
    SessionId, SessionManager, SessionState, SessionTarget, SystemSshHost, SystemSshTarget,
    TerminalSize, SYSTEM_SSH_PROGRAM,
};
use russh::keys::PublicKey;
use support::{next_host_key_question, next_state, output_until_closed, TestSshServer};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize {
    cols: 400,
    rows: 50,
};

#[cfg(unix)]
fn new_key() -> PublicKey {
    use russh::keys::{Algorithm, PrivateKey};

    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone()
}

fn openssh(key: &PublicKey) -> String {
    key.to_openssh().unwrap()
}

/// The app's known hosts in `data`, with `text` as the file.
fn known_hosts_with(data: &TempDir, text: &str) -> KnownHosts {
    std::fs::write(data.path().join(FILE_NAME), text).unwrap();
    KnownHosts::in_data_folder(data.path())
}

fn host_at(host: &str, port: u16) -> SystemSshHost {
    SystemSshHost {
        host: host.into(),
        port,
        username: Some("admin".into()),
    }
}

/// Opens the system ssh tab for `target` and waits for it to start.
async fn open(
    known_hosts: KnownHosts,
    target: SystemSshTarget,
) -> (SessionManager, SessionId, SessionEvents) {
    let manager = SessionManager::new(known_hosts);
    let (id, mut events) = manager.open(SessionTarget::SystemSsh(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    (manager, id, events)
}

#[cfg(unix)]
mod stand_in {
    //! The stand-in client and what it shows.

    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::*;

    /// Takes the file from `UserKnownHostsFile="..."`. The key fetch
    /// (`StrictHostKeyChecking=no`) notes that it ran in `$FETCHES` and
    /// writes `$FAKE_KEY`, if set, as the client would; the session prints
    /// its options and its file between `FILE:` and `END`.
    const SCRIPT: &str = r#"#!/bin/sh
file=""
fetch=""
for arg in "$@"; do
  case "$arg" in
    UserKnownHostsFile=*) file=${arg#UserKnownHostsFile=}; file=${file#\"}; file=${file%\"} ;;
    StrictHostKeyChecking=no) fetch=1 ;;
  esac
done
if [ -n "$fetch" ]; then
  echo fetched >> "$FETCHES"
  if [ -n "$FAKE_KEY" ]; then printf 'device %s\n' "$FAKE_KEY" > "$file"; fi
  exit 255
fi
printf 'ARGS:%s\n' "$*"
printf 'MODES:%s %s\n' "$(ls -ld "$(dirname "$file")" | cut -c1-10)" "$(ls -l "$file" | cut -c1-10)"
printf 'FILE:%s\n' "$file"
cat "$file"
printf 'END\n'
"#;

    pub struct StandIn {
        pub folder: TempDir,
        script: PathBuf,
    }

    impl StandIn {
        pub fn new() -> Self {
            let folder = TempDir::new().unwrap();
            let script = folder.path().join("fake-ssh");
            std::fs::write(&script, SCRIPT).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self { folder, script }
        }

        fn fetches(&self) -> PathBuf {
            self.folder.path().join("fetches")
        }

        /// The client for 10.0.0.7 at 2222, whose fetch finds `key`.
        pub fn target(&self, key: Option<&PublicKey>) -> SystemSshTarget {
            let mut environment = vec![(
                "FETCHES".to_owned(),
                self.fetches().to_string_lossy().into_owned(),
            )];
            if let Some(key) = key {
                environment.push(("FAKE_KEY".into(), openssh(key)));
            }
            system_ssh_target(
                self.script.to_str(),
                &host_at("10.0.0.7", 2222),
                Some(self.folder.path().into()),
                environment,
                &ClientAlgorithms::default(),
            )
        }

        /// How many times the key was fetched.
        pub fn fetched(&self) -> usize {
            std::fs::read_to_string(self.fetches())
                .map(|text| text.lines().count())
                .unwrap_or(0)
        }
    }

    /// What the session's client was given: its options, its known-hosts
    /// file and that file's lines. The session must end by itself.
    pub struct Given {
        pub args: String,
        /// The folder's and the file's modes, as `ls -l` shows them.
        pub modes: String,
        pub file: PathBuf,
        pub lines: Vec<String>,
    }

    pub async fn given(events: &mut SessionEvents) -> Given {
        assert_eq!(next_state(events).await, SessionState::Connected);
        let (output, reason) = output_until_closed(events, Duration::from_secs(10)).await;
        assert_eq!(
            reason,
            CloseReason::LocalExited {
                exit_status: Some(0)
            }
        );
        let text = String::from_utf8_lossy(&output).replace('\r', "");
        let mut lines = text.lines();
        let args = lines
            .find_map(|line| line.strip_prefix("ARGS:"))
            .unwrap_or_else(|| panic!("no arguments in {text:?}"))
            .to_owned();
        let modes = lines
            .next()
            .and_then(|line| line.strip_prefix("MODES:"))
            .unwrap_or_else(|| panic!("no modes in {text:?}"))
            .to_owned();
        let file = lines
            .next()
            .and_then(|line| line.strip_prefix("FILE:"))
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("no file in {text:?}"));
        let lines = lines
            .take_while(|line| *line != "END")
            .map(str::to_owned)
            .collect();
        Given {
            args,
            modes,
            file,
            lines,
        }
    }

    /// The private folder the file was in is gone once the session ended.
    pub fn removed(file: &Path) {
        let folder = file.parent().unwrap();
        assert!(
            folder
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(enodix_core::session::PRIVATE_FOLDER_PREFIX),
            "{folder:?}"
        );
        assert!(!folder.exists(), "{folder:?} is still there");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_key_is_shown_and_taken_into_the_apps_list_after_yes() {
    let client = stand_in::StandIn::new();
    let key = new_key();
    let data = TempDir::new().unwrap();
    let known_hosts = KnownHosts::in_data_folder(data.path());
    let (manager, id, mut events) = open(known_hosts.clone(), client.target(Some(&key))).await;

    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.host, "10.0.0.7");
    assert_eq!(question.port, 2222);
    assert_eq!(question.key, HostKey::of(&key));
    assert!(!question.changed());
    // Nothing is trusted before the yes.
    assert!(known_hosts.trusted("10.0.0.7", 2222).unwrap().is_empty());
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();

    let given = stand_in::given(&mut events).await;
    assert_eq!(given.lines, [format!("10.0.0.7 {}", openssh(&key))]);
    assert!(
        given.args.contains("StrictHostKeyChecking=yes"),
        "{}",
        given.args
    );
    assert!(
        given.args.contains("HostKeyAlias=10.0.0.7"),
        "{}",
        given.args
    );
    assert_eq!(known_hosts.trusted("10.0.0.7", 2222).unwrap(), [key]);
    // Only the user could open the folder and read the file; both are gone
    // now.
    assert_eq!(given.modes, "drwx------ -rw-------");
    stand_in::removed(&given.file);
    assert_eq!(client.fetched(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_key_trusted_once_is_given_to_the_client_but_not_remembered() {
    let client = stand_in::StandIn::new();
    let key = new_key();
    let known_hosts = KnownHosts::in_memory();
    let (manager, id, mut events) = open(known_hosts.clone(), client.target(Some(&key))).await;
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustOnce)
        .unwrap();
    let given = stand_in::given(&mut events).await;
    assert_eq!(given.lines, [format!("10.0.0.7 {}", openssh(&key))]);
    assert!(known_hosts.trusted("10.0.0.7", 2222).unwrap().is_empty());
    stand_in::removed(&given.file);
}

#[cfg(unix)]
#[tokio::test]
async fn a_key_not_trusted_never_reaches_the_client() {
    let client = stand_in::StandIn::new();
    let known_hosts = KnownHosts::in_memory();
    let (manager, id, mut events) =
        open(known_hosts.clone(), client.target(Some(&new_key()))).await;
    let question = next_host_key_question(&mut events).await;
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    // Closed before the session's client ran: no output at all.
    let (output, reason) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    assert_eq!(reason, CloseReason::Failed(OpenError::HostKeyNotTrusted));
    assert!(output.is_empty(), "{:?}", String::from_utf8_lossy(&output));
    assert!(known_hosts.trusted("10.0.0.7", 2222).unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_fetched_key_the_app_has_revoked_is_refused_without_asking() {
    let client = stand_in::StandIn::new();
    let key = new_key();
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(&data, &format!("@revoked * {}\n", openssh(&key)));
    let (_manager, _id, mut events) = open(known_hosts, client.target(Some(&key))).await;
    // `output_until_closed` fails on a question.
    let (output, reason) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    match reason {
        CloseReason::Failed(OpenError::KnownHosts(message)) => {
            assert!(message.contains("revoked"), "{message}");
            assert!(message.contains("10.0.0.7:2222"), "{message}");
        }
        other => panic!("expected the revoked key refused, got {other:?}"),
    }
    assert!(output.is_empty());
}

/// A host the app trusts a key for: nothing is fetched or asked, and the
/// client gets the trusted key, the authorities that vouch for the host
/// and the revoked keys; a key the client is then shown that is none of
/// them, it refuses (strict checking).
#[cfg(unix)]
#[tokio::test]
async fn a_known_host_is_given_its_keys_authorities_and_revocations_without_asking() {
    let client = stand_in::StandIn::new();
    let (trusted, authority, revoked) = (new_key(), new_key(), new_key());
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(
        &data,
        &format!(
            "[10.0.0.7]:2222 {}\n@cert-authority [10.0.0.*]:2222 {}\n@revoked * {}\nother.example {}\n",
            openssh(&trusted),
            openssh(&authority),
            openssh(&revoked),
            openssh(&new_key()),
        ),
    );
    let (_manager, _id, mut events) = open(known_hosts, client.target(Some(&new_key()))).await;
    let given = stand_in::given(&mut events).await;
    assert_eq!(
        given.lines,
        [
            format!("10.0.0.7 {}", openssh(&trusted)),
            format!("@cert-authority 10.0.0.7 {}", openssh(&authority)),
            format!("@revoked 10.0.0.7 {}", openssh(&revoked)),
        ]
    );
    assert_eq!(client.fetched(), 0);
    stand_in::removed(&given.file);
}

#[cfg(unix)]
#[tokio::test]
async fn a_host_whose_only_remembered_key_is_revoked_is_refused_without_fetching() {
    let client = stand_in::StandIn::new();
    let key = new_key();
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(
        &data,
        &format!(
            "[10.0.0.7]:2222 {key}\n@revoked [10.0.0.7]:2222 {key}\n",
            key = openssh(&key)
        ),
    );
    let (_manager, _id, mut events) = open(known_hosts, client.target(Some(&new_key()))).await;
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    assert!(
        matches!(&reason, CloseReason::Failed(OpenError::KnownHosts(message)) if message.contains("revoked")),
        "{reason:?}"
    );
    assert_eq!(client.fetched(), 0);
}

/// The fetch got nothing (the device could not be reached, or agreed on no
/// algorithm): the client still runs, with no key for the host, so it
/// refuses the device with its own words.
#[cfg(unix)]
#[tokio::test]
async fn a_key_that_could_not_be_fetched_leaves_the_client_nothing_to_accept() {
    let client = stand_in::StandIn::new();
    let revoked = new_key();
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(&data, &format!("@revoked * {}\n", openssh(&revoked)));
    let (_manager, _id, mut events) = open(known_hosts, client.target(None)).await;
    let given = stand_in::given(&mut events).await;
    assert_eq!(
        given.lines,
        [format!("@revoked 10.0.0.7 {}", openssh(&revoked))]
    );
    assert_eq!(client.fetched(), 1);
    stand_in::removed(&given.file);
}

/// An installed client, or `None` (the test then says it is skipped).
fn installed_client() -> Option<String> {
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|folder| folder.join("ssh").is_file() || folder.join("ssh.exe").is_file())
    });
    if on_path {
        return Some(SYSTEM_SSH_PROGRAM.into());
    }
    let windows = std::path::Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
    (cfg!(windows) && windows.is_file()).then(|| windows.to_string_lossy().into_owned())
}

/// The real client for the test server. Its agent variable points nowhere,
/// on top of the fetch's `IdentityAgent=none`.
fn real_target(program: &str, server: &TestSshServer) -> SystemSshTarget {
    system_ssh_target(
        Some(program),
        &host_at("127.0.0.1", server.port()),
        None,
        vec![(
            "SSH_AUTH_SOCK".into(),
            std::env::temp_dir()
                .join("enodix-no-agent-here")
                .to_string_lossy()
                .into_owned(),
        )],
        &ClientAlgorithms::default(),
    )
}

#[tokio::test]
async fn the_installed_client_fetches_the_devices_key_for_the_question() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let server = TestSshServer::start().await;
    let known_hosts = KnownHosts::in_memory();
    let (manager, id, mut events) = open(known_hosts.clone(), real_target(&program, &server)).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key, HostKey::of(server.host_key()));
    assert_eq!(question.port, server.port());
    assert!(!question.changed());
    // No: the session's client is never started.
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    assert_eq!(reason, CloseReason::Failed(OpenError::HostKeyNotTrusted));
    assert!(known_hosts
        .trusted("127.0.0.1", server.port())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn the_installed_clients_key_is_refused_when_revoked() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let server = TestSshServer::start().await;
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(
        &data,
        &format!("@revoked * {}\n", openssh(server.host_key())),
    );
    let (_manager, _id, mut events) = open(known_hosts, real_target(&program, &server)).await;
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(40)).await;
    assert!(
        matches!(&reason, CloseReason::Failed(OpenError::KnownHosts(message)) if message.contains("revoked")),
        "{reason:?}"
    );
}
