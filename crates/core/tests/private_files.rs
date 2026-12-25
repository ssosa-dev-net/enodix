//! Files only you can read (#97, Unix): the data folders are 0700, and the
//! session logs, job results, config versions and `known_hosts` the app
//! writes are 0600, whatever the umask. An upgrade tightens what an older
//! version left, once, and never follows a link. Everything here is in
//! temporary folders.
#![cfg(unix)]

mod support;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use enodix_core::configs::ConfigStore;
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{self, HostResult, HostState, JobEvent, JobReport, JobStep, JobTarget};
use enodix_core::known_hosts::{KnownHosts, FILE_NAME};
use enodix_core::logging::LogFolder;
use enodix_core::private::{self, TIGHTENED_FILE};
use enodix_core::session::{SessionState, SessionTarget, TerminalSize};
use enodix_core::workspace::{HostId, Workspace};
use russh::keys::{Algorithm, PrivateKey};
use support::{next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME};
use tempfile::TempDir;

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Every file and folder below `root` (not `root`), links left out.
fn everything_below(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                folders.push(entry.path());
            }
            found.push(entry.path());
        }
    }
    found.sort();
    found
}

/// Every folder below `root` is 0700 and every file 0600.
fn only_the_users(root: &Path) {
    let below = everything_below(root);
    assert!(!below.is_empty(), "nothing below {}", root.display());
    for path in below {
        let expected = if path.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(
            mode(&path),
            expected,
            "{} is {:o}",
            path.display(),
            mode(&path)
        );
    }
}

fn workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    workspace
}

#[tokio::test]
async fn a_session_log_and_its_folders_are_only_the_users() {
    let server = TestSshServer::start().await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[(
            "Site/r1.yaml",
            format!("address: 127.0.0.1\nport: {}\n", server.port()),
        )],
    );
    let logs_root = temp.path().join("logs");
    let logs = LogFolder::new(&logs_root);
    let manager = support::manager();
    let id = HostId::new("Site/r1.yaml");
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());

    let (session, mut events) = manager.open_logged(
        SessionTarget::Ssh(target),
        TerminalSize { cols: 80, rows: 24 },
        logs.host_log(&workspace, &id),
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    output_ending_with(&mut events, PROMPT).await;
    manager.close(session).unwrap();
    while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}

    only_the_users(&logs_root);
    assert_eq!(mode(&logs_root), 0o700);
}

#[test]
fn a_job_run_is_only_the_users() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(
        &temp,
        &[
            ("Site/_folder.yaml", "credential_profile: lab\n".into()),
            (
                "Site/r1.yaml",
                "address: 127.0.0.1\nport: 1\nplatform: frr\n".into(),
            ),
            ("_snippets.yaml", "show: show version\n".into()),
        ],
    );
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
    let target = JobTarget::Folder {
        path: "Site".into(),
    };
    let step = JobStep::Snippet {
        name: "show".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let plan = job::plan(
        &workspace,
        &Profiles::new(&store, &workspace),
        &target,
        &step,
    )
    .unwrap();
    assert_eq!(plan.hosts.len(), 1, "{:?}", plan.skipped);
    let root = temp.path().join("jobs");
    let runs = RunStore::new(&root);

    let mut recorder = runs.begin(workspace.id().unwrap(), &target, &plan).unwrap();
    let host = &plan.hosts[0];
    recorder
        .record(&JobEvent::Output {
            host: host.id.clone(),
            text: "the running configuration\n".into(),
        })
        .unwrap();
    recorder
        .record(&JobEvent::Finished(JobReport {
            hosts: vec![HostResult {
                id: host.id.clone(),
                name: host.name.clone(),
                state: HostState::Done,
                output: "the running configuration\n".into(),
                backup: None,
                exit_status: None,
                facts: None,
                bytes: None,
                fetched: None,
                login_warnings: Vec::new(),
            }],
            file: None,
            logins: Vec::new(),
        }))
        .unwrap();
    drop(recorder);

    only_the_users(&root);
    assert_eq!(mode(&root), 0o700);
}

#[test]
fn a_config_version_is_only_the_users() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("configs");
    let configs = ConfigStore::new(&root);

    configs
        .save(
            "workspace-id",
            &HostId::new("Site/r1.yaml"),
            "hostname r1\n",
            None,
        )
        .unwrap();

    only_the_users(&root);
    assert_eq!(mode(&root), 0o700);
}

#[test]
fn known_hosts_is_only_the_users() {
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone();

    KnownHosts::in_data_folder(&data)
        .remember("r1.example.net", 22, &key)
        .unwrap();

    assert_eq!(mode(&data.join(FILE_NAME)), 0o600);
    only_the_users(&data);
}

#[test]
fn the_data_folders_are_private_from_the_first_start() {
    let temp = TempDir::new().unwrap();
    let new = temp.path().join("share").join("dev.enodix");
    let older = temp.path().join("older");
    fs::create_dir(&older).unwrap();
    set_mode(&older, 0o755);
    // A folder the user made a link to elsewhere: left as it is.
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    set_mode(&elsewhere, 0o755);
    let linked = temp.path().join("linked");
    symlink(&elsewhere, &linked).unwrap();

    let failed = private::private_folders(&[&new, &older, &linked]);

    assert_eq!(mode(&new), 0o700);
    assert_eq!(mode(&older), 0o700);
    // The link is not followed to change what it points to; it is reported
    // (#356), saying what to do.
    assert_eq!(mode(&elsewhere), 0o755);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].0, linked);
    assert!(failed[0].1.contains("is a link to"), "{}", failed[0].1);
    assert!(failed[0].1.contains("chmod 700"), "{}", failed[0].1);

    // Once what it points to is the user's alone, it is not reported.
    set_mode(&elsewhere, 0o700);
    assert!(private::private_folders(&[&linked]).is_empty());
    assert_eq!(mode(&elsewhere), 0o700);
}

#[test]
fn an_upgrade_tightens_what_is_there_once_and_follows_no_link() {
    let temp = TempDir::new().unwrap();
    let data = temp.path().join("data");
    let deep = data.join("logs").join("workspaces").join("lab");
    fs::create_dir_all(&deep).unwrap();
    let log = deep.join("2026-01-01_10-00-00.log");
    fs::write(&log, "r1# show run\n").unwrap();
    set_mode(&log, 0o644);
    let program = data.join("python").join("bin").join("python3");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(&program, "#!/bin/sh\n").unwrap();
    set_mode(&program, 0o755);
    for folder in [
        data.clone(),
        data.join("logs"),
        data.join("logs").join("workspaces"),
        deep.clone(),
        data.join("python"),
        data.join("python").join("bin"),
    ] {
        set_mode(&folder, 0o755);
    }
    // Links to what is not the app's: neither changed nor walked into.
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, "the user's").unwrap();
    set_mode(&outside, 0o644);
    let outside_folder = temp.path().join("outside");
    fs::create_dir(&outside_folder).unwrap();
    set_mode(&outside_folder, 0o755);
    let inside_outside = outside_folder.join("notes.txt");
    fs::write(&inside_outside, "notes").unwrap();
    set_mode(&inside_outside, 0o644);
    symlink(&outside, data.join("link-to-a-file")).unwrap();
    symlink(&outside_folder, deep.join("link-to-a-folder")).unwrap();
    let record = data.join(TIGHTENED_FILE);

    let done = private::tighten_once(&[&data, &data.join("logs")], &record).unwrap();

    assert!(done.failed.is_empty(), "{:?}", done.failed);
    // data, logs, workspaces, lab, the log, python, bin, python3.
    assert_eq!(done.changed, 8);
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&deep), 0o700);
    assert_eq!(mode(&log), 0o600);
    // The owner's bits stay: a program stays one.
    assert_eq!(mode(&program), 0o700);
    assert_eq!(mode(&outside), 0o644);
    assert_eq!(mode(&outside_folder), 0o755);
    assert_eq!(mode(&inside_outside), 0o644);
    assert_eq!(mode(&record), 0o600);

    // Once: the next start walks nothing (a file loosened since stays).
    set_mode(&log, 0o644);
    assert_eq!(
        private::tighten_once(&[&data, &data.join("logs")], &record),
        None
    );
    assert_eq!(mode(&log), 0o644);
}

#[test]
fn tightening_a_link_changes_nothing() {
    let temp = TempDir::new().unwrap();
    let target = temp.path().join("target.txt");
    fs::write(&target, "x").unwrap();
    set_mode(&target, 0o644);
    let link = temp.path().join("link");
    symlink(&target, &link).unwrap();

    assert!(private::tighten(&link).is_err());
    assert_eq!(mode(&target), 0o644);
}
