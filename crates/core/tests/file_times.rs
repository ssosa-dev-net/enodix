//! Keeping a file's modification time in the Files tab's transfers (#167),
//! through `enodix_core::files::FileBrowsers` against the test SSH server:
//! what a user sees on the other side after an upload and a download, over
//! SFTP (setstat, the local file's time) and over SCP (`scp -p`), and with
//! the choice off.

mod support;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use enodix_core::files::{
    follow, BrowserEvent, BrowserId, FileBrowsers, TransferState, TransferWatch,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const HOST: &str = "r1";

/// A day, a week and some seconds ago, in whole seconds as SFTP has them.
fn long_ago() -> SystemTime {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    UNIX_EPOCH + Duration::from_secs(now.as_secs() - 9 * 24 * 3600 - 1234)
}

fn stamp(path: &Path, time: SystemTime) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn seconds(path: &Path) -> u64 {
    fs::metadata(path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn next(events: &mut UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

async fn sftp(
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
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

async fn scp(
    remote: &Path,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_scp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open(HOST, server.target(), known_hosts(), None, None);
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected transfer only, got {other:?}"),
    }
    (server, browsers, id, events)
}

/// The state a transfer ends in.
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

fn assert_done_keeping(state: TransferState) {
    match state {
        TransferState::Done { time, .. } => assert_eq!(time, None),
        other => panic!("expected done, got {other:?}"),
    }
}

#[tokio::test]
async fn an_sftp_upload_gives_the_file_on_the_device_its_local_time() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("a.cfg");
    fs::write(&file, b"hostname a\n").unwrap();
    let then = long_ago();
    stamp(&file, then);
    let (_server, browsers, id, _events) = sftp(remote.path()).await;
    assert!(browsers.keep_times(id), "on as a browser opens");

    let mut added = browsers.upload(id, "/", vec![file.clone()]).unwrap();
    assert_done_keeping(last(added.remove(0).1).await);

    assert_eq!(
        seconds(&remote.path().join("a.cfg")),
        then.duration_since(UNIX_EPOCH).unwrap().as_secs()
    );
}

#[tokio::test]
async fn an_sftp_download_gives_the_local_file_the_devices_time() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"hostname r1\n").unwrap();
    let then = long_ago();
    stamp(&remote.path().join("running.cfg"), then);
    let (_server, browsers, id, _events) = sftp(remote.path()).await;

    let mut added = browsers
        .download(id, "/", vec!["running.cfg".into()], local.path())
        .unwrap();
    assert_done_keeping(last(added.remove(0).1).await);

    assert_eq!(
        seconds(&local.path().join("running.cfg")),
        then.duration_since(UNIX_EPOCH).unwrap().as_secs()
    );
}

#[tokio::test]
async fn with_the_choice_off_the_new_file_has_the_time_of_the_transfer() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("a.cfg");
    fs::write(&file, b"hostname a\n").unwrap();
    fs::write(remote.path().join("b.cfg"), b"hostname b\n").unwrap();
    let then = long_ago();
    stamp(&file, then);
    stamp(&remote.path().join("b.cfg"), then);
    let (_server, browsers, id, _events) = sftp(remote.path()).await;
    browsers.set_keep_times(id, false);
    assert!(!browsers.keep_times(id));

    let mut up = browsers.upload(id, "/", vec![file]).unwrap();
    assert_done_keeping(last(up.remove(0).1).await);
    let mut down = browsers
        .download(id, "/", vec!["b.cfg".into()], local.path())
        .unwrap();
    assert_done_keeping(last(down.remove(0).1).await);

    let old = then.duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert!(seconds(&remote.path().join("a.cfg")) > old + 24 * 3600);
    assert!(seconds(&local.path().join("b.cfg")) > old + 24 * 3600);
}

#[tokio::test]
async fn an_scp_upload_and_fetch_keep_the_time_too() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("a.cfg");
    fs::write(&file, b"hostname a\n").unwrap();
    let then = long_ago();
    stamp(&file, then);
    let old = then.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let (_server, browsers, id, _events) = scp(remote.path()).await;

    let (_, watch) = browsers.send(id, file, "/a.cfg").unwrap();
    assert_done_keeping(last(watch).await);
    assert_eq!(seconds(&remote.path().join("a.cfg")), old);

    // The device's file has another time; the fetch brings it along.
    let other = then - Duration::from_secs(3 * 24 * 3600);
    stamp(&remote.path().join("a.cfg"), other);
    let into = TempDir::new().unwrap();
    let (_, watch) = browsers.fetch(id, "/a.cfg", into.path()).unwrap();
    assert_done_keeping(last(watch).await);
    assert_eq!(
        seconds(&into.path().join("a.cfg")),
        other.duration_since(UNIX_EPOCH).unwrap().as_secs()
    );
}

#[tokio::test]
async fn over_scp_with_the_choice_off_no_time_is_asked_for() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("a.cfg");
    fs::write(&file, b"hostname a\n").unwrap();
    let then = long_ago();
    stamp(&file, then);
    let (server, browsers, id, _events) = scp(remote.path()).await;
    browsers.set_keep_times(id, false);

    let (_, watch) = browsers.send(id, file, "/a.cfg").unwrap();
    assert_done_keeping(last(watch).await);

    assert!(
        seconds(&remote.path().join("a.cfg")) > then.duration_since(UNIX_EPOCH).unwrap().as_secs()
    );
    let commands = server.exec_commands();
    assert!(commands
        .iter()
        .all(|command| !String::from_utf8_lossy(command).contains("-p")));
}
