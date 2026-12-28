//! Every approval kept on this computer is listed, whichever file it is
//! in, with what it covers and when it was given, and one or all of them
//! are taken back (#211). That a session asks again once its approval is
//! taken back is in the tests of each question (`agent_forwarding.rs`,
//! `workspace_forwards.rs`, `proxy_command.rs`, `keepalive_anti_idle.rs`,
//! `break_sequence.rs`).

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use enodix_core::app_state::{AppState, KnownWorkspace};
use enodix_core::approvals::{
    ApprovalKind, ApprovalList, ApprovalNames, Approvals, ArgumentFile, CaFileKey, GitFolderKey,
    KeptApproval, KeptApprovals, LogFolderKey, LoginBackupKey, ProxyCommandKey, RetentionKey,
    RetentionKind, TakeBackError, FILE_NAME,
};
use enodix_core::job::{self, JobOptions, JobStep, JobTarget, StartError};
use enodix_core::platform::{built_in_platform, PlatformDefinition};
use enodix_core::session::{
    AgentApprovals, AgentForwardingKey, AntiIdleText, RemoteForwardApprovals, RemoteForwardKey,
    X11Approvals,
};
use enodix_core::steps::{Answer, Step, Steps};
use enodix_core::workspace::{SavedJob, Snippet, Workspace};
use serde_json::{json, Value};
use support::jobs::{folder, host, snippet, Lab};
use support::TestSshServer;
use tempfile::TempDir;

const AGENT_FILE: &str = "agent_forwarding.json";
const FORWARDS_FILE: &str = "remote_forwards.json";

/// A definition a workspace could add.
fn definition(name: &str) -> PlatformDefinition {
    let mut definition = built_in_platform("eos").unwrap().definition();
    definition.name = name.into();
    definition.other_names = Vec::new();
    definition
}

fn backup_of(host: &str) -> LoginBackupKey {
    LoginBackupKey {
        workspace: "w1".into(),
        host: host.into(),
        address: "10.0.0.1".into(),
        port: 2222,
        profile: Some("lab".into()),
    }
}

fn git_folder() -> GitFolderKey {
    GitFolderKey {
        folder: "/srv/work/configs".into(),
        repository: "/srv/work".into(),
    }
}

fn proxy() -> ProxyCommandKey {
    ProxyCommandKey {
        program: r"C:\tools\relay.exe".into(),
        sha256: "SHA256:AA:BB".into(),
        args: vec!["-W".into(), "%h:%p".into(), "two words".into()],
        files: vec![ArgumentFile {
            path: r"C:\tools\relay.conf".into(),
            sha256: "SHA256:CC:DD".into(),
        }],
    }
}

fn agent_to(host: &str) -> AgentForwardingKey {
    AgentForwardingKey {
        workspace: "w1".into(),
        folder: PathBuf::from("/srv/lab"),
        host: host.into(),
        address: "10.0.0.2".into(),
        port: 22,
        through: Vec::new(),
    }
}

fn forward(spec: &str) -> RemoteForwardKey {
    RemoteForwardKey {
        workspace: "w1".into(),
        folder: PathBuf::from("/srv/lab"),
        host: "r1.yaml".into(),
        address: "10.0.0.3".into(),
        port: 22,
        forward: spec.into(),
        to_addresses: Vec::new(),
        through: vec!["10.0.0.1:22".into()],
    }
}

/// One approval of every kind, given as the app gives them.
fn give_every_kind(data: &Path) {
    let approvals = Approvals::in_data_folder(data);
    approvals.approve_platform(&definition("mine")).unwrap();
    approvals
        .approve_login_backup(backup_of("r1.yaml"))
        .unwrap();
    approvals
        .approve_log_folder(LogFolderKey {
            workspace: "w1".into(),
            path: "/srv/logs".into(),
        })
        .unwrap();
    approvals
        .approve_ca_file(CaFileKey {
            path: "/srv/ca.pem".into(),
            sha256: "SHA256:EE:FF".into(),
        })
        .unwrap();
    approvals.approve_proxy_command(proxy()).unwrap();
    approvals.approve_anti_idle_text("show clock").unwrap();
    approvals.approve_break_sequence("~b").unwrap();
    approvals
        .approve_retention(RetentionKey {
            workspace: "w1".into(),
            host: "r1.yaml".into(),
            kind: RetentionKind::BackupVersions,
            value: 5,
        })
        .unwrap();
    let folder = TempDir::new().unwrap();
    let image = folder.path().join("ios.bin").display().to_string();
    let send = SavedJob::new(
        "Images",
        JobStep::SendFile {
            file: image,
            destination: "flash:".into(),
            overwrite: true,
        },
        JobTarget::Folder {
            path: String::new(),
        },
    );
    let mut workspace = Workspace::open(folder.path()).unwrap();
    approvals.save_job(&mut workspace, None, &send).unwrap();
    approvals.approve_git_folder(git_folder()).unwrap();
    workspace
        .save_snippet(None, &Snippet::new("Ping", "ping 10.0.0.1"))
        .unwrap();
    let asked = approvals
        .local_snippet_question(&workspace, "Ping")
        .unwrap();
    approvals
        .approve_local_snippet(&workspace, "Ping", &asked.digest)
        .unwrap();
    AgentApprovals::in_data_folder(data)
        .remember(agent_to("r1.yaml"))
        .unwrap();
    X11Approvals::in_data_folder(data)
        .remember(agent_to("r1.yaml"))
        .unwrap();
    let forwards = RemoteForwardApprovals::in_data_folder(data);
    forwards.remember(forward("L 8080:db:5432")).unwrap();
}

fn list(data: &Path) -> ApprovalList {
    KeptApprovals::in_data_folder(data).list(&ApprovalNames::default())
}

fn one(list: &ApprovalList, kind: ApprovalKind) -> &KeptApproval {
    let found: Vec<_> = list.approvals.iter().filter(|a| a.kind == kind).collect();
    assert_eq!(found.len(), 1, "{kind:?}: {list:#?}");
    found[0]
}

/// What `approval` covers under `label`.
fn values<'a>(approval: &'a KeptApproval, label: &str) -> Vec<&'a str> {
    approval
        .covers
        .iter()
        .filter(|covered| covered.label == label)
        .map(|covered| covered.value.as_str())
        .collect()
}

fn json_of(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn nothing_is_listed_and_no_file_made_where_nothing_was_approved() {
    let data = TempDir::new().unwrap();
    assert_eq!(list(data.path()), ApprovalList::default());
    assert_eq!(fs::read_dir(data.path()).unwrap().count(), 0);
}

#[test]
fn every_kind_is_listed_with_what_it_covers_and_when_it_was_given() {
    let data = TempDir::new().unwrap();
    let before = Utc::now().timestamp();
    give_every_kind(data.path());
    let after = Utc::now().timestamp();

    let list = list(data.path());
    assert_eq!(list.unreadable, []);
    assert_eq!(list.unknown, []);
    let kinds: Vec<_> = list.approvals.iter().map(|a| a.kind).collect();
    assert_eq!(kinds, ApprovalKind::ALL);
    for approval in &list.approvals {
        let given = approval.given.as_deref().expect("a date");
        let given = DateTime::parse_from_rfc3339(given).unwrap().timestamp();
        assert!((before..=after).contains(&given), "{approval:?}");
        assert_eq!(approval.note, None, "{approval:?}");
        assert!(!approval.allows.is_empty());
    }

    let platform = one(&list, ApprovalKind::Platform);
    assert_eq!(values(platform, "Platform"), ["mine"]);
    assert_eq!(
        values(platform, "Definition (SHA-256)"),
        [definition("mine").digest()]
    );
    // All that the definition decides once approved, not only for jobs.
    for part in [
        "Jobs and backups on login",
        "telnet and serial",
        "username, password and enable secret",
        "checks an upload",
        "file jobs",
    ] {
        assert!(platform.allows.contains(part), "{}", platform.allows);
    }
    let backup = one(&list, ApprovalKind::LoginBackup);
    assert_eq!(values(backup, "Host"), ["r1.yaml"]);
    assert_eq!(values(backup, "Address"), ["10.0.0.1 port 2222"]);
    assert_eq!(values(backup, "Credential profile"), ["lab"]);
    // No list of workspaces here: the id is all there is to say.
    assert!(values(backup, "Workspace")[0].contains("id w1"));
    let job = one(&list, ApprovalKind::FileJob);
    assert!(values(job, "File on this computer")[0].ends_with("ios.bin"));
    assert_eq!(values(job, "Folder on the devices"), ["flash:"]);
    assert_eq!(values(job, "Hosts"), ["every host of the workspace"]);
    assert_eq!(values(job, "Files already there"), ["are replaced"]);
    let folder = one(&list, ApprovalKind::LogFolder);
    assert_eq!(values(folder, "Folder"), ["/srv/logs"]);
    let ca = one(&list, ApprovalKind::CaFile);
    assert_eq!(values(ca, "File"), ["/srv/ca.pem"]);
    assert_eq!(values(ca, "Its contents"), ["SHA256:EE:FF"]);
    let command = one(&list, ApprovalKind::ProxyCommand);
    assert_eq!(values(command, "Program"), [r"C:\tools\relay.exe"]);
    assert_eq!(values(command, "Its contents"), ["SHA256:AA:BB"]);
    assert_eq!(values(command, "Argument"), ["-W", "%h:%p", "two words"]);
    assert_eq!(
        values(command, "File it names"),
        [r"C:\tools\relay.conf, SHA256:CC:DD"]
    );
    let text = one(&list, ApprovalKind::AntiIdleText);
    assert_eq!(values(text, "Text"), ["show clock"]);
    let sequence = one(&list, ApprovalKind::BreakSequence);
    assert_eq!(values(sequence, "Text"), ["~b"]);
    assert!(
        sequence.allows.contains("Send break"),
        "{}",
        sequence.allows
    );
    let retention = one(&list, ApprovalKind::Retention);
    assert_eq!(
        values(retention, "Setting"),
        ["backup_keep_versions of 5 or more versions"]
    );
    let commits = one(&list, ApprovalKind::GitFolder);
    assert_eq!(values(commits, "Folder"), ["/srv/work/configs"]);
    assert_eq!(values(commits, "Repository"), ["/srv/work"]);
    let agent = one(&list, ApprovalKind::AgentForwarding);
    assert_eq!(values(agent, "Address"), ["10.0.0.2 port 22"]);
    assert_eq!(
        values(agent, "Open from"),
        [PathBuf::from("/srv/lab").display().to_string()]
    );
    let x11 = one(&list, ApprovalKind::X11Forwarding);
    assert_eq!(values(x11, "Address"), ["10.0.0.2 port 22"]);
    assert!(x11.allows.contains("what you copy"), "{}", x11.allows);
    let opened = one(&list, ApprovalKind::PortForward);
    assert_eq!(values(opened, "Forward"), ["L 8080:db:5432"]);
    assert_eq!(values(opened, "Through"), ["10.0.0.1:22"]);
    assert!(
        opened.allows.contains("127.0.0.1:8080") && opened.allows.contains("db:5432"),
        "{}",
        opened.allows
    );
}

/// The three kinds of forward are kept in one list: each says who listens
/// and what is reached.
#[test]
fn each_kind_of_forward_says_who_listens_and_what_it_reaches() {
    let data = TempDir::new().unwrap();
    let forwards = RemoteForwardApprovals::in_data_folder(data.path());
    for spec in ["L 8080:db:5432", "D 1080", "R *:0:10.9.9.9:80"] {
        forwards
            .remember(RemoteForwardKey {
                to_addresses: if spec.starts_with('R') {
                    vec!["10.9.9.9".into()]
                } else {
                    Vec::new()
                },
                ..forward(spec)
            })
            .unwrap();
    }
    let list = list(data.path());
    let allows = |spec: &str| {
        let found = list
            .approvals
            .iter()
            .find(|a| values(a, "Forward") == [spec]);
        found.expect(spec).allows.clone()
    };
    assert!(allows("L 8080:db:5432").contains("this computer listens on 127.0.0.1:8080"));
    assert!(allows("D 1080").contains("SOCKS proxy with no login"));
    let remote = allows("R *:0:10.9.9.9:80");
    assert!(
        remote.contains("the device listens on every address, on a free port")
            && remote.contains("10.9.9.9:80 from this computer"),
        "{remote}"
    );
}

/// A workspace is named by its folder where this computer knows it, and a
/// definition says whether the open workspace has it now.
#[test]
fn workspaces_are_named_and_a_definition_says_if_the_open_workspace_has_it() {
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    let root = temp.path().join("campus");
    let mut workspace = Workspace::create(&root).unwrap();
    let id = workspace.ensure_id().unwrap().to_owned();
    workspace.save_platform(None, &definition("mine")).unwrap();
    let mut state = AppState::load(&data);
    state.remember(&root);
    let known: Vec<KnownWorkspace> = state.known_workspaces(None);

    let approvals = Approvals::in_data_folder(&data);
    let saved = workspace.platform("mine").unwrap().clone();
    approvals.approve_platform(&saved).unwrap();
    let mut older = saved.clone();
    older.show_config = Some("show startup-config".into());
    approvals.approve_platform(&older).unwrap();
    approvals.approve_platform(&definition("gone")).unwrap();
    approvals
        .approve_login_backup(LoginBackupKey {
            workspace: id,
            ..backup_of("r1.yaml")
        })
        .unwrap();

    let names = ApprovalNames::of_workspaces(&known).with_open(&workspace);
    let list = KeptApprovals::in_data_folder(&data).list(&names);
    let named = values(one(&list, ApprovalKind::LoginBackup), "Workspace")[0].to_owned();
    assert!(named.starts_with("campus ("), "{named}");
    let open = |digest: String| {
        let approval = list
            .approvals
            .iter()
            .find(|a| values(a, "Definition (SHA-256)") == [digest.as_str()])
            .unwrap();
        values(approval, "Open workspace").join("")
    };
    assert_eq!(open(saved.digest()), "has this very definition now");
    assert!(open(older.digest()).contains("another definition of this name"));
    assert_eq!(open(definition("gone").digest()), "");
}

/// An approval of a workspace on the list whose folder is not there now (an
/// unplugged drive) or whose id cannot be read is not said to be of none.
#[test]
fn an_approval_of_a_workspace_that_cannot_be_read_now_is_not_said_to_be_unknown() {
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    let state_with = |roots: &[&str]| {
        let mut state = AppState::load(&data);
        for root in roots {
            state.remember(&temp.path().join(root));
        }
        state.known_workspaces(None)
    };
    Workspace::create(temp.path().join("here"))
        .unwrap()
        .ensure_id()
        .unwrap();
    Approvals::in_data_folder(&data)
        .approve_login_backup(backup_of("r1.yaml"))
        .unwrap();
    let named = |known: &[KnownWorkspace]| {
        let list = KeptApprovals::in_data_folder(&data).list(&ApprovalNames::of_workspaces(known));
        values(one(&list, ApprovalKind::LoginBackup), "Workspace")[0].to_owned()
    };
    // Every one on the list was read, and none has the id now. A folder
    // without one may have had it (a share not mounted, a branch without
    // the file), so the approval is not said to be of none of them.
    fs::create_dir_all(temp.path().join("new")).unwrap();
    let no_id = temp.path().join("no-id");
    fs::create_dir_all(&no_id).unwrap();
    fs::write(no_id.join("_workspace.yaml"), "log_folder: logs\n").unwrap();
    let text = named(&state_with(&["here", "new", "no-id"]));
    assert!(
        text.contains("none of the workspaces on this computer's list has this id now"),
        "{text}"
    );

    let bare = temp.path().join("damaged");
    fs::create_dir_all(&bare).unwrap();
    fs::write(bare.join("_workspace.yaml"), "id: [\n").unwrap();
    let text = named(&state_with(&[
        "here",
        "new",
        "no-id",
        "unplugged",
        "damaged",
    ]));
    assert!(!text.contains("on this computer's list"), "{text}");
    assert!(text.contains("id w1"), "{text}");
    assert!(text.contains("unplugged (") && text.contains("damaged ("));
    for readable in ["here (", "new (", "no-id ("] {
        assert!(!text.contains(readable), "{text}");
    }
}

/// The files as earlier versions wrote them: no dates, and keys that have
/// since grown. They still count, and nothing is invented about them.
#[test]
fn approvals_of_earlier_versions_say_their_date_is_unknown_and_still_count() {
    let data = TempDir::new().unwrap();
    let mine = definition("mine");
    fs::write(
        data.path().join(FILE_NAME),
        json!({
            "platforms": [{ "digest": mine.digest(), "name": "mine" }],
            "loginBackups": [{ "workspace": "w1", "host": "r1.yaml" }],
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        data.path().join(AGENT_FILE),
        json!({ "always": [
            { "workspace": "w1", "host": "r1.yaml", "address": "10.0.0.2", "port": 22 },
        ] })
        .to_string(),
    )
    .unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    assert!(approvals.platform_approved(&mine.digest()));

    let before = list(data.path());
    assert_eq!(before.approvals.len(), 3);
    assert!(before.approvals.iter().all(|a| a.given.is_none()));
    assert_eq!(one(&before, ApprovalKind::Platform).note, None);
    // Kept before the address, or the folder, was part of the key: they
    // cover nothing, and that is said.
    for kind in [ApprovalKind::LoginBackup, ApprovalKind::AgentForwarding] {
        let note = one(&before, kind).note.expect("a note");
        assert!(note.contains("covers nothing any more"), "{note}");
    }

    // One given now has a date; the earlier ones still have none.
    approvals.approve_platform(&definition("other")).unwrap();
    let after = list(data.path());
    let platforms: Vec<_> = after
        .approvals
        .iter()
        .filter(|a| a.kind == ApprovalKind::Platform)
        .map(|a| (values(a, "Platform")[0], a.given.is_some()))
        .collect();
    assert_eq!(platforms, [("other", true), ("mine", false)]);
}

/// What an earlier version reads of an entry given now: the fields it
/// knows, unchanged, beside one it ignores.
#[test]
fn an_entry_given_now_holds_what_earlier_versions_read_and_a_date() {
    let data = TempDir::new().unwrap();
    give_every_kind(data.path());
    let approvals = json_of(&data.path().join(FILE_NAME));
    let mut backup = approvals["loginBackups"][0].clone();
    assert!(backup.as_object_mut().unwrap().remove("given").is_some());
    assert_eq!(
        backup,
        json!({
            "workspace": "w1", "host": "r1.yaml", "address": "10.0.0.1",
            "port": 2222, "profile": "lab",
        })
    );
    let mut forward = json_of(&data.path().join(FORWARDS_FILE))["always"][0].clone();
    assert!(forward.as_object_mut().unwrap().remove("given").is_some());
    assert_eq!(forward["forward"], "L 8080:db:5432");
    assert_eq!(forward["through"], json!(["10.0.0.1:22"]));
    assert_eq!(forward.as_object().unwrap().len(), 8);
}

/// A file a newer version wrote: its fields and its own kinds survive an
/// approval given and one taken back here, and what this version cannot
/// show is said to be there.
#[test]
fn what_a_newer_version_wrote_is_kept_and_said() {
    let data = TempDir::new().unwrap();
    let file = data.path().join(FILE_NAME);
    let mine = definition("mine");
    let platform = json!({
        "digest": mine.digest(), "name": "mine", "given": "2030-01-02T03:04:05Z", "by": "sam",
    });
    let mut command = serde_json::to_value(proxy()).unwrap();
    command["files"][0]["signedBy"] = json!("someone");
    fs::write(
        &file,
        json!({
            "platforms": [platform],
            "proxyCommands": [command],
            "containers": [{ "image": "relay" }],
            "format": 7,
        })
        .to_string(),
    )
    .unwrap();

    let approvals = Approvals::in_data_folder(data.path());
    approvals
        .approve_login_backup(backup_of("r1.yaml"))
        .unwrap();
    let kept = KeptApprovals::in_data_folder(data.path());
    let listed = list(data.path());
    let backup = one(&listed, ApprovalKind::LoginBackup).id.clone();
    kept.take_back(ApprovalKind::LoginBackup, &backup).unwrap();

    let now = json_of(&file);
    assert_eq!(now["platforms"], json!([platform]));
    assert_eq!(now["proxyCommands"], json!([command]));
    assert_eq!(now["containers"], json!([{ "image": "relay" }]));
    assert_eq!(now["format"], 7);

    assert_eq!(listed.unknown.len(), 1);
    assert_eq!(listed.unknown[0].file, file.display().to_string());
    assert_eq!(listed.unknown[0].names, ["containers", "format"]);
    // Taking all back takes what is shown.
    let taken = kept.take_back_all();
    assert_eq!((taken.taken, taken.failed.len()), (2, 0));
    let now = json_of(&file);
    assert_eq!(now["platforms"], json!([]));
    assert_eq!(now["containers"], json!([{ "image": "relay" }]));
    assert_eq!(now["format"], 7);
}

#[test]
fn taking_one_back_takes_the_one_shown_wherever_it_is_now() {
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    for host in ["r1.yaml", "r2.yaml", "r3.yaml"] {
        approvals.approve_login_backup(backup_of(host)).unwrap();
    }
    let shown = list(data.path());
    let id = |host: &str| {
        let found = shown
            .approvals
            .iter()
            .find(|a| values(a, "Host") == [host])
            .unwrap();
        found.id.clone()
    };
    let kept = KeptApprovals::in_data_folder(data.path());

    // The first goes, so the second is now where the first was.
    kept.take_back(ApprovalKind::LoginBackup, &id("r1.yaml"))
        .unwrap();
    kept.take_back(ApprovalKind::LoginBackup, &id("r2.yaml"))
        .unwrap();
    // Counted at once by a handle that was there before.
    assert!(!approvals.login_backup_approved(&backup_of("r1.yaml")));
    assert!(!approvals.login_backup_approved(&backup_of("r2.yaml")));
    assert!(approvals.login_backup_approved(&backup_of("r3.yaml")));

    // Taken back already: said, and nothing else goes in its place.
    let again = kept.take_back(ApprovalKind::LoginBackup, &id("r2.yaml"));
    assert!(matches!(again, Err(TakeBackError::NotKept)), "{again:?}");
    // The same id under another kind names nothing.
    let other = kept.take_back(ApprovalKind::Retention, &id("r3.yaml"));
    assert!(matches!(other, Err(TakeBackError::NotKept)), "{other:?}");
    assert!(approvals.login_backup_approved(&backup_of("r3.yaml")));
}

#[test]
fn each_kind_taken_back_is_no_longer_approved() {
    let data = TempDir::new().unwrap();
    give_every_kind(data.path());
    let kept = KeptApprovals::in_data_folder(data.path());
    for approval in list(data.path()).approvals {
        kept.take_back(approval.kind, &approval.id).unwrap();
        let left = list(data.path());
        assert!(
            left.approvals.iter().all(|a| a.kind != approval.kind),
            "{left:?}"
        );
    }
    let approvals = Approvals::in_data_folder(data.path());
    assert!(!approvals.platform_approved(&definition("mine").digest()));
    assert!(!approvals.login_backup_approved(&backup_of("r1.yaml")));
    assert!(!approvals.proxy_command_approved(&proxy()));
    let digest = |text: &str| AntiIdleText::new(text).digest();
    assert!(!approvals.anti_idle_text_approved(&digest("show clock")));
    assert!(!approvals.break_sequence_approved(&digest("~b")));
    assert!(!approvals.git_folder_approved(&git_folder()));
    assert!(!approvals.retention_approved(Some("w1"), "r1.yaml", RetentionKind::BackupVersions, 5));
    assert!(!AgentApprovals::in_data_folder(data.path()).approved(&agent_to("r1.yaml")));
    assert!(
        !RemoteForwardApprovals::in_data_folder(data.path()).approved(&forward("L 8080:db:5432"))
    );
}

/// The very same thing kept twice (a file put together by hand) is one row,
/// and taking it back leaves neither.
#[test]
fn an_approval_kept_twice_is_one_and_both_go() {
    let data = TempDir::new().unwrap();
    let mine = definition("mine");
    fs::write(
        data.path().join(FILE_NAME),
        json!({ "platforms": [
            { "digest": mine.digest(), "name": "mine" },
            { "name": "mine", "digest": mine.digest(), "given": "2026-01-02T03:04:05Z" },
        ] })
        .to_string(),
    )
    .unwrap();
    let listed = list(data.path());
    let platform = one(&listed, ApprovalKind::Platform);
    assert_eq!(platform.given.as_deref(), Some("2026-01-02T03:04:05Z"));
    KeptApprovals::in_data_folder(data.path())
        .take_back(ApprovalKind::Platform, &platform.id)
        .unwrap();
    assert!(!Approvals::in_data_folder(data.path()).platform_approved(&mine.digest()));
}

#[test]
fn taking_all_back_empties_every_file() {
    let data = TempDir::new().unwrap();
    give_every_kind(data.path());
    let taken = KeptApprovals::in_data_folder(data.path()).take_back_all();
    let every = ApprovalKind::ALL.len();
    assert_eq!((taken.taken, taken.failed.len()), (every, 0));
    assert_eq!(list(data.path()).approvals, []);
    assert!(
        !RemoteForwardApprovals::in_data_folder(data.path()).approved(&forward("L 8080:db:5432"))
    );
    // Again: nothing to take, nothing wrong.
    let taken = KeptApprovals::in_data_folder(data.path()).take_back_all();
    assert_eq!((taken.taken, taken.failed.len()), (0, 0));
}

/// A file that cannot be read, whole or in one entry, is said to be, holds
/// no approval, and is never written over; the other files are listed and
/// emptied all the same.
#[test]
fn an_unreadable_file_is_said_and_left_as_it_is() {
    for bad in ["not json", r#"{ "always": [{ "workspace": 7 }] }"#] {
        let data = TempDir::new().unwrap();
        give_every_kind(data.path());
        let file = data.path().join(AGENT_FILE);
        fs::write(&file, bad).unwrap();

        let listed = list(data.path());
        let others = ApprovalKind::ALL.len() - 1;
        assert_eq!(listed.approvals.len(), others);
        assert_eq!(listed.unreadable.len(), 1);
        assert_eq!(listed.unreadable[0].file, file.display().to_string());
        assert!(!listed.unreadable[0].reason.is_empty());

        let kept = KeptApprovals::in_data_folder(data.path());
        match kept.take_back(ApprovalKind::AgentForwarding, "0") {
            Err(TakeBackError::File { file: said, .. }) => {
                assert_eq!(said, file.display().to_string());
            }
            other => panic!("{other:?}"),
        }
        let taken = kept.take_back_all();
        assert_eq!(taken.taken, others);
        assert_eq!(taken.failed.len(), 1);
        assert_eq!(taken.failed[0].file, file.display().to_string());
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
        assert_eq!(list(data.path()).approvals, []);
    }
}

/// Text a workspace wrote is shown inertly: what shows as nothing, turns
/// the text around or drives a terminal is written out.
#[test]
fn hidden_characters_are_written_out() {
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    approvals
        .approve_login_backup(LoginBackupKey {
            workspace: "w\u{202E}1".into(),
            address: "10.0.0.1\u{200B}".into(),
            profile: Some("a\u{1b}[31mb\nc".into()),
            ..backup_of("r\u{2066}1.yaml")
        })
        .unwrap();
    let listed = list(data.path());
    let backup = one(&listed, ApprovalKind::LoginBackup);
    assert_eq!(values(backup, "Host"), [r"r\u{2066}1.yaml"]);
    assert_eq!(values(backup, "Address"), [r"10.0.0.1\u{200B} port 2222"]);
    assert_eq!(
        values(backup, "Credential profile"),
        [r"a\u{001B}[31mb\u{000A}c"]
    );
    assert!(values(backup, "Workspace")[0].contains(r"w\u{202E}1"));
}

/// An anti-idle text counts by its hash, and so does a break sequence: a
/// text beside another one's hash is not what was approved.
#[test]
fn a_typed_text_that_is_not_its_hashs_is_said() {
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    approvals.approve_anti_idle_text("show clock").unwrap();
    approvals.approve_break_sequence("show clock").unwrap();
    let file = data.path().join(FILE_NAME);
    let changed = fs::read_to_string(&file)
        .unwrap()
        .replace("show clock", "harmless");
    fs::write(&file, changed).unwrap();
    let listed = list(data.path());
    for kind in [ApprovalKind::AntiIdleText, ApprovalKind::BreakSequence] {
        let note = one(&listed, kind).note.unwrap();
        assert!(note.contains("not the one the hash is of"), "{note}");
    }
}

/// Two copies of the app (two handles) giving and taking back approvals at
/// the same moment take turns: none taken back returns, none given is lost.
#[test]
fn approvals_given_and_taken_back_at_the_same_moment_do_not_undo_each_other() {
    const EACH: usize = 25;
    let data = TempDir::new().unwrap();
    let path = data.path();
    let first = Approvals::in_data_folder(path);
    for n in 0..EACH {
        first
            .approve_login_backup(backup_of(&format!("old{n}.yaml")))
            .unwrap();
    }
    let ids: Vec<String> = list(path).approvals.into_iter().map(|a| a.id).collect();
    std::thread::scope(|scope| {
        for lane in 0..2 {
            scope.spawn(move || {
                let approvals = Approvals::in_data_folder(path);
                for n in 0..EACH {
                    approvals
                        .approve_login_backup(backup_of(&format!("new{lane}-{n}.yaml")))
                        .unwrap();
                }
            });
        }
        scope.spawn(|| {
            let kept = KeptApprovals::in_data_folder(path);
            for id in &ids {
                kept.take_back(ApprovalKind::LoginBackup, id).unwrap();
            }
        });
    });
    let left: BTreeSet<String> = list(path)
        .approvals
        .iter()
        .map(|a| values(a, "Host")[0].to_owned())
        .collect();
    let new: BTreeSet<String> = (0..2)
        .flat_map(|lane| (0..EACH).map(move |n| format!("new{lane}-{n}.yaml")))
        .collect();
    assert_eq!(left, new);
}

/// Another copy of the app hangs while it saves an approval: a save here
/// gives up soon, with why, and what is approved is looked up at once
/// meanwhile, also through the handle whose save waits.
#[test]
fn a_save_that_hangs_in_another_copy_holds_nothing_up_for_long() {
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    let mine = definition("mine");
    approvals.approve_platform(&mine).unwrap();
    let hung = fs::File::options()
        .write(true)
        .open(data.path().join(format!("{FILE_NAME}.lock")))
        .unwrap();
    hung.lock().unwrap();

    let started = Instant::now();
    let saving = std::thread::spawn({
        let approvals = approvals.clone();
        move || approvals.approve_platform(&definition("other"))
    });
    std::thread::sleep(Duration::from_millis(200));
    let asked = Instant::now();
    assert!(approvals.platform_approved(&mine.digest()));
    let waited = asked.elapsed();
    assert!(!saving.is_finished(), "the save did not wait");
    let error = saving.join().unwrap().unwrap_err();
    let gave_up = started.elapsed();
    assert!(waited < Duration::from_secs(1), "looked up in {waited:?}");
    assert!(gave_up < Duration::from_secs(10), "gave up in {gave_up:?}");
    assert!(
        error.to_string().contains("could not get the lock"),
        "{error}"
    );

    hung.unlock().unwrap();
    approvals.approve_platform(&definition("other")).unwrap();
    assert_eq!(approvals.approved_platforms().len(), 2);
}

/// Pre-flight stops a job on a definition whose approval was taken back.
#[tokio::test]
async fn a_job_is_stopped_in_pre_flight_again_once_its_definition_is_taken_back() {
    let server = TestSshServer::start_device("r1").await;
    let lab = Lab::new(&[
        (
            "_platforms.yaml",
            "mine:\n  prompt: '[\\w.\\-]+(\\(\\S+\\))?[>#]'\n".into(),
        ),
        ("_snippets.yaml", "Show: show hostname\n".into()),
        ("r1.yaml", host(&server, "mine", "")),
    ]);
    let data = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    let mine = lab.workspace.platform("mine").unwrap();
    approvals.approve_platform(mine).unwrap();
    let mut plan = lab.plan(&folder(""), &snippet("Show"));
    plan.check_platforms(&approvals);
    assert!(plan.unapproved_platforms.is_empty());
    let options = JobOptions {
        approvals: approvals.clone(),
        ..JobOptions::default()
    };
    assert_eq!(job::check(&plan, &options), Ok(()));

    let id = one(&list(data.path()), ApprovalKind::Platform).id.clone();
    KeptApprovals::in_data_folder(data.path())
        .take_back(ApprovalKind::Platform, &id)
        .unwrap();

    plan.check_platforms(&approvals);
    assert_eq!(plan.unapproved_platforms.len(), 1);
    assert_eq!(
        job::check(&plan, &options),
        Err(StartError::NotApproved(vec!["mine".into()]))
    );
    assert_eq!(server.connections(), 0);
}

/// A snippet runs in a shell on this computer once the user said yes to what
/// it holds, whatever it is called; changed, it asks again.
#[test]
fn a_snippet_asks_once_before_it_runs_on_this_computer() {
    let data = TempDir::new().unwrap();
    let folder = TempDir::new().unwrap();
    let mut workspace = Workspace::open(folder.path()).unwrap();
    let approvals = Approvals::in_data_folder(data.path());
    let ping = workspace
        .save_snippet(
            None,
            &Snippet::new("Ping", "ping {{address}}\necho \u{202e}x"),
        )
        .unwrap();

    let asked = approvals
        .local_snippet_question(&workspace, "Ping")
        .unwrap();
    assert_eq!(asked.lines, ["ping {{address}}", "echo \\u{202E}x"]);
    assert_eq!(approvals.local_snippet_question(&workspace, "None"), None);
    approvals
        .approve_local_snippet(&workspace, "Ping", &asked.digest)
        .unwrap();
    assert_eq!(approvals.local_snippet_question(&workspace, "Ping"), None);

    // The same under another name; another text, or steps, is another thing.
    let renamed = Snippet {
        name: "Reach".into(),
        ..ping.clone()
    };
    workspace.save_snippet(Some(&ping), &renamed).unwrap();
    assert_eq!(approvals.local_snippet_question(&workspace, "Reach"), None);
    let changed = Snippet::new("Reach", "ping {{address}}; whoami");
    workspace.save_snippet(Some(&renamed), &changed).unwrap();
    let again = approvals
        .local_snippet_question(&workspace, "Reach")
        .unwrap();
    let refused = approvals.approve_local_snippet(&workspace, "Reach", &asked.digest);
    assert!(refused.unwrap_err().to_string().contains("has changed"));
    approvals
        .approve_local_snippet(&workspace, "Reach", &again.digest)
        .unwrap();

    // Of one with steps, every line that it may send is shown.
    let steps = Steps {
        steps: vec![Step::send("echo ready"), Step::wait_for("done")],
        answers: vec![Answer {
            when: "ready".into(),
            send: "whoami".into(),
        }],
        stops: vec!["error".into()],
        timeout_secs: 30,
    };
    workspace
        .save_snippet(None, &Snippet::with_steps("Steps", steps))
        .unwrap();
    let asked = approvals
        .local_snippet_question(&workspace, "Steps")
        .unwrap();
    assert_eq!(
        asked.lines,
        [
            "Whenever \u{201c}ready\u{201d} shows: answer \u{201c}whoami\u{201d}",
            "Whenever \u{201c}error\u{201d} shows: stop",
            "1. Send \u{201c}echo ready\u{201d}, wait for the prompt",
            "2. Wait for \u{201c}done\u{201d}",
        ]
    );

    // Taken back, it asks again.
    let listed = list(data.path());
    let text = "ping {{address}}; whoami";
    let kept = listed.approvals.iter().find(|approval| {
        approval.kind == ApprovalKind::LocalSnippet && values(approval, "Text") == [text]
    });
    KeptApprovals::in_data_folder(data.path())
        .take_back(ApprovalKind::LocalSnippet, &kept.unwrap().id)
        .unwrap();
    assert!(approvals
        .local_snippet_question(&workspace, "Reach")
        .is_some());
}
