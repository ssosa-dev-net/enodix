//! Synchronise (#165, part 2) through `enodix_core::files::FileBrowsers`,
//! against the test SSH server: the differences shown before anything
//! moves, a mirror either way, both ways with the newer winning, deletion
//! only on a yes of its own and only after every copy went through, and the
//! safety rules of whole folders (links, case, cancel, no kept parts).

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use enodix_core::files::{
    BrowseError, BrowserEvent, BrowserId, FileBrowsers, FolderRunId, FolderSummary, Outcome, Side,
    SyncMode, SyncPlan, SyncReason,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

const HOST: &str = "r1";

async fn connected(remote: &Path) -> (TestSshServer, FileBrowsers, BrowserId) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    let event = tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event");
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
    (server, browsers, id)
}

/// Every file under `root` by its path with `/`, with its bytes.
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(base: &Path, folder: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(format!("{rel}/"), None);
                walk(base, &path, out);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Writes `bytes` to `path` with the modification time `age` seconds ago.
fn write_aged(path: &Path, bytes: &[u8], age: u64) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
    let time = SystemTime::now() - Duration::from_secs(age);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn names(items: &[enodix_core::files::SyncItem]) -> Vec<&str> {
    let mut names: Vec<_> = items.iter().map(|item| item.path.as_str()).collect();
    names.sort();
    names
}

async fn finish(browsers: &FileBrowsers, run: FolderRunId) -> FolderSummary {
    tokio::time::timeout(WAIT, browsers.folder_summary(run))
        .await
        .expect("the run ends in time")
        .expect("a summary")
}

/// Local and remote folders to compare: both hold `same.txt`; here only
/// `new.txt` and `sub/deep.txt`; `changed.txt` differs in size; `extra.txt`
/// and `old/gone.txt` are on the device only.
fn lay_out(local: &Path, remote: &Path) {
    write_aged(&local.join("same.txt"), b"same", 5000);
    write_aged(&remote.join("same.txt"), b"same", 5000);
    write_aged(&local.join("new.txt"), b"brand new", 100);
    write_aged(&local.join("sub/deep.txt"), b"deep", 100);
    write_aged(&local.join("changed.txt"), b"longer now", 100);
    write_aged(&remote.join("changed.txt"), b"short", 5000);
    write_aged(&remote.join("extra.txt"), b"extra", 100);
    write_aged(&remote.join("old/gone.txt"), b"gone", 100);
}

async fn plan(
    browsers: &FileBrowsers,
    id: BrowserId,
    local: &Path,
    mode: SyncMode,
    delete: bool,
) -> SyncPlan {
    browsers
        .plan_sync(id, local, "/", mode, delete)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_differences_are_shown_before_anything_moves_and_a_second_run_finds_none() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    lay_out(local.path(), remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;
    let before = (tree(local.path()), tree(remote.path()));

    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!(names(&plan.up), ["changed.txt", "new.txt", "sub/deep.txt"]);
    assert_eq!(plan.up_count, 3);
    assert_eq!(plan.up_bytes, 10 + 9 + 4);
    let reason = |name: &str| plan.up.iter().find(|i| i.path == name).unwrap().reason;
    assert_eq!(reason("changed.txt"), SyncReason::Size);
    assert_eq!(reason("new.txt"), SyncReason::New);
    assert_eq!(plan.down_count, 0);
    assert_eq!(plan.same, 1);
    assert_eq!(plan.folders_up, 1);
    // Deletion is off: what is only on the device is counted, not listed.
    assert!(plan.deletes.is_empty());
    assert_eq!(plan.extra, 2);
    // Nothing moved by planning.
    assert_eq!((tree(local.path()), tree(remote.path())), before);

    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    assert_eq!(started.added.len(), 3);
    let summary = finish(&browsers, started.run).await;
    assert_eq!((summary.done, summary.deleted), (3, 0));
    assert!(summary.failed.is_empty());

    let remote_tree = tree(remote.path());
    assert_eq!(remote_tree["new.txt"], Some(b"brand new".to_vec()));
    assert_eq!(remote_tree["sub/deep.txt"], Some(b"deep".to_vec()));
    assert_eq!(remote_tree["changed.txt"], Some(b"longer now".to_vec()));
    // Not deleted: deletion was off.
    assert!(remote_tree.contains_key("extra.txt"));
    assert!(remote_tree.contains_key("old/gone.txt"));
    assert!(!remote_tree.keys().any(|name| name.contains(".part")));

    // The copies carry their source's time, so nothing differs now.
    let again = self::plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!((again.up_count, again.down_count), (0, 0), "{again:?}");
    assert_eq!(again.same, 4);
}

#[tokio::test]
async fn nothing_is_deleted_without_a_yes_of_its_own() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    lay_out(local.path(), remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    let mut gone: Vec<_> = plan
        .deletes
        .iter()
        .map(|d| (d.path.as_str(), d.side, d.folder))
        .collect();
    gone.sort_by_key(|g| g.0);
    assert_eq!(
        gone,
        [
            ("extra.txt", Side::Remote, false),
            ("old", Side::Remote, true),
            ("old/gone.txt", Side::Remote, false),
        ]
    );
    assert_eq!(plan.delete_count, 3);
    assert_eq!(plan.delete_bytes, 5 + 4);
    assert_eq!(tree(remote.path()).len(), 5);

    // Yes to the copies, no to the deletions.
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!((summary.done, summary.deleted), (3, 0));
    assert!(tree(remote.path()).contains_key("extra.txt"));
    assert!(tree(remote.path()).contains_key("old/gone.txt"));

    // A plan made without deleting cannot be started with it.
    let plain = self::plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert!(matches!(
        browsers.start_sync(plain.id, false, true, false).await,
        Err(BrowseError::BadName { .. })
    ));
    browsers.discard_plan(plain.id);

    // The separate yes.
    let again = self::plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    assert_eq!(again.up_count, 0);
    let (started, _) = browsers
        .start_sync(again.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.deleted, 3, "{summary:?}");
    assert!(summary.failed.is_empty());
    assert_eq!(tree(remote.path()), tree(local.path()));
}

#[tokio::test]
async fn a_file_that_changed_since_the_plan_is_kept_not_deleted() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    lay_out(local.path(), remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    // Someone writes to the device's file after the plan.
    fs::write(remote.path().join("extra.txt"), b"extra, and more").unwrap();

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert!(
        summary
            .failed
            .iter()
            .any(|f| f.path == "extra.txt" && f.reason.contains("changed")),
        "{summary:?}"
    );
    assert!(remote.path().join("extra.txt").exists());
    // Its folder was not touched either: it is still there with the file
    // that could be deleted gone only if it was still as planned.
    assert_eq!(summary.deleted, 2, "{summary:?}");
}

#[tokio::test]
async fn deletion_waits_for_every_copy_and_is_held_when_one_fails() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    lay_out(local.path(), remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    // A file to send is gone by the time of the yes.
    fs::remove_file(local.path().join("new.txt")).unwrap();

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 2);
    assert_eq!(summary.failed.len(), 1);
    assert_eq!(summary.deleted, 0);
    assert!(summary.deletes_held.is_some(), "{summary:?}");
    assert!(remote.path().join("extra.txt").exists());
    assert!(remote.path().join("old/gone.txt").exists());
}

/// A copy left out because its target changed since the comparison holds
/// the mirror's deletions back, as a failed one does (#359): whether it was
/// seen at the start or just before the copy was put in place.
#[tokio::test]
async fn a_copy_left_out_as_changed_holds_the_deletions_back() {
    for during in [false, true] {
        let local = TempDir::new().unwrap();
        let remote = TempDir::new().unwrap();
        write_aged(&local.path().join("a.txt"), b"local a", 10);
        write_aged(&remote.path().join("a.txt"), b"old a", 5000);
        write_aged(&remote.path().join("extra.txt"), b"extra", 100);
        let (server, browsers, id) = connected(remote.path()).await;
        let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
        assert_eq!(names(&plan.up), ["a.txt"]);
        if !during {
            fs::write(remote.path().join("a.txt"), b"edited on the device").unwrap();
        } else {
            server.sftp_quirks().hold_from(0);
        }
        let (started, _) = browsers
            .start_sync(plan.id, false, true, false)
            .await
            .unwrap();
        if during {
            tokio::time::sleep(Duration::from_millis(300)).await;
            fs::write(remote.path().join("a.txt"), b"edited on the device").unwrap();
            server.sftp_quirks().release();
        }
        let summary = finish(&browsers, started.run).await;
        assert_eq!(summary.skipped_count, 1, "{during}: {summary:?}");
        assert_eq!(summary.failed_count, 0, "{during}: {summary:?}");
        assert_eq!(summary.deleted, 0, "{during}: {summary:?}");
        assert!(
            summary
                .deletes_held
                .as_deref()
                .is_some_and(|held| held.contains("changed since the comparison")),
            "{during}: {summary:?}"
        );
        assert!(remote.path().join("extra.txt").exists(), "{during}");
        assert_eq!(
            fs::read(remote.path().join("a.txt")).unwrap(),
            b"edited on the device"
        );
    }
}

#[tokio::test]
async fn a_cancelled_run_deletes_nothing_and_leaves_no_parts() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    for n in 0..6 {
        write_aged(
            &local.path().join(format!("f{n}.bin")),
            &[1u8; 400_000],
            100,
        );
    }
    write_aged(&remote.path().join("extra.txt"), b"extra", 100);
    let (server, browsers, id) = connected(remote.path()).await;
    // The count of what never started needs one file at a time (#167).
    browsers.set_parallel(id, 1);
    server.sftp_quirks().throttle(200_000);
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(browsers.cancel_folder(started.run) >= 5);
    let summary = finish(&browsers, started.run).await;
    assert!(summary.cancelled >= 5, "{summary:?}");
    assert_eq!(summary.deleted, 0);
    assert!(summary.deletes_held.is_some());
    assert!(remote.path().join("extra.txt").exists());
    assert!(!tree(remote.path()).keys().any(|n| n.contains(".part")));
}

#[tokio::test]
async fn a_mirror_down_copies_and_deletes_on_this_side_and_warns_of_a_newer_target() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&remote.path().join("a.txt"), b"from device", 100);
    write_aged(&remote.path().join("dir/b.txt"), b"bee", 100);
    // The same size, but a newer file here: a mirror still overwrites it.
    write_aged(&remote.path().join("c.txt"), b"1111", 1000);
    write_aged(&local.path().join("c.txt"), b"2222", 10);
    write_aged(&local.path().join("only-here.txt"), b"mine", 100);
    write_aged(&local.path().join("localdir/x.txt"), b"x", 100);
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Down, true).await;
    assert_eq!(names(&plan.down), ["a.txt", "c.txt", "dir/b.txt"]);
    assert_eq!(plan.up_count, 0);
    assert_eq!(plan.folders_down, 1);
    let c = plan.down.iter().find(|i| i.path == "c.txt").unwrap();
    assert_eq!(c.reason, SyncReason::TargetNewer);
    assert!(plan.deletes.iter().all(|d| d.side == Side::Local));
    assert_eq!(plan.delete_count, 3);

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!((summary.done, summary.deleted), (3, 3), "{summary:?}");
    assert_eq!(tree(local.path()), tree(remote.path()));
    // Nothing on the device changed.
    assert_eq!(tree(remote.path()).len(), 4);
}

#[tokio::test]
async fn both_ways_the_newer_wins_new_files_cross_and_nothing_is_deleted() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("newer-here.txt"), b"local v2", 10);
    write_aged(&remote.path().join("newer-here.txt"), b"remote v1", 1000);
    write_aged(&local.path().join("newer-there.txt"), b"local v1", 1000);
    write_aged(&remote.path().join("newer-there.txt"), b"remote v2", 10);
    write_aged(&local.path().join("only-here.txt"), b"here", 100);
    write_aged(&remote.path().join("only-there/x.txt"), b"there", 100);
    // Different in size, the same time: nobody knows which is right.
    write_aged(&local.path().join("tie.txt"), b"aaa", 500);
    write_aged(&remote.path().join("tie.txt"), b"bbbbbb", 500);
    let (_server, browsers, id) = connected(remote.path()).await;

    assert!(matches!(
        browsers
            .plan_sync(id, local.path(), "/", SyncMode::Both, true)
            .await,
        Err(BrowseError::BadName { .. })
    ));
    let plan = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    assert_eq!(names(&plan.up), ["newer-here.txt", "only-here.txt"]);
    assert_eq!(names(&plan.down), ["newer-there.txt", "only-there/x.txt"]);
    assert!(plan.deletes.is_empty());
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].path, "tie.txt");
    // Times a few minutes apart are no sign of a wrong clock (#359).
    assert_eq!(plan.clock_warning, None);

    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 4, "{summary:?}");
    let (l, r) = (tree(local.path()), tree(remote.path()));
    assert_eq!(l["newer-here.txt"], Some(b"local v2".to_vec()));
    assert_eq!(r["newer-here.txt"], Some(b"local v2".to_vec()));
    assert_eq!(l["newer-there.txt"], Some(b"remote v2".to_vec()));
    assert_eq!(l["only-there/x.txt"], Some(b"there".to_vec()));
    assert_eq!(r["only-here.txt"], Some(b"here".to_vec()));
    // The tie is untouched on both sides.
    assert_eq!(l["tie.txt"], Some(b"aaa".to_vec()));
    assert_eq!(r["tie.txt"], Some(b"bbbbbb".to_vec()));
    // And it settles: only the tie is left to say.
    let again = self::plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    assert_eq!((again.up_count, again.down_count), (0, 0), "{again:?}");
}

#[cfg(any(unix, windows))]
fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

#[tokio::test]
async fn a_link_is_never_followed_written_through_copied_or_deleted() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    write_aged(&outside.path().join("precious.txt"), b"keep", 100);
    // `sub` is a folder on the device and a link here; `linked` is only a
    // link here.
    write_aged(&remote.path().join("sub/a.txt"), b"a", 100);
    link_dir(outside.path(), &local.path().join("sub"));
    link_dir(outside.path(), &local.path().join("linked"));
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Down, true).await;
    assert_eq!(plan.down_count, 0);
    assert!(plan.deletes.is_empty());
    let skipped: Vec<_> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
    assert!(
        skipped.contains(&"sub") && skipped.contains(&"linked"),
        "{skipped:?}"
    );
    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!((summary.done, summary.deleted), (0, 0));
    assert_eq!(
        tree(outside.path()).keys().collect::<Vec<_>>(),
        ["precious.txt"]
    );
    assert!(local.path().join("linked").exists());
}

#[tokio::test]
async fn a_folder_that_became_a_link_after_the_plan_is_not_written_through() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    write_aged(&remote.path().join("sub/a.txt"), b"a", 100);
    write_aged(&remote.path().join("sub/deeper/b.txt"), b"b", 100);
    write_aged(&local.path().join("sub/keep.txt"), b"k", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Down, false).await;
    assert_eq!(plan.down_count, 2);
    fs::remove_dir_all(local.path().join("sub")).unwrap();
    link_dir(outside.path(), &local.path().join("sub"));

    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 0, "{summary:?}");
    assert!(summary.failed.iter().all(|f| f.reason.contains("link")));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn names_that_differ_only_in_case_are_left_alone_on_both_sides() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("Notes.txt"), b"upper", 100);
    write_aged(&remote.path().join("notes.txt"), b"lower", 100);
    write_aged(&local.path().join("fine.txt"), b"fine", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    assert_eq!(names(&plan.up), ["fine.txt"]);
    assert!(plan.deletes.is_empty());
    let mut skipped: Vec<_> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
    skipped.sort();
    assert_eq!(skipped, ["Notes.txt", "notes.txt"]);
    assert!(plan.skipped[0].reason.contains("capital"));
}

#[tokio::test]
async fn a_device_name_that_cannot_be_a_local_file_is_skipped_not_written() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&remote.path().join("CON"), b"device name", 100);
    write_aged(&remote.path().join("ok.txt"), b"ok", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Down, false).await;
    assert_eq!(names(&plan.down), ["ok.txt"]);
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].path, "CON");
}

/// What a program acts on by itself does not come down with the others; what
/// is here stays, and goes up as anything else.
#[tokio::test]
async fn gits_own_folder_and_shortcuts_do_not_come_down() {
    let (local, remote) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_aged(&local.path().join("lab/.git/config"), b"mine", 5000);
    write_aged(&remote.path().join("lab/.git/config"), b"theirs", 100);
    write_aged(&remote.path().join("module/.git"), b"gitdir: x", 100);
    write_aged(&remote.path().join("a.lnk"), b"x", 100);
    write_aged(&remote.path().join("a.txt"), b"a", 100);
    let (_server, browsers, id) = connected(remote.path()).await;

    for (mode, delete) in [(SyncMode::Down, true), (SyncMode::Both, false)] {
        let down = plan(&browsers, id, local.path(), mode, delete).await;
        assert_eq!(names(&down.down), ["a.txt"]);
        assert!(down.deletes.is_empty());
        let mut skipped: Vec<_> = down.skipped.iter().map(|each| &each.path).collect();
        skipped.sort();
        assert_eq!(skipped, ["a.lnk", "lab/.git", "module/.git"]);
    }
    let up = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!(names(&up.up), ["lab/.git/config"]);
}

#[tokio::test]
async fn a_plan_is_used_once_and_over_scp_nothing_is_compared() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("a.txt"), b"a", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    assert!(matches!(
        browsers.start_sync(plan.id, false, false, false).await,
        Err(BrowseError::BadName { .. })
    ));

    let scp_remote = TempDir::new().unwrap();
    let server = TestSshServer::start().await;
    server.serve_scp(scp_remote.path());
    let scp = FileBrowsers::new();
    let (id, mut events) = scp.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    let event = tokio::time::timeout(WAIT, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, BrowserEvent::TransferOnly { .. }));
    assert!(scp
        .plan_sync(id, local.path(), "/", SyncMode::Up, false)
        .await
        .is_err());
}

#[tokio::test]
async fn a_device_with_no_room_for_the_copies_asks_first() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("big.bin"), &[3u8; 50_000], 100);
    let server = TestSshServer::start().await;
    server.serve_sftp(remote.path());
    server.sftp_quirks().report_space(1_000, 1_000_000);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    let event = tokio::time::timeout(WAIT, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, BrowserEvent::Connected { .. }));
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    let space = plan.not_enough_space.expect("a warning");
    assert_eq!((space.free, space.needed), (1_000, 50_000));
    assert!(matches!(
        browsers.start_sync(plan.id, false, false, false).await,
        Err(BrowseError::NoRoom { .. })
    ));
    // Kept: the user may say yes anyway.
    let (started, _) = browsers
        .start_sync(plan.id, true, false, false)
        .await
        .unwrap();
    assert_eq!(finish(&browsers, started.run).await.done, 1);
}

#[tokio::test]
async fn a_mirror_flags_every_file_it_would_replace_that_is_newer_whatever_the_sizes() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    // The device's copy was edited after the local one, and is longer.
    write_aged(&local.path().join("edited.txt"), b"old", 1000);
    write_aged(
        &remote.path().join("edited.txt"),
        b"edited on the device",
        10,
    );
    // An ordinary change: the source is newer.
    write_aged(&local.path().join("plain.txt"), b"new and longer", 10);
    write_aged(&remote.path().join("plain.txt"), b"old", 1000);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    let reason = |name: &str| plan.up.iter().find(|i| i.path == name).unwrap().reason;
    assert_eq!(reason("edited.txt"), SyncReason::TargetNewer);
    assert_eq!(reason("plain.txt"), SyncReason::Size);
    assert_eq!(plan.target_newer, 1);
}

#[tokio::test]
async fn a_target_changed_since_the_plan_is_not_copied_over() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("a.txt"), b"from here", 100);
    write_aged(&remote.path().join("a.txt"), b"there", 1000);
    write_aged(&local.path().join("b.txt"), b"new", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    // Someone edits the device's file after the comparison.
    write_aged(&remote.path().join("a.txt"), b"edited meanwhile", 1);
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 1, "{summary:?}");
    // Left out and listed, not a failure (#359).
    assert_eq!(summary.failed_count, 0, "{summary:?}");
    assert!(summary
        .skipped
        .iter()
        .any(|s| s.path == "a.txt" && s.reason.contains("changed")));
    assert_eq!(
        fs::read(remote.path().join("a.txt")).unwrap(),
        b"edited meanwhile"
    );
}

#[tokio::test]
async fn a_folder_swapped_for_a_link_after_the_plan_is_not_deleted_through_here() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    write_aged(&remote.path().join("x.txt"), b"x", 100);
    write_aged(&local.path().join("logs/a.txt"), b"keep me", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Down, true).await;
    assert_eq!(plan.delete_count, 2);
    // `logs` is moved away and a link left in its place.
    fs::rename(local.path().join("logs"), outside.path().join("logs")).unwrap();
    link_dir(&outside.path().join("logs"), &local.path().join("logs"));

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.deleted, 0, "{summary:?}");
    assert!(summary.failed.iter().any(|f| f.reason.contains("link")));
    assert_eq!(
        fs::read(outside.path().join("logs/a.txt")).unwrap(),
        b"keep me"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_swapped_for_a_link_on_the_device_is_not_deleted_through() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    write_aged(&local.path().join("x.txt"), b"x", 100);
    write_aged(&remote.path().join("logs/a.txt"), b"keep me", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    assert_eq!(plan.delete_count, 2);
    fs::rename(remote.path().join("logs"), outside.path().join("logs")).unwrap();
    link_dir(&outside.path().join("logs"), &remote.path().join("logs"));

    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.deleted, 0, "{summary:?}");
    assert!(!summary.failed.is_empty());
    assert_eq!(
        fs::read(outside.path().join("logs/a.txt")).unwrap(),
        b"keep me"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_cannot_be_read_is_skipped_whole_never_taken_as_empty() {
    use std::os::unix::fs::PermissionsExt;
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("sub/secret.txt"), b"s", 100);
    write_aged(&remote.path().join("sub/secret.txt"), b"s", 100);
    write_aged(&remote.path().join("sub/other.txt"), b"o", 100);
    let sub = local.path().join("sub");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&sub).is_ok();
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        // Running as root: the folder reads fine, nothing to check.
        return;
    }
    assert!(plan.deletes.is_empty(), "{plan:?}");
    assert!(plan.skipped.iter().any(|s| s.path == "sub"));
}

#[tokio::test]
async fn names_that_differ_only_in_how_an_accent_is_written_are_one_name_and_left_alone() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    // The same letter, composed here and decomposed on the device.
    write_aged(&local.path().join("caf\u{e9}.txt"), b"local", 100);
    write_aged(&remote.path().join("cafe\u{301}.txt"), b"remote", 100);
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    assert_eq!(plan.up_count, 0);
    assert!(plan.deletes.is_empty());
    assert_eq!(plan.skipped.len(), 2, "{plan:?}");
}

#[tokio::test]
async fn sizes_a_device_states_add_up_without_wrapping() {
    // Two files of 2^63 bytes each: their sum does not fit in 64 bits.
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    server.sftp_quirks().list_also_sized("huge-1", 1 << 63);
    server.sftp_quirks().list_also_sized("huge-2", 1 << 63);
    let down = plan(&browsers, id, local.path(), SyncMode::Down, false).await;
    assert_eq!(down.down_count, 2);
    assert_eq!(down.down_bytes, u64::MAX);
    // Mirroring up deletes them: their sizes add up the same way.
    let up = plan(&browsers, id, local.path(), SyncMode::Up, true).await;
    assert_eq!(up.delete_count, 2);
    assert_eq!(up.delete_bytes, u64::MAX);
}

/// Writes `bytes` to `path` with the modification time `time`.
fn write_at(path: &Path, bytes: &[u8], time: SystemTime) {
    fs::write(path, bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// #359: the partial file a tab's transfer kept, on either side and in
/// either name form, is never copied: it is listed as left out.
#[tokio::test]
async fn partial_files_of_unfinished_transfers_are_left_out_and_listed() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("run.cfg"), b"config", 100);
    write_aged(
        &local.path().join(".image.bin.part"),
        b"half a download",
        100,
    );
    write_aged(
        &local.path().join(".image.bin.2.part"),
        b"another half",
        100,
    );
    write_aged(
        &remote.path().join(".big.bin.part-00a1b2c3d4"),
        b"half an upload",
        100,
    );
    let (_server, browsers, id) = connected(remote.path()).await;

    for mode in [SyncMode::Up, SyncMode::Down, SyncMode::Both] {
        let plan = plan(&browsers, id, local.path(), mode, false).await;
        let copied: Vec<&str> = plan
            .up
            .iter()
            .chain(&plan.down)
            .map(|i| i.path.as_str())
            .collect();
        assert!(
            copied.iter().all(|path| !path.contains(".part")),
            "{mode:?}: {copied:?}"
        );
        let mut left: Vec<&str> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
        left.sort();
        assert_eq!(
            left,
            [
                ".big.bin.part-00a1b2c3d4",
                ".image.bin.2.part",
                ".image.bin.part"
            ],
            "{mode:?}"
        );
        assert!(plan
            .skipped
            .iter()
            .all(|s| s.reason.contains("partial file")));
        browsers.discard_plan(plan.id);
    }
    // Deleting leaves them too.
    let plan = plan(&browsers, id, local.path(), SyncMode::Down, true).await;
    assert_eq!(plan.delete_count, 1, "{plan:?}");
    assert_eq!(plan.deletes[0].path, "run.cfg");
}

/// #359: a mirror does not plan to delete a folder that holds a partial
/// file (it would not be empty), nor the folders around it; the rest of
/// what is only on that side is still deleted.
#[tokio::test]
async fn a_mirror_keeps_a_folder_that_holds_a_partial_file() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    fs::create_dir_all(local.path().join("old/inner")).unwrap();
    write_aged(
        &local.path().join("old/inner/.image.bin.part"),
        b"half",
        100,
    );
    write_aged(&local.path().join("old/gone.txt"), b"gone", 100);
    fs::create_dir_all(local.path().join("empty")).unwrap();
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Down, true).await;
    let mut deleted: Vec<&str> = plan.deletes.iter().map(|d| d.path.as_str()).collect();
    deleted.sort();
    assert_eq!(deleted, ["empty", "old/gone.txt"], "{plan:?}");
    let (started, _) = browsers
        .start_sync(plan.id, false, true, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.failed_count, 0, "{summary:?}");
    assert_eq!(summary.deleted, 2, "{summary:?}");
    assert!(local.path().join("old/inner/.image.bin.part").exists());
    assert!(!local.path().join("old/gone.txt").exists());
}

/// #359: a device whose files are dated before 2000 has a clock that was
/// never set: Both ways warns above the list and starts only with a yes of
/// its own. A mirror does not decide by time and does not ask.
#[tokio::test]
async fn both_ways_warns_of_a_device_clock_before_2000_and_needs_its_own_yes() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let unset = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400 * 30);
    write_aged(&local.path().join("a.txt"), b"local", 100);
    write_at(&remote.path().join("a.txt"), b"remote!", unset);
    write_at(&remote.path().join("b.txt"), b"only there", unset);
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    let warning = plan.clock_warning.clone().expect("a clock warning");
    assert!(warning.contains("before 2000"), "{warning}");
    assert!(matches!(
        browsers.start_sync(plan.id, false, false, false).await,
        Err(BrowseError::BadName { .. })
    ));
    // The plan is kept for the yes.
    let (started, _) = browsers
        .start_sync(plan.id, false, false, true)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 2, "{summary:?}");

    let mirror = self::plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!(mirror.clock_warning, None);
}

/// #359: when most files on both sides have times hours apart, one clock
/// is likely wrong: Both ways says so.
#[tokio::test]
async fn both_ways_warns_when_most_files_have_times_hours_apart() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        write_aged(&local.path().join(name), b"same", 60);
        write_aged(&remote.path().join(name), b"same", 60 + 5 * 3600);
    }
    write_aged(&local.path().join("d.txt"), b"same", 60);
    write_aged(&remote.path().join("d.txt"), b"same", 60);
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    let warning = plan.clock_warning.expect("a clock warning");
    assert!(warning.starts_with("3 of the 4 files"), "{warning}");
}

/// #359: each copy is checked again just before it starts, not only when
/// the run starts: a local file edited while earlier copies ran is not
/// overwritten, and the summary lists it as left out.
#[tokio::test]
async fn a_target_edited_while_earlier_copies_run_is_not_overwritten() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&remote.path().join("a.txt"), b"device a", 10);
    write_aged(&remote.path().join("b.txt"), b"device b", 10);
    write_aged(&local.path().join("a.txt"), b"old a", 5000);
    write_aged(&local.path().join("b.txt"), b"old b", 5000);
    let (server, browsers, id) = connected(remote.path()).await;
    browsers.set_parallel(id, 1);

    let plan = plan(&browsers, id, local.path(), SyncMode::Down, false).await;
    assert_eq!(names(&plan.down), ["a.txt", "b.txt"]);
    // The first copy waits on the device; the second waits its turn.
    server.sftp_quirks().hold_from(0);
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    fs::write(local.path().join("b.txt"), b"edited here meanwhile").unwrap();
    server.sftp_quirks().release();

    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 1, "{summary:?}");
    assert_eq!(summary.failed_count, 0, "{summary:?}");
    assert_eq!(summary.skipped_count, 1, "{summary:?}");
    assert_eq!(summary.skipped[0].path, "b.txt");
    assert!(summary.skipped[0]
        .reason
        .contains("changed since the comparison"));
    assert_eq!(fs::read(local.path().join("a.txt")).unwrap(), b"device a");
    assert_eq!(
        fs::read(local.path().join("b.txt")).unwrap(),
        b"edited here meanwhile"
    );
}

/// The target is looked at again just before the copy is put in place
/// (#359): a local file edited while its download runs is not replaced.
#[tokio::test]
async fn a_local_file_edited_while_its_download_runs_is_not_replaced() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&remote.path().join("a.txt"), b"device a", 10);
    write_aged(&local.path().join("a.txt"), b"old a", 5000);
    let (server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Down, false).await;
    assert_eq!(names(&plan.down), ["a.txt"]);
    // The copy has begun (its start check passed) and waits on the device.
    server.sftp_quirks().hold_from(0);
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    fs::write(local.path().join("a.txt"), b"edited during the copy").unwrap();
    server.sftp_quirks().release();

    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 0, "{summary:?}");
    assert_eq!(summary.failed_count, 0, "{summary:?}");
    assert_eq!(summary.skipped_count, 1, "{summary:?}");
    assert!(summary.skipped[0]
        .reason
        .contains("changed since the comparison"));
    assert_eq!(
        fs::read(local.path().join("a.txt")).unwrap(),
        b"edited during the copy"
    );
    let left: Vec<_> = fs::read_dir(local.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["a.txt"], "no part file is left");
}

/// The same for an upload: a device file edited while its upload runs is
/// not replaced, and the copy sent is removed (#359).
#[tokio::test]
async fn a_device_file_edited_while_its_upload_runs_is_not_replaced() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("a.txt"), b"local a", 10);
    write_aged(&remote.path().join("a.txt"), b"old a", 5000);
    let (server, browsers, id) = connected(remote.path()).await;

    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!(names(&plan.up), ["a.txt"]);
    server.sftp_quirks().hold_from(0);
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    fs::write(remote.path().join("a.txt"), b"edited on the device").unwrap();
    server.sftp_quirks().release();

    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 0, "{summary:?}");
    assert_eq!(summary.skipped_count, 1, "{summary:?}");
    assert_eq!(
        fs::read(remote.path().join("a.txt")).unwrap(),
        b"edited on the device"
    );
    let left: Vec<_> = fs::read_dir(remote.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["a.txt"], "the copy sent is removed");
}

/// A device that gives no times in a listing, but does for one file, still
/// has its files replaced: only the fields both looks give are compared
/// (#359).
#[tokio::test]
async fn a_listing_with_fewer_attributes_than_a_stat_still_copies() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("a.txt"), b"the new local a", 10);
    write_aged(&remote.path().join("a.txt"), b"old a", 5000);
    let (server, browsers, id) = connected(remote.path()).await;
    server.sftp_quirks().list_without_times();

    let plan = plan(&browsers, id, local.path(), SyncMode::Up, false).await;
    assert_eq!(names(&plan.up), ["a.txt"]);
    let (started, _) = browsers
        .start_sync(plan.id, false, false, false)
        .await
        .unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 1, "{summary:?}");
    assert_eq!(summary.skipped_count, 0, "{summary:?}");
    assert_eq!(
        fs::read(remote.path().join("a.txt")).unwrap(),
        b"the new local a"
    );
}

/// Synchronises two files, changes one digit of the copy of `run.cfg` before
/// the run is summed up, and compares again (#523).
async fn an_edit_right_after_the_copy_shows(mode: SyncMode) {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let (from, to) = match mode {
        SyncMode::Up => (local.path(), remote.path()),
        _ => (remote.path(), local.path()),
    };
    write_aged(&from.join("big.bin"), &[7; 300_000], 5000);
    write_aged(&from.join("run.cfg"), b"ip 10.0.0.1", 5000);
    let (_server, browsers, id) = connected(remote.path()).await;

    let before = plan(&browsers, id, local.path(), mode, false).await;
    let (started, watches) = browsers
        .start_sync(before.id, false, false, false)
        .await
        .unwrap();
    for watch in watches {
        let outcome = tokio::time::timeout(WAIT, watch.outcome()).await.unwrap();
        assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    }
    fs::write(to.join("run.cfg"), b"ip 10.0.0.2").unwrap();
    let summary = finish(&browsers, started.run).await;
    assert_eq!(summary.done, 2, "{summary:?}");

    let after = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    let (edited, other) = match mode {
        SyncMode::Up => (&after.down, &after.up),
        _ => (&after.up, &after.down),
    };
    assert_eq!(names(edited), ["run.cfg"], "{after:?}");
    assert!(other.is_empty(), "{after:?}");
    assert_eq!(after.same, 1, "{after:?}");
}

#[tokio::test]
async fn a_device_file_edited_after_its_upload_shows_in_the_next_comparison() {
    an_edit_right_after_the_copy_shows(SyncMode::Up).await;
}

#[tokio::test]
async fn a_local_file_edited_after_its_download_shows_in_the_next_comparison() {
    an_edit_right_after_the_copy_shows(SyncMode::Down).await;
}

/// A source edited while it is copied is newer than its copy, also when the
/// edit leaves its size as it was (#523).
#[tokio::test]
async fn a_source_edited_while_it_is_copied_shows_in_the_next_comparison() {
    for mode in [SyncMode::Up, SyncMode::Down] {
        let local = TempDir::new().unwrap();
        let remote = TempDir::new().unwrap();
        let (from, to) = match mode {
            SyncMode::Up => (local.path(), remote.path()),
            _ => (remote.path(), local.path()),
        };
        write_aged(&from.join("run.cfg"), b"ip 10.0.0.1", 5000);
        let (server, browsers, id) = connected(remote.path()).await;
        let before = plan(&browsers, id, local.path(), mode, false).await;
        server.sftp_quirks().hold_from(0);
        let (started, _) = browsers
            .start_sync(before.id, false, false, false)
            .await
            .unwrap();
        // The copy has begun once its partial file is there.
        tokio::time::timeout(WAIT, async {
            while fs::read_dir(to).unwrap().next().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the copy begins in time");
        fs::write(from.join("run.cfg"), b"ip 10.0.0.2").unwrap();
        server.sftp_quirks().release();
        assert_eq!(finish(&browsers, started.run).await.done, 1);

        let after = plan(&browsers, id, local.path(), mode, false).await;
        assert_eq!(after.same, 0, "{after:?}");
        assert_eq!(after.up_count + after.down_count, 1, "{after:?}");
    }
}

/// The tab's choice to leave times alone is not for a synchronisation: its
/// next comparison would copy everything again.
#[tokio::test]
async fn copies_keep_their_times_when_the_tab_does_not() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_aged(&local.path().join("up.txt"), b"up", 5000);
    write_aged(&remote.path().join("down.txt"), b"down", 5000);
    let (_server, browsers, id) = connected(remote.path()).await;
    browsers.set_keep_times(id, false);

    let before = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    let (started, _) = browsers
        .start_sync(before.id, false, false, false)
        .await
        .unwrap();
    assert_eq!(finish(&browsers, started.run).await.done, 2);

    let after = plan(&browsers, id, local.path(), SyncMode::Both, false).await;
    assert_eq!((after.up_count, after.down_count, after.same), (0, 0, 2));
}
