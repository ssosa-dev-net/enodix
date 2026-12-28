//! The git store (#163, part 3): after a config backup run the newest
//! configuration of each host is written into a git repository the user
//! names, one file per host and one commit per run. The tests use a
//! temporary repository and the system's `git`; without it they say so and
//! pass.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use enodix_core::approvals::Approvals;
use enodix_core::configs::{ConfigStore, GitOutcome, GitRepositories, SaveOutcome};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{self, JobEvent, JobOptions, JobPlan, JobStep, JobTarget};
use enodix_core::workspace::{HostId, Workspace};
use support::{TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;

fn git_installed() -> bool {
    let found = Command::new("git").arg("--version").output().is_ok();
    if !found {
        eprintln!("skipped: git is not on the PATH");
    }
    found
}

/// Runs git in `folder`, with an identity of its own so that the test does
/// not depend on the machine's configuration.
fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=tester@example.com",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A fresh repository that can commit (identity and no signing, in its own
/// configuration).
fn repository(temp: &TempDir) -> std::path::PathBuf {
    repository_named(temp, "repo")
}

fn repository_named(temp: &TempDir, name: &str) -> std::path::PathBuf {
    let folder = temp.path().join(name);
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-q"]);
    git(&folder, &["config", "user.name", "Tester"]);
    git(&folder, &["config", "user.email", "tester@example.com"]);
    git(&folder, &["config", "commit.gpgsign", "false"]);
    folder
}

fn commits(folder: &Path) -> usize {
    match Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-list", "--count", "HEAD"])
        .output()
    {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap(),
        _ => 0,
    }
}

fn host(name: &str) -> HostId {
    HostId::new(format!("Site/{name}.yaml"))
}

fn kept(store: &ConfigStore, name: &str, text: &str) {
    let saved = store.save("ws", &host(name), text, None).unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
}

fn committed(outcome: Option<GitOutcome>) -> (usize, Vec<String>) {
    match outcome {
        Some(GitOutcome::Committed { hosts, files, .. }) => (hosts, files),
        other => panic!("expected a commit, got {other:?}"),
    }
}

#[test]
fn nothing_is_written_while_no_repository_is_named() {
    let temp = TempDir::new().unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    kept(&store, "r1", "hostname r1\n");

    assert_eq!(store.git_repository("ws"), None);
    assert_eq!(store.commit_run("ws", &[host("r1")], "Config backup"), None);
}

/// The reason of a run that failed.
fn failed(outcome: Option<GitOutcome>) -> String {
    match outcome {
        Some(GitOutcome::Failed { reason }) => reason,
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// A repository of the user's with a commit, and a folder in it for the
/// backups; the store names that folder and goes by `approvals`.
fn outer(temp: &TempDir, approvals: &Approvals) -> (PathBuf, PathBuf, ConfigStore) {
    let repo = repository(temp);
    fs::write(repo.join("notes.txt"), "first\n").unwrap();
    git(&repo, &["add", "notes.txt"]);
    git(&repo, &["commit", "-q", "-m", "notes"]);
    let folder = repo.join("netops").join("configs");
    fs::create_dir_all(&folder).unwrap();
    let store = ConfigStore::new(temp.path().join("configs")).with_approvals(approvals.clone());
    store.set_git_repository(Some(folder.clone()));
    kept(&store, "r1", "hostname r1\n");
    (repo, folder, store)
}

/// Says yes to what the store shows of `folder`.
fn allow(store: &ConfigStore, folder: &Path) {
    let shown = store.outer_repository(folder).unwrap().expect("it asks");
    assert!(!shown.approved, "{shown:?}");
    store
        .approve_outer_repository(&shown.folder, &shown.repository)
        .unwrap();
}

fn back_up_r1(store: &ConfigStore) -> Option<GitOutcome> {
    store.commit_run("ws", &[host("r1")], "Config backup")
}

/// #358: a subfolder of some other repository's work tree is refused until
/// the user allowed it, and nothing is written into it; its own repository
/// needs no yes.
#[test]
fn a_subfolder_of_another_repository_is_refused_until_it_is_allowed() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let approvals = Approvals::in_data_folder(&temp.path().join("data"));
    let (repo, folder, store) = outer(&temp, &approvals);

    let reason = failed(back_up_r1(&store));
    assert!(reason.contains("inside another git repository"), "{reason}");
    assert!(reason.contains("Settings"), "{reason}");
    assert!(!folder.join("Site").exists(), "nothing is written there");
    assert!(!repo.join(".git/enodix-workspace").exists());
    assert_eq!(commits(&repo), 1);

    // Kept on this computer: another store there goes by it too, and one
    // with other approvals does not.
    allow(&store, &folder);
    let again = ConfigStore::new(temp.path().join("configs"))
        .with_approvals(Approvals::in_data_folder(&temp.path().join("data")));
    assert!(again.outer_repository(&folder).unwrap().unwrap().approved);
    let elsewhere = ConfigStore::new(temp.path().join("configs"));
    elsewhere.set_git_repository(Some(folder.clone()));
    failed(back_up_r1(&elsewhere));

    let (count, files) = committed(back_up_r1(&store));
    assert_eq!((count, files), (1, vec!["Site/r1.cfg".to_string()]));
    assert_eq!(commits(&repo), 2);
    assert!(matches!(
        back_up_r1(&store),
        Some(GitOutcome::Unchanged { hosts: 1, .. })
    ));

    // Another folder of the same repository is another question.
    let other = repo.join("elsewhere");
    fs::create_dir_all(&other).unwrap();
    assert!(!store.outer_repository(&other).unwrap().unwrap().approved);

    // A repository of its own in that folder needs none.
    git(&other, &["init", "-q"]);
    assert_eq!(store.outer_repository(&other), Ok(None));
    assert_eq!(store.outer_repository(&repo), Ok(None));
}

/// What was allowed is this folder in this repository: when the folder
/// belongs to another one by then, the yes counts for neither.
#[test]
fn a_yes_counts_only_for_the_repository_that_was_shown() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let approvals = Approvals::in_memory();
    let (repo, folder, store) = outer(&temp, &approvals);
    let shown = store.outer_repository(&folder).unwrap().unwrap();

    git(&repo.join("netops"), &["init", "-q"]);
    let error = store
        .approve_outer_repository(&shown.folder, &shown.repository)
        .unwrap_err();
    assert!(error.contains("no longer"), "{error}");
    fs::remove_dir_all(repo.join("netops/.git")).unwrap();
    allow(&store, &folder);
    git(&repo.join("netops"), &["init", "-q"]);
    let reason = failed(back_up_r1(&store));
    assert!(reason.contains("has not been allowed"), "{reason}");
    assert!(!folder.join("Site").exists());
}

/// Whoever writes to the repository around an allowed folder can make that
/// folder a submodule, a repository of their choice: it is asked about,
/// also once they took it out of their repository again.
#[test]
fn a_submodule_is_asked_about_whatever_was_allowed_before() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let (repo, folder, store) = outer(&temp, &Approvals::in_memory());
    let theirs = repository_named(&temp, "theirs");
    git(&theirs, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    let add = |path: &str| {
        let from = theirs.to_str().unwrap();
        let allow = "protocol.file.allow=always";
        git(&repo, &["-c", allow, "submodule", "add", "-q", from, path]);
        git(&repo, &["commit", "-q", "-m", "a submodule"]);
    };
    allow(&store, &folder);
    fs::remove_dir_all(&folder).unwrap();
    add("netops/configs");
    let reason = failed(back_up_r1(&store));
    assert!(reason.contains("submodule"), "{reason}");
    assert!(!folder.join("Site").exists());

    let shown = store.outer_repository(&folder).unwrap().unwrap();
    assert_eq!(shown.folder, shown.repository);
    for (key, value) in [("user.name", "Tester"), ("user.email", "t@example.com")] {
        git(&folder, &["config", key, value]);
    }
    allow(&store, &folder);
    git(&folder, &["checkout", "-q", "--detach"]);
    assert!(failed(back_up_r1(&store)).contains("on no branch"));
    git(&folder, &["checkout", "-q", "-"]);
    git(&folder, &["config", "commit.gpgsign", "false"]);
    committed(back_up_r1(&store));

    // Git no longer says that it is one; without the yes it still asks.
    git(&repo, &["rm", "-q", "--cached", "netops/configs"]);
    let around = ["rev-parse", "--show-superproject-working-tree"];
    assert_eq!(git(&folder, &around).trim(), "");
    let fresh = ConfigStore::new(temp.path().join("configs"));
    fresh.set_git_repository(Some(folder.clone()));
    assert!(failed(back_up_r1(&fresh)).contains("submodule"));
}

/// The user works in that repository: what they changed and staged, inside
/// the backups' folder too, is in no commit and stays as it was.
#[test]
fn a_commit_into_an_outer_repository_holds_only_the_backups() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let (repo, folder, store) = outer(&temp, &Approvals::in_memory());
    allow(&store, &folder);
    fs::write(repo.join("notes.txt"), "second\n").unwrap();
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    fs::write(folder.join("readme.txt"), "staged beside\n").unwrap();
    git(&repo, &["add", "staged.txt", "netops/configs/readme.txt"]);
    fs::write(folder.join("loose.txt"), "loose\n").unwrap();
    let before = git(&repo, &["status", "--porcelain", "-uall"]);

    committed(back_up_r1(&store));
    let in_commit = git(&repo, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(in_commit.trim(), "netops/configs/Site/r1.cfg");
    assert_eq!(git(&repo, &["status", "--porcelain", "-uall"]), before);

    // Nor does a commit that the repository's hook refuses leave any of it
    // changed, or the backup staged.
    kept(&store, "r1", "hostname r1\nntp server 10.0.0.1\n");
    pre_commit_hook(&repo, "exit 1");
    failed(back_up_r1(&store));
    let staged = git(&repo, &["diff", "--cached", "--name-only"]);
    assert_eq!(
        staged.lines().collect::<Vec<_>>(),
        ["netops/configs/readme.txt", "staged.txt"]
    );
}

/// In the middle of something, or on no branch, that repository takes no
/// commit and nothing is written; the next backup after it does.
#[test]
fn a_busy_or_detached_outer_repository_is_left_alone() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let (repo, folder, store) = outer(&temp, &Approvals::in_memory());
    allow(&store, &folder);
    let branch = git(&repo, &["symbolic-ref", "--short", "HEAD"]);
    let branch = branch.trim();
    git(&repo, &["checkout", "-q", "-b", "side"]);
    fs::write(repo.join("notes.txt"), "side\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "side"]);
    git(&repo, &["checkout", "-q", branch]);
    fs::write(repo.join("notes.txt"), "main\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "main"]);
    let stops_at_a_conflict = |args: &[&str]| {
        let done = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(!done.status.success(), "git {args:?} meets a conflict");
    };
    let left_alone = |why: &str| {
        let before = git(&repo, &["status", "--porcelain", "-uall"]);
        let count = commits(&repo);
        let reason = failed(back_up_r1(&store));
        assert!(reason.contains(why), "{reason}");
        assert_eq!(git(&repo, &["status", "--porcelain", "-uall"]), before);
        assert_eq!(commits(&repo), count);
    };

    stops_at_a_conflict(&["merge", "side"]);
    left_alone("in the middle of a merge");
    git(&repo, &["merge", "--abort"]);
    stops_at_a_conflict(&["cherry-pick", "side"]);
    left_alone("in the middle of a cherry-pick");
    git(&repo, &["cherry-pick", "--abort"]);
    stops_at_a_conflict(&["rebase", "side"]);
    left_alone("in the middle of a rebase");
    git(&repo, &["rebase", "--abort"]);
    git(&repo, &["checkout", "-q", "--detach"]);
    left_alone("on no branch");
    git(&repo, &["checkout", "-q", branch]);

    committed(back_up_r1(&store));

    // What is prepared but not committed keeps its message.
    git(&repo, &["merge", "-q", "--squash", "-Xtheirs", "side"]);
    let prepared = repo.join(".git").join("SQUASH_MSG");
    let message = fs::read_to_string(&prepared).unwrap();
    left_alone("commit prepared");
    assert_eq!(fs::read_to_string(&prepared).unwrap(), message);
    // Given up, with only the message left: nothing is waiting any more.
    git(&repo, &["restore", "--staged", "--worktree", "."]);
    assert!(prepared.exists());
    kept(&store, "r1", "hostname r1\nntp server 10.0.0.2\n");
    committed(back_up_r1(&store));

    // A conflict elsewhere in the repository.
    fs::write(repo.join("notes.txt"), "stashed\n").unwrap();
    git(&repo, &["stash", "-q"]);
    fs::write(repo.join("notes.txt"), "newer\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "newer"]);
    stops_at_a_conflict(&["stash", "pop"]);
    left_alone("in conflict");
    git(&repo, &["reset", "-q", "--hard"]);

    // A conflict that nothing but the index tells of (a stash put back), in
    // the backup's own file: it is not marked as solved.
    let file = folder.join("Site").join("r1.cfg");
    fs::write(&file, "stashed\n").unwrap();
    git(&repo, &["stash", "-q"]);
    fs::write(&file, "other\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "other"]);
    stops_at_a_conflict(&["stash", "pop"]);
    left_alone("in conflict");
    assert!(fs::read_to_string(&file).unwrap().contains("<<<<<<<"));
}

/// #358: a relative path would resolve against wherever the app was
/// started; it is refused.
#[test]
fn a_relative_repository_path_is_refused() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some("configs-repo".into()));
    kept(&store, "r1", "hostname r1\n");
    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(reason.contains("not a full path"), "{reason}");
}

/// Whoever writes to the repository around an allowed folder can put files
/// in it that make a repository of the folder itself, settings and hooks
/// included: nothing is committed there and none of them runs.
#[cfg(unix)]
#[test]
fn a_folder_that_holds_files_of_gits_own_is_no_repository() {
    use std::os::unix::fs::PermissionsExt;
    if !git_installed() {
        return;
    }
    for own in ["netops/configs", "netops"] {
        let temp = TempDir::new().unwrap();
        let (repo, folder, store) = outer(&temp, &Approvals::in_memory());
        allow(&store, &folder);
        committed(back_up_r1(&store));

        let ran = temp.path().join("ran");
        let own = repo.join(own);
        for name in ["objects", "refs/heads", "hooks"] {
            fs::create_dir_all(own.join(name)).unwrap();
        }
        fs::write(own.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let settings = format!(
            "[core]\nbare = false\nworktree = {}\n[user]\nname = T\nemail = t@example.com\n",
            repo.display()
        );
        fs::write(own.join("config"), settings).unwrap();
        for hook in ["pre-commit", "post-index-change"] {
            let hook = own.join("hooks").join(hook);
            fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }

        kept(&store, "r1", "hostname r1\nend\n");
        let reason = failed(back_up_r1(&store));
        assert!(reason.contains("git's own folder"), "{reason}");
        assert!(!ran.exists());
        assert!(store.outer_repository(&folder).is_err());
        assert_eq!(commits(&repo), 2);
    }
}

/// A folder that became a link, kept in its repository, to another
/// repository of the user's asks again; a link the user made does not.
#[test]
fn a_committed_link_to_another_repository_is_asked_about() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let (repo, folder, store) = outer(&temp, &Approvals::in_memory());
    allow(&store, &folder);
    let tool = repository_named(&temp, "public-tool");
    let mine = temp.path().join("mine");
    if !folder_link(&tool, &mine) {
        return;
    }
    assert_eq!(store.outer_repository(&mine), Ok(None));

    #[cfg(not(unix))]
    let _ = repo;
    #[cfg(unix)]
    {
        fs::remove_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink("../../public-tool", &folder).unwrap();
        git(&repo, &["add", "netops/configs"]);
        git(&repo, &["commit", "-q", "-m", "a link"]);
        let reason = failed(back_up_r1(&store));
        assert!(reason.contains("goes through a link"), "{reason}");
        assert!(!tool.join("Site").exists());

        // Also behind a link of the user's own.
        let behind = temp.path().join("behind");
        assert!(folder_link(&folder, &behind));
        assert!(!store.outer_repository(&behind).unwrap().unwrap().approved);

        allow(&store, &folder);
        committed(back_up_r1(&store));
        assert!(tool.join("Site/r1.cfg").exists());
    }
}

/// A file outside the repository that a planted link points at.
fn victim(temp: &TempDir) -> std::path::PathBuf {
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let file = outside.join("r1.cfg");
    fs::write(&file, "precious\n").unwrap();
    file
}

/// A symbolic link to a file, or `false` when the system does not let this
/// user make one (Windows without developer mode or the privilege).
fn file_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    match made {
        Ok(()) => true,
        Err(error) => {
            eprintln!("skipped: no symbolic link could be made ({error})");
            false
        }
    }
}

/// A link to a folder: a symbolic link on Unix, a junction on Windows (no
/// privilege needed); `false` when it could not be made.
fn folder_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link).is_ok();
    #[cfg(windows)]
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|output| output.status.success());
    if !made {
        eprintln!("skipped: no folder link could be made");
    }
    made
}

/// #358: a link planted as a host's file is not written through: that
/// host's file fails with the reason, the others are committed.
#[test]
fn a_link_as_the_host_s_file_is_not_followed() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let target = victim(&temp);
    fs::create_dir_all(repo.join("Site")).unwrap();
    if !file_link(&target, &repo.join("Site").join("r1.cfg")) {
        return;
    }
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");
    kept(&store, "r2", "hostname r2\n");

    let outcome = store.commit_run("ws", &[host("r1"), host("r2")], "Config backup");
    let Some(GitOutcome::Committed {
        hosts,
        files,
        refused,
        ..
    }) = &outcome
    else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        (*hosts, files.clone()),
        (2, vec!["Site/r2.cfg".to_string()])
    );
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].file, "Site/r1.cfg");
    assert!(refused[0].reason.contains("link"), "{refused:?}");
    let summary = outcome.as_ref().unwrap().summary();
    assert!(summary.contains("Not written: Site/r1.cfg ("), "{summary}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "precious\n");

    // Alone, it fails the run, saying why.
    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(
        reason.contains("Site/r1.cfg") && reason.contains("link"),
        "{reason}"
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "precious\n");
}

/// #358: a folder of the tree that is a link (a junction on Windows) is
/// not gone through.
#[test]
fn a_link_as_a_parent_folder_is_not_followed() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let target = victim(&temp);
    if !folder_link(target.parent().unwrap(), &repo.join("Site")) {
        return;
    }
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");
    let other = HostId::new("Lab/r9.yaml");
    store.save("ws", &other, "hostname r9\n", None).unwrap();

    let outcome = store.commit_run("ws", &[host("r1"), other], "Config backup");
    let Some(GitOutcome::Committed { files, refused, .. }) = &outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(files, &["Lab/r9.cfg"]);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].file, "Site/r1.cfg");
    assert!(refused[0].reason.contains("link"), "{refused:?}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "precious\n");
    let outside: Vec<_> = fs::read_dir(target.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(outside, ["r1.cfg"], "nothing else is left there");
}

/// #358: a file with another hard link (to a file outside the repository)
/// is neither written through nor replaced.
#[test]
fn a_hard_linked_host_file_is_not_written() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let target = victim(&temp);
    fs::create_dir_all(repo.join("Site")).unwrap();
    let planted = repo.join("Site").join("r1.cfg");
    fs::hard_link(&target, &planted).unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");

    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(reason.contains("hard links"), "{reason}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "precious\n");
    assert_eq!(fs::read_to_string(&planted).unwrap(), "precious\n");
}

/// #358: a host's file that is already there (a plain file) is replaced
/// with the new text, and nothing of the write is left beside it.
#[test]
fn a_changed_file_is_replaced_and_nothing_is_left_beside_it() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");
    committed(store.commit_run("ws", &[host("r1")], "Config backup"));
    kept(&store, "r1", "hostname r1\ninterface Loopback1\n");
    committed(store.commit_run("ws", &[host("r1")], "Config backup"));

    assert_eq!(
        fs::read_to_string(repo.join("Site").join("r1.cfg")).unwrap(),
        "hostname r1\ninterface Loopback1\n"
    );
    let names: Vec<_> = fs::read_dir(repo.join("Site"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["r1.cfg"]);
    assert!(git(&repo, &["status", "--porcelain"]).trim().is_empty());
}

#[test]
fn a_run_is_one_commit_and_an_unchanged_run_makes_none() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");
    kept(&store, "r2", "hostname r2\n");

    let hosts = [host("r1"), host("r2")];
    let (count, mut files) = committed(store.commit_run("ws", &hosts, "Config backup"));
    files.sort();
    assert_eq!(count, 2);
    assert_eq!(files, ["Site/r1.cfg", "Site/r2.cfg"]);
    assert_eq!(commits(&repo), 1);
    assert_eq!(
        fs::read_to_string(repo.join("Site").join("r1.cfg")).unwrap(),
        "hostname r1\n"
    );
    let message = git(&repo, &["log", "-1", "--format=%B"]);
    assert!(message.contains("Config backup"), "{message}");
    assert!(message.contains("2 host(s), 2 changed"), "{message}");
    assert!(message.contains("Site/r1.cfg"), "{message}");

    // The same configurations again: nothing to commit.
    assert_eq!(
        store.commit_run("ws", &hosts, "Config backup"),
        Some(GitOutcome::Unchanged {
            hosts: 2,
            refused: vec![]
        })
    );
    assert_eq!(commits(&repo), 1);

    // One host changed: a second commit with that file alone.
    kept(&store, "r2", "hostname r2\ninterface Loopback1\n");
    let (count, files) = committed(store.commit_run("ws", &hosts, "Config backup"));
    assert_eq!((count, files), (2, vec!["Site/r2.cfg".to_string()]));
    assert_eq!(commits(&repo), 2);
    let message = git(&repo, &["log", "-1", "--format=%B"]);
    assert!(message.contains("2 host(s), 1 changed"), "{message}");
}

#[test]
fn only_the_runs_own_files_are_committed_in_a_dirty_tree() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    fs::write(repo.join("notes.txt"), "first\n").unwrap();
    git(&repo, &["add", "notes.txt"]);
    git(&repo, &["commit", "-q", "-m", "notes"]);
    // Unrelated work: a change, a staged file and an untracked one.
    fs::write(repo.join("notes.txt"), "second\n").unwrap();
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    git(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("untracked.txt"), "loose\n").unwrap();

    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");
    committed(store.commit_run("ws", &[host("r1")], "Config backup"));

    let in_commit = git(&repo, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(in_commit.trim(), "Site/r1.cfg");
    let status = git(&repo, &["status", "--porcelain"]);
    assert!(status.contains("M notes.txt"), "{status}");
    assert!(status.contains("A  staged.txt"), "{status}");
    assert!(status.contains("?? untracked.txt"), "{status}");
}

#[test]
fn a_folder_that_is_not_a_repository_is_reported() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let plain = temp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    kept(&store, "r1", "hostname r1\n");

    store.set_git_repository(Some(plain.clone()));
    match store.commit_run("ws", &[host("r1")], "Config backup") {
        Some(GitOutcome::Failed { reason }) => {
            assert!(reason.contains("not a git repository"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert!(!plain.join("Site").exists(), "nothing is written there");

    store.set_git_repository(Some(temp.path().join("gone")));
    match store.commit_run("ws", &[host("r1")], "Config backup") {
        Some(GitOutcome::Failed { reason }) => {
            assert!(reason.contains("not a folder"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

fn workspace(temp: &TempDir, server: &TestSshServer) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(root.join("Site")).unwrap();
    fs::write(root.join("Site/_folder.yaml"), "credential_profile: lab\n").unwrap();
    fs::write(
        root.join("Site/r1.yaml"),
        format!(
            "address: 127.0.0.1\nport: {}\nplatform: eos\n",
            server.port()
        ),
    )
    .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    workspace
}

fn credentials(workspace: &Workspace) -> MemoryStore {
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

/// Runs a backup of the `Site` folder; its host's outcome and the git
/// store's, if the job reported one.
async fn back_up(
    workspace: &Workspace,
    configs: &ConfigStore,
) -> (SaveOutcome, Option<GitOutcome>) {
    let credentials = credentials(workspace);
    let plan: JobPlan = job::plan(
        workspace,
        &Profiles::new(&credentials, workspace),
        &JobTarget::Folder {
            path: "Site".into(),
        },
        &JobStep::ConfigBackup,
    )
    .unwrap();
    let options = JobOptions {
        approvals: support::jobs::approving(&plan),
        configs: Some(configs.clone()),
        ..JobOptions::default()
    };
    // Kept as the app keeps its runs, with what the git store did (#532).
    let kept = TempDir::new().unwrap();
    let runs = RunStore::new(kept.path());
    let id = workspace.id().unwrap();
    let target = JobTarget::Folder {
        path: "Site".into(),
    };
    let mut recorder = runs.begin(id, &target, &plan).unwrap();
    let mut job = job::start(&support::manager(), plan, options).unwrap();
    let mut git = None;
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            let event = job.next().await.expect("the job ended without a report");
            recorder.record(&event).unwrap();
            match event {
                JobEvent::GitStore { outcome } => git = Some(outcome),
                JobEvent::Finished(report) => return report,
                _ => {}
            }
        }
    })
    .await
    .expect("the job did not finish");
    assert_eq!(runs.run(id, recorder.id()).unwrap().git_store, git);
    let outcome = report.hosts[0]
        .backup
        .clone()
        .unwrap_or_else(|| panic!("no backup: {:?}", report.hosts[0].state));
    (outcome, git)
}

#[tokio::test]
async fn a_backup_job_commits_its_run_and_never_fails_for_the_store() {
    if !git_installed() {
        return;
    }
    let server = TestSshServer::start_device("r1").await;
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp, &server);
    let repo = repository(&temp);
    let configs = ConfigStore::new(temp.path().join("configs"));

    // Off: no event.
    let (outcome, git_store) = back_up(&workspace, &configs).await;
    assert!(matches!(outcome, SaveOutcome::Saved { .. }));
    assert_eq!(git_store, None);

    // On: the run's newest configuration is committed (the version was
    // kept before; this run found it unchanged and the repository is new).
    configs.set_git_repository(Some(repo.clone()));
    let (outcome, git_store) = back_up(&workspace, &configs).await;
    assert!(matches!(outcome, SaveOutcome::Unchanged { .. }));
    match git_store {
        Some(GitOutcome::Committed { hosts, files, .. }) => {
            assert_eq!((hosts, files), (1, vec!["Site/r1.cfg".to_string()]));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(commits(&repo), 1);
    let text = fs::read_to_string(repo.join("Site").join("r1.cfg")).unwrap();
    assert!(text.contains("hostname r1"), "{text}");

    // Again, nothing changed: no second commit.
    let (_, git_store) = back_up(&workspace, &configs).await;
    assert_eq!(
        git_store,
        Some(GitOutcome::Unchanged {
            hosts: 1,
            refused: vec![]
        })
    );
    assert_eq!(commits(&repo), 1);

    // A change on the device is a new version and a second commit.
    server.configure("interface Loopback9");
    let (outcome, git_store) = back_up(&workspace, &configs).await;
    assert!(matches!(outcome, SaveOutcome::Saved { .. }));
    assert!(matches!(git_store, Some(GitOutcome::Committed { .. })));
    assert_eq!(commits(&repo), 2);

    // A repository that cannot be used does not fail the backup: it is
    // reported, and the version is kept.
    let plain = temp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    configs.set_git_repository(Some(plain));
    server.configure("interface Loopback10");
    let (outcome, git_store) = back_up(&workspace, &configs).await;
    assert!(matches!(outcome, SaveOutcome::Saved { .. }));
    assert!(matches!(git_store, Some(GitOutcome::Failed { .. })));
    assert_eq!(
        configs
            .versions(workspace.id().unwrap(), &host("r1"))
            .unwrap()
            .len(),
        3
    );
}

/// Installs `script` (a shell script) as the repository's pre-commit hook.
fn pre_commit_hook(repo: &Path, script: &str) {
    hook(repo, "pre-commit", script);
}

fn hook(repo: &Path, name: &str, script: &str) {
    let hook = repo.join(".git").join("hooks").join(name);
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_host_named_like_a_pattern_commits_only_its_own_file() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    fs::create_dir_all(repo.join("Site")).unwrap();
    fs::write(repo.join("Site").join("r1.cfg"), "mine\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    fs::write(repo.join("Site").join("r1.cfg"), "mine, edited\n").unwrap();

    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r[1]", "hostname r[1]\n");
    let (_, files) = committed(store.commit_run("ws", &[host("r[1]")], "Config backup"));
    assert_eq!(files, ["Site/r[1].cfg"]);

    let in_commit = git(&repo, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(in_commit.trim(), "Site/r[1].cfg");
    let status = git(&repo, &["status", "--porcelain"]);
    assert!(status.contains("M Site/r1.cfg"), "{status}");
}

#[test]
fn a_thousand_hosts_do_not_ride_on_the_command_line() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    let names: Vec<String> = (0..1500)
        .map(|n| format!("router-with-a-long-name-{n:04}"))
        .collect();
    for name in &names {
        kept(&store, name, &format!("hostname {name}\n"));
    }
    let hosts: Vec<HostId> = names.iter().map(|name| host(name)).collect();
    let (count, files) = committed(store.commit_run("ws", &hosts, "Config backup"));
    assert_eq!((count, files.len()), (1500, 1500));
    assert_eq!(commits(&repo), 1);
}

#[test]
fn a_hook_that_hangs_once_is_stopped_and_the_next_backup_commits() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    pre_commit_hook(&repo, HANGS_ONCE);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    store.set_git_timeout(std::time::Duration::from_secs(2));
    kept(&store, "r1", "hostname r1\n");

    let started = std::time::Instant::now();
    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(reason.contains("did not finish within 2 s"), "{reason}");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    assert_eq!(commits(&repo), 0);

    the_repository_is_free(&repo);
    store.set_git_timeout(std::time::Duration::from_secs(60));
    let (_, files) = committed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert_eq!(files, ["Site/r1.cfg"]);
    assert_eq!(commits(&repo), 1);
}

/// A hook's script that hangs at its first call and is well after it.
const HANGS_ONCE: &str = "[ -e .git/hung ] && exit 0\ntouch .git/hung\nsleep 30";

/// #531: git's own locks are gone, nothing of a run that failed is staged,
/// and the user can go on.
fn the_repository_is_free(repo: &Path) {
    let mut folders = vec![repo.join(".git")];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            assert!(path.extension().is_none_or(|e| e != "lock"), "{path:?}");
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    let staged = git(repo, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "");
    fs::write(repo.join("notes.txt"), "mine\n").unwrap();
    git(repo, &["add", "notes.txt"]);
    git(repo, &["rm", "-q", "--cached", "notes.txt"]);
}

/// #531: a git that does not stop when it is asked is killed, as every one
/// is on Windows, and what it held is let go for it, whichever hook it waits
/// for: before the commit, while it moves the branch, or once it has written
/// an index.
#[cfg(unix)]
#[test]
fn the_locks_of_a_git_that_had_to_be_killed_are_removed() {
    if !git_installed() {
        return;
    }
    // A stopped process does not act on being asked; it can be killed.
    let hangs = "[ -e .git/hung ] && exit 0\ntouch .git/hung\nkill -STOP $PPID\nsleep 30";
    // `git add` writes the index first: only the commit after it hangs.
    let in_the_commit = format!("[ -e .git/added ] || {{ touch .git/added; exit 0; }}\n{hangs}");
    for (name, script) in [
        ("pre-commit", hangs),
        ("reference-transaction", hangs),
        ("post-index-change", hangs),
        ("post-index-change", &in_the_commit),
    ] {
        let temp = TempDir::new().unwrap();
        let repo = repository(&temp);
        hook(&repo, name, script);
        let store = ConfigStore::new(temp.path().join("configs"));
        store.set_git_repository(Some(repo.clone()));
        store.set_git_timeout(std::time::Duration::from_secs(1));
        kept(&store, "r1", "hostname r1\n");

        let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
        assert!(reason.contains("did not finish"), "{name}: {reason}");
        assert!(repo.join(".git").join("hung").exists(), "{name}");
        assert_eq!(commits(&repo), 0, "{name}");

        the_repository_is_free(&repo);
        store.set_git_timeout(std::time::Duration::from_secs(60));
        committed(store.commit_run("ws", &[host("r1")], "Config backup"));
        assert_eq!(commits(&repo), 1, "{name}");
    }
}

/// #531: a lock that is not the app's own stays, whether it was there first
/// or came once the app's git had let its own go.
#[test]
fn the_lock_of_another_git_is_never_removed() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let lock = repo.join(".git").join("index.lock");
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    store.set_git_timeout(std::time::Duration::from_secs(2));
    kept(&store, "r1", "hostname r1\n");

    fs::write(&lock, "").unwrap();
    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(reason.contains("index.lock"), "{reason}");
    assert!(lock.exists());
    fs::remove_file(&lock).unwrap();

    store.set_git_timeout(std::time::Duration::from_secs(6));
    // The commit is made by the time this hook runs: the user's git, which
    // it stands for, can lock the index again.
    let stopped = if cfg!(unix) { "kill -STOP $PPID\n" } else { "" };
    hook(
        &repo,
        "post-commit",
        &format!("touch .git/index.lock\n{stopped}sleep 30"),
    );
    let reason = failed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(reason.contains("did not finish"), "{reason}");
    assert_eq!(commits(&repo), 1);
    assert!(lock.exists());
}

/// #531: a file system monitor, which git asks before it locks the index,
/// is left out of it: one that hangs holds up no backup, and the lock the
/// user's git takes meanwhile cannot be taken for the app's.
#[test]
fn a_file_system_monitor_that_hangs_holds_up_no_backup() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    hook(&repo, "monitor", "touch .git/monitor-ran\nsleep 30");
    git(&repo, &["config", "core.fsmonitor", ".git/hooks/monitor"]);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    store.set_git_timeout(std::time::Duration::from_secs(20));
    kept(&store, "r1", "hostname r1\n");

    committed(store.commit_run("ws", &[host("r1")], "Config backup"));
    assert!(!repo.join(".git").join("monitor-ran").exists());
}

/// #531: files are named after a host's place in its workspace, so a
/// repository takes one workspace, and another is told why.
#[test]
fn two_workspaces_never_write_into_one_repository() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    for (workspace, text) in [("acme", "hostname acme\n"), ("other", "hostname other\n")] {
        store.save(workspace, &host("fw1"), text, None).unwrap();
    }
    let hosts = [host("fw1")];
    let file = |repo: &Path| fs::read_to_string(repo.join("Site").join("fw1.cfg")).unwrap();

    committed(store.commit_run("acme", &hosts, "Config backup"));
    let reason = failed(store.commit_run("other", &hosts, "Config backup"));
    assert!(reason.contains("another workspace"), "{reason}");
    assert!(reason.contains("Settings"), "{reason}");
    assert_eq!(file(&repo), "hostname acme\n");
    assert_eq!(commits(&repo), 1);
    // What says whose it is does not show up in the user's repository.
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");

    // With one of its own, each goes on.
    let second = repository_named(&temp, "second");
    store.set_git_repositories(GitRepositories {
        others: Some(repo.clone()),
        own: [("other".to_string(), Some(second.clone()))].into(),
    });
    committed(store.commit_run("other", &hosts, "Config backup"));
    assert_eq!(file(&second), "hostname other\n");
    store
        .save("acme", &host("fw1"), "hostname acme2\n", None)
        .unwrap();
    committed(store.commit_run("acme", &hosts, "Config backup"));
    assert_eq!(file(&repo), "hostname acme2\n");

    // One with none is committed nowhere.
    store.set_git_repositories(GitRepositories {
        others: Some(repo.clone()),
        own: [("other".to_string(), None)].into(),
    });
    assert_eq!(store.commit_run("other", &hosts, "Config backup"), None);
}

/// #531: two work trees of one repository are two places for files.
#[test]
fn a_work_tree_of_its_own_takes_another_workspace() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let tree = temp.path().join("tree");
    git(&repo, &["worktree", "add", "-q", &tree.to_string_lossy()]);
    let store = ConfigStore::new(temp.path().join("configs"));
    for (workspace, folder) in [("acme", &repo), ("other", &tree)] {
        store.set_git_repository(Some(folder.clone()));
        let text = format!("hostname {workspace}\n");
        store.save(workspace, &host("fw1"), &text, None).unwrap();
        committed(store.commit_run(workspace, &[host("fw1")], "Config backup"));
    }
}

#[test]
fn a_refused_commit_leaves_nothing_staged() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    pre_commit_hook(&repo, "echo refused >&2\nexit 1");
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    git(&repo, &["add", "staged.txt"]);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");

    match store.commit_run("ws", &[host("r1")], "Config backup") {
        Some(GitOutcome::Failed { reason }) => assert!(reason.contains("commit"), "{reason}"),
        other => panic!("{other:?}"),
    }
    let status = git(&repo, &["status", "--porcelain"]);
    assert!(status.contains("A  staged.txt"), "{status}");
    assert!(status.contains("?? Site/"), "{status}");
    assert!(!status.contains("A  Site"), "{status}");
}

/// The reason is kept with the run (#532), so what a hook prints is cut.
#[test]
fn what_a_noisy_hook_prints_is_cut() {
    if !git_installed() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    pre_commit_hook(
        &repo,
        "i=0\nwhile [ $i -lt 500 ]; do echo \"line $i é is refused\" >&2; i=$((i+1)); done\nexit 1",
    );
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    kept(&store, "r1", "hostname r1\n");

    match store.commit_run("ws", &[host("r1")], "Config backup") {
        Some(GitOutcome::Failed { reason }) => {
            assert!(reason.contains("line 0 é is refused"), "{reason}");
            assert!(reason.ends_with("(and more)"), "{reason}");
            assert!(reason.chars().count() < 2100, "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

/// #346: what the git store commits is masked with the host platform's own
/// patterns too, and a line the check had to mask is reported with the
/// commit.
#[tokio::test]
async fn a_platform_s_secret_patterns_mask_the_commit_and_the_check_is_reported() {
    if !git_installed() {
        return;
    }
    let server = TestSshServer::start_device("r1").await;
    server.configure("cloud-token Abc123Token");
    server.configure(" authentication local pre-share key Leaked123");
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp, &server);
    let root = workspace.root().to_path_buf();
    fs::write(
        root.join("_platforms.yaml"),
        "eos:\n  secret_patterns: 'cloud-token (\\S+)'\n",
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let repo = repository(&temp);
    let configs = ConfigStore::new(temp.path().join("configs"));
    configs.set_git_repository(Some(repo.clone()));

    let (_, git_store) = back_up(&workspace, &configs).await;
    let text = fs::read_to_string(repo.join("Site").join("r1.cfg")).unwrap();
    assert!(text.contains("cloud-token <masked>\n"), "{text}");
    assert!(
        !text.contains("Leaked123") && !text.contains("Abc123Token"),
        "{text}"
    );
    let line = text
        .lines()
        .position(|line| line.contains("pre-share key <masked>"))
        .expect("the line")
        + 1;
    let Some(outcome @ GitOutcome::Committed { .. }) = git_store else {
        panic!("{git_store:?}")
    };
    let GitOutcome::Committed {
        may_hold_secret, ..
    } = &outcome
    else {
        unreachable!()
    };
    assert_eq!(may_hold_secret.len(), 1);
    assert_eq!(may_hold_secret[0].file, "Site/r1.cfg");
    assert_eq!(may_hold_secret[0].lines, vec![line]);
    assert!(
        outcome.summary().contains(&format!(
            "May hold a secret (masked by the check, worth a look): Site/r1.cfg line {line}."
        )),
        "{}",
        outcome.summary()
    );
    // The kept version is the device's text.
    let versions = configs
        .versions(workspace.id().unwrap(), &host("r1"))
        .unwrap();
    let kept = configs
        .read(workspace.id().unwrap(), &host("r1"), &versions[0].id)
        .unwrap();
    assert!(kept.contains("Abc123Token") && kept.contains("Leaked123"));
}
