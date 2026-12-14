//! Quick connect (#132): SSH with a password, a key file or the agent, a
//! jump host from the open workspace, legacy crypto and the terminal type;
//! telnet; and a host saved from what was used. Against the in-process test
//! servers and the in-process agent, never the user's own.

mod support;

use std::fs;
use std::path::Path;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, ProfileError, Profiles,
};
use enodix_core::quick::{
    quick_ssh_target, quick_telnet_target, QuickHost, QuickLogin, QuickSsh, QuickTelnet,
};
use enodix_core::session::{
    CloseReason, OpenError, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget,
    SshAgent, SshAuth, TerminalSize,
};
use enodix_core::workspace::{HostId, Protocol, TerminalType, Workspace};
use russh::keys::{Algorithm, PrivateKey};
use russh::{cipher, MethodKind, Preferred};
use support::agent::TestAgent;
use support::telnet::{TestTelnetServer, USERNAME_PROMPT};
use support::{
    next_prompt, next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const PASSPHRASE: &str = "open sesame";

fn ssh(port: u16, login: QuickLogin) -> QuickSsh {
    QuickSsh {
        host: "127.0.0.1".into(),
        port,
        username: USERNAME.into(),
        login,
        jump_host: None,
        legacy_crypto: false,
        terminal_type: TerminalType::default(),
    }
}

fn open_ssh(
    profiles: Option<&Profiles<'_>>,
    quick: QuickSsh,
) -> (SessionManager, SessionId, SessionEvents) {
    let target = quick_ssh_target(profiles, quick).unwrap();
    let manager = support::manager();
    let (id, events) = manager.open(SessionTarget::Ssh(target), SIZE);
    (manager, id, events)
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

/// What the device says the terminal type is.
async fn terminal_type(
    manager: &SessionManager,
    id: SessionId,
    events: &mut SessionEvents,
) -> String {
    manager.write(id, b"term\r".to_vec()).unwrap();
    String::from_utf8_lossy(&output_ending_with(events, PROMPT).await).into_owned()
}

#[tokio::test]
async fn a_password_login_connects_with_the_default_terminal_type() {
    let server = TestSshServer::start().await;
    let (manager, id, mut events) = open_ssh(
        None,
        ssh(server.port(), QuickLogin::Password(PASSWORD.into())),
    );
    connected(&mut events).await;
    assert!(terminal_type(&manager, id, &mut events)
        .await
        .contains("xterm-256color"));
}

#[tokio::test]
async fn the_terminal_type_is_the_one_asked_for() {
    let server = TestSshServer::start().await;
    let quick = QuickSsh {
        terminal_type: TerminalType::Vt100,
        ..ssh(server.port(), QuickLogin::Password(PASSWORD.into()))
    };
    let (manager, id, mut events) = open_ssh(None, quick);
    connected(&mut events).await;
    assert!(terminal_type(&manager, id, &mut events)
        .await
        .contains("vt100"));
}

#[tokio::test]
async fn a_key_file_logs_in_and_an_encrypted_one_asks_for_its_passphrase() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();

    let plain = temp.path().join("plain");
    server.write_client_key(&plain, None);
    let (_manager, _id, mut events) =
        open_ssh(None, ssh(server.port(), QuickLogin::KeyFile(plain)));
    connected(&mut events).await;

    let encrypted = temp.path().join("encrypted");
    server.write_client_key(&encrypted, Some(PASSPHRASE));
    let (manager, id, mut events) = open_ssh(
        None,
        ssh(server.port(), QuickLogin::KeyFile(encrypted.clone())),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let prompt = next_prompt(&mut events).await;
    let ask = prompt
        .passphrase
        .clone()
        .expect("the passphrase question (#121)");
    assert_eq!(ask.key_file, encrypted.display().to_string());
    manager
        .answer_prompt(id, prompt.id, vec![PASSPHRASE.into(), "".into()])
        .unwrap();
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
}

#[tokio::test]
async fn the_agent_logs_in_with_the_keys_it_holds() {
    let server = TestSshServer::start().await;
    let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let agent = TestAgent::start(&[other, server.client_key().clone()]).await;
    let login = QuickLogin::Agent(SshAgent::At(agent.path().to_path_buf()));
    let (_manager, _id, mut events) = open_ssh(None, ssh(server.port(), login));
    connected(&mut events).await;

    // An agent without the key is refused, as a host's would be.
    let empty =
        TestAgent::start(&[PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()])
            .await;
    let login = QuickLogin::Agent(SshAgent::At(empty.path().to_path_buf()));
    let (_manager, _id, mut events) = open_ssh(None, ssh(server.port(), login));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(_))
    ));
}

#[tokio::test]
async fn legacy_crypto_reaches_a_device_that_offers_only_old_algorithms() {
    let device = TestSshServer::start_with_algorithms(Preferred {
        cipher: vec![cipher::Name::try_from("aes128-cbc").unwrap()].into(),
        ..Preferred::default()
    })
    .await;
    let login = || QuickLogin::Password(PASSWORD.into());

    let (_manager, _id, mut events) = open_ssh(None, ssh(device.port(), login()));
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match next_state(&mut events).await {
        SessionState::Closed(CloseReason::Failed(OpenError::Negotiation(failure))) => {
            assert!(failure.legacy_crypto_would_help());
        }
        other => panic!("expected a failed negotiation, got {other:?}"),
    }

    let quick = QuickSsh {
        legacy_crypto: true,
        ..ssh(device.port(), login())
    };
    let (_manager, _id, mut events) = open_ssh(None, quick);
    connected(&mut events).await;
}

/// A workspace made of `files` (relative path, text).
fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("quick");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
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
    (temp, workspace)
}

fn host(port: u16, extra: &str) -> String {
    format!("address: 127.0.0.1\nport: {port}\n{extra}")
}

fn store_for(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

#[tokio::test]
async fn a_jump_host_of_the_workspace_is_gone_through_with_its_own_login() {
    // The hops take a password only and the device a key only, so a
    // login that leaked from one to the other would be refused.
    let core = TestSshServer::start_offering(&[MethodKind::Password]).await;
    let site = TestSshServer::start_offering(&[MethodKind::Password]).await;
    let device = TestSshServer::start_offering(&[MethodKind::PublicKey]).await;
    let (temp, workspace) = workspace(&[
        (
            "_folder.yaml",
            "credential_profile: lab
"
            .into(),
        ),
        ("core.yaml", host(core.port(), "")),
        (
            "site.yaml",
            host(
                site.port(),
                "jump_host: core.yaml
",
            ),
        ),
    ]);
    let key = temp.path().join("device_key");
    device.write_client_key(&key, None);
    let store = store_for(&workspace);
    let profiles = Profiles::new(&store, &workspace);

    let quick = QuickSsh {
        jump_host: Some(HostId::new("site.yaml")),
        ..ssh(device.port(), QuickLogin::KeyFile(key.clone()))
    };
    let target = quick_ssh_target(Some(&profiles), quick.clone()).unwrap();
    let names: Vec<&str> = target.jump_hosts.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["core.yaml", "site.yaml"]);
    assert_eq!(target.jump_hosts[1].port, site.port());
    assert_eq!(
        target.jump_hosts[1].auth,
        SshAuth::Password(PASSWORD.into())
    );
    assert!(matches!(target.auth, SshAuth::PrivateKey { .. }));

    let (_manager, _id, mut events) = open_ssh(Some(&profiles), quick);
    connected(&mut events).await;
    assert_eq!(core.forwarded(), 1);
    assert_eq!(site.forwarded(), 1);
    assert_eq!(device.forwarded(), 0);
}

#[tokio::test]
async fn a_jump_host_that_cannot_be_used_is_refused() {
    let bastion = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[
        ("bastion.yaml", host(bastion.port(), "")),
        ("console.yaml", host(23, "protocol: telnet\n")),
    ]);
    let store = store_for(&workspace);
    let profiles = Profiles::new(&store, &workspace);
    let through = |id: &str| QuickSsh {
        jump_host: Some(HostId::new(id)),
        ..ssh(22, QuickLogin::Password(PASSWORD.into()))
    };

    assert!(matches!(
        quick_ssh_target(Some(&profiles), through("console.yaml")),
        Err(ProfileError::JumpChain(_))
    ));
    assert!(matches!(
        quick_ssh_target(Some(&profiles), through("nothing.yaml")),
        Err(ProfileError::NotFound(_))
    ));
    // Without an open workspace there is nothing to take it from.
    assert!(matches!(
        quick_ssh_target(None, through("bastion.yaml")),
        Err(ProfileError::Invalid(_))
    ));
}

#[tokio::test]
async fn telnet_connects_to_a_host_and_port() {
    let device = TestTelnetServer::start().await;
    let target = quick_telnet_target(
        None,
        QuickTelnet {
            host: "127.0.0.1".into(),
            port: device.port(),
            jump_host: None,
            terminal_type: TerminalType::default(),
        },
    )
    .unwrap();
    let manager = support::manager();
    let (id, mut events) = manager.open(SessionTarget::Telnet(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    assert!(!manager.encrypted(id).unwrap());
}

#[tokio::test]
async fn telnet_goes_through_a_jump_host_of_the_workspace() {
    let bastion = TestSshServer::start().await;
    let device = TestTelnetServer::start().await;
    let (_temp, workspace) = workspace(&[(
        "bastion.yaml",
        host(bastion.port(), "credential_profile: lab\n"),
    )]);
    let store = store_for(&workspace);
    let profiles = Profiles::new(&store, &workspace);
    let target = quick_telnet_target(
        Some(&profiles),
        QuickTelnet {
            host: "127.0.0.1".into(),
            port: device.port(),
            jump_host: Some(HostId::new("bastion.yaml")),
            terminal_type: TerminalType::default(),
        },
    )
    .unwrap();
    let manager = support::manager();
    let (_id, mut events) = manager.open(SessionTarget::Telnet(target), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, USERNAME_PROMPT).await;
    assert_eq!(bastion.forwarded(), 1);
}

fn read(root: &Path, id: &HostId) -> String {
    fs::read_to_string(root.join(id.as_str())).unwrap()
}

#[test]
fn a_saved_host_keeps_what_was_used_and_no_secret() {
    let (temp, mut workspace) = workspace(&[
        ("Lab/_folder.yaml", "tags: [lab]\n".into()),
        ("bastion.yaml", host(22, "")),
    ]);
    let root = temp.path().join("quick");
    let id = workspace
        .save_quick_host(
            "Lab",
            "old-switch",
            &QuickHost {
                address: "10.0.0.9".into(),
                protocol: Protocol::Ssh,
                port: 2222,
                jump_host: Some(HostId::new("bastion.yaml")),
                legacy_crypto: true,
                terminal_type: TerminalType::Vt100,
            },
        )
        .unwrap();
    assert_eq!(id, HostId::new("Lab/old-switch.yaml"));
    let text = read(&root, &id);
    for expected in [
        "address: 10.0.0.9",
        "port: 2222",
        "jump_host: bastion.yaml",
        "legacy_crypto: true",
        "terminal_type: vt100",
    ] {
        assert!(text.contains(expected), "{expected} missing from {text}");
    }
    for secret in ["password", "passphrase", "key_file", "username"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // What a fresh open of the files gives is what is held, and the host
    // resolves with what was used.
    let fresh = Workspace::open(&root).unwrap();
    let resolved = fresh.resolve_host(&id).unwrap();
    assert_eq!(resolved.settings.port.as_ref().unwrap().value, 2222);
    assert!(resolved.settings.legacy_crypto.value);
    assert_eq!(resolved.settings.terminal_type.value, TerminalType::Vt100);
    assert_eq!(resolved.settings.protocol.value, Protocol::Ssh);
    assert_eq!(
        resolved.settings.jump_host.as_ref().unwrap().value,
        "bastion.yaml"
    );
    assert_eq!(workspace.tree(), fresh.tree());
}

#[test]
fn a_telnet_host_is_saved_with_its_protocol_and_defaults_are_left_out() {
    let (temp, mut workspace) = workspace(&[]);
    let root = temp.path().join("quick");
    let id = workspace
        .save_quick_host(
            "",
            "console",
            &QuickHost {
                address: "10.0.0.5".into(),
                protocol: Protocol::Telnet,
                port: 23,
                jump_host: None,
                legacy_crypto: false,
                terminal_type: TerminalType::default(),
            },
        )
        .unwrap();
    let text = read(&root, &id);
    assert!(text.contains("protocol: telnet"), "{text}");
    for left_out in ["port", "legacy_crypto", "terminal_type", "jump_host"] {
        assert!(!text.contains(left_out), "{left_out} in {text}");
    }
}

#[test]
fn a_host_is_not_saved_when_its_jump_host_is_refused_or_its_name_is_taken() {
    let (temp, mut workspace) = workspace(&[
        ("console.yaml", host(23, "protocol: telnet\n")),
        ("taken.yaml", host(22, "")),
    ]);
    let root = temp.path().join("quick");
    let quick = |jump: Option<&str>| QuickHost {
        address: "10.0.0.9".into(),
        protocol: Protocol::Ssh,
        port: 22,
        jump_host: jump.map(HostId::new),
        legacy_crypto: false,
        terminal_type: TerminalType::default(),
    };
    for jump in ["console.yaml", "nothing.yaml"] {
        assert!(workspace
            .save_quick_host("", "new", &quick(Some(jump)))
            .is_err());
        assert!(!root.join("new.yaml").exists());
    }
    assert!(workspace
        .save_quick_host("", "taken", &quick(None))
        .is_err());
}

#[test]
fn a_saved_host_writes_what_differs_from_its_folder_and_inherits_the_rest() {
    let (temp, mut workspace) = workspace(&[
        (
            "Lab/_folder.yaml",
            "protocol: telnet
port: 2001
legacy_crypto: true
terminal_type: linux
"
            .into(),
        ),
        ("bastion.yaml", host(22, "")),
    ]);
    let root = temp.path().join("quick");
    let saved = |workspace: &mut Workspace, name: &str, quick: QuickHost| {
        let id = workspace.save_quick_host("Lab", name, &quick).unwrap();
        let resolved = workspace.resolve_host(&id).unwrap();
        (read(&root, &id), resolved)
    };

    // What the connection used is what the host resolves to, whatever the
    // folder sets.
    let (text, resolved) = saved(
        &mut workspace,
        "ssh-default",
        QuickHost {
            address: "10.0.0.9".into(),
            protocol: Protocol::Ssh,
            port: 22,
            jump_host: Some(HostId::new("bastion.yaml")),
            legacy_crypto: false,
            terminal_type: TerminalType::default(),
        },
    );
    for expected in [
        "protocol: ssh",
        "port: 22",
        "legacy_crypto: false",
        "terminal_type: xterm-256color",
        "jump_host: bastion.yaml",
    ] {
        assert!(text.contains(expected), "{expected} missing from {text}");
    }
    assert_eq!(resolved.settings.protocol.value, Protocol::Ssh);
    assert_eq!(resolved.settings.port.as_ref().unwrap().value, 22);
    assert!(!resolved.settings.legacy_crypto.value);

    // What the folder already sets is left to be inherited.
    let (text, _) = saved(
        &mut workspace,
        "as-folder",
        QuickHost {
            address: "10.0.0.8".into(),
            protocol: Protocol::Telnet,
            port: 2001,
            jump_host: Some(HostId::new("bastion.yaml")),
            legacy_crypto: true,
            terminal_type: TerminalType::Linux,
        },
    );
    assert_eq!(
        text.trim(),
        "address: 10.0.0.8
jump_host: bastion.yaml"
    );
}

#[test]
fn a_saved_host_file_is_never_seen_without_its_settings() {
    // #409: the host file is written once, whole. A reader that keeps
    // reading the folder while hosts are saved never finds one of them
    // holding its address alone.
    let (temp, mut workspace) = workspace(&[
        ("Lab/_folder.yaml", "tags: [lab]\n".into()),
        ("bastion.yaml", host(22, "")),
    ]);
    let folder = temp.path().join("quick/Lab");
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let folder = folder.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(entries) = fs::read_dir(&folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name.starts_with("saved-") {
                        continue;
                    }
                    if let Ok(text) = fs::read_to_string(entry.path()) {
                        seen.push((name, text));
                    }
                }
            }
            seen
        })
    };
    for n in 0..20 {
        workspace
            .save_quick_host(
                "Lab",
                &format!("saved-{n}"),
                &QuickHost {
                    address: format!("10.0.0.{n}"),
                    protocol: Protocol::Ssh,
                    port: 2222,
                    jump_host: Some(HostId::new("bastion.yaml")),
                    legacy_crypto: false,
                    terminal_type: TerminalType::default(),
                },
            )
            .unwrap();
    }
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let seen = reader.join().unwrap();
    assert!(!seen.is_empty(), "the reader saw no host file");
    for (name, text) in seen {
        assert!(
            text.contains("jump_host: bastion.yaml") && text.contains("port: 2222"),
            "{name} was read as {text:?}"
        );
    }
}

#[test]
fn a_save_that_fails_part_way_leaves_no_host() {
    // #409: when the host file cannot be written, nothing of it is left:
    // no file, no host in the workspace, nothing beside it.
    let (temp, mut workspace) = workspace(&[("bastion.yaml", host(22, ""))]);
    let root = temp.path().join("quick");
    // A folder where the file is first written makes that write fail.
    fs::create_dir(root.join(".blocked.yaml.tmp")).unwrap();
    let before: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let error = workspace
        .save_quick_host(
            "",
            "blocked",
            &QuickHost {
                address: "10.0.0.9".into(),
                protocol: Protocol::Ssh,
                port: 2222,
                jump_host: Some(HostId::new("bastion.yaml")),
                legacy_crypto: false,
                terminal_type: TerminalType::default(),
            },
        )
        .unwrap_err();
    assert!(!root.join("blocked.yaml").exists(), "{error}");
    assert!(workspace.host(&HostId::new("blocked.yaml")).is_none());
    let mut after: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let mut before = before;
    before.sort();
    after.sort();
    assert_eq!(before, after);
}

#[test]
fn a_folders_jump_host_that_a_host_cannot_switch_off_refuses_the_save() {
    let (temp, mut workspace) = workspace(&[
        (
            "Site/_folder.yaml",
            "jump_host: bastion.yaml
"
            .into(),
        ),
        ("bastion.yaml", host(22, "")),
    ]);
    let quick = |jump: Option<&str>| QuickHost {
        address: "10.0.0.9".into(),
        protocol: Protocol::Ssh,
        port: 22,
        jump_host: jump.map(HostId::new),
        legacy_crypto: false,
        terminal_type: TerminalType::default(),
    };
    let error = workspace
        .save_quick_host("Site", "direct", &quick(None))
        .unwrap_err();
    assert!(error.to_string().contains("jump host"), "{error}");
    assert!(!temp.path().join("quick/Site/direct.yaml").exists());
    // The folder's own jump host is inherited, not repeated.
    let id = workspace
        .save_quick_host("Site", "through", &quick(Some("BASTION.yaml")))
        .unwrap();
    assert!(!read(&temp.path().join("quick"), &id).contains("jump_host"));
}
