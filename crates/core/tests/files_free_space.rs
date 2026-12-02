//! Free space on the device (#167), through `enodix_core::files::FileBrowsers`
//! against the test SSH server: the free and total space of the folder
//! shown (SFTP's `statvfs@openssh.com`), unknown where the device cannot
//! tell, and the question before an upload that will not fit: nothing is
//! written, the numbers are given, and sending anyway goes through.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::files::{
    follow, BrowserEvent, BrowserId, FileBrowsers, NotEnoughSpace, Space, TransferState,
    TransferWatch,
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

/// A server serving `remote` over SFTP (reporting `space` as free and total
/// when given) and a browser on it at `/`.
async fn connected(
    remote: &Path,
    space: Option<(u64, u64)>,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    if let Some((free, total)) = space {
        server.sftp_quirks().report_space(free, total);
    }
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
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

fn local_file(folder: &TempDir, name: &str, bytes: usize) -> std::path::PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, vec![7u8; bytes]).unwrap();
    path
}

#[tokio::test]
async fn the_folder_shown_reports_its_free_and_total_space() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((1_000, 4_000))).await;
    assert_eq!(
        browsers.space(id, "/").await.unwrap(),
        Some(Space {
            free: 1_000,
            total: 4_000
        })
    );
}

#[tokio::test]
async fn a_device_without_the_extension_has_unknown_space_and_is_never_blocked() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), None).await;
    assert_eq!(browsers.space(id, "/").await.unwrap(), None);

    let local = TempDir::new().unwrap();
    let file = local_file(&local, "big.bin", 5_000);
    let (_, watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("big.bin")).unwrap().len(),
        5_000
    );
}

#[tokio::test]
async fn an_upload_that_will_not_fit_asks_before_writing_anything() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((1_000, 4_000))).await;
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "big.bin", 5_000);

    let (_, watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    match last(watch).await {
        TransferState::Failed {
            reason,
            not_enough_space,
            partial,
            ..
        } => {
            assert_eq!(
                not_enough_space,
                Some(NotEnoughSpace {
                    free: 1_000,
                    needed: 5_000
                })
            );
            assert!(reason.contains("1000 bytes free"), "{reason}");
            assert!(reason.contains("5000 bytes"), "{reason}");
            assert!(reason.contains("Nothing was sent"), "{reason}");
            assert_eq!(partial, "no partial file was left");
        }
        other => panic!("expected the not enough space question, got {other:?}"),
    }
    assert_eq!(
        fs::read_dir(remote.path()).unwrap().count(),
        0,
        "nothing was written, not even a temporary file"
    );
}

#[tokio::test]
async fn sending_anyway_goes_through() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((1_000, 4_000))).await;
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "big.bin", 5_000);

    let (_, watch) = browsers.send_anyway(id, file, "/big.bin").unwrap();
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("big.bin")).unwrap().len(),
        5_000
    );
}

#[tokio::test]
async fn a_file_that_fits_is_sent_without_a_question() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((10_000, 40_000))).await;
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "small.bin", 5_000);
    let (_, watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
}

#[tokio::test]
async fn over_scp_the_space_is_unknown() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open(
        HOST,
        server.target(),
        known_hosts(),
        Some("/flash".into()),
        None,
    );
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected transfer only, got {other:?}"),
    }
    assert_eq!(browsers.space(id, "/flash").await.unwrap(), None);
}

#[tokio::test]
async fn a_resumed_upload_needs_room_only_for_the_rest() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let total = 2 * 1024 * 1024u64;
    let file = local.path().join("big.bin");
    fs::write(&file, vec![3u8; total as usize]).unwrap();
    let (server, browsers, id, _events) =
        connected(remote.path(), Some((10 * total, 40 * total))).await;
    server.sftp_quirks().hold_from(512 * 1024);
    let (added, mut watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Running { done, .. } if done > 0
        ) {
            watch.changed().await;
        }
    })
    .await
    .expect("the upload runs");
    assert!(browsers.cancel_transfer(added.id));
    server.sftp_quirks().release();
    assert!(matches!(
        last(watch).await,
        TransferState::Cancelled {
            resumable: true,
            ..
        }
    ));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let offer = browsers.check_resume(added.id).await.unwrap();
    let rest = offer.total - offer.bytes;
    assert!(rest < total && rest > 0, "{offer:?}");

    // Less room than the rest: the question, with the rest as the need,
    // and the part is kept.
    server.sftp_quirks().report_space(rest - 1, 40 * total);
    let (again, watch) = browsers.resume(added.id).unwrap();
    match last(watch).await {
        TransferState::Failed {
            not_enough_space,
            resumable,
            ..
        } => {
            assert_eq!(
                not_enough_space,
                Some(NotEnoughSpace {
                    free: rest - 1,
                    needed: rest
                })
            );
            assert!(resumable, "the part stays to go on from");
        }
        other => panic!("expected the question, got {other:?}"),
    }
    // Trying anyway goes on from the part with the check off.
    let (_, watch) = browsers.resume_anyway(again.id).unwrap();
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("big.bin")).unwrap().len() as u64,
        total
    );
}

#[tokio::test]
async fn a_resumed_upload_with_room_for_the_rest_goes_on() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let total = 2 * 1024 * 1024u64;
    let file = local.path().join("big.bin");
    fs::write(&file, vec![3u8; total as usize]).unwrap();
    let (server, browsers, id, _events) =
        connected(remote.path(), Some((10 * total, 40 * total))).await;
    server.sftp_quirks().hold_from(512 * 1024);
    let (added, mut watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Running { done, .. } if done > 0
        ) {
            watch.changed().await;
        }
    })
    .await
    .expect("the upload runs");
    assert!(browsers.cancel_transfer(added.id));
    server.sftp_quirks().release();
    last(watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let offer = browsers.check_resume(added.id).await.unwrap();
    let rest = offer.total - offer.bytes;
    // Room for the rest, though not for the whole file: it goes on.
    server.sftp_quirks().report_space(rest, 40 * total);
    let (_, watch) = browsers.resume(added.id).unwrap();
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("big.bin")).unwrap().len() as u64,
        total
    );
}

#[tokio::test]
async fn a_file_that_is_there_gets_the_second_copy_question_not_this_one() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("old.bin"), b"old").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((1_000, 4_000))).await;
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "old.bin", 5_000);
    let (_, watch) = browsers
        .upload(id, "/", vec![file.clone()])
        .unwrap()
        .remove(0);
    match last(watch).await {
        TransferState::Failed {
            in_place_only,
            not_enough_space,
            ..
        } => {
            assert!(in_place_only, "the second copy has no room");
            assert_eq!(not_enough_space, None);
        }
        other => panic!("expected no room for a copy, got {other:?}"),
    }
    // Trying anyway does not switch that check off.
    let (_, watch) = browsers.send_anyway(id, file, "/old.bin").unwrap();
    match last(watch).await {
        TransferState::Failed {
            in_place_only,
            not_enough_space,
            ..
        } => {
            assert!(in_place_only);
            assert_eq!(not_enough_space, None);
        }
        other => panic!("expected no room for a copy, got {other:?}"),
    }
    assert_eq!(fs::read(remote.path().join("old.bin")).unwrap(), b"old");
}

#[tokio::test]
async fn the_state_reaches_the_interface_with_camel_case_fields() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path(), Some((1_000, 4_000))).await;
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "big.bin", 5_000);
    let (_, watch) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    let json = serde_json::to_value(last(watch).await).unwrap();
    assert_eq!(json["kind"], "failed");
    assert_eq!(json["notEnoughSpace"]["free"], 1_000);
    assert_eq!(json["notEnoughSpace"]["needed"], 5_000);
    assert_eq!(json["inPlaceOnly"], false);
}
