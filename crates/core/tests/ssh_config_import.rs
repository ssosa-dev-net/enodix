//! OpenSSH config import (#26): the `Host` entries of an `~/.ssh/config`
//! as workspace hosts, values resolved as `ssh` resolves them, `ProxyJump`
//! as the jump host, what is not imported reported, and the no-overwrite
//! rule. Each import is checked by reading the workspace on disk after.

mod support;

use std::collections::HashMap;
use std::fs;
use std::time::{Duration, Instant};

use enodix_core::credentials::{AuthDraft, AuthSummary, MemoryStore, ProfileDraft, Profiles};
use enodix_core::import::ssh_config::{
    SshConfig, SshConfigError, SshConfigImport, SshConfigImportError,
};
use enodix_core::import::{
    ExistingProfile, ImportReport, PreviewOutcome, ProfileChoice, ProfileLogin, ReportEntry,
};
use enodix_core::workspace::{HostId, Interval, Workspace};
use support::workspaces::{fixture_copy, read};
use tempfile::TempDir;

/// The `edit` fixture (Access/sw1, Core/core-r1, Core/core-r2.yml, Empty)
/// as a writable copy, opened.
fn workspace() -> (TempDir, std::path::PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn import(config: &str, target: &str) -> SshConfigImport {
    SshConfigImport::new(SshConfig::parse(config), target)
}

/// `(line, name, reason)` of each entry.
fn entries(entries: &[ReportEntry]) -> Vec<(Option<usize>, String, Option<String>)> {
    entries
        .iter()
        .map(|e| (e.line, e.name.clone(), e.reason.clone()))
        .collect()
}

fn names(entries: &[ReportEntry]) -> Vec<String> {
    entries.iter().map(|e| e.name.clone()).collect()
}

fn created(report: &ImportReport) -> Vec<String> {
    report
        .created
        .iter()
        .map(|e| e.host.as_ref().unwrap().to_string())
        .collect()
}

fn id(path: &str) -> HostId {
    HostId::new(path)
}

#[test]
fn each_named_host_is_imported_with_its_address_and_port() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
# Lab devices
Host edge-r1
    HostName 10.1.0.1
    Port 2222

Host edge-r2 edge-r3
  Hostname=edge.example.net
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();

    assert_eq!(
        created(&report),
        [
            "Empty/edge-r1.yaml",
            "Empty/edge-r2.yaml",
            "Empty/edge-r3.yaml"
        ]
    );
    assert_eq!(
        report.created.iter().map(|e| e.line).collect::<Vec<_>>(),
        [Some(2), Some(6), Some(6)]
    );
    assert!(report.skipped.is_empty() && report.failed.is_empty());
    assert_eq!(
        read(&root, "Empty/edge-r1.yaml"),
        "address: 10.1.0.1\nport: 2222\n"
    );
    let r2 = ws.host(&id("Empty/edge-r2.yaml")).unwrap();
    assert_eq!(r2.address, "edge.example.net");
    assert_eq!(r2.settings.port, None);
}

#[test]
fn a_host_without_a_hostname_is_reached_by_its_name_as_ssh_does() {
    let (_temp, _root, mut ws) = workspace();
    let report = import("Host core1.lab.example\n", "Empty")
        .run(&mut ws, &[])
        .unwrap();
    assert_eq!(created(&report), ["Empty/core1.lab.example.yaml"]);
    let host = ws.host(&id("Empty/core1.lab.example.yaml")).unwrap();
    assert_eq!(host.address, "core1.lab.example");
}

#[test]
fn values_come_from_every_matching_block_the_first_one_winning() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Port 2200

Host r1
    HostName 10.0.0.1

Host r2
    HostName %h.lab.example
    Port 22

Host r* !r3
    Port 830
    HostName ignored.example

Host r3
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        ["Empty/r1.yaml", "Empty/r2.yaml", "Empty/r3.yaml"]
    );
    // The global Port comes first, so it wins over the blocks.
    let r1 = ws.host(&id("Empty/r1.yaml")).unwrap();
    assert_eq!(
        (r1.address.as_str(), r1.settings.port),
        ("10.0.0.1", Some(2200))
    );
    let r2 = ws.host(&id("Empty/r2.yaml")).unwrap();
    assert_eq!(r2.address, "r2.lab.example");
    // `r* !r3` passes r3 over: it keeps its own name as the address.
    let r3 = ws.host(&id("Empty/r3.yaml")).unwrap();
    assert_eq!((r3.address.as_str(), r3.settings.port), ("r3", Some(2200)));
}

#[test]
fn a_proxyjump_to_another_host_of_the_file_becomes_its_jump_host() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
Host bastion
    HostName 192.0.2.10

Host core-r1
    HostName 10.0.0.1

Host * !bastion
    ProxyJump bastion
";
    let preview = import(config, "Core").preview(&ws).unwrap();
    let jump = |name: &str| {
        preview
            .hosts
            .iter()
            .find(|host| host.name == name)
            .and_then(|host| host.host.as_ref())
            .and_then(|host| host.settings.jump_host.clone())
    };
    assert_eq!(jump("bastion"), None);
    assert_eq!(jump("core-r1").as_deref(), Some("Core/bastion.yaml"));

    // core-r1 exists in Core: confirmed, it takes the jump host.
    let report = import(config, "Core")
        .run(&mut ws, &[id("Core/core-r1.yaml")])
        .unwrap();
    assert_eq!(created(&report), ["Core/bastion.yaml"]);
    assert_eq!(names(&report.updated), ["core-r1"]);
    let r1 = ws.host(&id("Core/core-r1.yaml")).unwrap();
    assert_eq!(r1.settings.jump_host.as_deref(), Some("Core/bastion.yaml"));
    assert_eq!(r1.address, "10.0.0.1");
    assert!(read(&root, "Core/bastion.yaml").contains("address: 192.0.2.10"));
}

#[test]
fn wildcard_and_match_entries_are_not_hosts() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Host *
    Port 22
Host *.lab 10.0.?.1 !bastion
Match all
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    assert!(preview.hosts.is_empty());
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert!(report.created.is_empty());
}

#[test]
fn bad_values_fail_their_host_and_the_others_import() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Host good
    HostName 10.0.0.1
Host badport
    Port 70000
Host withport
    HostName 10.0.0.2:2222
Host token
    HostName %h.%d
Host good
    HostName 10.9.9.9
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/good.yaml"]);
    // A name given twice is one host; its first block's values win.
    assert_eq!(ws.host(&id("Empty/good.yaml")).unwrap().address, "10.0.0.1");
    assert_eq!(
        entries(&report.failed),
        [
            (
                Some(3),
                "badport".to_string(),
                Some("Port 70000 is not a port (1 to 65535)".to_string())
            ),
            (
                Some(5),
                "withport".to_string(),
                Some(
                    "the HostName has a port after it (10.0.0.2:2222): \
                     write 10.0.0.2 as the HostName and Port 2222"
                        .to_string()
                )
            ),
            (
                Some(7),
                "token".to_string(),
                Some("HostName %h.%d uses %d, which the import does not expand".to_string())
            ),
        ]
    );
}

#[test]
fn existing_hosts_are_skipped_unless_confirmed() {
    let (_temp, root, mut ws) = workspace();
    let before = read(&root, "Core/core-r1.yaml");
    let config = "Host core-r1\n    HostName 10.9.0.1\n";

    let preview = import(config, "Core").preview(&ws).unwrap();
    assert_eq!(
        preview.hosts[0].outcome,
        PreviewOutcome::Exists {
            id: id("Core/core-r1.yaml")
        }
    );
    let report = import(config, "Core").run(&mut ws, &[]).unwrap();
    assert!(report.created.is_empty());
    assert_eq!(names(&report.skipped), ["core-r1"]);
    assert_eq!(read(&root, "Core/core-r1.yaml"), before);
}

#[test]
fn a_target_folder_that_is_not_there_and_a_missing_file_are_reported() {
    let (temp, _root, ws) = workspace();
    let error = import("Host r1\n", "Nowhere").preview(&ws).unwrap_err();
    assert!(matches!(error, SshConfigImportError::NoSuchFolder(_)));

    let missing = temp.path().join("no-config");
    let error = SshConfig::read(&missing).unwrap_err();
    assert!(matches!(error, SshConfigError::Io(_)));
    assert_eq!(
        error.to_string(),
        "cannot read the SSH config file: there is no such file; check the path"
    );
    // A real file reads as its text does.
    let file = temp.path().join("config");
    fs::write(&file, "Host from-file\n").unwrap();
    let config = SshConfig::read(&file).unwrap();
    let preview = SshConfigImport::new(config, "Empty").preview(&ws).unwrap();
    assert_eq!(preview.hosts[0].name, "from-file");
}

#[test]
fn a_byte_order_mark_at_the_start_of_the_file_is_ignored() {
    let (_temp, root, mut ws) = workspace();
    let config = "\u{feff}Host r1\n    HostName 10.0.0.1\n";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml"]);
    assert!(read(&root, "Empty/r1.yaml").contains("address: 10.0.0.1"));
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
}

/// A `Host` line may hold all of a network: the time grew with the square of
/// the number of its names (#601).
#[test]
fn thousands_of_names_on_one_host_line_are_read_at_once() {
    let (_temp, _root, ws) = workspace();
    let mut line = String::from("Host lab* !lab-old? !r7");
    for name in 0..10_000 {
        line.push_str(&format!(" r{name} R{name}"));
    }
    let started = Instant::now();
    let import = import(&format!("{line}\n    Port 2222\n"), "Empty");
    let preview = import.preview(&ws).unwrap();
    let took = started.elapsed();
    assert_eq!(preview.hosts.len(), 9_999);
    assert_eq!(preview.hosts[8].name, "r9");
    assert_eq!(names(&preview.skipped), ["r7"]);
    assert!(took < Duration::from_secs(20), "{took:?}");
}

/// With a `Host` block for each host, every block was looked at for every
/// name (#655). The first value of a keyword wins, whichever kind of block
/// has it.
#[test]
fn thousands_of_host_blocks_are_read_at_once() {
    let (_temp, _root, ws) = workspace();
    let mut config = String::from("Host R7\n    Port 2007\nHost r?\n    Port 2222\n");
    for name in 0..10_000 {
        config.push_str(&format!(
            "Host r{name}\n    HostName 10.0.0.1\n    Port 23\n"
        ));
    }
    config.push_str("Host * !r9999\n    Port 24\n    ServerAliveInterval 7\n");
    let started = Instant::now();
    let preview = import(&config, "Empty").preview(&ws).unwrap();
    let took = started.elapsed();
    assert_eq!(preview.hosts.len(), 10_000);
    let settings = |name: &str| {
        let mut hosts = preview.hosts.iter();
        let host = hosts.find(|host| host.name.eq_ignore_ascii_case(name));
        let settings = &host.unwrap().host.as_ref().unwrap().settings;
        (settings.port, settings.keepalive.is_some())
    };
    assert_eq!(settings("r7"), (Some(2007), true));
    assert_eq!(settings("r8"), (Some(2222), true));
    assert_eq!(settings("r80"), (Some(23), true));
    assert_eq!(settings("r9999"), (Some(23), false));
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_proxyjump_that_cannot_be_a_jump_host_is_reported_and_the_host_imported() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Host a
    ProxyJump http://gw.example.net

Host b
    ProxyJump b

Host c
    ProxyJump none

Host d
    ProxyJump gw:99999
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/a.yaml",
            "Empty/b.yaml",
            "Empty/c.yaml",
            "Empty/d.yaml"
        ]
    );
    for host in [
        "Empty/a.yaml",
        "Empty/b.yaml",
        "Empty/c.yaml",
        "Empty/d.yaml",
    ] {
        assert_eq!(ws.host(&id(host)).unwrap().settings.jump_host, None);
    }
    assert_eq!(
        entries(&report.skipped),
        [
            (
                Some(2),
                "a: ProxyJump http://gw.example.net".to_string(),
                Some("not an ssh hop: set the host's Jump host by hand".to_string())
            ),
            (
                Some(5),
                "b: ProxyJump b".to_string(),
                Some("it names the host itself".to_string())
            ),
            (
                Some(11),
                "d: ProxyJump gw:99999".to_string(),
                Some("99999 is not a port (1 to 65535)".to_string())
            ),
        ]
    );
}

#[test]
fn several_hops_become_a_chain_when_each_is_a_host_of_the_import() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
Host b1
    HostName 192.0.2.1

Host b2
    HostName 192.0.2.2

Host r1
    HostName 10.0.0.1
    ProxyJump b1,b2
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    let jump = |name: &str| {
        preview
            .hosts
            .iter()
            .find(|host| host.name == name)
            .and_then(|host| host.host.as_ref())
            .and_then(|host| host.settings.jump_host.clone())
    };
    assert_eq!(jump("b1"), None);
    assert_eq!(jump("b2").as_deref(), Some("Empty/b1.yaml"));
    assert_eq!(jump("r1").as_deref(), Some("Empty/b2.yaml"));
    assert!(preview.skipped.is_empty(), "{:?}", preview.skipped);

    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report).len(), 3);
    assert!(read(&root, "Empty/r1.yaml").contains("jump_host: Empty/b2.yaml"));
    // The workspace itself follows the chain: b1 first, then b2.
    let r1 = ws.resolve_host(&id("Empty/r1.yaml")).unwrap();
    let chain = ws.jump_chain(&r1).unwrap();
    assert_eq!(
        chain
            .iter()
            .map(|hop| hop.host.address.clone())
            .collect::<Vec<_>>(),
        ["192.0.2.1", "192.0.2.2"]
    );
}

#[test]
fn a_hop_that_is_not_in_the_file_makes_its_jump_host_with_its_user_and_port() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
Host r1
    ProxyJump ops@gw.example.net:2222

Host r2
    ProxyJump gw.example.net:2222
";
    let mut job = import(config, "Empty");
    let preview = job.preview(&ws).unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["r1", "r2", "gw.example.net"]);
    let made = &preview.hosts[2];
    assert_eq!(
        made.outcome,
        PreviewOutcome::Create {
            id: id("Empty/gw.example.net.yaml")
        }
    );
    assert!(made
        .note
        .as_deref()
        .unwrap()
        .contains("made for the ProxyJump of r1"));
    // The user of the hop is proposed as a profile on the made host.
    assert_eq!(preview.proposed_profiles.len(), 1);
    assert_eq!(preview.proposed_profiles[0].username, "ops");
    // Nothing shows the agent: how it logs in is left to set up.
    assert_eq!(preview.proposed_profiles[0].login, None);

    job.profiles = vec![ProfileChoice {
        username: "ops".into(),
        name: "ops-agent".into(),
        login: None,
    }];
    let report = job.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/r1.yaml",
            "Empty/r2.yaml",
            "Empty/gw.example.net.yaml"
        ]
    );
    let text = read(&root, "Empty/gw.example.net.yaml");
    assert!(text.contains("address: gw.example.net"), "{text}");
    assert!(text.contains("port: 2222"), "{text}");
    assert!(text.contains("credential_profile: ops-agent"), "{text}");
    for host in ["Empty/r1.yaml", "Empty/r2.yaml"] {
        assert_eq!(
            ws.host(&id(host)).unwrap().settings.jump_host.as_deref(),
            Some("Empty/gw.example.net.yaml")
        );
    }
}

#[test]
fn a_hop_that_differs_from_its_host_makes_a_jump_host_entry_of_its_own() {
    let (_temp, _root, ws) = workspace();
    let config = "\
Host bastion
    HostName 192.0.2.10
    Port 2222
    User root
    IdentityFile ~/.ssh/root-key

Host r1
    ProxyJump admin@bastion:2200

Host b2
    ProxyJump other

Host r2
    ProxyJump bastion,b2

Host r3
    ProxyJump bastion

Host r4
    ProxyJump root@bastion:2222
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    let host = |name: &str| {
        preview
            .hosts
            .iter()
            .find(|h| h.name == name)
            .unwrap_or_else(|| panic!("no entry {name}"))
    };
    let jump = |name: &str| host(name).host.as_ref().unwrap().settings.jump_host.clone();
    // r1 goes through bastion as admin on 2200: its own entry, same address.
    let made = host("admin@bastion-2200");
    assert_eq!(made.host.as_ref().unwrap().address, "192.0.2.10");
    assert_eq!(made.host.as_ref().unwrap().settings.port, Some(2200));
    assert_eq!(made.username.as_deref(), Some("admin"));
    // The key of the Host is that of the new user too.
    assert!(matches!(made.login, Some(ProfileLogin::KeyFile { .. })));
    assert!(made
        .note
        .as_deref()
        .unwrap()
        .contains("made for the ProxyJump of r1"));
    assert_eq!(jump("r1").as_deref(), Some("Empty/admin@bastion-2200.yaml"));
    // r3 and r4 say what the Host says: the Host itself.
    assert_eq!(jump("r3").as_deref(), Some("Empty/bastion.yaml"));
    assert_eq!(jump("r4").as_deref(), Some("Empty/bastion.yaml"));
    // The Host keeps its own values.
    assert_eq!(host("bastion").username.as_deref(), Some("root"));
    assert_eq!(
        host("bastion").host.as_ref().unwrap().settings.port,
        Some(2222)
    );
    // b2 goes through "other" (a host that is made) on its own, so the chain
    // of r2 does not change that.
    let skipped = entries(&preview.skipped);
    assert!(
        skipped
            .iter()
            .any(|(_, name, reason)| name == "r2: ProxyJump bastion,b2"
                && reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("b2 goes through other on its own"))),
        "{skipped:?}"
    );
    // Only a port that differs: named after the port; only a user: the user.
    let config = "\
Host gw
    HostName 192.0.2.20
Host a
    ProxyJump gw:2200
Host b
    ProxyJump jump@gw
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["gw", "a", "b", "gw-2200", "jump@gw"]);
}

#[test]
fn a_hop_user_of_a_host_with_a_key_file_and_no_user_logs_in_with_that_key() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "\
Host gw
    IdentityFile ~/.ssh/gw-key
Host r1
    ProxyJump ops@gw
",
    )]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    assert_eq!(preview.proposed_profiles.len(), 1);
    assert_eq!(preview.proposed_profiles[0].username, "ops");
    assert_eq!(
        preview.proposed_profiles[0].login,
        Some(ProfileLogin::KeyFile {
            path: dir.join("gw-key").to_string_lossy().to_string()
        })
    );
}

#[test]
fn a_hop_that_is_not_a_host_takes_the_global_and_wildcard_lines_ssh_applies() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "\
Host r1
    ProxyJump bastion1

Host r2
    ProxyJump bad1

Host bastion*
    HostName %h.corp.net
    User jump
    IdentityFile ~/.ssh/jump
    Port 2201

Host bad*
    HostName %n.corp.net
",
    )]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    let made = preview
        .hosts
        .iter()
        .find(|h| h.name == "bastion1")
        .expect("the hop is made");
    let host = made.host.as_ref().unwrap();
    assert_eq!(host.address, "bastion1.corp.net");
    assert_eq!(host.settings.port, Some(2201));
    assert_eq!(made.username.as_deref(), Some("jump"));
    assert_eq!(
        made.login,
        Some(ProfileLogin::KeyFile {
            path: dir.join("jump").to_string_lossy().to_string()
        })
    );
    // A token that is not expanded lists the host with the reason, as for
    // a Host of the file.
    let skipped = entries(&preview.skipped);
    assert!(
        skipped
            .iter()
            .any(|(_, name, reason)| name == "r2: ProxyJump bad1"
                && reason.as_deref().is_some_and(|r| r.contains("%n"))),
        "{skipped:?}"
    );
}

#[test]
fn jump_hosts_that_lead_back_to_each_other_fail_their_hosts() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Host a
    ProxyJump b

Host b
    ProxyJump a

Host fine
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/fine.yaml"]);
    assert_eq!(names(&report.failed), ["a", "b"]);
    assert!(report.failed[0].reason.as_deref().unwrap().contains("loop"));
}

#[test]
fn other_keywords_match_blocks_and_includes_without_a_file_are_reported() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
Include ~/.ssh/work.conf

Host r1
    ProxyCommand nc -X 5 -x proxy:1080 %h %p
    Compression yes

Host r2
    Compression no

Match host *.corp exec \"true\"
    User corp
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml", "Empty/r2.yaml"]);
    assert_eq!(
        entries(&report.skipped)
            .into_iter()
            .map(|(line, name, _)| (line, name))
            .collect::<Vec<_>>(),
        [
            (Some(1), "Include".to_string()),
            (Some(4), "ProxyCommand".to_string()),
            (Some(5), "Compression".to_string()),
            (Some(10), "Match".to_string()),
            (Some(4), "r1: ProxyCommand".to_string()),
        ]
    );
    let reason = |name: &str| {
        report
            .skipped
            .iter()
            .find(|e| e.name == name)
            .and_then(|e| e.reason.clone())
            .unwrap()
    };
    assert!(reason("Match").starts_with("Match blocks are not imported"));
    assert!(reason("Include").contains("only followed when the config is read from a file"));
    // Nothing the Match block says (User corp) reaches a host.
    for host in ["Empty/r1.yaml", "Empty/r2.yaml"] {
        assert!(!read(&root, host).contains("corp"));
    }
}

// --- User and IdentityFile: proposed credential profiles ------------------

/// A `.ssh` folder in a temp folder, with its `config`.
fn ssh_folder(files: &[(&str, &str)]) -> (TempDir, std::path::PathBuf) {
    let temp = TempDir::new().unwrap();
    let dir = temp.path().join(".ssh");
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (temp, dir)
}

fn read_ssh(dir: &std::path::Path) -> SshConfig {
    SshConfig::read_in(&dir.join("config"), dir).unwrap()
}

#[test]
fn a_user_with_a_key_file_or_the_agent_is_proposed_as_a_profile_the_user_names() {
    let (temp, dir) = ssh_folder(&[(
        "config",
        "\
Host r1
    User admin
    IdentityFile ~/.ssh/id_ed25519
Host r2
    User admin
    IdentityFile ~/.ssh/id_ed25519
Host r3
    User admin
    ForwardAgent yes
Host r4
    User operator
    IdentityFile ~/.ssh/ops
Host r5
    IdentityFile ~/.ssh/orphan
Host r6
",
    )]);
    let key = |name: &str| dir.join(name).to_string_lossy().to_string();
    let (_workspace_temp, root, mut ws) = workspace();
    let mut job = SshConfigImport::new(read_ssh(&dir), "Empty");

    let preview = job.preview(&ws).unwrap();
    let proposed: Vec<_> = preview
        .proposed_profiles
        .iter()
        .map(|p| {
            (
                p.username.as_str(),
                p.suggested_name.as_str(),
                p.rows,
                p.login.clone(),
            )
        })
        .collect();
    assert_eq!(
        proposed,
        [
            (
                "admin",
                "admin",
                2,
                Some(ProfileLogin::KeyFile {
                    path: key("id_ed25519")
                })
            ),
            ("admin", "admin-2", 1, Some(ProfileLogin::Agent)),
            (
                "operator",
                "operator",
                1,
                Some(ProfileLogin::KeyFile { path: key("ops") })
            ),
        ]
    );
    // Nothing is named yet: no host has a profile.
    assert!(preview.hosts.iter().all(|h| h
        .host
        .as_ref()
        .unwrap()
        .settings
        .credential_profile
        .is_none()));
    // The key of a host with no user is left out, and said.
    assert_eq!(
        entries(&preview.skipped),
        [(
            Some(14),
            "r5: IdentityFile".to_string(),
            Some("there is no User for it: a credential profile needs a username".to_string())
        )]
    );

    job.profiles = vec![
        ProfileChoice {
            username: "admin".into(),
            name: "lab-key".into(),
            login: Some(ProfileLogin::KeyFile {
                path: key("id_ed25519"),
            }),
        },
        ProfileChoice {
            username: "admin".into(),
            name: "lab-agent".into(),
            login: Some(ProfileLogin::Agent),
        },
    ];
    let mut report = job.run(&mut ws, &[]).unwrap();
    assert_eq!(created(&report).len(), 6);
    assert_eq!(
        ws.host(&id("Empty/r1.yaml"))
            .unwrap()
            .settings
            .credential_profile
            .as_deref(),
        Some("lab-key")
    );
    assert_eq!(
        ws.host(&id("Empty/r3.yaml"))
            .unwrap()
            .settings
            .credential_profile
            .as_deref(),
        Some("lab-agent")
    );
    // operator was not named: its host has none.
    assert_eq!(
        ws.host(&id("Empty/r4.yaml"))
            .unwrap()
            .settings
            .credential_profile,
        None
    );
    // No key is copied and no path is written to a host file.
    for host in ["r1", "r2", "r3", "r4"] {
        let text = read(&root, &format!("Empty/{host}.yaml"));
        assert!(
            !text.contains("id_ed25519") && !text.contains("ops"),
            "{text}"
        );
    }
    let to_set_up: Vec<_> = report
        .profiles
        .iter()
        .map(|p| (p.name.as_str(), p.username.as_str(), p.hosts, p.created))
        .collect();
    assert_eq!(
        to_set_up,
        [
            ("lab-key", "admin", 2, false),
            ("lab-agent", "admin", 1, false)
        ]
    );

    // The import makes them: the key profile refers to the file where it is.
    let store = MemoryStore::new();
    report.create_profiles(&Profiles::new(&store, &ws));
    assert!(report.profiles.iter().all(|p| p.created));
    let stored = Profiles::new(&store, &ws).list().unwrap();
    let by_name = |name: &str| stored.iter().find(|p| p.name == name).unwrap();
    assert_eq!(by_name("lab-key").username, "admin");
    assert_eq!(
        by_name("lab-key").auth,
        AuthSummary::PrivateKey {
            key_file: dir.join("id_ed25519"),
            has_passphrase: false
        }
    );
    assert_eq!(
        by_name("lab-agent").auth,
        AuthSummary::Agent {
            key: None,
            only_this_key: false
        }
    );
    drop(temp);
}

#[test]
fn a_profile_name_chosen_for_two_logins_is_refused_and_an_existing_one_is_used() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "\
Host r1
    User admin
    IdentityFile ~/.ssh/a
Host r2
    User admin
    IdentityAgent ~/.ssh/agent.sock
",
    )]);
    let (_workspace_temp, _root, ws) = workspace();
    let mut job = SshConfigImport::new(read_ssh(&dir), "Empty");
    job.profiles = vec![
        ProfileChoice {
            username: "admin".into(),
            name: "same".into(),
            login: Some(ProfileLogin::KeyFile {
                path: dir.join("a").to_string_lossy().to_string(),
            }),
        },
        ProfileChoice {
            username: "admin".into(),
            name: "same".into(),
            login: Some(ProfileLogin::Agent),
        },
    ];
    let preview = job.preview(&ws).unwrap();
    assert!(preview
        .hosts
        .iter()
        .all(|h| matches!(h.outcome, PreviewOutcome::Fail { .. })));

    // A profile that exists for the same user is simply used.
    job.profiles = vec![ProfileChoice {
        username: "admin".into(),
        name: "have".into(),
        login: Some(ProfileLogin::Agent),
    }];
    job.existing_profiles = vec![ExistingProfile {
        name: "have".into(),
        username: "admin".into(),
    }];
    let preview = job.preview(&ws).unwrap();
    let agent = preview
        .proposed_profiles
        .iter()
        .find(|p| p.login == Some(ProfileLogin::Agent))
        .unwrap();
    assert!(agent.exists);
}

// --- Include ---------------------------------------------------------------

#[test]
fn include_is_followed_with_globs_nesting_and_the_block_it_is_in() {
    let (_temp, dir) = ssh_folder(&[
        (
            "config",
            "\
Include conf.d/*.conf
Include ~/.ssh/extra
Include missing.conf
Include nothing/*.conf

Host main1
    HostName 10.0.0.1

Host app
    Include app.conf
    HostName 10.9.9.9
",
        ),
        (
            "conf.d/a.conf",
            "Host inc-a\n  HostName 10.1.0.1\n  User ann\n",
        ),
        (
            "conf.d/b.conf",
            "Host inc-b\n  HostName 10.1.0.2\n  Include nested\n",
        ),
        ("conf.d/notes.txt", "Host not-included\n"),
        ("nested", "Host deep\n  HostName 10.2.0.1\n"),
        ("extra", "Host extra1\n  HostName 10.3.0.1\n"),
        ("app.conf", "Port 2200\nHost other\n  HostName 10.7.7.7\n"),
    ]);
    let (_workspace_temp, root, mut ws) = workspace();
    let job = SshConfigImport::new(read_ssh(&dir), "Empty");
    let preview = job.preview(&ws).unwrap();

    // Each included file, in the order they were met, and what was not read.
    let files: Vec<(String, Option<String>)> = preview
        .included
        .iter()
        .map(|e| (e.name.clone(), e.reason.clone()))
        .collect();
    let read_names: Vec<&str> = files
        .iter()
        .filter(|(_, reason)| reason.is_none())
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        read_names,
        [
            "conf.d/a.conf",
            "conf.d/b.conf",
            "nested",
            "extra",
            "app.conf"
        ]
    );
    let not_read: Vec<&str> = files
        .iter()
        .filter(|(_, reason)| reason.is_some())
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(not_read, ["missing.conf", "nothing/*.conf"]);
    assert_eq!(
        files_reason(&preview.included, "missing.conf").as_deref(),
        Some("there is no such file; check the path")
    );

    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    // `other` is a Host of a file included inside `Host app`: ssh reads
    // that file only for `app`, so `ssh other` never sees 10.7.7.7. So for
    // `deep`, in a file included inside `Host inc-b`.
    assert_eq!(names, ["inc-a", "inc-b", "extra1", "main1", "app"]);
    // A host of an included file says where it is.
    assert_eq!(preview.hosts[0].file.as_deref(), Some("conf.d/a.conf"));
    assert_eq!(preview.hosts[3].file, None);
    assert!(preview.skipped.iter().any(|e| e.name == "nested: deep"));
    let other = preview
        .skipped
        .iter()
        .find(|e| e.name == "app.conf: other")
        .expect("other is listed");
    assert_eq!(other.line, Some(2));
    assert!(other
        .reason
        .as_deref()
        .unwrap()
        .contains("included inside Host app"));

    let report = job.run(&mut ws, &[]).unwrap();
    assert_eq!(report.files, preview.included);
    // The block `app` goes on after the included file, which has its own
    // Host; the file's lines before that Host are `app`'s.
    let app = ws.host(&id("Empty/app.yaml")).unwrap();
    assert_eq!(
        (app.address.as_str(), app.settings.port),
        ("10.9.9.9", Some(2200))
    );
    assert!(ws.host(&id("Empty/other.yaml")).is_none());
    assert!(read(&root, "Empty/inc-a.yaml").contains("address: 10.1.0.1"));
}

#[test]
fn an_include_inside_a_host_block_applies_only_to_the_names_of_that_block() {
    let (_temp, dir) = ssh_folder(&[
        (
            "config",
            "\
Host bastion
    HostName 192.0.2.10
    Include b.conf

Host gw
    HostName 192.0.2.1

Host r1
    HostName 10.0.0.1

Host *.lab
    Include lab.conf
",
        ),
        (
            "b.conf",
            "\
Host *
    ProxyJump gw
    User root
    LocalForward 8080 127.0.0.1:80
",
        ),
        (
            "lab.conf",
            "\
Host core.lab
    HostName 10.5.0.1
Host edge
    HostName 10.5.0.2
",
        ),
    ]);
    let (_workspace_temp, _root, mut ws) = workspace();
    let job = SshConfigImport::new(read_ssh(&dir), "Empty");
    let preview = job.preview(&ws).unwrap();
    let host = |name: &str| {
        preview
            .hosts
            .iter()
            .find(|h| h.name == name)
            .unwrap_or_else(|| panic!("{name} is previewed"))
    };
    // bastion takes what its Include gives.
    let bastion = host("bastion");
    let settings = &bastion.host.as_ref().unwrap().settings;
    assert_eq!(settings.jump_host.as_deref(), Some("Empty/gw.yaml"));
    assert_eq!(settings.forwards.len(), 1);
    assert_eq!(bastion.username.as_deref(), Some("root"));
    // The others never see the `Host *` of b.conf.
    for name in ["gw", "r1"] {
        let entry = host(name);
        let settings = &entry.host.as_ref().unwrap().settings;
        assert_eq!(settings.jump_host, None, "{name}");
        assert!(settings.forwards.is_empty(), "{name}");
        assert_eq!(entry.username, None, "{name}");
    }
    // A Host of an included file is a host where the including block takes
    // its name.
    assert_eq!(host("core.lab").host.as_ref().unwrap().address, "10.5.0.1");
    assert!(preview.hosts.iter().all(|h| h.name != "edge"));
    assert!(
        preview
            .skipped
            .iter()
            .any(|e| e.name == "lab.conf: edge"
                && e.reason.as_deref().unwrap().contains("Host *.lab"))
    );
    let report = job.run(&mut ws, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/bastion.yaml",
            "Empty/gw.yaml",
            "Empty/r1.yaml",
            "Empty/core.lab.yaml"
        ]
    );
}

#[test]
fn a_proxyjump_with_a_token_is_refused_with_why() {
    let (_temp, _root, ws) = workspace();
    let preview = import("Host r1\n    ProxyJump %h-gw\n", "Empty")
        .preview(&ws)
        .unwrap();
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["r1"], "no host named after the token");
    let r1 = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(r1.settings.jump_host, None);
    let entry = preview
        .skipped
        .iter()
        .find(|e| e.name == "r1: ProxyJump %h-gw")
        .expect("the ProxyJump is listed");
    assert!(entry
        .reason
        .as_deref()
        .unwrap()
        .contains("uses a token, which the import does not expand"));
}

#[test]
fn the_first_of_proxycommand_and_proxyjump_decides_how_a_host_is_reached() {
    let (_temp, _root, ws) = workspace();
    let config = "\
Host gw
    ProxyJump none

Host by-command
    ProxyCommand nc -X 5 -x proxy:1080 %h %p

Host direct
    ProxyCommand none

Host jumps
    ProxyJump gw

Host *
    ProxyJump gw
    ProxyCommand nc relay 22
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    let jump = |name: &str| {
        preview
            .hosts
            .iter()
            .find(|h| h.name == name)
            .and_then(|h| h.host.as_ref())
            .unwrap_or_else(|| panic!("{name} is imported"))
            .settings
            .jump_host
            .clone()
    };
    // Its own ProxyCommand comes first: the wildcard ProxyJump is not used.
    assert_eq!(jump("by-command"), None);
    // `ProxyCommand none` first: reached directly, as ssh does.
    assert_eq!(jump("direct"), None);
    // A ProxyJump first wins over the wildcard ProxyCommand.
    assert_eq!(jump("jumps").as_deref(), Some("Empty/gw.yaml"));
    assert_eq!(jump("gw"), None);
    let listed: Vec<&str> = preview
        .skipped
        .iter()
        .filter(|e| e.name.ends_with(": ProxyCommand"))
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(listed, ["by-command: ProxyCommand"]);
    let entry = preview
        .skipped
        .iter()
        .find(|e| e.name == "by-command: ProxyCommand")
        .unwrap();
    assert_eq!(entry.line, Some(5));
    assert!(entry
        .reason
        .as_deref()
        .unwrap()
        .contains("reached by a command"));
}

/// What `ssh -G -F <config> <name>` prints, as `keyword -> values` (the
/// keywords it may give several times joined by newlines); `None` when no
/// OpenSSH client is there to ask.
fn ssh_g(config: &std::path::Path, name: &str) -> Option<HashMap<String, String>> {
    let output = std::process::Command::new("ssh")
        .arg("-G")
        .arg("-F")
        .arg(config)
        .arg(name)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    assert!(
        output.status.success(),
        "ssh -G {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut values: HashMap<String, String> = HashMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let (keyword, value) = line.split_once(' ').unwrap_or((line, ""));
        values
            .entry(keyword.to_string())
            .and_modify(|v| {
                v.push('\n');
                v.push_str(value);
            })
            .or_insert_with(|| value.to_string());
    }
    Some(values)
}

/// How the `ssh` here must write `dir` in an `Include` to read a file in
/// it: as Windows writes it (`C:/...`), or as an MSYS build such as Git's
/// does (`/c/...`); `None` when there is no `ssh`, or neither works.
fn ssh_include_folder(dir: &std::path::Path) -> Option<String> {
    let native = dir.to_string_lossy().replace('\\', "/");
    let mut candidates = vec![native.clone()];
    let bytes = native.as_bytes();
    if bytes.len() > 2 && bytes[1] == b':' {
        candidates.push(format!("/{}{}", native[..1].to_lowercase(), &native[2..]));
    }
    fs::write(dir.join("probe.conf"), "User probe-user\n").unwrap();
    let probe = dir.join("probe");
    let found = candidates.into_iter().find_map(|folder| {
        fs::write(&probe, format!("Include \"{folder}/probe.conf\"\n")).unwrap();
        let user = ssh_g(&probe, "x")?.remove("user");
        (user.as_deref() == Some("probe-user")).then_some(folder)
    });
    fs::remove_file(dir.join("probe.conf")).unwrap();
    fs::remove_file(&probe).unwrap();
    found
}

#[test]
fn includes_inside_host_blocks_resolve_as_ssh_g_does() {
    let temp = TempDir::new().unwrap();
    let dir = temp.path().join(".ssh");
    fs::create_dir_all(&dir).unwrap();
    // Absolute paths: `ssh -F` reads relative ones below the real ~/.ssh.
    let Some(folder) = ssh_include_folder(&dir) else {
        eprintln!("no OpenSSH client (ssh) here: the comparison with ssh -G is not run");
        return;
    };
    let native = dir.to_string_lossy().replace('\\', "/");
    fs::write(
        dir.join("b.conf"),
        "User topuser\nHost *\n    ProxyJump gw\n    User root\n    LocalForward 8080 127.0.0.1:80\nHost other\n    Port 9999\n",
    )
    .unwrap();
    fs::write(
        dir.join("lab.conf"),
        "Port 2200\nHost core.lab\n    HostName 10.5.0.1\nHost edge\n    HostName 10.5.0.2\n",
    )
    .unwrap();
    // The same config twice: its Includes written for the import, and for
    // the ssh here (an MSYS build writes `C:` as `/c`).
    let text = |folder: &str| {
        format!(
            "\
Host bastion
    HostName 192.0.2.10
    Include \"{folder}/b.conf\"
    Port 2022

Host gw
    HostName 192.0.2.1
    ProxyJump none

Host other
    HostName 10.0.0.2

Host cmd
    ProxyCommand nc relay 22

Host *.lab
    Include \"{folder}/lab.conf\"

Host *
    ProxyJump gw
",
        )
    };
    fs::write(dir.join("config"), text(&native)).unwrap();
    let for_ssh = dir.join("config.ssh");
    fs::write(&for_ssh, text(&folder)).unwrap();
    // The user ssh gives a name no line sets.
    let default_user = ssh_g(&for_ssh, "gw").unwrap()["user"].clone();

    let (_workspace_temp, _root, ws) = workspace();
    let config = SshConfig::read_in(&dir.join("config"), &dir).unwrap();
    let preview = SshConfigImport::new(config, "Empty").preview(&ws).unwrap();
    let imported: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(imported, ["bastion", "gw", "other", "cmd", "core.lab"]);
    for entry in &preview.hosts {
        let name = entry.name.as_str();
        let host = entry.host.as_ref().unwrap();
        let ssh = ssh_g(&for_ssh, name).unwrap();
        assert_eq!(host.address, ssh["hostname"], "{name}: hostname");
        assert_eq!(
            host.settings.port.unwrap_or(22).to_string(),
            ssh["port"],
            "{name}: port"
        );
        assert_eq!(
            entry.username.as_deref().unwrap_or(&default_user),
            ssh["user"],
            "{name}: user"
        );
        let jump = host
            .settings
            .jump_host
            .as_deref()
            .map(|id| id.trim_start_matches("Empty/").trim_end_matches(".yaml"));
        assert_eq!(
            jump,
            ssh.get("proxyjump").map(String::as_str),
            "{name}: proxyjump"
        );
        assert_eq!(
            host.settings.forwards.len(),
            ssh.get("localforward").map_or(0, |v| v.lines().count()),
            "{name}: forwards"
        );
        if ssh.contains_key("proxycommand") {
            assert!(
                preview
                    .skipped
                    .iter()
                    .any(|e| e.name == format!("{name}: ProxyCommand")),
                "{name} is listed as reached by a command"
            );
        }
    }
}

fn files_reason(files: &[ReportEntry], name: &str) -> Option<String> {
    files
        .iter()
        .find(|e| e.name == name)
        .and_then(|e| e.reason.clone())
}

#[test]
fn an_include_cycle_is_read_once_and_said() {
    let (_temp, dir) = ssh_folder(&[
        ("config", "Include one\nHost main\n"),
        ("one", "Host h1\n  Include two\n"),
        ("two", "Host h2\n  Include one\n  Include config\n"),
    ]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    let files: Vec<(String, bool)> = preview
        .included
        .iter()
        .map(|e| (e.name.clone(), e.reason.is_some()))
        .collect();
    assert_eq!(
        files,
        [
            ("one".to_string(), false),
            ("two".to_string(), false),
            ("one".to_string(), true),
            ("config".to_string(), true),
        ]
    );
    assert!(preview.included[2]
        .reason
        .as_deref()
        .unwrap()
        .contains("cycle"));
    let names: Vec<&str> = preview.hosts.iter().map(|h| h.name.as_str()).collect();
    // h2 is in a file included inside `Host h1`: not a host of its own.
    assert_eq!(names, ["h1", "main"]);
    assert!(preview.skipped.iter().any(|e| e.name == "two: h2"));
}

#[test]
fn include_goes_no_deeper_than_sixteen_levels() {
    let mut files: Vec<(String, String)> = vec![("config".into(), "Include lvl0\n".into())];
    for level in 0..20 {
        files.push((
            format!("lvl{level}"),
            format!("Host h{level}\n  Include lvl{}\n", level + 1),
        ));
    }
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let (_temp, dir) = ssh_folder(&refs);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    assert!(preview.hosts.iter().any(|h| h.name == "h0"));
    assert!(!preview.hosts.iter().any(|h| h.name == "h19"));
    assert!(preview.included.iter().any(|e| e
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("levels of Include"))));
}

// --- Legacy crypto, forwards and keepalives -------------------------------

#[test]
fn legacy_algorithms_turn_legacy_crypto_on() {
    let (_temp, _root, mut ws) = workspace();
    let config = "\
Host old1
    HostKeyAlgorithms +ssh-rsa
Host old2
    KexAlgorithms +diffie-hellman-group1-sha1
Host old3
    PubkeyAcceptedAlgorithms +ssh-rsa
Host new1
    HostKeyAlgorithms -ssh-rsa
Host new2
    KexAlgorithms +curve25519-sha256
Host plain
";
    import(config, "Empty").run(&mut ws, &[]).unwrap();
    let legacy = |name: &str| {
        ws.host(&id(&format!("Empty/{name}.yaml")))
            .unwrap()
            .settings
            .legacy_crypto
    };
    assert_eq!(legacy("old1"), Some(true));
    assert_eq!(legacy("old2"), Some(true));
    assert_eq!(legacy("old3"), Some(true));
    assert_eq!(legacy("new1"), None);
    assert_eq!(legacy("new2"), None);
    assert_eq!(legacy("plain"), None);
}

#[test]
fn forwards_and_keepalives_become_the_hosts_settings() {
    let (_temp, root, mut ws) = workspace();
    let config = "\
Host fwd
    LocalForward 8443 10.0.0.1:443
    LocalForward 127.0.0.1:2222 10.0.0.2:22
    DynamicForward 1080
    ServerAliveInterval 30
    ServerAliveCountMax 4

Host open
    LocalForward *:8080 10.0.0.1:80
    ServerAliveInterval 0
    ServerAliveCountMax 0
";
    let report = import(config, "Empty").run(&mut ws, &[]).unwrap();
    let fwd = ws.host(&id("Empty/fwd.yaml")).unwrap();
    let forwards: Vec<(&str, &str)> = fwd
        .settings
        .forwards
        .iter()
        .map(|f| (f.name.as_str(), f.forward.as_str()))
        .collect();
    assert_eq!(
        forwards,
        [
            ("local-8443", "L 8443:10.0.0.1:443"),
            ("local-2222", "L 127.0.0.1:2222:10.0.0.2:22"),
            ("socks-1080", "D 1080"),
        ]
    );
    assert_eq!(fwd.settings.keepalive, Some(Interval::Seconds(30)));
    assert_eq!(fwd.settings.keepalive_max, Some(4));
    let text = read(&root, "Empty/fwd.yaml");
    assert!(
        text.contains("keepalive: 30") && text.contains("keepalive_max: 4"),
        "{text}"
    );

    // A forward that would listen on the network is not kept; 0 is "off".
    let open = ws.host(&id("Empty/open.yaml")).unwrap();
    assert!(open.settings.forwards.is_empty());
    assert_eq!(open.settings.keepalive, Some(Interval::Off));
    assert_eq!(open.settings.keepalive_max, None);
    let notes: Vec<&str> = report.skipped.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(notes, ["open: ServerAliveCountMax", "open: LocalForward"]);
    assert!(report.skipped[1]
        .reason
        .as_deref()
        .unwrap()
        .contains("reachable from the network"));
}

/// Comments at the end of a line, quotes and times (#535), against what
/// `ssh -G -F <config> <name>` of OpenSSH 9.6p1 prints for the same lines,
/// written down here since other versions read some of them differently.
#[test]
fn comments_at_the_end_of_a_line_and_times_are_read_as_ssh_g_reads_them() {
    let (_temp, _root, ws) = workspace();
    let config = "\
Host gw # the office
    HostName 192.0.2.1 # its address

Host sw1 # core switch, room 4
    HostName 10.0.0.1\t# management
    Port 2222 #ssh
    User 'ops # one' # quoted
    LocalForward 8080 localhost:80 # web
    DynamicForward 1080 # socks
    ProxyJump gw # via the office
    ServerAliveInterval 1m # often
    ServerAliveCountMax 5 # times
    KexAlgorithms +diffie-hellman-group1-sha1 # old

Host sw#2 \"sw3\" 'sw4'
    User a#b
    ProxyJump gw# no space
    ServerAliveInterval 2h30m
    KexAlgorithms curve25519-sha256 # not +diffie-hellman-group1-sha1

Host later
    ServerAliveInterval none # the next one counts
    ServerAliveInterval 1M30

Host command
    ProxyCommand none # direct
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    let found: Vec<_> = preview
        .hosts
        .iter()
        .map(|entry| {
            let host = entry.host.as_ref().unwrap();
            let set = &host.settings;
            (
                entry.name.as_str(),
                host.address.as_str(),
                set.port,
                entry.username.as_deref(),
                set.jump_host.as_deref(),
                set.keepalive,
                set.legacy_crypto,
            )
        })
        .collect();
    let every = |seconds| Some(Interval::Seconds(seconds));
    let gw = Some("Empty/gw.yaml");
    assert_eq!(
        found,
        [
            ("gw", "192.0.2.1", None, None, None, None, None),
            (
                "sw1",
                "10.0.0.1",
                Some(2222),
                Some("ops # one"),
                gw,
                every(60),
                Some(true)
            ),
            ("sw#2", "sw#2", None, Some("a#b"), gw, every(9000), None),
            ("sw3", "sw3", None, Some("a#b"), gw, every(9000), None),
            ("sw4", "sw4", None, Some("a#b"), gw, every(9000), None),
            ("later", "later", None, None, None, every(90), None),
            ("command", "command", None, None, None, None, None),
        ]
    );
    let sw1 = &preview.hosts[1].host.as_ref().unwrap().settings;
    assert_eq!(sw1.keepalive_max, Some(5));
    let forwards: Vec<&str> = sw1.forwards.iter().map(|f| f.forward.as_str()).collect();
    assert_eq!(forwards, ["L 8080:localhost:80", "D 1080"]);
    // `ssh` takes the comment as part of the command, so that one is listed.
    assert_eq!(
        names(&preview.skipped),
        ["ProxyCommand", "command: ProxyCommand"]
    );
}

#[test]
fn a_time_ssh_or_the_app_refuses_is_listed() {
    let (_temp, _root, ws) = workspace();
    let config = "\
Host word
    ServerAliveInterval 5x
Host long
    ServerAliveInterval 1w
";
    let preview = import(config, "Empty").preview(&ws).unwrap();
    assert_eq!(
        names(&preview.skipped),
        ["word: ServerAliveInterval", "long: ServerAliveInterval"]
    );
    assert!(preview.hosts.iter().all(|entry| entry
        .host
        .as_ref()
        .unwrap()
        .settings
        .keepalive
        .is_none()));
}

#[test]
fn a_replaced_host_keeps_its_other_forwards() {
    let (_temp, _root, mut ws) = workspace();
    let config = "Host core-r1\n    DynamicForward 1080\n";
    let report = import(config, "Core")
        .run(&mut ws, &[id("Core/core-r1.yaml")])
        .unwrap();
    assert_eq!(names(&report.updated), ["core-r1"]);
    let host = ws.host(&id("Core/core-r1.yaml")).unwrap();
    assert!(host
        .settings
        .forwards
        .iter()
        .any(|f| f.name == "socks-1080"));
}

#[test]
fn a_user_with_no_key_is_left_to_set_up_unless_the_config_shows_the_agent() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "Host plain
    User admin
Host forwarded
    User fwd
    ForwardAgent yes
Host socket
    User sock
    IdentityAgent ~/.ssh/agent.sock
Host never
    User nev
    ForwardAgent yes
    IdentityAgent none
",
    )]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    let logins: Vec<_> = preview
        .proposed_profiles
        .iter()
        .map(|p| (p.username.as_str(), p.login.clone()))
        .collect();
    assert_eq!(
        logins,
        [
            ("admin", None),
            ("fwd", Some(ProfileLogin::Agent)),
            ("sock", Some(ProfileLogin::Agent)),
            ("nev", None),
        ]
    );
}

#[test]
fn a_profile_that_exists_under_the_name_is_never_overwritten() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "Host r1
    User admin
    IdentityFile ~/.ssh/new-key
",
    )]);
    let (_workspace_temp, _root, mut ws) = workspace();
    let store = MemoryStore::new();
    let first_key = dir.join("old-key");
    Profiles::new(&store, &ws)
        .save(
            None,
            &ProfileDraft {
                name: "lab".into(),
                username: "admin".into(),
                auth: AuthDraft::PrivateKey {
                    key_file: first_key.clone(),
                    passphrase: Some(String::new()),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let mut job = SshConfigImport::new(read_ssh(&dir), "Empty");
    job.existing_profiles = vec![ExistingProfile {
        name: "lab".into(),
        username: "admin".into(),
    }];
    job.profiles = vec![ProfileChoice {
        username: "admin".into(),
        name: "lab".into(),
        login: Some(ProfileLogin::KeyFile {
            path: dir.join("new-key").to_string_lossy().to_string(),
        }),
    }];
    let mut report = job.run(&mut ws, &[]).unwrap();
    report.create_profiles(&Profiles::new(&store, &ws));
    let stored = Profiles::new(&store, &ws).list().unwrap();
    let lab: Vec<_> = stored.iter().filter(|p| p.name == "lab").collect();
    assert_eq!(lab.len(), 1);
    assert_eq!(
        lab[0].auth,
        AuthSummary::PrivateKey {
            key_file: first_key,
            has_passphrase: false
        }
    );
}

#[test]
fn a_relative_identity_file_is_read_below_the_ssh_folder() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "Host r1
    User admin
    IdentityFile keys/r1
Host r2
    User ops
    IdentityFile /srv/keys/r2
",
    )]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    let key = |user: &str| {
        preview
            .proposed_profiles
            .iter()
            .find(|p| p.username == user)
            .and_then(|p| p.login.clone())
    };
    assert_eq!(
        key("admin"),
        Some(ProfileLogin::KeyFile {
            path: dir.join("keys").join("r1").to_string_lossy().to_string()
        })
    );
    assert_eq!(
        key("ops"),
        Some(ProfileLogin::KeyFile {
            path: "/srv/keys/r2".to_string()
        })
    );
    // With no .ssh folder known, a relative path is listed, not stored.
    let preview = import(
        "Host r1
    User admin
    IdentityFile keys/r1
",
        "Empty",
    )
    .preview(&ws)
    .unwrap();
    assert!(preview.skipped.iter().any(|e| e
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("relative path"))));
}

#[test]
fn an_include_in_a_match_block_is_listed_with_why_it_is_not_followed() {
    let (_temp, dir) = ssh_folder(&[
        (
            "config",
            "Host r1

Match host *.corp
    Include extra.conf
",
        ),
        (
            "extra.conf",
            "Host hidden
",
        ),
    ]);
    let (_workspace_temp, _root, ws) = workspace();
    let preview = SshConfigImport::new(read_ssh(&dir), "Empty")
        .preview(&ws)
        .unwrap();
    assert!(preview.hosts.iter().all(|h| h.name != "hidden"));
    let include = preview
        .skipped
        .iter()
        .find(|e| e.name == "Include")
        .expect("the Include is listed");
    assert_eq!(include.line, Some(4));
    assert!(include
        .reason
        .as_deref()
        .unwrap()
        .contains("an Include inside a Match block is not followed: the lines of a Match block are not applied"));
}

// --- What a file from somebody else may name and how much it may hold -----

#[test]
fn an_include_and_a_key_file_on_a_network_share_are_left_out() {
    let (_temp, dir) = ssh_folder(&[(
        "config",
        "Include \\\\server.invalid\\s\\x.conf\nInclude //server.invalid/s/*\nHost r1\n  \
         HostName 10.0.0.1\n  User ann\n  IdentityFile \\\\server.invalid\\keys\\id\n",
    )]);
    let (_workspace_temp, _root, workspace) = workspace();
    let import = SshConfigImport::new(read_ssh(&dir), "");
    let preview = import.preview(&workspace).unwrap();
    assert_eq!(preview.included.len(), 2);
    for include in &preview.included {
        let why = include.reason.as_deref().unwrap();
        assert!(why.contains("network share"), "{why}");
    }
    let key = preview
        .skipped
        .iter()
        .find(|e| e.name == "r1: IdentityFile");
    let why = key.unwrap().reason.as_deref().unwrap();
    assert!(why.contains("network share"), "{why}");
}

#[cfg(unix)]
#[test]
fn an_include_of_what_is_no_plain_file_is_not_read() {
    let (_temp, dir) = ssh_folder(&[("config", "Include /dev/zero\nHost r1\n")]);
    let (_workspace_temp, _root, workspace) = workspace();
    let import = SshConfigImport::new(read_ssh(&dir), "");
    let preview = import.preview(&workspace).unwrap();
    let why = preview.included[0].reason.as_deref().unwrap();
    assert!(why.contains("not a plain file"), "{why}");
    assert_eq!(preview.hosts.len(), 1);
}

#[test]
fn lines_that_apply_to_very_many_hosts_are_listed_up_to_a_number() {
    let names: String = (0..2_000).map(|n| format!(" r{n}")).collect();
    let config = format!(
        "User ann\n{}{}Host{names}\n",
        "IdentityFile x\n".repeat(1_000),
        (0..300)
            .map(|n| format!("DynamicForward {}\n", 2000 + n))
            .collect::<String>(),
    );
    let (_temp, _root, workspace) = workspace();
    let import = SshConfigImport::new(SshConfig::parse(&config), "");
    let preview = import.preview(&workspace).unwrap();
    assert_eq!(preview.hosts.len(), 2_000);
    assert!(preview.skipped.len() < 11_000, "{}", preview.skipped.len());
    let more = preview.skipped.iter().filter(|e| e.name == "More lines");
    assert_eq!(more.count(), 1);
    let host = preview.hosts[0].host.as_ref().unwrap();
    assert_eq!(host.settings.forwards.len(), 200);
}

#[test]
fn what_a_line_gives_to_many_hosts_has_a_limit() {
    let many: String = (0..150_000).map(|n| format!(" r{n}")).collect();
    let path = "x".repeat(4_000);
    let (_temp, _root, workspace) = workspace();
    let config = format!("User ann\nIdentityFile /{path}\nHost{many}\n");
    let refused = SshConfigImport::new(SshConfig::parse(&config), "")
        .preview(&workspace)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("more than 256 MB"), "{refused}");

    // A value of any length is named by its start.
    let names: String = (0..300).map(|n| format!(" r{n}")).collect();
    let long = "1".repeat(1_000_000);
    let hops = vec!["gw"; 33].join(",");
    for (line, reason) in [
        (format!("Port {long}"), "is not a port"),
        (format!("HostName {long}"), "longer than"),
        (format!("ProxyJump {long}%"), "longer than"),
        (format!("ProxyJump {hops}"), "more than 32 hosts"),
    ] {
        let config = SshConfig::parse(&format!("{line}\nHost{names}\n"));
        let preview = SshConfigImport::new(config, "")
            .preview(&workspace)
            .unwrap();
        let failed = preview.hosts.iter().filter_map(|host| match &host.outcome {
            PreviewOutcome::Fail { reason } => Some(reason.clone()),
            _ => None,
        });
        let listed = preview
            .skipped
            .iter()
            .filter_map(|entry| entry.reason.clone());
        let reasons: Vec<String> = failed.chain(listed).collect();
        assert_eq!(reasons.len(), 300);
        assert!(reasons[0].contains(reason), "{}", reasons[0]);
        assert!(reasons.iter().all(|reason| reason.len() < 1_000));
        assert!(preview.skipped.iter().all(|entry| entry.name.len() < 1_000));
    }
}

#[test]
fn a_long_host_line_is_named_by_its_start_for_each_name_it_leaves_out() {
    let temp = TempDir::new().unwrap();
    let ssh = temp.path().join(".ssh");
    fs::create_dir(&ssh).unwrap();
    let names = |start: &str| -> String { (0..20_000).map(|n| format!(" {start}{n}")).collect() };
    fs::write(
        ssh.join("config"),
        format!("Host{}\nInclude more\n", names("a")),
    )
    .unwrap();
    fs::write(ssh.join("more"), format!("Host{}\n", names("b"))).unwrap();
    let (_temp, _root, workspace) = workspace();
    let config = SshConfig::read_in(&ssh.join("config"), &ssh).unwrap();
    let preview = SshConfigImport::new(config, "")
        .preview(&workspace)
        .unwrap();
    assert_eq!(preview.hosts.len(), 20_000);
    let reason = preview.skipped[0].reason.as_deref().unwrap();
    assert!(reason.contains("inside Host a0 a1 a2 "), "{reason}");
    assert!(reason.contains("which b0 is not"), "{reason}");
    let long = |entry: &&ReportEntry| entry.reason.as_ref().is_some_and(|r| r.len() > 1_000);
    assert_eq!(preview.skipped.iter().filter(long).count(), 0);
    assert_eq!(preview.skipped.len(), 10_001);
}

#[test]
fn the_files_of_a_config_hold_so_much_in_all() {
    let temp = TempDir::new().unwrap();
    let ssh = temp.path().join(".ssh");
    fs::create_dir(&ssh).unwrap();
    fs::write(
        ssh.join("config"),
        format!("Include{}\n", " big".repeat(30)),
    )
    .unwrap();
    let comment = format!("# {}\n", "x".repeat(4_000_000));
    fs::write(ssh.join("big"), comment).unwrap();
    let config = SshConfig::read_in(&ssh.join("config"), &ssh).unwrap();
    let (_temp, _root, workspace) = workspace();
    let preview = SshConfigImport::new(config, "")
        .preview(&workspace)
        .unwrap();
    let read = preview.included.iter().filter(|e| e.reason.is_none());
    assert_eq!(read.count(), 16);
    let refused = preview.included[29].reason.as_deref().unwrap();
    assert!(refused.contains("more than 64 MB in all"), "{refused}");
}

#[test]
fn very_many_hosts_with_very_many_wildcards_are_refused_at_once() {
    let names: String = (0..50_000).map(|n| format!(" r{n}")).collect();
    let (_temp, _root, workspace) = workspace();
    let started = Instant::now();
    for more in [
        "Host *x\n".repeat(50_000),
        format!("Host{names}{}\n", " !*x".repeat(50_000)),
        format!("Host *\n{}", "LogLevel INFO\n".repeat(50_000)),
    ] {
        let config = SshConfig::parse(&format!("Host{names}\n{more}"));
        let refused = SshConfigImport::new(config, "").preview(&workspace);
        let refused = refused.unwrap_err();
        assert!(
            matches!(refused, SshConfigImportError::TooLong),
            "{refused}"
        );
    }
    let lines = "x\n".repeat(3_000_000);
    let refused = SshConfigImport::new(SshConfig::parse(&lines), "").preview(&workspace);
    let refused = refused.unwrap_err();
    assert!(
        matches!(refused, SshConfigImportError::TooMuch(_)),
        "{refused}"
    );
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn very_many_ways_to_write_one_hop_are_told_apart_at_once() {
    let user = |n: usize| -> String {
        let letter = |(at, c): (usize, char)| match n >> at & 1 {
            1 => c.to_ascii_uppercase(),
            _ => c,
        };
        "administratorofall".char_indices().map(letter).collect()
    };
    let hosts: String = (0..30_000)
        .map(|n| format!("Host r{n}\nProxyJump {}@gw\n", user(n)))
        .collect();
    let (_temp, _root, workspace) = workspace();
    let started = Instant::now();
    let preview = SshConfigImport::new(SshConfig::parse(&hosts), "")
        .preview(&workspace)
        .unwrap();
    assert_eq!(preview.hosts.len(), 60_000);
    assert_eq!(
        preview.hosts[59_999].name,
        format!("{}@gw-29999", user(29_999))
    );
    assert!(started.elapsed() < Duration::from_secs(60));
}
