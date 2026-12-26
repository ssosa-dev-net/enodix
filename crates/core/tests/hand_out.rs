//! Files and folders of a device handed to another program, as a drag out of
//! the Files tab does where the system never says where they go (#167):
//! `FileBrowsers::offer_files`, `offer_folder` and `hand_out`, against the
//! test SSH server. A file is given only once it is here whole, and nothing of
//! it stays behind.

mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::files::{
    sweep_edit_scratch, BrowserEvent, BrowserId, FileBrowsers, HandOutError, HandedOut,
    OfferedFile, Outcome, PIECE_NAME_MAX, SCRATCH_KEPT,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

/// A server serving `remote` and a browser on it, whose files in transit go
/// through `scratch`.
async fn connected(
    remote: &Path,
    scratch: &Path,
) -> (TestSshServer, Arc<FileBrowsers>, BrowserId) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    let browsers = Arc::new(FileBrowsers::with_scratch_folder(scratch.to_owned()));
    let (id, mut events) =
        browsers.open("r1", server.target(), known_hosts(), Some("/".into()), None);
    match tokio::time::timeout(WAIT, events.recv()).await.unwrap() {
        Some(BrowserEvent::Connected { .. }) => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id)
}

fn picked(names: &[&str]) -> Vec<OfferedFile> {
    names
        .iter()
        .map(|name| OfferedFile {
            name: (*name).to_owned(),
            size: Some(5),
            modified: Some(1_000_000_000),
        })
        .collect()
}

/// Waits until nothing is left in `scratch`.
async fn emptied(scratch: &Path) {
    let gone = async {
        while fs::read_dir(scratch).is_ok_and(|mut entries| entries.next().is_some()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, gone)
        .await
        .expect("the files in transit are removed");
}

#[tokio::test]
async fn files_are_given_whole_and_nothing_stays_behind() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    fs::write(remote.path().join("a.cfg"), b"alpha").unwrap();
    fs::write(remote.path().join("b.bin"), vec![7u8; 400_000]).unwrap();
    let (_server, browsers, id) = connected(remote.path(), scratch.path()).await;

    let offer = browsers
        .offer_files(id, "/", picked(&["a.cfg", "b.bin"]))
        .unwrap();
    let names: Vec<_> = offer.pieces().iter().map(|piece| &piece.path).collect();
    assert_eq!(names, ["a.cfg", "b.bin"]);
    assert!(offer.pieces()[0].modified.is_some());
    // Offering moves nothing and leaves nothing.
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);

    let Ok(HandedOut::Files(added)) = browsers.hand_out(&offer).await else {
        panic!("files are handed out as files");
    };
    assert_eq!(added.len(), 2);
    let first = offer.file(0).await.unwrap();
    let second = offer.file(1).await.unwrap();
    assert_eq!(fs::read(first).unwrap(), b"alpha");
    assert_eq!(fs::read(second).unwrap(), vec![7u8; 400_000]);
    // One drop, one hand-over.
    assert!(browsers.hand_out(&offer).await.is_err());

    offer.finish(&browsers);
    emptied(scratch.path()).await;
    assert_eq!(offer.file(0).await, Err(HandOutError::Cancelled));
    assert_eq!(fs::read(remote.path().join("a.cfg")).unwrap(), b"alpha");
}

#[tokio::test]
async fn a_folder_is_given_with_everything_in_it() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let top = remote.path().join("top");
    fs::create_dir_all(top.join("sub")).unwrap();
    fs::create_dir_all(top.join("empty")).unwrap();
    fs::write(top.join("a.txt"), b"alpha").unwrap();
    fs::write(top.join("sub/c.txt"), b"charlie").unwrap();
    let (_server, browsers, id) = connected(remote.path(), scratch.path()).await;

    let offer = browsers.offer_folder(id, "/", "top").await.unwrap();
    let pieces: Vec<_> = offer
        .pieces()
        .iter()
        .map(|piece| (piece.path.as_str(), piece.folder, piece.size))
        .collect();
    assert_eq!(pieces[0], ("top", true, None));
    assert!(pieces.contains(&("top/empty", true, None)));
    assert!(pieces.contains(&("top/a.txt", false, Some(5))));
    assert!(pieces.contains(&("top/sub/c.txt", false, Some(7))));
    assert_eq!(pieces.len(), 5);

    let Ok(HandedOut::Folder(started, _)) = browsers.hand_out(&offer).await else {
        panic!("a folder is handed out as a folder");
    };
    for (at, piece) in offer.pieces().iter().enumerate() {
        if piece.folder {
            continue;
        }
        let given = fs::read(offer.file(at).await.unwrap()).unwrap();
        assert_eq!(given, fs::read(remote.path().join(&piece.path)).unwrap());
    }
    let summary = browsers.folder_summary(started.run).await.unwrap();
    assert_eq!((summary.done, summary.failed_count), (2, 0));
    offer.finish(&browsers);
    emptied(scratch.path()).await;
}

#[tokio::test]
async fn a_cancelled_file_is_never_given() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    fs::write(remote.path().join("image.bin"), vec![1u8; 3_000_000]).unwrap();
    let (server, browsers, id) = connected(remote.path(), scratch.path()).await;
    server.sftp_quirks().throttle(200_000);

    let offer = Arc::new(
        browsers
            .offer_files(id, "/", picked(&["image.bin"]))
            .unwrap(),
    );
    let Ok(HandedOut::Files(added)) = browsers.hand_out(&offer).await else {
        panic!("files are handed out as files");
    };
    let asked = tokio::spawn({
        let offer = offer.clone();
        async move { offer.file(0).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!asked.is_finished(), "a file in part was given");
    assert!(browsers.cancel_transfer(added[0].0.id));
    assert_eq!(asked.await.unwrap(), Err(HandOutError::Cancelled));
}

#[tokio::test]
async fn finishing_stops_what_is_still_on_its_way() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    fs::write(remote.path().join("image.bin"), vec![1u8; 3_000_000]).unwrap();
    let (server, browsers, id) = connected(remote.path(), scratch.path()).await;
    server.sftp_quirks().throttle(200_000);

    let offer = browsers
        .offer_files(id, "/", picked(&["image.bin"]))
        .unwrap();
    let Ok(HandedOut::Files(added)) = browsers.hand_out(&offer).await else {
        panic!("files are handed out as files");
    };
    offer.finish(&browsers);
    let (_, watch) = added.into_iter().next().unwrap();
    assert!(matches!(watch.outcome().await, Outcome::Cancelled { .. }));
    emptied(scratch.path()).await;
}

#[tokio::test]
async fn a_file_that_fails_says_why_and_the_others_are_given() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    fs::write(remote.path().join("here.txt"), b"alpha").unwrap();
    let (_server, browsers, id) = connected(remote.path(), scratch.path()).await;

    let offer = browsers
        .offer_files(id, "/", picked(&["gone.txt", "here.txt"]))
        .unwrap();
    browsers.hand_out(&offer).await.unwrap();
    assert!(matches!(offer.file(0).await, Err(HandOutError::Failed(_))));
    assert_eq!(fs::read(offer.file(1).await.unwrap()).unwrap(), b"alpha");
    offer.finish(&browsers);
}

#[tokio::test]
async fn a_name_that_cannot_be_a_file_here_is_not_offered() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (_server, browsers, id) = connected(remote.path(), scratch.path()).await;
    for name in ["..", "a/b", "..\\up.exe", "C:x", "nul", ""] {
        assert!(
            browsers.offer_files(id, "/", picked(&[name])).is_err(),
            "{name} was offered"
        );
    }
    let long = "x".repeat(PIECE_NAME_MAX + 1);
    assert!(browsers.offer_files(id, "/", picked(&[&long])).is_err());
}

#[tokio::test]
async fn a_path_too_long_to_hand_over_is_left_out_of_the_folder() {
    let (remote, scratch) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let part = "d".repeat(130);
    let deep = remote.path().join("top").join(&part);
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("short.txt"), b"alpha").unwrap();
    fs::write(deep.join("n".repeat(130)), b"alpha").unwrap();
    let (_server, browsers, id) = connected(remote.path(), scratch.path()).await;

    let offer = browsers.offer_folder(id, "/", "top").await.unwrap();
    let files: Vec<_> = offer.pieces().iter().filter(|each| !each.folder).collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].path.ends_with("short.txt"));
    let Ok(HandedOut::Folder(started, _)) = browsers.hand_out(&offer).await else {
        panic!("a folder is handed out as a folder");
    };
    let summary = browsers.folder_summary(started.run).await.unwrap();
    assert_eq!((summary.done, summary.skipped_count), (1, 1));
    offer.finish(&browsers);
}

#[test]
fn files_a_crash_left_in_transit_go_at_a_later_start() {
    let scratch = TempDir::new().unwrap();
    let left = scratch
        .path()
        .join("enodix-drag-6f2d1c1e-8a53-4f8c-9d8e-0a5a3f6f7a10");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("startup.cfg"), b"x").unwrap();
    let now = std::time::SystemTime::now();
    assert_eq!(sweep_edit_scratch(scratch.path(), now), 0);
    let later = now + SCRATCH_KEPT + Duration::from_secs(60);
    assert_eq!(sweep_edit_scratch(scratch.path(), later), 1);
    assert!(!left.exists());
}
