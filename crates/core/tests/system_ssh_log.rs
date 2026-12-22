//! The system ssh tab is logged like any session (#129): in the host's log
//! folder, named by the same template, with the same header, timestamps and
//! notes of what was done, when the host's (inherited) `logging` setting is
//! on. Its header says the connection ran through the system's ssh client,
//! which is insecure, and gives the host's address and port, not the
//! program's.
//!
//! The client is a stand-in that ignores the options it is given: a shell
//! script on Unix (it asks for a password with echo off, as ssh does, then
//! runs what it is typed), `cmd.exe` on Windows. The host's key is trusted,
//! so no key is fetched. No real ssh, agent or `~/.ssh` is used.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::guard::CommandGuard;
use enodix_core::known_hosts::{KnownHosts, FILE_NAME};
use enodix_core::logging::{LogFolder, LogNameTemplate};
use enodix_core::paste::{PasteGate, PasteRules, PasteSafety, SessionNow};
use enodix_core::session::{
    system_ssh_target, ClientAlgorithms, CloseReason, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, TerminalSize,
};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize {
    cols: 120,
    rows: 30,
};

/// The password the profile stores: never passed to the client.
const PROFILE_PASSWORD: &str = "profile-pass-71";

/// The password typed into the client's own prompt.
#[cfg(unix)]
const TYPED_PASSWORD: &str = "typed-secret-93";

/// What a terminal answers ConPTY's cursor position request with.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
const CURSOR_REPORT: &[u8] = b"\x1b[1;1R";

/// Asks for a password with echo off, as ssh does (the prompt comes after
/// echo is off, so nothing typed for it is echoed), says how long it was,
/// then runs each line it is typed until `exit`.
#[cfg(unix)]
const SCRIPT: &str = r#"#!/bin/sh
stty -echo
printf 'admin@10.0.0.7 password: '
read secret
stty echo
printf '\nwelcome to the old router (%s characters)\n' "${#secret}"
while read line; do
  case "$line" in
    exit) printf 'bye\n'; exit 0 ;;
    *) printf 'ran:%s\n' "$line" ;;
  esac
done
"#;

/// The workspace: `Legacy/r1.yaml`, with logging and timestamps inherited
/// from its folder, and its credential profile `old` (user `admin`).
/// `Quiet/r2.yaml` inherits logging off.
fn workspace(temp: &TempDir) -> Workspace {
    let root = temp.path().join("lab");
    for (path, text) in [
        (
            "Legacy/_folder.yaml",
            "logging: true\nlog_timestamps: true\ncredential_profile: old\n",
        ),
        (
            "Legacy/r1.yaml",
            "name: r1\naddress: 10.0.0.7\nport: 2222\n",
        ),
        ("Quiet/_folder.yaml", "logging: false\n"),
        ("Quiet/r2.yaml", "address: 10.0.0.8\n"),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "old".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: PROFILE_PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

/// The app's known hosts, trusting a key for 10.0.0.7:2222.
fn known_hosts(data: &TempDir) -> KnownHosts {
    use russh::keys::{Algorithm, PrivateKey};

    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .to_openssh()
        .unwrap();
    fs::write(
        data.path().join(FILE_NAME),
        format!("[10.0.0.7]:2222 {key}\n"),
    )
    .unwrap();
    KnownHosts::in_data_folder(data.path())
}

/// The stand-in client's program.
#[cfg(unix)]
fn stand_in(folder: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;

    let script = folder.join("fake-ssh");
    fs::write(&script, SCRIPT).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script.to_string_lossy().into_owned()
}

#[cfg(windows)]
fn stand_in(_folder: &Path) -> String {
    // Ignores the ssh options and runs what it is typed.
    "cmd.exe".into()
}

/// Reads a session's output as a terminal does: acknowledges it and
/// answers ConPTY's cursor position requests.
struct Reader {
    seen: Vec<u8>,
    answered: usize,
}

impl Reader {
    fn new() -> Self {
        Self {
            seen: Vec::new(),
            answered: 0,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen).into_owned()
    }

    /// Reads until `done` holds for the output, or the session closes
    /// (its reason is returned then).
    async fn until(
        &mut self,
        manager: &SessionManager,
        id: SessionId,
        events: &mut SessionEvents,
        done: impl Fn(&str) -> bool,
    ) -> Option<CloseReason> {
        let read = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if done(&self.text()) {
                    return None;
                }
                match events.next().await {
                    Some(SessionEvent::Output(bytes)) => {
                        events.acknowledge(bytes.len());
                        self.seen.extend_from_slice(&bytes);
                        let asked = self
                            .seen
                            .windows(CURSOR_QUERY.len())
                            .filter(|part| *part == CURSOR_QUERY)
                            .count();
                        while self.answered < asked {
                            manager.write(id, CURSOR_REPORT.to_vec()).unwrap();
                            self.answered += 1;
                        }
                    }
                    Some(SessionEvent::State(SessionState::Closed(reason))) => return Some(reason),
                    Some(SessionEvent::HostKey(question)) => {
                        panic!("the trusted host was asked about: {question:?}")
                    }
                    Some(_) => {}
                    None => panic!("the session's events ended without a close"),
                }
            }
        })
        .await;
        read.unwrap_or_else(|_| panic!("timed out; the output was {:?}", self.text()))
    }
}

/// Every file below `folder`.
fn files_below(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                // The record of the logs, not one of them (#154).
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// The `# ` lines a log starts with, without the mark.
fn header_of(log: &str) -> Vec<String> {
    log.lines()
        .take_while(|line| !line.is_empty())
        .map(|line| line.trim_start_matches("# ").to_owned())
        .collect()
}

/// Whether `line` starts with a `[YYYY-MM-DD HH:MM:SS] ` stamp.
fn stamped(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() > 22
        && bytes[0] == b'['
        && bytes[20] == b']'
        && chrono::NaiveDateTime::parse_from_str(&line[1..20], "%Y-%m-%d %H:%M:%S").is_ok()
}

#[tokio::test]
async fn the_system_ssh_tab_is_logged_like_any_session_and_says_how_it_connected() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp);
    let store = store(&workspace);
    let profiles = Profiles::new(&store, &workspace);
    let data = TempDir::new().unwrap();
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path())
        .with_app("Test app", "9.8.7")
        .with_name_template(LogNameTemplate::parse("{host}_{protocol}_{address}_{user}").unwrap());
    let id = HostId::new("Legacy/r1.yaml");

    // Off where the host inherits logging off, as for any session.
    assert_eq!(
        logs.host_log(&workspace, &HostId::new("Quiet/r2.yaml")),
        None
    );

    let program = stand_in(temp.path());
    let host = profiles.system_ssh_host(&id).unwrap();
    let target = system_ssh_target(
        Some(&program),
        &host,
        Vec::new(),
        &ClientAlgorithms::default(),
    );
    let manager = SessionManager::new(known_hosts(&data));
    let (session, mut events) = manager.open_logged(
        SessionTarget::SystemSsh(target),
        SIZE,
        logs.host_log(&workspace, &id),
    );
    let mut reader = Reader::new();

    // The user pastes once the device has shown something: here, the
    // prompt of `cmd.exe`.
    #[cfg(windows)]
    reader
        .until(&manager, session, &mut events, |text| text.contains('>'))
        .await;
    #[cfg(unix)]
    {
        reader
            .until(&manager, session, &mut events, |text| {
                text.contains("password: ")
            })
            .await;
        manager
            .write(session, format!("{TYPED_PASSWORD}\r").into_bytes())
            .unwrap();
        let wanted = format!("({} characters)", TYPED_PASSWORD.len());
        reader
            .until(&manager, session, &mut events, |text| {
                text.contains(&wanted)
            })
            .await;
    }

    // A confirmed paste is noted (#153), then its lines go out as the
    // interface sends them.
    let gate = PasteGate::new();
    let lines = "echo one-from-the-device\necho two-from-the-device\n";
    let asked = gate.plan(
        session,
        lines,
        SessionNow {
            safety: PasteSafety::default(),
            guard: CommandGuard::everywhere(),
            connection: manager.connection(session),
        },
        PasteRules::default(),
    );
    assert!(asked.plan.confirm);
    assert!(gate.approve_noted(&asked.token, &manager, None));
    manager
        .write(session, lines.replace('\n', "\r").into_bytes())
        .unwrap();
    // The command echoed and its output: twice each.
    reader
        .until(&manager, session, &mut events, |text| {
            text.matches("two-from-the-device").count() >= 2
        })
        .await;
    manager.write(session, b"exit\r".to_vec()).unwrap();
    let reason = reader
        .until(&manager, session, &mut events, |_| false)
        .await
        .unwrap();
    assert!(
        matches!(reason, CloseReason::LocalExited { .. }),
        "{reason:?}: {}",
        reader.text()
    );

    // The same place and the same name as for an SSH session to the host.
    let folder = logs.host_folder(&workspace, &id).unwrap();
    let files = files_below(log_root.path());
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].parent().unwrap(), folder);
    assert_eq!(
        files[0].file_name().unwrap().to_string_lossy(),
        "r1_system ssh_10.0.0.7_admin.log"
    );
    let log = fs::read_to_string(&files[0]).unwrap();

    let header = header_of(&log);
    for wanted in [
        "Session log".to_owned(),
        "Host: r1 (id Legacy/r1.yaml)".to_owned(),
        "Address: 10.0.0.7:2222".to_owned(),
        "Protocol: system ssh".to_owned(),
        format!(
            "Client: the system's ssh client ({program}), outdated algorithms allowed: insecure"
        ),
        "Device user: admin".to_owned(),
        "App: Test app 9.8.7".to_owned(),
    ] {
        assert!(header.contains(&wanted), "{wanted:?} not in {header:#?}");
    }
    assert!(log.contains("\n# Reason: the shell ended"), "{log}");

    // What the terminal showed, each line stamped.
    let output_lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("from-the-device"))
        .collect();
    assert!(output_lines.len() >= 2, "{log}");
    assert!(output_lines.iter().all(|line| stamped(line)), "{log}");
    let note = log
        .find("--- paste of 2 lines confirmed ---")
        .unwrap_or_else(|| panic!("no paste note in {log}"));
    assert!(note < log.find("two-from-the-device").unwrap(), "{log}");

    // Never a password: not the profile's, which the client is not given,
    // nor the one typed at the client's prompt, which it did not echo.
    assert!(!log.contains(PROFILE_PASSWORD), "{log}");
    #[cfg(unix)]
    {
        assert!(log.contains("welcome to the old router"), "{log}");
        assert!(log.contains("ran:echo two-from-the-device"), "{log}");
        assert!(!log.contains(TYPED_PASSWORD), "{log}");
        assert!(!reader.text().contains(TYPED_PASSWORD), "echoed");
    }
}
