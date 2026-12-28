//! Whole folders through `enodix_core::files::FileBrowsers` (#165, part 1),
//! against the test SSH server: a folder planned first (counts and size,
//! nothing moved), sent and fetched with every file through the transfer
//! engine, links skipped, a device's hostile names never written, a file
//! that fails not stopping the rest, the room on the device asked about,
//! and over SCP file by file.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::files::{
    BrowseError, BrowserEvent, BrowserId, Direction, FileBrowsers, FileError, FolderSummary,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const HOST: &str = "r1";

async fn next(events: &mut UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// A server serving `remote` over SFTP and a browser on it at `/`.
async fn connected(remote: &Path) -> (TestSshServer, FileBrowsers, BrowserId) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id)
}

/// Every file under `root`, by its path from there with `/`, with its bytes;
/// folders with no bytes are listed with a trailing `/`.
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

/// A folder `top` with files, a nested folder and an empty one.
fn sample(root: &Path) -> PathBuf {
    let top = root.join("top");
    fs::create_dir_all(top.join("sub/deep")).unwrap();
    fs::create_dir_all(top.join("empty")).unwrap();
    fs::write(top.join("a.txt"), b"alpha").unwrap();
    fs::write(top.join("b.bin"), vec![9u8; 300_000]).unwrap();
    fs::write(top.join("sub/c.txt"), b"charlie").unwrap();
    fs::write(top.join("sub/deep/d.txt"), b"delta delta").unwrap();
    top
}

async fn summary(browsers: &FileBrowsers, run: enodix_core::files::FolderRunId) -> FolderSummary {
    tokio::time::timeout(WAIT, browsers.folder_summary(run))
        .await
        .expect("the folder ends in time")
        .expect("a summary")
}

#[tokio::test]
async fn a_folder_is_counted_first_then_goes_up_with_everything_in_it() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert_eq!(plan.direction, Direction::Upload);
    assert_eq!(plan.name, "top");
    assert_eq!(plan.files, 4);
    // top, sub, deep and empty
    assert_eq!(plan.folders, 4);
    assert_eq!(plan.bytes, 5 + 300_000 + 7 + 11);
    assert!(plan.skipped.is_empty());
    assert!(plan.not_enough_space.is_none());
    // Nothing moved by planning.
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);

    let (started, watches) = browsers.start_folder(plan.id, false).await.unwrap();
    assert_eq!(started.added.len(), 4);
    assert_eq!(watches.len(), 4);
    assert!(started.failures.is_empty());
    let summary = summary(&browsers, started.run).await;
    assert_eq!(summary.done, 4);
    assert_eq!(summary.bytes, 300_023);
    assert!(summary.failed.is_empty());
    assert_eq!(summary.cancelled, 0);

    assert_eq!(tree(&remote.path().join("top")), tree(&top));
    // Every file was checked as any transfer is: no temporary name is left.
    assert!(!tree(remote.path())
        .keys()
        .any(|name| name.contains(".part")));
}

#[tokio::test]
async fn a_folder_comes_down_with_everything_in_it() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let top = sample(remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    assert_eq!(plan.direction, Direction::Download);
    assert_eq!((plan.files, plan.folders), (4, 4));
    assert_eq!(plan.bytes, 300_023);
    assert_eq!(fs::read_dir(into.path()).unwrap().count(), 0);

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    assert_eq!((summary.done, summary.failed.len()), (4, 0));
    assert_eq!(tree(&into.path().join("top")), tree(&top));
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_skipped_and_never_followed_both_ways() {
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), b"secret").unwrap();

    // Up: a link to a file and a link to a folder.
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), top.join("l.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), top.join("lf")).unwrap();
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert_eq!(plan.files, 4);
    let skipped: Vec<_> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(skipped, ["top/l.txt", "top/lf"]);
    assert!(plan.skipped[0].reason.contains("link"));
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let done = summary(&browsers, started.run).await;
    assert_eq!(done.skipped.len(), 2);
    assert!(!remote.path().join("top/l.txt").exists());
    assert!(!remote.path().join("top/lf").exists());

    // Down: the same on the device's side.
    let served = TempDir::new().unwrap();
    let top = sample(served.path());
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), top.join("l.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), top.join("lf")).unwrap();
    let into = TempDir::new().unwrap();
    let (_server, browsers, id) = connected(served.path()).await;
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    assert_eq!(plan.skipped.len(), 2);
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    summary(&browsers, started.run).await;
    assert!(!into.path().join("top/l.txt").exists());
    assert!(!into.path().join("top/lf").exists());
}

#[tokio::test]
async fn names_a_device_lists_that_could_leave_the_folder_are_skipped_not_written() {
    let remote = TempDir::new().unwrap();
    let top = remote.path().join("top");
    fs::create_dir_all(&top).unwrap();
    fs::write(top.join("real.txt"), b"fine").unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    let hostile = [
        "../escape.txt",
        "..\\escape.txt",
        "/etc/passwd",
        "C:evil.txt",
        "\\\\server\\share",
        "a/b.txt",
        "...",
        "CON",
        "line\nbreak",
    ];
    for name in hostile {
        server.sftp_quirks().list_also(name, false);
    }
    server.sftp_quirks().list_also("..\\dir", true);

    // A place with a parent to escape into.
    let scratch = TempDir::new().unwrap();
    let into = scratch.path().join("chosen");
    fs::create_dir(&into).unwrap();
    let plan = browsers
        .plan_download_folder(id, "/", "top", &into)
        .await
        .unwrap();
    assert_eq!(plan.files, 1, "{:?}", plan.skipped);
    assert_eq!(plan.skipped.len(), hostile.len() + 1);
    for name in hostile.iter().chain(&["..\\dir"]) {
        let found = plan
            .skipped
            .iter()
            .find(|skipped| skipped.path == format!("top/{name}"))
            .unwrap_or_else(|| panic!("{name:?} skipped: {:?}", plan.skipped));
        assert!(!found.reason.is_empty());
    }

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    assert_eq!((summary.done, summary.failed.len()), (1, 0));

    // Only the chosen folder was written to, and only with the real file.
    assert_eq!(
        tree(scratch.path()),
        BTreeMap::from([
            ("chosen/".to_owned(), None),
            ("chosen/top/".to_owned(), None),
            ("chosen/top/real.txt".to_owned(), Some(b"fine".to_vec())),
        ])
    );
    // Nothing next to the chosen folder or above.
    let parent = scratch.path().parent().unwrap();
    assert!(!parent.join("escape.txt").exists());
    assert!(!scratch.path().join("escape.txt").exists());
}

/// Hidden files are named before the yes, and Git's own folder is not
/// fetched: there may be a repository where the folder goes.
#[tokio::test]
async fn hidden_files_are_named_and_gits_own_folder_is_left_out() {
    let remote = TempDir::new().unwrap();
    let top = remote.path().join("top");
    fs::create_dir_all(top.join("sub/.Git")).unwrap();
    fs::create_dir_all(top.join(".git")).unwrap();
    fs::write(top.join(".git/config"), b"theirs").unwrap();
    fs::write(top.join("sub/.profile"), b"p").unwrap();
    // A submodule has a file of that name.
    fs::create_dir_all(top.join("module")).unwrap();
    fs::write(top.join("module/.git"), b"gitdir: x").unwrap();
    fs::write(top.join("today.txt.LNK"), b"x").unwrap();
    fs::write(top.join("a.txt"), b"a").unwrap();
    let into = TempDir::new().unwrap();
    fs::create_dir_all(into.path().join("top/.git")).unwrap();
    fs::write(into.path().join("top/.git/config"), b"mine").unwrap();

    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    assert_eq!(plan.files, 2);
    assert_eq!(plan.hidden, ["top/sub/.profile"]);
    assert_eq!(plan.hidden_count, 1);
    let mut skipped: Vec<_> = plan.skipped.iter().map(|each| &each.path).collect();
    skipped.sort();
    let expected = [
        "top/.git",
        "top/module/.git",
        "top/sub/.Git",
        "top/today.txt.LNK",
    ];
    assert_eq!(skipped, expected);
    let why = |path: &str| {
        let found = plan.skipped.iter().find(|each| each.path == path);
        found.unwrap().reason.as_str()
    };
    assert!(why("top/.git").starts_with("Git's own folder"));
    assert!(why("top/module/.git").starts_with("Git's own file"));
    assert!(why("top/today.txt.LNK").contains("shortcut"));

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    assert_eq!(summary(&browsers, started.run).await.done, 2);
    let mine = fs::read(into.path().join("top/.git/config")).unwrap();
    assert_eq!(mine, b"mine");
    assert!(!into.path().join("top/sub/.Git").exists());
}

#[tokio::test]
async fn a_folder_name_that_is_not_one_plain_name_is_refused() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let (_server, browsers, id) = connected(remote.path()).await;
    for name in ["..", "../x", "/abs", "a\\b", ""] {
        let plan = browsers
            .plan_download_folder(id, "/", name, into.path())
            .await;
        assert!(
            matches!(plan, Err(BrowseError::BadName { .. })),
            "{name:?}: {plan:?}"
        );
    }
    assert_eq!(fs::read_dir(into.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_file_that_fails_does_not_stop_the_others_and_the_summary_says_which() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    sample(remote.path());
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    // The device loses a file between the plan and the yes.
    fs::remove_file(remote.path().join("top/sub/c.txt")).unwrap();

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    assert_eq!(summary.done, 3);
    assert_eq!(summary.failed.len(), 1);
    assert_eq!(summary.failed[0].path, "top/sub/c.txt");
    assert!(!summary.failed[0].reason.is_empty());
    assert!(into.path().join("top/sub/deep/d.txt").exists());
    assert!(into.path().join("top/b.bin").exists());
    assert!(!into.path().join("top/sub/c.txt").exists());
}

#[tokio::test]
async fn a_folder_that_cannot_be_made_fails_its_files_and_the_rest_goes() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    // On the device `top/sub` is a file.
    fs::create_dir(remote.path().join("top")).unwrap();
    fs::write(remote.path().join("top/sub"), b"in the way").unwrap();
    let (_server, browsers, id) = connected(remote.path()).await;

    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let paths: Vec<_> = started.failures.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"top/sub"), "{paths:?}");
    assert!(paths.contains(&"top/sub/c.txt"), "{paths:?}");
    assert!(paths.contains(&"top/sub/deep/d.txt"), "{paths:?}");
    let summary = summary(&browsers, started.run).await;
    assert_eq!(summary.done, 2, "{:?}", summary.failed);
    assert_eq!(summary.failed.len(), started.failures.len());
    assert_eq!(fs::read(remote.path().join("top/a.txt")).unwrap(), b"alpha");
    assert_eq!(
        fs::read(remote.path().join("top/sub")).unwrap(),
        b"in the way"
    );
}

#[tokio::test]
async fn a_folder_the_device_has_no_room_for_asks_first_and_goes_when_told() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let server = TestSshServer::start().await;
    server.serve_sftp(remote.path());
    // Room for each file but not for the folder.
    server.sftp_quirks().report_space(310_000 - 20_000, 1 << 30);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));

    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    let short = plan.not_enough_space.expect("the folder does not fit");
    assert_eq!((short.free, short.needed), (290_000, 300_023));

    let refused = browsers.start_folder(plan.id, false).await;
    assert!(
        matches!(
            refused,
            Err(BrowseError::NoRoom {
                free: 290_000,
                needed: 300_023
            })
        ),
        "{refused:?}"
    );
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);

    // The same plan, now yes anyway.
    let (started, _) = browsers.start_folder(plan.id, true).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    assert_eq!((summary.done, summary.failed.len()), (4, 0));
    assert_eq!(tree(&remote.path().join("top")), tree(&top));
}

#[tokio::test]
async fn a_folder_that_fits_is_not_asked_about() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let server = TestSshServer::start().await;
    server.serve_sftp(remote.path());
    server.sftp_quirks().report_space(1 << 20, 1 << 30);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert!(plan.not_enough_space.is_none());
}

#[tokio::test]
async fn over_scp_the_files_go_one_by_one_and_folders_inside_are_skipped() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::TransferOnly { .. }
    ));

    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert_eq!((plan.files, plan.folders), (2, 0));
    assert_eq!(plan.bytes, 300_005);
    let mut skipped: Vec<_> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
    skipped.sort();
    assert_eq!(skipped, ["empty", "sub"]);
    assert!(plan.skipped[0].reason.contains("SCP"));
    assert!(plan
        .note
        .as_deref()
        .is_some_and(|note| note.contains("SCP")));

    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    assert_eq!((summary.done, summary.failed.len()), (2, 0));
    assert_eq!(summary.skipped.len(), 2);
    assert_eq!(
        tree(remote.path()).keys().collect::<Vec<_>>(),
        ["a.txt", "b.bin"]
    );

    // A folder cannot be fetched: SCP cannot list it.
    let into = TempDir::new().unwrap();
    let refused = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await;
    assert!(
        matches!(
            refused,
            Err(BrowseError::File(FileError::TransferOnly { .. }))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_plan_is_used_once_and_only_the_core_decides_what_is_in_it() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    browsers.discard_plan(plan.id);
    assert!(matches!(
        browsers.start_folder(plan.id, false).await,
        Err(BrowseError::BadName { .. })
    ));
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    browsers.start_folder(plan.id, false).await.unwrap();
    assert!(browsers.start_folder(plan.id, false).await.is_err());
    // Not a folder: refused when planning.
    let file = top.join("a.txt");
    assert!(matches!(
        browsers.plan_upload_folder(id, &file, "/").await,
        Err(BrowseError::BadName { .. })
    ));
}

#[tokio::test]
async fn names_that_differ_only_in_case_are_skipped_so_they_cannot_overwrite_each_other() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    let top = remote.path().join("top");
    fs::create_dir_all(&top).unwrap();
    fs::write(top.join("ok.txt"), b"fine").unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    // The device lists two files and a folder and a file of one name.
    server.sftp_quirks().list_also("A.txt", false);
    server.sftp_quirks().list_also("a.txt", false);
    server.sftp_quirks().list_also("X", false);
    server.sftp_quirks().list_also("x", true);

    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    let skipped: Vec<_> = plan.skipped.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(skipped, ["top/a.txt", "top/x"], "{:?}", plan.skipped);
    assert!(plan.skipped[0].reason.contains("capital letters"));
    assert_eq!(plan.skipped_count, 2);
}

#[tokio::test]
async fn what_is_shown_of_a_big_skip_list_is_capped_with_the_count() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    fs::create_dir_all(remote.path().join("top")).unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    for n in 0..300 {
        server.sftp_quirks().list_also(&format!("bad:{n}"), false);
    }
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    assert_eq!(plan.skipped.len(), enodix_core::files::SHOWN_MAX);
    assert_eq!(plan.skipped_count, 300);
}

#[tokio::test]
async fn a_started_folder_can_be_cancelled_whole() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = local.path().join("top");
    fs::create_dir_all(&top).unwrap();
    for n in 0..8 {
        fs::write(top.join(format!("f{n}.bin")), vec![1u8; 400_000]).unwrap();
    }
    let (server, browsers, id) = connected(remote.path()).await;
    // The count of what never started needs one file at a time (#167).
    browsers.set_parallel(id, 1);
    server.sftp_quirks().throttle(200_000);
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    assert_eq!(started.added.len(), 8);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(browsers.cancel_folder(started.run) >= 7);
    let summary = summary(&browsers, started.run).await;
    assert!(summary.cancelled >= 7, "{summary:?}");
    assert!(summary.done <= 1, "{summary:?}");
    // Nothing queued ever started, and the running file left no hidden part
    // on the device (a folder's files keep none) and nothing to resume.
    let left = tree(&remote.path().join("top"));
    assert!(left.len() <= 1, "{:?}", left.keys());
    assert!(!tree(remote.path())
        .keys()
        .any(|name| name.contains(".part")));
    assert!(browsers.check_resume(started.added[0].id).await.is_err());
    // A finished run is nothing to cancel.
    assert_eq!(browsers.cancel_folder(started.run), 0);
}

#[tokio::test]
async fn a_folder_of_thousands_of_files_is_queued_and_cancelled_whole() {
    const FILES: usize = 4_000;
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = local.path().join("top");
    fs::create_dir_all(&top).unwrap();
    for n in 0..FILES {
        fs::write(top.join(format!("f{n:04}.txt")), b"x").unwrap();
    }
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert_eq!(plan.files, FILES);

    let (started, watches) = browsers.start_folder(plan.id, false).await.unwrap();
    assert_eq!((started.added.len(), watches.len()), (FILES, FILES));
    assert!(started.failures.is_empty());
    browsers.cancel_folder(started.run);
    let summary = summary(&browsers, started.run).await;
    assert_eq!(summary.failed_count, 0, "{summary:?}");
    assert_eq!(summary.done + summary.cancelled, FILES, "{summary:?}");
}

/// Makes `link` a link to the folder `target`: a symbolic link, or on
/// Windows a junction (what `mklink /J` makes, which needs no privilege).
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
async fn nothing_is_written_through_a_link_in_the_chosen_folder_or_under_it() {
    let remote = TempDir::new().unwrap();
    sample(remote.path());
    let outside = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    // `top/sub` already exists here as a link to somewhere else.
    fs::create_dir(into.path().join("top")).unwrap();
    link_dir(outside.path(), &into.path().join("top/sub"));
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    // Neither `sub` nor `sub/deep` was made through the link.
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    assert_eq!(summary.done, 2, "{summary:?}");
    assert!(summary
        .failed
        .iter()
        .any(|failed| failed.path == "top/sub" && failed.reason.contains("link")));
    assert!(summary
        .failed
        .iter()
        .any(|failed| failed.path == "top/sub/deep/d.txt"));
    assert!(into.path().join("top/a.txt").exists());
}

#[tokio::test]
async fn a_folder_that_became_a_link_after_the_plan_is_not_followed_up() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    // After the yes was asked for: `sub` is swapped for a link.
    fs::remove_dir_all(top.join("sub")).unwrap();
    link_dir(outside.path(), &top.join("sub"));
    let (started, _) = browsers.start_folder(plan.id, false).await.unwrap();
    let summary = summary(&browsers, started.run).await;
    // Neither `sub` nor `sub/deep` was made on the device.
    assert!(!remote.path().join("top/sub").exists());
    assert!(remote.path().join("top/a.txt").exists());
    assert_eq!(summary.done, 2, "{summary:?}");
    assert!(outside.path().join("secret.txt").exists());
}

#[tokio::test]
async fn over_scp_a_folder_that_became_a_link_after_the_plan_sends_nothing() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = sample(local.path());
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::TransferOnly { .. }
    ));
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    fs::remove_dir_all(&top).unwrap();
    link_dir(outside.path(), &top);
    let started = browsers.start_folder(plan.id, false).await;
    assert!(
        matches!(started, Err(BrowseError::BadName { .. })),
        "{started:?}"
    );
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn names_that_are_not_text_are_skipped_each_with_its_own_path() {
    use std::os::unix::ffi::OsStrExt;
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    let top = local.path().join("top");
    fs::create_dir_all(&top).unwrap();
    fs::write(top.join("ok.txt"), b"fine").unwrap();
    for bytes in [&b"bad\xff1"[..], &b"bad\xff2"[..]] {
        fs::write(top.join(std::ffi::OsStr::from_bytes(bytes)), b"x").unwrap();
    }
    let (_server, browsers, id) = connected(remote.path()).await;
    let plan = browsers.plan_upload_folder(id, &top, "/").await.unwrap();
    assert_eq!(plan.files, 1);
    assert_eq!(plan.skipped.len(), 2);
    assert_ne!(plan.skipped[0].path, plan.skipped[1].path);
    assert!(plan.skipped[0].reason.contains("not valid text"));
}

#[tokio::test]
async fn sizes_a_device_states_add_up_without_wrapping() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    fs::create_dir_all(remote.path().join("top")).unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    // Two files of 2^63 bytes each: their sum does not fit in 64 bits.
    server.sftp_quirks().list_also_sized("huge-1", 1 << 63);
    server.sftp_quirks().list_also_sized("huge-2", 1 << 63);
    let plan = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap();
    assert_eq!(plan.files, 2);
    assert_eq!(plan.bytes, u64::MAX);
}

#[tokio::test]
async fn a_folder_with_too_many_entries_to_list_is_refused_with_the_reason() {
    let remote = TempDir::new().unwrap();
    let into = TempDir::new().unwrap();
    fs::create_dir_all(remote.path().join("top")).unwrap();
    let (server, browsers, id) = connected(remote.path()).await;
    server.sftp_quirks().list_without_end(1000);
    let error = browsers
        .plan_download_folder(id, "/", "top", into.path())
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("more than 100000 entries"),
        "{error}"
    );
}
