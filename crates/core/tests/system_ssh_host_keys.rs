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

use std::path::Path;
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
        identity_file: None,
        agent_key: None,
        jumps: None,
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

    /// Takes the file from `UserKnownHostsFile=...` (named without a path:
    /// the client starts in the session's private folder). The key fetch
    /// (`StrictHostKeyChecking=no`) notes that it ran in `$FETCHES`, keeps
    /// what is in its file there in `$FETCH_FILE`, and adds `$FAKE_KEY`, if
    /// set, as the client would (or, with `$FAKE_HANG`, hangs as a device
    /// that never finishes the key exchange); the session prints its
    /// options and its file between `FILE:` and `END`.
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
  cat "$file" > "$FETCH_FILE"
  if [ -n "$FAKE_HANG" ]; then sleep 60; fi
  if [ -n "$FAKE_KEY" ]; then printf 'device %s\n' "$FAKE_KEY" >> "$file"; fi
  exit 255
fi
printf 'ARGS:%s\n' "$*"
printf 'MODES:%s %s\n' "$(ls -ld "$(dirname "$file")" | cut -c1-10)" "$(ls -l "$file" | cut -c1-10)"
printf 'FILE:%s/%s\n' "$(pwd)" "$file"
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

        /// What the fetch's file held when the fetch started.
        pub fn fetch_file(&self) -> String {
            std::fs::read_to_string(self.folder.path().join("fetch-file")).unwrap_or_default()
        }

        /// The client for 10.0.0.7 at 2222, whose fetch finds `key`.
        pub fn target(&self, key: Option<&PublicKey>) -> SystemSshTarget {
            let mut environment = vec![
                (
                    "FETCHES".to_owned(),
                    self.fetches().to_string_lossy().into_owned(),
                ),
                (
                    "FETCH_FILE".to_owned(),
                    self.folder
                        .path()
                        .join("fetch-file")
                        .to_string_lossy()
                        .into_owned(),
                ),
            ];
            if let Some(key) = key {
                environment.push(("FAKE_KEY".into(), openssh(key)));
            }
            system_ssh_target(
                self.script.to_str(),
                &host_at("10.0.0.7", 2222),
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
        assert_eq!(
            folder.parent(),
            Some(enodix_core::session::private_folders_root().as_path()),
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

/// #408: when the client could not be asked what it knows, the tab says so
/// in plain words before the client starts, so that its refusal is not all
/// the user sees; a client that answered gets no such line.
#[cfg(unix)]
#[tokio::test]
async fn a_client_that_could_not_be_asked_is_said_in_the_tab() {
    let client = stand_in::StandIn::new();
    let mut target = client.target(None);
    target.client = Some(ClientAlgorithms {
        unasked: Some("ssh -Q kex did not answer within 30 s".into()),
        ..ClientAlgorithms::default()
    });
    let data = TempDir::new().unwrap();
    let (_manager, _id, mut events) = open(known_hosts_with(&data, ""), target).await;
    let (output, _) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    let text = String::from_utf8_lossy(&output);
    assert!(
        text.contains(
            "could not ask ssh which algorithms it supports: ssh -Q kex did not answer within 30 s."
        ),
        "{text}"
    );

    let answered = stand_in::StandIn::new();
    let (_manager, _id, mut events) =
        open(known_hosts_with(&data, ""), answered.target(None)).await;
    let (output, _) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    assert!(!String::from_utf8_lossy(&output).contains("could not ask ssh"));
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

/// A host the app trusts only through a certificate authority: the fetch
/// is given the authority (a certificate it vouches for writes nothing),
/// and a plain key the device presents instead is asked about on the card,
/// which says why.
#[cfg(unix)]
#[tokio::test]
async fn a_plain_key_from_a_host_trusted_through_an_authority_is_asked_about() {
    let client = stand_in::StandIn::new();
    let (authority, key) = (new_key(), new_key());
    let data = TempDir::new().unwrap();
    let known_hosts = known_hosts_with(
        &data,
        &format!("@cert-authority [10.0.0.*]:2222 {}\n", openssh(&authority)),
    );
    let (manager, id, mut events) = open(known_hosts, client.target(Some(&key))).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key, HostKey::of(&key));
    // Its own warning, not the one for a certificate that was refused.
    assert!(question.unvouched, "{question:?}");
    assert_eq!(question.certificate, None);
    assert_eq!(
        client.fetch_file(),
        format!("@cert-authority 10.0.0.7 {}\n", openssh(&authority))
    );
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustOnce)
        .unwrap();
    let given = stand_in::given(&mut events).await;
    assert_eq!(
        given.lines,
        [
            format!("10.0.0.7 {}", openssh(&key)),
            format!("@cert-authority 10.0.0.7 {}", openssh(&authority)),
        ]
    );
}

/// A host name a key cannot be remembered for (a comma would make it two
/// hosts in the file): the card says so and offers Trust once, which
/// works; the client looks the key up by the fixed alias.
#[cfg(unix)]
#[tokio::test]
async fn a_host_name_that_cannot_be_remembered_is_trusted_once() {
    let client = stand_in::StandIn::new();
    let key = new_key();
    let mut target = client.target(Some(&key));
    target.host.host = "r1,core1".into();
    let known_hosts = KnownHosts::in_memory();
    let (manager, id, mut events) = open(known_hosts.clone(), target).await;
    let question = next_host_key_question(&mut events).await;
    let reason = question.cannot_remember.as_deref().unwrap_or_default();
    assert!(reason.contains("r1,core1"), "{question:?}");
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustOnce)
        .unwrap();
    let given = stand_in::given(&mut events).await;
    assert_eq!(
        given.lines,
        [format!(
            "{} {}",
            enodix_core::session::FALLBACK_HOST_KEY_ALIAS,
            openssh(&key)
        )]
    );
    assert!(given.args.ends_with("-- r1,core1"), "{}", given.args);
}

/// A device that never finishes the key exchange does not hold the tab:
/// the fetch gives up, and the tab says why.
#[cfg(unix)]
#[tokio::test]
async fn a_device_that_never_finishes_the_key_exchange_is_given_up_on() {
    let client = stand_in::StandIn::new();
    let mut target = client.target(Some(&new_key()));
    target.environment.push(("FAKE_HANG".into(), "1".into()));
    let started = std::time::Instant::now();
    let (_manager, _id, mut events) = open(KnownHosts::in_memory(), target).await;
    let (_output, reason) = output_until_closed(&mut events, Duration::from_secs(30)).await;
    match reason {
        CloseReason::Failed(OpenError::Connect(message)) => {
            assert!(message.contains("host key within"), "{message}");
        }
        other => panic!("expected the fetch given up on, got {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(25));
}

/// The real client honours the file it is given: the app trusts another
/// key for the in-process server, and the client refuses the server's own
/// before any login. Its only identity is a file that does not exist, and
/// its agent variable points nowhere, so neither the agent nor `~/.ssh` is
/// used (the configuration is not read: `-F none`).
#[tokio::test]
async fn the_installed_client_refuses_a_key_other_than_the_trusted_one() {
    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let server = TestSshServer::start().await;
    let known_hosts = KnownHosts::in_memory();
    let wrong = new_key();
    known_hosts
        .remember("127.0.0.1", server.port(), &wrong)
        .unwrap();
    let keys = TempDir::new().unwrap();
    let mut target = real_target(&program, &server);
    target.host.identity_file = Some(keys.path().join("no_such_key"));
    let (manager, id, mut events) = open(known_hosts, target).await;
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let (output, reason) = answered_until_closed(&manager, id, &mut events).await;
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("Host key verification failed"), "{text}");
    assert!(!text.to_lowercase().contains("password:"), "{text}");
    assert!(
        matches!(reason, CloseReason::LocalExited { exit_status: Some(status) } if status != 0),
        "{reason:?}"
    );
}

/// The output until the session closes, answering the pseudo terminal's
/// cursor query (Windows' ConPTY asks once and waits, as a terminal would
/// answer).
async fn answered_until_closed(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) -> (Vec<u8>, CloseReason) {
    const QUERY: &[u8] = b"\x1b[6n";
    let mut received = Vec::new();
    let reason = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match events.next().await {
                Some(enodix_core::session::SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    for _ in bytes.windows(QUERY.len()).filter(|part| *part == QUERY) {
                        manager.write(id, b"\x1b[1;1R".to_vec()).unwrap();
                    }
                    received.extend_from_slice(&bytes);
                }
                Some(enodix_core::session::SessionEvent::State(SessionState::Closed(reason))) => {
                    return reason
                }
                Some(_) => {}
                None => panic!("the session's events ended"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("still open: {:?}", String::from_utf8_lossy(&received)));
    (received, reason)
}

/// Folders a crash left behind go at the next start; one a session holds,
/// one too new, and anything else in the folder stay.
/// A key file whose path has `${` (the client would read a variable
/// there) ends the tab before any client starts: left out, the client
/// would offer its default keys and the agent's instead.
#[tokio::test]
async fn a_key_file_the_client_would_misread_ends_the_tab_before_it_starts() {
    let missing = TempDir::new().unwrap();
    let target = system_ssh_target(
        missing.path().join("no-such-ssh").to_str(),
        &SystemSshHost {
            identity_file: Some(missing.path().join("${HOME}").join("id_rsa")),
            agent_key: None,
            ..host_at("10.0.0.7", 22)
        },
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let (_manager, _id, mut events) = open(KnownHosts::in_memory(), target).await;
    let (output, reason) = output_until_closed(&mut events, Duration::from_secs(10)).await;
    match reason {
        CloseReason::Failed(OpenError::Connect(message)) => {
            assert!(message.contains("${"), "{message}");
            assert!(message.contains("key file"), "{message}");
        }
        other => panic!("expected the key file refused, got {other:?}"),
    }
    assert!(output.is_empty());
}

#[test]
fn folders_left_by_a_crash_are_swept_but_not_one_in_use() {
    use enodix_core::session::{sweep_stale, PRIVATE_FOLDER_LOCK, PRIVATE_FOLDER_PREFIX};

    let temporary = TempDir::new().unwrap();
    let folder = |name: &str| {
        let path = temporary.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("known_hosts"), "").unwrap();
        path
    };
    let left = folder(&format!("{PRIVATE_FOLDER_PREFIX}left"));
    std::fs::write(left.join(PRIVATE_FOLDER_LOCK), "").unwrap();
    let unlocked = folder(&format!("{PRIVATE_FOLDER_PREFIX}no-lock"));
    let in_use = folder(&format!("{PRIVATE_FOLDER_PREFIX}in-use"));
    let lock = std::fs::File::create(in_use.join(PRIVATE_FOLDER_LOCK)).unwrap();
    lock.lock().unwrap();
    let other = folder("someone-elses");

    // Too new: nothing goes.
    sweep_stale(temporary.path(), Duration::from_secs(3600));
    assert!(left.exists() && unlocked.exists() && in_use.exists());

    sweep_stale(temporary.path(), Duration::ZERO);
    assert!(!left.exists());
    assert!(!unlocked.exists());
    assert!(in_use.exists());
    assert!(other.exists());
    drop(lock);
}

/// A folder another local user (or anything else) planted where the sweep
/// looks, with a FIFO for the lock file, or a link to one, does not hang
/// it (#356): the sweep opens nothing but a regular file, without
/// following a link, and leaves such a folder as it is. It runs on a
/// thread of its own here, given a few seconds.
#[cfg(unix)]
#[test]
fn a_planted_fifo_or_link_never_holds_up_the_sweep() {
    use enodix_core::session::{sweep_stale, PRIVATE_FOLDER_LOCK, PRIVATE_FOLDER_PREFIX};

    let temporary = TempDir::new().unwrap();
    let folder = |name: &str| {
        let path = temporary
            .path()
            .join(format!("{PRIVATE_FOLDER_PREFIX}{name}"));
        std::fs::create_dir(&path).unwrap();
        path
    };
    let fifo_at = |path: &Path| {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(made.success());
    };
    let fifo = folder("fifo");
    fifo_at(&fifo.join(PRIVATE_FOLDER_LOCK));
    let linked = folder("link");
    let elsewhere = temporary.path().join("elsewhere-fifo");
    fifo_at(&elsewhere);
    std::os::unix::fs::symlink(&elsewhere, linked.join(PRIVATE_FOLDER_LOCK)).unwrap();
    let left = folder("left");
    std::fs::write(left.join(PRIVATE_FOLDER_LOCK), "").unwrap();

    let root = temporary.path().to_path_buf();
    let (done, swept) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        sweep_stale(&root, Duration::ZERO);
        let _ = done.send(());
    });
    swept
        .recv_timeout(Duration::from_secs(10))
        .expect("the sweep is held up by a FIFO");
    assert!(fifo.exists(), "a folder with a FIFO is left as it is");
    assert!(linked.exists(), "a folder with a link is left as it is");
    assert!(elsewhere.exists());
    assert!(!left.exists(), "a folder a crash left still goes");
}

/// The sessions' private folders are made in a folder of the user's own,
/// never in the shared temporary folder on Linux (#356): the runtime folder
/// only when it is this user's and no one else's (after `su` it can name
/// another user's, and some setups point it at `/tmp`), else the cache
/// folder.
#[test]
fn private_folders_are_made_in_a_folder_of_the_users_own() {
    use enodix_core::session::{private_folders_root, private_folders_root_from};

    let temp = TempDir::new().unwrap();
    let runtime = temp.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    let cache = temp.path().join("cache");
    let home = temp.path().join("home");
    let root = |runtime: &Path| private_folders_root_from(Some(runtime), Some(&cache), Some(&home));

    if cfg!(all(unix, not(target_os = "macos"))) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let set_mode = |mode| {
                std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(mode)).unwrap()
            };
            set_mode(0o700);
            assert_eq!(root(&runtime), runtime);
            // Others can open it: not a runtime folder of the user's own.
            set_mode(0o755);
            assert_eq!(root(&runtime), cache);
            set_mode(0o1777);
            assert_eq!(root(&runtime), cache);
            set_mode(0o700);
            // Another user's folder (the root folder, `/`, is root's; the
            // test is not run as root).
            let mine = std::fs::metadata(temp.path()).unwrap().uid();
            if std::fs::metadata("/").unwrap().uid() != mine {
                assert_eq!(root(Path::new("/")), cache);
            }
        }
        // Not there, or relative: not taken.
        assert_eq!(root(&temp.path().join("missing")), cache);
        assert_eq!(root(Path::new("runtime")), cache);
        assert_eq!(
            private_folders_root_from(None, None, Some(&home)),
            home.join(".cache")
        );
        assert_eq!(
            private_folders_root_from(None, Some(Path::new("relative")), Some(&home)),
            home.join(".cache")
        );
        assert_eq!(
            private_folders_root_from(None, None, None),
            std::env::temp_dir()
        );
        if std::env::var_os("HOME").is_some() {
            assert_ne!(private_folders_root(), std::env::temp_dir());
        }
    } else {
        assert_eq!(root(&runtime), std::env::temp_dir());
        assert_eq!(private_folders_root(), std::env::temp_dir());
    }
}

/// An old device the app's own SSH cannot negotiate with (MD5 MACs only):
/// the installed client, allowed the outdated algorithms, fetches its key,
/// the card shows it, and after the yes the session's client accepts that
/// key alone. The stand-in's reply holds nothing valid after the key, so
/// the client stops at the signature, never at a login.
#[tokio::test]
async fn an_old_devices_key_is_asked_about_and_then_accepted_by_the_installed_client() {
    use enodix_core::session::ask_client_algorithms;
    use support::algorithms::{FakeDevice, Offer};

    let Some(program) = installed_client() else {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    };
    let client = ask_client_algorithms(Some(&program)).await;
    let knows_md5 = client
        .mac
        .as_deref()
        .is_some_and(|macs| macs.lines().any(|mac| mac.trim() == "hmac-md5"));
    if !knows_md5 {
        eprintln!("skipped: {program} does not know hmac-md5");
        return;
    }
    let key = russh::keys::load_secret_key(support::rsa_client_key(), None).unwrap();
    let device = FakeDevice::start_presenting_on(
        0,
        Offer {
            kex: vec!["diffie-hellman-group14-sha1".into()],
            host_key: vec!["ssh-rsa".into()],
            cipher: vec!["aes128-cbc".into()],
            mac: vec!["hmac-md5".into()],
        },
        key.public_key(),
    )
    .await;
    let keys = TempDir::new().unwrap();
    let target = system_ssh_target(
        Some(&program),
        &SystemSshHost {
            host: "127.0.0.1".into(),
            port: device.port(),
            username: Some("admin".into()),
            identity_file: Some(keys.path().join("no_such_key")),
            agent_key: None,
            jumps: None,
        },
        vec![(
            "SSH_AUTH_SOCK".into(),
            keys.path().join("no-agent").to_string_lossy().into_owned(),
        )],
        &client,
    );
    let known_hosts = KnownHosts::in_memory();
    let (manager, id, mut events) = open(known_hosts.clone(), target).await;
    let question = next_host_key_question(&mut events).await;
    assert_eq!(question.key, HostKey::of(key.public_key()));
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::TrustAndRemember)
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    let (output, reason) = answered_until_closed(&manager, id, &mut events).await;
    let text = String::from_utf8_lossy(&output);
    assert!(!text.contains("Host key verification failed"), "{text}");
    assert!(!text.to_lowercase().contains("password:"), "{text}");
    assert!(
        matches!(reason, CloseReason::LocalExited { exit_status: Some(status) } if status != 0),
        "{reason:?}"
    );
    let trusted = known_hosts.trusted("127.0.0.1", device.port()).unwrap();
    assert_eq!(trusted.len(), 1);
    assert_eq!(trusted[0].key_data(), key.public_key().key_data());
}
