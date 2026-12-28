//! The Files tab's local pane (#167, part 2): a folder of this computer
//! listed like the device's, and what goes between the panes through the
//! transfer engine against the test SSH server: a selection from the local
//! pane up into the device's folder, a selection from the device down into
//! the local pane's folder, and the same rule for a file of the same name
//! (it is told before anything is replaced).

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::files::{
    follow, list_local, local_roots, local_start, BrowserEvent, BrowserId, EntryKind, FileBrowsers,
    LocalError, TransferState, TransferWatch,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

async fn connected(
    remote: &Path,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open("r1", server.target(), known_hosts(), Some("/".into()), None);
    match tokio::time::timeout(WAIT, events.recv()).await {
        Ok(Some(BrowserEvent::Connected { .. })) => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

async fn last(watch: TransferWatch) -> TransferState {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    tokio::time::timeout(
        WAIT,
        follow(watch, Duration::from_millis(10), move |state| {
            sender.send(state).is_ok()
        }),
    )
    .await
    .expect("the transfer ends in time");
    let mut last = None;
    while let Ok(state) = receiver.try_recv() {
        last = Some(state);
    }
    last.expect("a state")
}

fn names(folder: &Path, typed: &str) -> Vec<String> {
    list_local(folder, typed)
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

#[test]
fn a_local_folder_lists_folders_first_then_files_by_name_with_sizes_and_paths() {
    let local = TempDir::new().unwrap();
    fs::create_dir(local.path().join("logs")).unwrap();
    fs::create_dir(local.path().join("Archive")).unwrap();
    fs::write(local.path().join("b.cfg"), b"12345").unwrap();
    fs::write(local.path().join("A.txt"), b"").unwrap();
    fs::write(local.path().join(".hidden"), b"x").unwrap();

    let listing = list_local(local.path(), "").unwrap();
    let shown: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(shown, ["Archive", "logs", ".hidden", "A.txt", "b.cfg"]);
    let file = listing.entries.iter().find(|e| e.name == "b.cfg").unwrap();
    assert_eq!(file.kind, EntryKind::File);
    assert_eq!(file.size, Some(5));
    assert!(file.modified.is_some());
    assert_eq!(Path::new(&file.path), local.path().join("b.cfg"));
    let folder = &listing.entries[0];
    assert_eq!(folder.kind, EntryKind::Folder);
    assert_eq!(folder.size, None);
    assert_eq!(listing.unnamed, 0);
    assert_eq!(
        listing.parent.as_deref().map(Path::new),
        local.path().parent()
    );
}

#[test]
fn a_typed_path_is_taken_from_the_folder_shown_and_dots_are_worked_out() {
    let local = TempDir::new().unwrap();
    fs::create_dir_all(local.path().join("a/b")).unwrap();
    fs::write(local.path().join("a/b/deep.txt"), b"d").unwrap();
    fs::write(local.path().join("top.txt"), b"t").unwrap();

    assert_eq!(names(&local.path().join("a"), "b"), ["deep.txt"]);
    assert_eq!(names(&local.path().join("a"), "./b/../b"), ["deep.txt"]);
    assert_eq!(
        names(&local.path().join("a/b"), ".."),
        ["b".to_string()],
        "up from a/b is a, which holds b"
    );
    assert_eq!(
        names(&local.path().join("a"), ""),
        ["b"],
        "empty lists it again"
    );
    let absolute = local.path().display().to_string();
    assert_eq!(
        names(&local.path().join("a"), &absolute),
        ["a", "top.txt"],
        "an absolute path replaces the folder shown"
    );
    let listing = list_local(&local.path().join("a"), "b/../../a/b").unwrap();
    assert!(!listing.folder.contains(".."));
}

#[test]
fn a_folder_that_cannot_be_listed_says_why() {
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("file.txt"), b"x").unwrap();
    assert!(matches!(
        list_local(local.path(), "missing"),
        Err(LocalError::NotFound(_))
    ));
    let error = list_local(local.path(), "file.txt").unwrap_err();
    assert!(matches!(error, LocalError::NotAFolder(_)), "{error:?}");
    assert!(error.to_string().contains("is not a folder"));
}

#[test]
fn the_start_folder_and_the_roots_are_folders_that_list() {
    assert!(local_start().is_dir());
    let roots = local_roots();
    assert!(!roots.is_empty());
    for root in roots {
        assert!(
            list_local(&local_start(), &root).is_ok(),
            "{root} lists from anywhere"
        );
        assert_eq!(list_local(&local_start(), &root).unwrap().parent, None);
    }
}

#[tokio::test]
async fn a_selection_in_the_local_pane_uploads_into_the_devices_current_folder() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("flash")).unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"hostname a\n").unwrap();
    fs::write(local.path().join("b.bin"), vec![3u8; 100_000]).unwrap();
    fs::write(local.path().join("not-chosen.txt"), b"x").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    // What the pane gives for the files ticked: their paths.
    let listing = list_local(local.path(), "").unwrap();
    let picked: Vec<_> = listing
        .entries
        .iter()
        .filter(|e| e.name == "a.cfg" || e.name == "b.bin")
        .map(|e| e.path.clone().into())
        .collect();
    let added = browsers.upload(id, "/flash", picked).unwrap();
    for (_, watch) in added {
        assert!(matches!(last(watch).await, TransferState::Done { .. }));
    }
    assert_eq!(
        fs::read(remote.path().join("flash/a.cfg")).unwrap(),
        b"hostname a\n"
    );
    assert_eq!(
        fs::read(remote.path().join("flash/b.bin")).unwrap().len(),
        100_000
    );
    assert!(!remote.path().join("flash/not-chosen.txt").exists());
}

#[tokio::test]
async fn a_selection_on_the_device_downloads_into_the_local_panes_folder_and_the_pane_shows_it() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"hostname r1\n").unwrap();
    fs::write(remote.path().join("other.cfg"), b"x").unwrap();
    let local = TempDir::new().unwrap();
    fs::create_dir(local.path().join("backups")).unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let into = local.path().join("backups");

    let added = browsers
        .download(id, "/", vec!["running.cfg".into()], &into, &[])
        .unwrap();
    for (added, watch) in added {
        assert_eq!(Path::new(&added.local), into.join("running.cfg"));
        assert!(matches!(last(watch).await, TransferState::Done { .. }));
    }
    assert_eq!(names(local.path(), "backups"), ["running.cfg"]);
    assert_eq!(
        fs::read(into.join("running.cfg")).unwrap(),
        b"hostname r1\n"
    );
}

#[tokio::test]
async fn files_of_the_same_name_are_told_on_both_sides_before_anything_is_replaced() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), b"device").unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"local").unwrap();
    fs::write(local.path().join("new.cfg"), b"new").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    // Up: the device says which names it has; nothing was sent yet.
    let present = browsers
        .present(id, "/", vec!["a.cfg".into(), "new.cfg".into()])
        .await
        .unwrap();
    assert_eq!(present, ["a.cfg"]);
    assert_eq!(fs::read(remote.path().join("a.cfg")).unwrap(), b"device");

    // Down: the local folder says which names it has.
    assert_eq!(
        browsers.existing_locally(local.path(), &["a.cfg".into(), "gone.cfg".into()]),
        ["a.cfg"]
    );
    assert_eq!(fs::read(local.path().join("a.cfg")).unwrap(), b"local");

    // Said yes: the file is replaced, and only then.
    let (_, watch) = browsers
        .download(
            id,
            "/",
            vec!["a.cfg".into()],
            local.path(),
            &["a.cfg".into()],
        )
        .unwrap()
        .remove(0);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(fs::read(local.path().join("a.cfg")).unwrap(), b"device");
}

#[tokio::test]
async fn a_name_the_device_gives_that_cannot_be_a_local_file_is_refused_into_the_local_folder() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    assert!(browsers
        .download(id, "/", vec!["..\\escape.txt".into()], local.path(), &[])
        .is_err());
    assert_eq!(names(local.path(), ""), Vec::<String>::new());
}

/// A link in a folder, where the system lets this account make one.
fn link(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, at).is_ok()
    }
}

#[test]
fn a_link_of_the_same_name_counts_as_there_even_when_it_points_nowhere() {
    let local = TempDir::new().unwrap();
    if !link(
        &local.path().join("missing"),
        &local.path().join("broken.cfg"),
    ) {
        eprintln!("no links here: skipped");
        return;
    }
    assert_eq!(
        FileBrowsers::new()
            .existing_locally(local.path(), &["broken.cfg".into(), "none.cfg".into()]),
        ["broken.cfg"]
    );
}

#[test]
fn links_are_listed_as_what_they_point_to_and_one_to_nowhere_as_other() {
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("real.cfg"), b"12").unwrap();
    fs::create_dir(local.path().join("dir")).unwrap();
    if !link(
        &local.path().join("real.cfg"),
        &local.path().join("to-file"),
    ) || !link(
        &local.path().join("nothing"),
        &local.path().join("dangling"),
    ) {
        eprintln!("no links here: skipped");
        return;
    }
    let listing = list_local(local.path(), "").unwrap();
    let kind = |name: &str| listing.entries.iter().find(|e| e.name == name).unwrap();
    assert_eq!(kind("to-file").kind, EntryKind::File);
    assert_eq!(kind("to-file").size, Some(2));
    assert_eq!(kind("dangling").kind, EntryKind::Other);
    assert_eq!(listing.unreadable, 0);
    assert_eq!(listing.cut, 0);
}

#[test]
fn a_folder_beyond_the_cap_lists_the_first_entries_and_counts_the_rest() {
    let local = TempDir::new().unwrap();
    let extra = 7;
    for number in 0..enodix_core::files::LOCAL_SHOWN_MAX + extra {
        fs::write(local.path().join(format!("f{number:06}.txt")), b"").unwrap();
    }
    let listing = list_local(local.path(), "").unwrap();
    assert_eq!(listing.entries.len(), enodix_core::files::LOCAL_SHOWN_MAX);
    assert_eq!(listing.cut, extra);
    assert_eq!(listing.entries[0].name, "f000000.txt");
}

/// `C:` alone is the drive's root, not the folder this program was in there.
#[cfg(windows)]
#[test]
fn a_drive_typed_without_a_backslash_is_its_root() {
    let local = TempDir::new().unwrap();
    assert_eq!(list_local(local.path(), "C:").unwrap().folder, "C:\\");
    assert_eq!(
        list_local(local.path(), "C:Windows").unwrap().folder,
        "C:\\Windows"
    );
}
