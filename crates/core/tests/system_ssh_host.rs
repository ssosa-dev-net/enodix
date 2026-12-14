//! A workspace host for the system's ssh client (#27): what it is told, and
//! how the session is marked. No session is opened here (the client's
//! arguments are in `system_ssh.rs`).

use std::fs;
use std::time::Duration;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::session::{
    system_ssh_target, AgentKeyChoice, SessionRecord, SshAuth, SystemSshHost, Transport,
    DEFAULT_SSH_PORT, SYSTEM_SSH_WARNING,
};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

fn workspace(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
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

#[test]
fn a_host_with_no_profile_leaves_the_user_to_the_client() {
    let (_temp, workspace) = workspace(&[("old.yaml", "address: 10.0.0.9\nport: 2222\n")]);
    let store = MemoryStore::new();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("old.yaml"))
        .unwrap();
    assert_eq!(
        host,
        SystemSshHost {
            host: "10.0.0.9".into(),
            port: 2222,
            username: None,
            identity_file: None,
            agent_key: None,
            jumps: None,
        }
    );
}

/// #129: a profile that logs in with a key file has the client offer that
/// key alone; its passphrase is typed in the terminal.
#[test]
fn a_profiles_key_file_is_passed_but_never_its_passphrase() {
    let (_temp, workspace) = workspace(&[
        ("_folder.yaml", "credential_profile: keys\n"),
        ("old.yaml", "address: 10.0.0.9\n"),
    ]);
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "keys".into(),
                username: "admin".into(),
                auth: ProfileAuth::PrivateKey {
                    key_file: "/keys/old_rsa".into(),
                    passphrase: Some("s3cret-phrase".into()),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("old.yaml"))
        .unwrap();
    assert_eq!(
        host.identity_file.as_deref(),
        Some("/keys/old_rsa".as_ref())
    );
    let target = system_ssh_target(None, &host, Vec::new(), &Default::default());
    assert!(!format!("{target:?}").contains("s3cret-phrase"));
}

/// #262: an agent profile that names its key has the client offer that
/// key (alone with "only this key"); one that names none leaves the client
/// to the agent's keys in its own order.
#[test]
fn an_agent_profiles_named_key_is_passed() {
    let (_temp, workspace) = workspace(&[
        ("only.yaml", "address: 10.0.0.9\ncredential_profile: only\n"),
        (
            "first.yaml",
            "address: 10.0.0.9\ncredential_profile: first\n",
        ),
        (
            "whole.yaml",
            "address: 10.0.0.9\ncredential_profile: whole\n",
        ),
    ]);
    let store = MemoryStore::new();
    for (name, key, only_this_key) in [
        ("only", Some(" SHA256:abc "), true),
        ("first", Some("laptop"), false),
        ("whole", None, false),
    ] {
        store
            .put(
                &workspace.credential_scope(),
                &CredentialProfile {
                    name: name.into(),
                    username: "admin".into(),
                    auth: ProfileAuth::Agent {
                        key: key.map(Into::into),
                        only_this_key,
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
    }
    let profiles = Profiles::new(&store, &workspace);
    let key = |id: &str| {
        profiles
            .system_ssh_host(&HostId::new(id))
            .unwrap()
            .agent_key
    };
    assert_eq!(
        key("only.yaml"),
        Some(AgentKeyChoice {
            key: "SHA256:abc".into(),
            only: true
        })
    );
    assert_eq!(
        key("first.yaml"),
        Some(AgentKeyChoice {
            key: "laptop".into(),
            only: false
        })
    );
    assert_eq!(key("whole.yaml"), None);
    let host = profiles.system_ssh_host(&HostId::new("only.yaml")).unwrap();
    assert_eq!(host.identity_file, None);
}

#[test]
fn the_profiles_username_is_passed_but_never_its_secret() {
    let (_temp, workspace) = workspace(&[
        ("_folder.yaml", "credential_profile: noc\n"),
        ("old.yaml", "address: 10.0.0.9\n"),
    ]);
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "noc".into(),
                username: "admin".into(),
                auth: ProfileAuth::Password {
                    password: "s3cret-pw".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("old.yaml"))
        .unwrap();
    assert_eq!(host.username.as_deref(), Some("admin"));
    assert_eq!(host.port, DEFAULT_SSH_PORT);
    let target = system_ssh_target(None, &host, Vec::new(), &Default::default());
    assert!(
        !format!("{target:?}").contains("s3cret-pw"),
        "the password reached the command line"
    );
}

/// #129: a host behind jump hosts is no longer refused. It carries its
/// chain, each hop logging in as for an SSH session (with its own
/// profile, or asking), and the device's connect timeout; no secret of a
/// hop reaches the client's command line.
#[test]
fn a_host_behind_jump_hosts_carries_the_chain_the_app_connects() {
    let (_temp, workspace) = workspace(&[
        (
            "bastion.yaml",
            "address: 10.0.0.1\ncredential_profile: gw\n",
        ),
        ("inner.yaml", "address: 10.0.0.2\njump_host: bastion.yaml\n"),
        (
            "Site/_folder.yaml",
            "jump_host: inner.yaml\nconnect_timeout: 7\n",
        ),
        ("Site/switch.yaml", "address: 10.1.0.9\n"),
    ]);
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "gw".into(),
                username: "jumper".into(),
                auth: ProfileAuth::Password {
                    password: "gw-s3cret".into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("Site/switch.yaml"))
        .unwrap();
    assert_eq!(host.host, "10.1.0.9");
    let jumps = host.jumps.as_ref().expect("the jump hosts");
    let hops: Vec<_> = jumps
        .jump_hosts
        .iter()
        .map(|jump| {
            (
                jump.name.as_str(),
                jump.host.as_str(),
                jump.username.as_str(),
            )
        })
        .collect();
    assert_eq!(
        hops,
        [
            ("bastion.yaml", "10.0.0.1", "jumper"),
            ("inner.yaml", "10.0.0.2", ""),
        ]
    );
    assert_eq!(
        jumps.jump_hosts[0].auth,
        SshAuth::Password("gw-s3cret".into())
    );
    // No profile: asked for while connecting.
    assert_eq!(jumps.jump_hosts[1].auth, SshAuth::Prompt);
    assert_eq!(jumps.connect_timeout, Duration::from_secs(7));

    let target = system_ssh_target(None, &host, Vec::new(), &Default::default());
    for command in [
        target.command(std::path::Path::new("private")),
        target.tunnelled_command(std::path::Path::new("private"), 40_000),
    ] {
        assert!(
            !format!("{command:?}").contains("gw-s3cret"),
            "a jump host's password reached the command line"
        );
    }
}

/// A host without jump hosts has none.
#[test]
fn a_direct_host_has_no_jump_hosts() {
    let (_temp, workspace) = workspace(&[("old.yaml", "address: 10.0.0.9\n")]);
    let store = MemoryStore::new();
    let host = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("old.yaml"))
        .unwrap();
    assert_eq!(host.jumps, None);
}

/// A broken chain is refused, as for an SSH session.
#[test]
fn a_broken_jump_chain_is_refused() {
    let (_temp, workspace) = workspace(&[
        ("Site/_folder.yaml", "jump_host: nowhere.yaml\n"),
        ("Site/switch.yaml", "address: 10.1.0.9\n"),
    ]);
    let store = MemoryStore::new();
    let error = Profiles::new(&store, &workspace)
        .system_ssh_host(&HostId::new("Site/switch.yaml"))
        .unwrap_err();
    assert!(error.to_string().contains("nowhere.yaml"), "{error}");
}

#[test]
fn the_record_of_such_a_session_carries_the_warning_and_the_host() {
    let (_temp, workspace) = workspace(&[("old.yaml", "address: 10.0.0.9\n")]);
    let id = HostId::new("old.yaml");
    let record = SessionRecord::for_host(&workspace, &id, Transport::Local, "old", "old (ssh)")
        .unwrap()
        .insecure(SYSTEM_SSH_WARNING);
    assert_eq!(record.insecure.as_deref(), Some(SYSTEM_SSH_WARNING));
    assert_eq!(record.host, Some(id));
    // An ordinary session has no such warning.
    assert_eq!(SessionRecord::new("a", "a").insecure, None);
}
