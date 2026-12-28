//! Where session logs go and what their files are called (#151): a file
//! name template with the host, address, protocol, device user, date and
//! time and a ticket; every value made safe as a file name; workspaces kept
//! apart by id, with the logs of the old layout moved once; and a log folder
//! a workspace suggests used only after the user's yes.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::TimeZone;
use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::history::{self};
use enodix_core::logging::{
    approve_suggestion, choose_root, wait_until_recorded, LogFolder, LogNameTemplate,
    LogRootSource, Migrated, NameValues,
};
use enodix_core::session::{
    AgentApprovals, CloseReason, RemoteForwardApprovals, SessionEvents, SessionState,
    SessionTarget, TerminalSize, X11Approvals,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{
    log_begun, next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT, USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

const ID_A: &str = "3f2b8c4e-0d7a-4f5e-9b1c-2a6d8e0f4b37";
const ID_B: &str = "9a1e7c20-5b3d-4c8f-8e2a-6d4f1b0c9a55";

/// A workspace folder called `lab` made of `files`; its folder is below the
/// returned temp folder.
fn workspace(files: &[(&str, String)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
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

fn host_file(server: &TestSshServer) -> String {
    format!("address: 127.0.0.1\nport: {}\n", server.port())
}

fn day() -> chrono::DateTime<chrono::Local> {
    chrono::Local
        .with_ymd_and_hms(2026, 11, 28, 14, 5, 9)
        .unwrap()
}

fn values<'a>(host: &'a str, ticket: &'a str) -> NameValues<'a> {
    NameValues {
        host,
        address: "10.0.0.1",
        protocol: "SSH",
        user: "admin",
        ticket,
        started: day(),
    }
}

fn template(text: &str) -> LogNameTemplate {
    LogNameTemplate::parse(text).unwrap()
}

#[test]
fn a_template_names_the_file_from_the_ticket_the_host_and_the_date() {
    let named = template("{ticket}_{host}_{date}");
    assert!(named.uses_ticket());
    assert_eq!(
        named.render(&values("r1", "CHG12345")),
        "CHG12345_r1_2026-11-28.log"
    );
    let parts =
        template("{host}-{address}-{protocol}-{user}-{year}{month}{day}-{hour}{minute}{second}");
    assert!(!parts.uses_ticket());
    assert_eq!(
        parts.render(&values("r1", "")),
        "r1-10.0.0.1-SSH-admin-20261128-140509.log"
    );
}

#[test]
fn the_default_template_is_the_name_logs_always_had() {
    for text in ["", "   ", "{date}_{time}"] {
        let named = template(text);
        assert_eq!(named.render(&values("r1", "")), "2026-11-28_14-05-09.log");
        assert!(!named.uses_ticket());
    }
}

#[test]
fn a_template_that_makes_no_sense_is_refused_with_why() {
    for (text, says) in [
        ("{host", "closing"),
        ("host}", "opening"),
        ("{hostname}", "no field {hostname}"),
        ("a/{host}", "cannot hold `/`"),
        ("..\\{host}", "cannot hold `\\`"),
        ("{host}:{date}", "cannot hold `:`"),
        (&"x".repeat(300), "longer than"),
    ] {
        let error = LogNameTemplate::parse(text).unwrap_err();
        assert!(error.contains(says), "{text}: {error}");
    }
}

/// Whether `name` is one plain file name that cannot leave its folder or
/// mean something else on any system.
fn plain_file_name(name: &str) -> bool {
    let path = Path::new(name);
    let one = path.components().count() == 1
        && matches!(
            path.components().next(),
            Some(std::path::Component::Normal(_))
        );
    one && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
        && name.ends_with(".log")
        && !name.chars().any(char::is_control)
        && !name.trim_end_matches(".log").ends_with(['.', ' '])
}

#[test]
fn nothing_a_host_or_a_person_types_can_leave_the_folder_or_name_a_device() {
    let named = template("{ticket}_{host}_{user}");
    let nasty = [
        "../../etc/passwd",
        "..\\..\\Windows\\System32",
        "..",
        ".",
        "/absolute",
        "C:\\boot.ini",
        "a/b\\c:d*e?f\"g<h>i|j",
        "x\u{0}y\nz\u{1b}[31m",
        "evil\u{202e}gpj.log",
        "CON",
        "nul",
        "Com1",
        "lpt9.txt",
        "name. ",
        "   ",
        "",
        &"long".repeat(100),
    ];
    for value in nasty {
        // As every kind of value, alone (the others empty) and with a name
        // from the template around it.
        for (host, ticket) in [(value, ""), ("", value), ("r1", value)] {
            let name = named.render(&NameValues {
                user: value,
                ..values(host, ticket)
            });
            assert!(plain_file_name(&name), "{value:?} gave {name:?}");
            assert!(name.len() <= 255, "{name}");
        }
    }
    // Alone in a template, the things Windows takes for devices get a
    // leading underscore.
    for device in ["CON", "nul", "Com1", "lpt9.txt", "aux", "CONIN$"] {
        let name = template("{host}").render(&values(device, ""));
        assert!(plain_file_name(&name), "{device}: {name}");
        assert!(name.starts_with('_'), "{device}: {name}");
    }
    // A template that ends up empty (only fields that are empty) falls
    // back to the default name.
    assert_eq!(
        template("{ticket}").render(&values("r1", "")),
        "2026-11-28_14-05-09.log"
    );
    assert_eq!(
        template("{host}").render(&values("../..", "")),
        "2026-11-28_14-05-09.log"
    );
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

async fn closed(events: &mut SessionEvents) {
    loop {
        if let SessionState::Closed(reason) = next_state(events).await {
            assert_eq!(reason, CloseReason::ClosedLocally);
            return;
        }
    }
}

/// One logged session to the host `file` of `workspace`, closed at once;
/// `ticket` is what the user answered when it opened.
async fn one_session(logs: &LogFolder, workspace: &Workspace, file: &str, ticket: Option<&str>) {
    let manager = support::manager();
    let id = HostId::new(file);
    let target = workspace
        .resolve_host(&id)
        .unwrap()
        .ssh_target(USERNAME.into(), PASSWORD.into());
    let log = logs
        .host_log(workspace, &id)
        .map(|log| log.with_ticket(ticket));
    let (session, mut events) = manager.open_logged(SessionTarget::Ssh(target), SIZE, log);
    connected(&mut events).await;
    manager.close(session).unwrap();
    closed(&mut events).await;
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    fn walk(folder: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                // The record of the logs, not one of them (#154).
                continue;
            }
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, &mut found);
    found.sort();
    found
}

#[tokio::test]
async fn a_session_is_logged_to_the_file_the_template_names_with_its_ticket() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host_file(&server))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path())
        .with_name_template(template("{ticket}_{host}_{protocol}_{user}_{address}"));
    assert!(logs.uses_ticket());

    one_session(&logs, &workspace, "r1.yaml", Some("CHG12345")).await;
    let folder = logs
        .host_folder(&workspace, &HostId::new("r1.yaml"))
        .unwrap();
    let names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [format!("CHG12345_r1_SSH_{USERNAME}_127.0.0.1.log")]);

    // The same name again in the same folder: numbered, never overwritten.
    one_session(&logs, &workspace, "r1.yaml", Some("CHG12345")).await;
    let mut names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            format!("CHG12345_r1_SSH_{USERNAME}_127.0.0.1.log"),
            format!("CHG12345_r1_SSH_{USERNAME}_127.0.0.1_2.log"),
        ]
    );
}

#[tokio::test]
async fn a_ticket_that_tries_to_leave_the_folder_stays_in_it() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host_file(&server))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path()).with_name_template(template("{ticket}_{host}"));
    for ticket in [
        "../../../escape",
        "..\\..\\escape",
        "C:\\Windows\\x",
        "CON\nNUL",
    ] {
        one_session(&logs, &workspace, "r1.yaml", Some(ticket)).await;
    }
    // Every file is below the host's folder, in no folder of its own.
    let folder = logs
        .host_folder(&workspace, &HostId::new("r1.yaml"))
        .unwrap();
    let files = files_below(log_root.path());
    assert_eq!(files.len(), 4, "{files:?}");
    for file in files {
        assert_eq!(file.parent().unwrap(), folder, "{file:?}");
        assert!(plain_file_name(
            &file.file_name().unwrap().to_string_lossy()
        ));
    }
    // Nothing was made beside the log folder either.
    assert!(!log_root.path().parent().unwrap().join("escape").exists());
}

#[tokio::test]
async fn without_a_ticket_the_field_is_empty_and_the_name_stays_tidy() {
    let server = TestSshServer::start().await;
    let (_temp, workspace) = workspace(&[("r1.yaml", host_file(&server))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path()).with_name_template(template("{ticket}_{host}"));
    // A session nobody opened by hand (no question was asked).
    one_session(&logs, &workspace, "r1.yaml", None).await;
    let files = files_below(log_root.path());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_name().unwrap().to_string_lossy(), "r1.log");
}

#[tokio::test]
async fn two_workspaces_whose_folders_share_a_name_log_apart() {
    let server = TestSshServer::start().await;
    let (_a, one) = workspace(&[
        ("_workspace.yaml", format!("id: {ID_A}\n")),
        ("r1.yaml", host_file(&server)),
    ]);
    let (_b, two) = workspace(&[
        ("_workspace.yaml", format!("id: {ID_B}\n")),
        ("r1.yaml", host_file(&server)),
    ]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    one_session(&logs, &one, "r1.yaml", None).await;
    one_session(&logs, &two, "r1.yaml", None).await;

    let workspaces = log_root.path().join("workspaces");
    let mut folders: Vec<_> = fs::read_dir(&workspaces)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    folders.sort();
    assert_eq!(folders, ["lab-3f2b8c4e", "lab-9a1e7c20"]);
    for folder in folders {
        assert_eq!(files_below(&workspaces.join(folder)).len(), 1);
    }
}

/// A log of the old layout, `workspaces/<name>/r1/<file>`.
fn old_log(log_root: &Path, name: &str, file: &str, text: &str) -> PathBuf {
    let path = log_root.join("workspaces").join(name).join("r1").join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn the_old_tree_of_a_workspace_moves_to_its_new_folder_once() {
    let (_temp, workspace) = workspace(&[("_workspace.yaml", format!("id: {ID_A}\n"))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    old_log(log_root.path(), "lab", "2026-01-01_10-00-00.log", "one");
    old_log(log_root.path(), "lab", "2026-01-02_10-00-00.log", "two");

    let migrated = logs.migrate_workspace_logs(&workspace, &[]);
    let new = log_root.path().join("workspaces").join("lab-3f2b8c4e");
    assert_eq!(
        migrated,
        Migrated::Moved {
            from: log_root.path().join("workspaces").join("lab"),
            to: new.clone()
        }
    );
    assert!(!log_root.path().join("workspaces").join("lab").exists());
    assert_eq!(
        fs::read_to_string(new.join("r1/2026-01-02_10-00-00.log")).unwrap(),
        "two"
    );
    assert_eq!(files_below(&new).len(), 2);
    // Again: nothing to do, nothing changes.
    assert_eq!(
        logs.migrate_workspace_logs(&workspace, &[]),
        Migrated::Nothing
    );
    assert_eq!(files_below(&new).len(), 2);
}

#[test]
fn an_old_tree_two_workspaces_could_own_is_left_where_it_is() {
    let (_a, one) = workspace(&[("_workspace.yaml", format!("id: {ID_A}\n"))]);
    let (_b, two) = workspace(&[("_workspace.yaml", format!("id: {ID_B}\n"))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let old = old_log(log_root.path(), "lab", "2026-01-01_10-00-00.log", "whose?");
    let known = [one.root().to_path_buf(), two.root().to_path_buf()];

    // Neither takes it: the logs do not say whose they are.
    for workspace in [&one, &two] {
        assert_eq!(
            logs.migrate_workspace_logs(workspace, &known),
            Migrated::Shared {
                folder: log_root.path().join("workspaces").join("lab")
            }
        );
    }
    assert_eq!(fs::read_to_string(old).unwrap(), "whose?");
    assert_eq!(files_below(log_root.path()).len(), 1);
}

#[test]
fn a_workspace_without_an_id_or_without_old_logs_moves_nothing() {
    let (_temp, no_id) = workspace(&[]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    old_log(log_root.path(), "lab", "2026-01-01_10-00-00.log", "kept");
    assert_eq!(logs.migrate_workspace_logs(&no_id, &[]), Migrated::Nothing);
    let (_temp, with_id) = workspace(&[("_workspace.yaml", format!("id: {ID_A}\n"))]);
    let empty = TempDir::new().unwrap();
    assert_eq!(
        LogFolder::new(empty.path()).migrate_workspace_logs(&with_id, &[]),
        Migrated::Nothing
    );
}

#[test]
fn a_migration_never_overwrites_a_file_and_reports_what_stayed() {
    let (_temp, workspace) = workspace(&[("_workspace.yaml", format!("id: {ID_A}\n"))]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    old_log(log_root.path(), "lab", "same.log", "old");
    old_log(log_root.path(), "lab", "other.log", "moves");
    old_log(log_root.path(), "lab-3f2b8c4e", "same.log", "new");

    let migrated = logs.migrate_workspace_logs(&workspace, &[]);
    let Migrated::Left { files, .. } = migrated else {
        panic!("{migrated:?}");
    };
    assert_eq!(files, 1);
    let new = log_root.path().join("workspaces").join("lab-3f2b8c4e/r1");
    assert_eq!(fs::read_to_string(new.join("same.log")).unwrap(), "new");
    assert_eq!(fs::read_to_string(new.join("other.log")).unwrap(), "moves");
    let old = log_root.path().join("workspaces").join("lab/r1");
    assert_eq!(fs::read_to_string(old.join("same.log")).unwrap(), "old");
}

#[test]
fn a_renamed_host_still_takes_its_logs_along_in_a_workspace_with_an_id() {
    let (_temp, mut workspace) = workspace(&[
        ("_workspace.yaml", format!("id: {ID_A}\n")),
        ("r1.yaml", "address: 10.0.0.1\n".into()),
    ]);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path());
    let old = logs
        .host_folder(&workspace, &HostId::new("r1.yaml"))
        .unwrap();
    assert!(old.ends_with("workspaces/lab-3f2b8c4e/r1"), "{old:?}");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("2026-01-01_10-00-00.log"), "kept").unwrap();

    let moved = workspace
        .rename_host(&HostId::new("r1.yaml"), "edge-1")
        .unwrap();
    let configs = enodix_core::configs::ConfigStore::new(log_root.path().join("configs"));
    let carried = history::carry(&workspace, &moved.hosts, &logs, &configs, None);
    assert!(carried.left.is_empty(), "{:?}", carried.left);
    let new = logs
        .host_folder(&workspace, &HostId::new("edge-1.yaml"))
        .unwrap();
    assert!(!old.exists());
    assert_eq!(
        fs::read_to_string(new.join("2026-01-01_10-00-00.log")).unwrap(),
        "kept"
    );
}

#[test]
fn the_users_folder_wins_and_a_workspace_suggestion_counts_only_after_a_yes() {
    let default = TempDir::new().unwrap();
    let share = TempDir::new().unwrap();
    let suggested = share.path().join("team-logs");
    let (_temp, workspace) = workspace(&[(
        "_workspace.yaml",
        format!("id: {ID_A}\nlog_folder: '{}'\n", suggested.display()),
    )]);
    let approvals = Approvals::in_memory();

    // Suggested, not approved: logs stay in the default folder.
    let root = choose_root(default.path(), "", Some(&workspace), &approvals);
    assert_eq!(root.folder, default.path());
    assert_eq!(root.source, LogRootSource::Default);
    let suggestion = root.suggestion.unwrap();
    assert_eq!(suggestion.path, suggested.display().to_string());
    assert!(!suggestion.approved);
    assert_eq!(suggestion.problem, None);

    // A yes to a path the user was not shown is refused.
    let error = approve_suggestion(&workspace, "/somewhere/else", &approvals).unwrap_err();
    assert!(error.contains("not the folder that was shown"), "{error}");
    assert_eq!(
        choose_root(default.path(), "", Some(&workspace), &approvals).source,
        LogRootSource::Default
    );

    approve_suggestion(&workspace, &suggested.display().to_string(), &approvals).unwrap();
    let root = choose_root(default.path(), "", Some(&workspace), &approvals);
    assert_eq!(root.folder, suggested);
    assert_eq!(root.source, LogRootSource::Workspace);

    // The workspace changes its mind: it asks again.
    let other = share.path().join("elsewhere");
    fs::write(
        workspace.root().join("_workspace.yaml"),
        format!("id: {ID_A}\nlog_folder: '{}'\n", other.display()),
    )
    .unwrap();
    let root = choose_root(default.path(), "", Some(&workspace), &approvals);
    assert_eq!(root.folder, default.path());
    assert!(!root.suggestion.unwrap().approved);

    // The same folder suggested by another workspace asks again too.
    let (_temp2, other_workspace) = self::workspace(&[(
        "_workspace.yaml",
        format!("id: {ID_B}\nlog_folder: '{}'\n", suggested.display()),
    )]);
    assert_eq!(
        choose_root(default.path(), "", Some(&other_workspace), &approvals).source,
        LogRootSource::Default
    );

    // The user's own folder beats any suggestion, approved or not.
    let own = share.path().join("mine");
    let root = choose_root(
        default.path(),
        &own.display().to_string(),
        Some(&workspace),
        &approvals,
    );
    assert_eq!(root.folder, own);
    assert_eq!(root.source, LogRootSource::Preference);
    assert_eq!(root.suggestion, None);
}

#[test]
fn a_folder_that_is_not_a_full_path_is_never_used() {
    let default = TempDir::new().unwrap();
    let (_temp, workspace) = workspace(&[(
        "_workspace.yaml",
        format!("id: {ID_A}\nlog_folder: logs/here\n"),
    )]);
    let approvals = Approvals::in_memory();
    let root = choose_root(
        default.path(),
        "relative/logs",
        Some(&workspace),
        &approvals,
    );
    assert_eq!(root.folder, default.path());
    assert!(root.problem.unwrap().contains("not a full path"));
    let suggestion = root.suggestion.unwrap();
    assert!(suggestion.problem.is_some() && !suggestion.approved);
    assert!(approve_suggestion(&workspace, "logs/here", &approvals).is_err());
}

/// A workspace may not suggest a folder on a network share (looking at it
/// would send this user's Windows login to the server it names): never
/// used, never approved. The user's own folder may be on one.
#[test]
fn a_workspace_never_suggests_a_folder_on_a_share() {
    let default = TempDir::new().unwrap();
    let approvals = Approvals::in_memory();
    for share in [
        r"\\example.invalid\s",
        "//example.invalid/s",
        r"\\?\UNC\example.invalid\s",
        r"\\.\pipe\logs",
    ] {
        let (_temp, workspace) = workspace(&[(
            "_workspace.yaml",
            format!("id: {ID_A}\nlog_folder: '{share}'\n"),
        )]);
        let root = choose_root(default.path(), "", Some(&workspace), &approvals);
        assert_eq!(root.source, LogRootSource::Default);
        let problem = root.suggestion.unwrap().problem.unwrap();
        assert!(problem.contains("network share"), "{share}: {problem}");
        let error = approve_suggestion(&workspace, share, &approvals).unwrap_err();
        assert!(error.contains("network share"), "{share}: {error}");
        assert_eq!(
            choose_root(default.path(), "", Some(&workspace), &approvals).source,
            LogRootSource::Default
        );
    }
    let own = choose_root(default.path(), r"\\example.invalid\mine", None, &approvals);
    if cfg!(windows) {
        assert_eq!(own.source, LogRootSource::Preference);
    }
}

/// A long name in a script that takes three bytes a character still gives a
/// name a file system takes (ext4 allows 255 bytes).
#[test]
fn long_values_in_wide_scripts_stay_within_the_bytes_a_file_name_may_have() {
    let wide = "漢".repeat(200);
    let emoji = "🚀".repeat(200);
    let named = template("{ticket}_{host}_{user}_{address}");
    for value in [&wide, &emoji] {
        let name = named.render(&NameValues {
            address: value,
            user: value,
            ..values(value, value)
        });
        assert!(name.len() <= 255, "{} bytes", name.len());
        assert!(plain_file_name(&name));
        assert!(name.starts_with('漢') || name.starts_with('🚀'));
    }
    // Every invisible format character is written out of a name.
    let hidden = "a\u{ad}b\u{61c}c\u{2028}d\u{2029}e\u{180e}f\u{e0041}g\u{2066}h";
    let name = template("{host}").render(&values(hidden, ""));
    assert_eq!(name, "a_b_c_d_e_f_g_h.log");
}

/// A suggestion whose path hides characters is not offered for approval.
#[test]
fn a_suggested_folder_with_hidden_characters_is_refused() {
    let default = TempDir::new().unwrap();
    let approvals = Approvals::in_memory();
    let (_temp, workspace) = workspace(&[(
        "_workspace.yaml",
        format!("id: {ID_A}\nlog_folder: \"/srv/logs\\u202Egpj\\u200B\"\n"),
    )]);
    let root = choose_root(default.path(), "", Some(&workspace), &approvals);
    let suggestion = root.suggestion.unwrap();
    let problem = suggestion.problem.unwrap();
    assert!(
        problem.contains("U+202E") && problem.contains("U+200B"),
        "{problem}"
    );
    assert!(!suggestion.approved);
    let shown = suggestion.path.clone();
    assert!(approve_suggestion(&workspace, &shown, &approvals).is_err());
    assert_eq!(
        choose_root(default.path(), "", Some(&workspace), &approvals).source,
        LogRootSource::Default
    );
}

/// The ticket given when the session opened names the files of its later
/// connections too.
#[tokio::test]
async fn a_reconnection_keeps_the_ticket_in_its_file_name() {
    use enodix_core::credentials::{
        CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
    };
    use enodix_core::session::{HostWay, OpenOptions, Reconnection, TypedLogin};

    let server = TestSshServer::start().await;
    let (_temp, mut workspace) = workspace(&[("r1.yaml", host_file(&server))]);
    workspace.ensure_id().unwrap();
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
    let profiles = Profiles::new(&store, &workspace);
    let log_root = TempDir::new().unwrap();
    let logs = LogFolder::new(log_root.path()).with_name_template(template("{ticket}_{host}"));
    let host = HostId::new("r1.yaml");
    let log = || logs.host_log(&workspace, &host).unwrap();

    let session = profiles
        .host_session(
            &host,
            HostWay::Ssh {
                typed: Some(TypedLogin {
                    username: USERNAME.into(),
                    password: PASSWORD.into(),
                }),
            },
        )
        .unwrap();
    let manager = support::manager();
    let (id, mut events) = manager.open_host(
        session,
        SIZE,
        OpenOptions {
            log: Some(log().with_ticket(Some("CHG42"))),
            ..OpenOptions::default()
        },
    );
    connected(&mut events).await;
    manager.close(id).unwrap();
    closed(&mut events).await;

    // The shell works the host out again and builds its log with no ticket.
    let origin = manager.origin(id).unwrap().unwrap();
    let Reconnection::Again(again) = Reconnection::work_out(&origin, Some(&profiles)).unwrap()
    else {
        panic!("the host is in the open workspace");
    };
    let mut events = manager
        .reconnect_host(
            id,
            again,
            SIZE,
            OpenOptions {
                log: Some(log()),
                ..OpenOptions::default()
            },
        )
        .unwrap();
    connected(&mut events).await;
    manager.close(id).unwrap();
    closed(&mut events).await;

    let folder = logs.host_folder(&workspace, &host).unwrap();
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["CHG42_r1.log", "CHG42_r1_2.log"]);
}

/// The names of the log files in `folder`, none if it is not there.
fn logs_in(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, Iterator::count)
}

/// Waits until the session is connected and shows its prompt.
async fn started(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

/// A suggested log folder taken back (#211): the open session goes on in
/// its file, and the next connection of the tab, reconnected as it was
/// made or duplicated, logs to the app's own folder.
#[tokio::test]
async fn a_suggested_folder_taken_back_is_not_used_by_the_tab_s_next_connection() {
    let server = TestSshServer::start().await;
    let own = TempDir::new().unwrap();
    let share = TempDir::new().unwrap();
    // The app's own folder below the suggested one: still told apart.
    for default in [own.path().to_path_buf(), share.path().join("team/app")] {
        let suggested = share.path().join("team");
        let (_temp, workspace) = workspace(&[
            (
                "_workspace.yaml",
                format!("id: {ID_A}\nlog_folder: '{}'\n", suggested.display()),
            ),
            ("r1.yaml", "address: 10.0.0.1\n".into()),
        ]);
        let approvals = Approvals::in_memory();
        approve_suggestion(&workspace, &suggested.display().to_string(), &approvals).unwrap();
        let below = |root: &Path| root.join("workspaces/lab-3f2b8c4e/r1");
        let log = LogFolder::new(&default)
            .with_chosen_root("", Some(&workspace), &approvals)
            .host_log(&workspace, &HostId::new("r1.yaml"))
            .unwrap();
        assert_eq!(log.folder(), below(&suggested));

        let manager = support::manager();
        let target = SessionTarget::Ssh(server.target());
        let (id, mut events) = manager.open_logged(target, SIZE, Some(log));
        started(&mut events).await;
        log_begun(&below(&suggested)).await;
        let kept = KeptApprovals::new(
            &approvals,
            &AgentApprovals::in_memory(),
            &X11Approvals::in_memory(),
            &RemoteForwardApprovals::in_memory(),
        );
        assert_eq!(kept.take_back_all().taken, 1);

        // A duplicate does not move the open session's log.
        let (copy, mut copied) = manager.duplicate(id, SIZE).unwrap();
        started(&mut copied).await;
        manager.close(copy).unwrap();
        while !matches!(next_state(&mut copied).await, SessionState::Closed(_)) {}
        assert_eq!(logs_in(&below(&suggested)), 1);
        assert_eq!(logs_in(&below(&default)), 1);
        manager.write(id, b"lines 1\r".to_vec()).unwrap();
        output_ending_with(&mut events, PROMPT).await;
        manager.close(id).unwrap();
        while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
        let first = fs::read_dir(below(&suggested)).unwrap().next().unwrap();
        let first = fs::read_to_string(first.unwrap().path()).unwrap();
        assert!(first.contains("lines 1"), "{first}");

        // As made, twice: the folder is worked out once.
        for count in 2..4 {
            let mut events = manager.reconnect(id, SIZE).unwrap();
            started(&mut events).await;
            manager.close(id).unwrap();
            while !matches!(next_state(&mut events).await, SessionState::Closed(_)) {}
            assert_eq!(logs_in(&below(&suggested)), 1);
            assert_eq!(logs_in(&below(&default)), count);
        }
        for folder in [&suggested, &default] {
            assert!(wait_until_recorded(folder, Duration::from_secs(60)));
        }
        fs::remove_dir_all(&suggested).unwrap();
    }
}

/// Whoever can write in the log folder may put a link there: the app neither
/// logs, moves nor deletes where it leads.
#[cfg(unix)]
#[tokio::test]
async fn no_log_goes_through_a_link_below_the_log_folder() {
    use std::os::unix::fs::symlink;
    let server = TestSshServer::start().await;
    let (_temp, mut workspace) = workspace(&[
        ("_workspace.yaml", format!("id: {ID_A}\n")),
        ("r1.yaml", host_file(&server)),
    ]);
    let temp = TempDir::new().unwrap();
    let (root, theirs) = (temp.path().join("logs"), temp.path().join("theirs"));
    let old = theirs.join("2020-01-01_10-00-00.log");
    fs::create_dir_all(&theirs).unwrap();
    fs::write(&old, "theirs").unwrap();
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(100 * 24 * 3600);
    let file = fs::File::options().write(true).open(&old).unwrap();
    file.set_modified(long_ago).unwrap();
    let is_untouched = || fs::read_dir(&theirs).unwrap().count() == 1 && old.is_file();
    let logs = LogFolder::new(&root);
    let id = HostId::new("r1.yaml");

    // The folder of the old layout, and that of the new one.
    fs::create_dir_all(root.join("workspaces")).unwrap();
    symlink(&theirs, root.join("workspaces/lab")).unwrap();
    let migrated = logs.migrate_workspace_logs(&workspace, &[]);
    let Migrated::Left { reason, .. } = &migrated else {
        panic!("{migrated:?}");
    };
    assert!(reason.contains("is a link"), "{reason}");
    assert!(is_untouched());

    // The host's own.
    let folder = logs.host_folder(&workspace, &id).unwrap();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    symlink(&theirs, &folder).unwrap();
    assert_eq!(logs.logs_past(&workspace, &id, 7), 0);
    let refused = logs.create_host_folder(&workspace, &id).unwrap_err();
    assert!(refused.to_string().contains("is a link"), "{refused}");
    let manager = enodix_core::session::SessionManager::new(support::known_hosts());
    let log = logs.host_log(&workspace, &id);
    let target = SessionTarget::Ssh(server.target());
    let (_id, mut events) = manager.open_logged(target, SIZE, log);
    let failed = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.next().await.expect("the session goes on") {
                enodix_core::session::SessionEvent::LogFailed(failure) => {
                    break format!("{failure:?}")
                }
                _ => continue,
            }
        }
    })
    .await
    .unwrap();
    assert!(failed.contains("is a link"), "{failed}");
    assert!(is_untouched());

    let moved = workspace.rename_host(&id, "edge-1").unwrap();
    let configs = enodix_core::configs::ConfigStore::new(temp.path().join("configs"));
    let carried = history::carry(&workspace, &moved.hosts, &logs, &configs, None);
    assert_eq!(carried.left.len(), 1, "{:?}", carried.left);
    assert!(is_untouched());
}
