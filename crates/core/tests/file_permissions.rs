//! A file's permissions in the Files tab (#167), through
//! `enodix_core::files::FileBrowsers` against the test SSH server: the mode
//! the device says (with owner and group, shown and never changed), a new
//! mode set with setstat and seen again in the listing, the device's
//! refusals in its words, and a device with no SFTP.

mod support;

use std::fs;
use std::path::Path;

use enodix_core::files::{BrowseError, BrowserEvent, BrowserId, FileBrowsers, FileError};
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
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[cfg(unix)]
#[tokio::test]
async fn the_mode_is_said_as_text_and_octal_with_owner_and_group() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"x").unwrap();
    chmod(&remote.path().join("running.cfg"), 0o640);
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let said = browsers.permissions(id, "/", "running.cfg").await.unwrap();

    assert_eq!(said.mode, 0o640);
    assert_eq!(said.text, "rw-r-----");
    assert_eq!(said.octal, "0640");
    // The test device says the numbers, not names.
    assert_eq!(said.owner.as_deref(), Some("1000"));
    assert_eq!(said.group.as_deref(), Some("1000"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_mode_is_set_on_the_device_and_the_listing_shows_it() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"x").unwrap();
    fs::create_dir(remote.path().join("logs")).unwrap();
    chmod(&remote.path().join("running.cfg"), 0o644);
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let now = browsers
        .set_permissions(id, "/", "running.cfg", 0o600)
        .await
        .unwrap();
    assert_eq!(now.mode, 0o600);
    assert_eq!(now.text, "rw-------");
    assert_eq!(mode_of(&remote.path().join("running.cfg")), 0o600);

    let listing = browsers.list(id, "/", "").await.unwrap();
    let entry = listing
        .entries
        .iter()
        .find(|entry| entry.name == "running.cfg")
        .unwrap();
    assert_eq!(entry.permissions.as_deref(), Some("rw-------"));

    // A folder too, and the setuid, setgid and sticky bits are the mode's.
    let folder = browsers
        .set_permissions(id, "/", "logs", 0o1750)
        .await
        .unwrap();
    assert_eq!(folder.octal, "1750");
    assert_eq!(mode_of(&remote.path().join("logs")), 0o1750);
}

#[tokio::test]
async fn a_file_that_is_not_there_says_so_and_a_mode_that_is_not_one_is_refused() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"x").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let set = browsers
        .set_permissions(id, "/", "missing.cfg", 0o600)
        .await;
    #[cfg(unix)]
    match set {
        Err(BrowseError::File(FileError::NotFound { path })) => {
            assert!(path.contains("missing.cfg"), "{path}")
        }
        other => panic!("expected not found, got {other:?}"),
    }
    // The Windows test server takes any mode silently, so the change "went
    // through" and only the read-back finds nothing there: said as that.
    #[cfg(not(unix))]
    match set {
        Err(BrowseError::ChangedNotRead { reason }) => {
            assert!(reason.contains("missing.cfg"), "{reason}")
        }
        other => panic!("expected a failed read-back, got {other:?}"),
    }
    match browsers.permissions(id, "/", "missing.cfg").await {
        Err(BrowseError::File(FileError::NotFound { .. })) => {}
        other => panic!("expected not found, got {other:?}"),
    }
    match browsers
        .set_permissions(id, "/", "running.cfg", 0o17_777)
        .await
    {
        Err(BrowseError::BadMode { reason }) => assert!(reason.contains("octal"), "{reason}"),
        other => panic!("expected a bad mode, got {other:?}"),
    }
    match browsers.permissions(id, "/", "a/b").await {
        Err(BrowseError::BadName { .. }) => {}
        other => panic!("expected a bad name, got {other:?}"),
    }
}

#[tokio::test]
async fn over_scp_there_is_no_sftp_and_the_answer_says_so() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"x").unwrap();
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open(HOST, server.target(), known_hosts(), None, None);
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected transfer only, got {other:?}"),
    }

    for result in [
        browsers.permissions(id, "/", "running.cfg").await.map(drop),
        browsers
            .set_permissions(id, "/", "running.cfg", 0o600)
            .await
            .map(drop),
    ] {
        match result {
            Err(BrowseError::File(error @ FileError::TransferOnly { .. })) => {
                assert!(
                    error.to_string().contains("cannot change permissions"),
                    "{error}"
                )
            }
            other => panic!("expected transfer only, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_browser_that_is_not_connected_cannot_ask() {
    let browsers = FileBrowsers::new();
    assert_eq!(
        browsers
            .permissions(BrowserId(99), "/", "running.cfg")
            .await
            .map(drop),
        Err(BrowseError::NotConnected)
    );
}
