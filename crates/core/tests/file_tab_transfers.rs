//! The Files tab's transfers through `enodix_core::files::FileBrowsers`
//! (#106), against the test SSH server: uploads into the folder shown and
//! downloads of named files into a local folder, which names are already
//! there (on the device and locally), the transfer states the interface
//! shows, cancelling, transfers waiting across a reconnect, closing a host,
//! and a device without SFTP, whose browser sends and fetches by path over
//! SCP and shows a refusal with its hint. Over SCP each transfer connects
//! and asks over the tab what its login asks (#109): a one-time code, a
//! host key trusted once.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::files::{
    follow, Added, BrowseError, BrowserEvent, BrowserId, Direction, FileBrowsers, Listing,
    TransferState, TransferWatch,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{HostKeyDecision, HostKeyQuestion, SshTarget};
use support::links::{is_link, linked};
use support::scp::ScpQuirk;
use support::{
    known_hosts, Misbehaviour, Stage, TestSshServer, CODE_QUESTION, ONE_TIME_CODE, OTP_USERNAME,
    WAIT,
};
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
    // These tests are about one transfer after another (#167).
    browsers.set_parallel(id, 1);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

/// Every state `watch` goes through (as `follow` gives them), up to the
/// last.
async fn states(watch: TransferWatch) -> Vec<TransferState> {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    tokio::time::timeout(
        WAIT,
        follow(watch, Duration::from_millis(10), move |state| {
            sender.send(state).is_ok()
        }),
    )
    .await
    .expect("the transfer ends in time");
    let mut all = Vec::new();
    while let Ok(state) = receiver.try_recv() {
        all.push(state);
    }
    all
}

async fn last(watch: TransferWatch) -> TransferState {
    states(watch).await.pop().expect("a state")
}

fn names(listing: &Listing) -> Vec<&str> {
    listing.entries.iter().map(|e| e.name.as_str()).collect()
}

#[tokio::test]
async fn uploads_go_into_the_folder_shown_one_after_the_other_and_the_listing_shows_them() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("flash")).unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"hostname a\n").unwrap();
    fs::write(local.path().join("b.bin"), vec![7u8; 300_000]).unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let added = browsers
        .upload(
            id,
            "/flash",
            vec![local.path().join("a.cfg"), local.path().join("b.bin")],
        )
        .unwrap();
    let infos: Vec<&Added> = added.iter().map(|(added, _)| added).collect();
    assert_eq!(infos[0].direction, Direction::Upload);
    assert_eq!(infos[0].name, "a.cfg");
    assert_eq!(infos[0].remote, "/flash/a.cfg");
    assert_eq!(infos[1].remote, "/flash/b.bin");
    let mut watches = added.into_iter().map(|(_, watch)| watch);
    let first = watches.next().unwrap();
    let second = watches.next().unwrap();

    let first = states(first).await;
    match first.last().unwrap() {
        TransferState::Done {
            bytes,
            hashes,
            checked,
            ..
        } => {
            assert_eq!(*bytes, 11);
            let hashes = hashes.as_ref().expect("an upload's hashes");
            assert_eq!(hashes.md5.len(), 32);
            assert_eq!(hashes.sha256.len(), 64);
            assert!(*checked);
        }
        other => panic!("expected done, got {other:?}"),
    }
    match last(second).await {
        TransferState::Done { bytes, .. } => assert_eq!(bytes, 300_000),
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(
        fs::read(remote.path().join("flash/a.cfg")).unwrap(),
        b"hostname a\n"
    );
    let listing = browsers.list(id, "/flash", "").await.unwrap();
    assert_eq!(names(&listing), ["a.cfg", "b.bin"]);
}

/// #639: where the device does not say what a link leads to, the upload's
/// row offers to overwrite in place, and that keeps the link.
#[tokio::test]
async fn an_upload_over_a_link_the_device_does_not_follow_offers_in_place() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(remote.path().join("r1.cfg"), "old").unwrap();
    if !linked("r1.cfg", &remote.path().join("startup.cfg")) {
        return;
    }
    let path = local.path().join("startup.cfg");
    fs::write(&path, "new").unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().realpath_keeps_links();

    let mut added = browsers.upload(id, "/", vec![path.clone()]).unwrap();
    let (_, watch) = added.pop().unwrap();
    match last(watch).await {
        TransferState::Failed {
            reason,
            in_place_only,
            ..
        } => {
            assert!(in_place_only);
            assert!(reason.contains("/startup.cfg is a link"), "{reason}");
        }
        other => panic!("not failed: {other:?}"),
    }
    assert_eq!(fs::read(remote.path().join("r1.cfg")).unwrap(), b"old");

    let (_, watch) = browsers.send_in_place(id, path, "/startup.cfg").unwrap();
    let state = last(watch).await;
    assert!(matches!(state, TransferState::Done { .. }), "{state:?}");
    assert_eq!(fs::read(remote.path().join("r1.cfg")).unwrap(), b"new");
    assert!(is_link(&remote.path().join("startup.cfg")));
}

#[tokio::test]
async fn downloads_put_the_named_files_in_the_local_folder() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("running.cfg"), b"hostname r1\n").unwrap();
    fs::write(remote.path().join("boot.bin"), vec![1u8; 100_000]).unwrap();
    let local = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let added = browsers
        .download(
            id,
            "/",
            vec!["running.cfg".into(), "boot.bin".into()],
            local.path(),
            &[],
        )
        .unwrap();
    assert_eq!(added[0].0.direction, Direction::Download);
    assert_eq!(added[0].0.local, local.path().join("running.cfg"));
    for (_, watch) in added {
        match last(watch).await {
            TransferState::Done { hashes, .. } => assert!(hashes.is_none()),
            other => panic!("expected done, got {other:?}"),
        }
    }
    assert_eq!(
        fs::read(local.path().join("running.cfg")).unwrap(),
        b"hostname r1\n"
    );
    assert_eq!(
        fs::read(local.path().join("boot.bin")).unwrap().len(),
        100_000
    );
}

#[tokio::test]
async fn the_names_already_there_are_told_on_the_device_and_locally() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), b"old").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let present = browsers
        .present(id, "/", vec!["a.cfg".into(), "new.cfg".into()])
        .await
        .unwrap();
    assert_eq!(present, ["a.cfg"]);

    let local = TempDir::new().unwrap();
    fs::write(local.path().join("x.txt"), b"").unwrap();
    assert_eq!(
        browsers.existing_locally(local.path(), &["x.txt".into(), "y.txt".into()]),
        ["x.txt"]
    );
}

#[tokio::test]
async fn a_running_upload_and_a_waiting_one_can_be_cancelled_and_say_what_was_left() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    fs::write(local.path().join("small.txt"), b"x").unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().hold_from(512 * 1024);

    let mut added = browsers
        .upload(
            id,
            "/",
            vec![local.path().join("big.bin"), local.path().join("small.txt")],
        )
        .unwrap()
        .into_iter();
    let (big, mut big_watch) = added.next().unwrap();
    let (small, small_watch) = added.next().unwrap();
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&big_watch.status()),
            TransferState::Running { done, .. } if done > 0
        ) {
            big_watch.changed().await;
        }
    })
    .await
    .expect("the upload runs");
    assert_eq!(
        TransferState::from(&small_watch.status()),
        TransferState::Waiting
    );

    assert!(browsers.cancel_transfer(small.id));
    match last(small_watch).await {
        TransferState::Cancelled { partial, .. } => {
            assert_eq!(partial, "no partial file was left")
        }
        other => panic!("expected cancelled, got {other:?}"),
    }
    assert!(browsers.cancel_transfer(big.id));
    server.sftp_quirks().release();
    // The tab keeps the partial file to go on from (#164).
    match last(big_watch).await {
        TransferState::Cancelled { partial, resumable } => {
            assert!(
                partial.starts_with("the partial file was kept as /.big.bin.part-"),
                "{partial}"
            );
            assert!(resumable);
        }
        other => panic!("expected cancelled, got {other:?}"),
    }
    assert_eq!(big.resume_note, None);
    assert!(!remote.path().join("big.bin").exists());
    assert!(!browsers.cancel_transfer(big.id), "it has ended");

    tokio::time::sleep(Duration::from_millis(500)).await;
    let offer = browsers.check_resume(big.id).await.unwrap();
    assert!(offer.bytes > 0 && offer.bytes < offer.total, "{offer:?}");
    let (again, watch) = browsers.resume(big.id).unwrap();
    assert_eq!(again.name, "big.bin");
    assert_eq!(again.remote, "/big.bin");
    assert_ne!(again.id, big.id);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("big.bin")).unwrap(),
        fs::read(local.path().join("big.bin")).unwrap()
    );
    assert!(matches!(
        browsers.check_resume(big.id).await,
        Err(BrowseError::Resume(_))
    ));
}

#[tokio::test]
async fn transfers_waiting_when_the_connection_is_lost_run_once_the_tab_reconnects() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    fs::write(local.path().join("next.txt"), b"next").unwrap();
    let (server, browsers, id, mut events) = connected(remote.path()).await;
    server.sftp_quirks().hold_from(512 * 1024);
    let mut added = browsers
        .upload(
            id,
            "/",
            vec![local.path().join("big.bin"), local.path().join("next.txt")],
        )
        .unwrap()
        .into_iter();
    let (_, big) = added.next().unwrap();
    let (_, waiting) = added.next().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.sever_connections();
    assert!(matches!(next(&mut events).await, BrowserEvent::Lost { .. }));
    match last(big).await {
        TransferState::Failed { reason, .. } => {
            assert!(reason.contains("connection"), "{reason}")
        }
        other => panic!("expected failed, got {other:?}"),
    }
    server.sftp_quirks().release();
    assert_eq!(
        TransferState::from(&waiting.status()),
        TransferState::Waiting
    );

    browsers.close(id);
    let (_, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
    assert!(matches!(last(waiting).await, TransferState::Done { .. }));
    assert_eq!(fs::read(remote.path().join("next.txt")).unwrap(), b"next");
}

#[tokio::test]
async fn closing_a_host_cancels_its_transfers_removes_the_partial_file_and_closes_its_browser() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().hold_from(512 * 1024);
    let (_, mut watch) = browsers
        .upload(id, "/", vec![local.path().join("big.bin")])
        .unwrap()
        .pop()
        .unwrap();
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
    browsers.close_host(HOST);
    server.sftp_quirks().release();
    // The connection stays until the cancelled upload removed its file.
    match last(watch).await {
        TransferState::Cancelled { partial, .. } => {
            assert_eq!(partial, "the partial file was removed from the device")
        }
        other => panic!("expected cancelled, got {other:?}"),
    }
    assert!(!remote.path().join("big.bin").exists());
    assert!(matches!(
        browsers.list(id, "/", "").await,
        Err(BrowseError::NotConnected)
    ));
}

#[tokio::test]
async fn a_finished_transfer_is_followed_to_its_end_even_when_slow_to_read() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.bin"), vec![9u8; 1024 * 1024]).unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let (_, watch) = browsers
        .upload(id, "/", vec![local.path().join("a.bin")])
        .unwrap()
        .pop()
        .unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    // Far slower than the transfer: the states in between are skipped,
    // never the last.
    follow(watch, Duration::from_millis(500), move |state| {
        sender.send(state).is_ok()
    })
    .await;
    let mut seen = Vec::new();
    while let Ok(state) = receiver.try_recv() {
        seen.push(state);
    }
    assert!(seen.len() <= 3, "{seen:?}");
    assert!(matches!(seen.last(), Some(TransferState::Done { .. })));
}

#[tokio::test]
async fn names_that_cannot_be_files_are_refused_before_anything_is_added() {
    let remote = TempDir::new().unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let local = TempDir::new().unwrap();
    assert!(matches!(
        browsers.download(id, "/", vec!["../x".into()], local.path(), &[]),
        Err(BrowseError::BadName { .. })
    ));
    assert!(matches!(
        browsers.fetch(id, "flash:", local.path(), false),
        Err(BrowseError::BadName { .. })
    ));
    // Names a device may list (a backslash is an ordinary character on
    // Unix) that would leave the folder, or name another place, as a local
    // file on Windows: refused on every system, before anything is added.
    for name in [
        r"..\..\AppData\Roaming\x.bat",
        r"\Windows\x",
        r"C:\x",
        "C:x",
        r"\\server\share\x",
        "a:stream",
        "CON",
        "nul.txt",
        "bell\u{7}",
        "ends with a dot.",
    ] {
        let refused = browsers.download(id, "/", vec![name.into()], local.path(), &[]);
        assert!(
            matches!(refused, Err(BrowseError::BadName { .. })),
            "{name:?}: {refused:?}"
        );
    }
    for remote in [r"/up/..\..\x.bat", r"/x\y"] {
        let refused = browsers.fetch(id, remote, local.path(), false);
        assert!(
            matches!(refused, Err(BrowseError::BadName { .. })),
            "{remote:?}: {refused:?}"
        );
    }
    assert_eq!(fs::read_dir(local.path()).unwrap().count(), 0);
}

/// #359: a listed name with a blank at either end is used as it is, never
/// trimmed into another file's name. A local file cannot keep such a name
/// on Windows, so the download is refused with the reason; the file
/// without the blank is not fetched in its place.
#[tokio::test]
async fn a_listed_name_with_a_blank_at_either_end_is_never_trimmed() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("x.cfg"), b"another file").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let local = TempDir::new().unwrap();
    for name in [" x.cfg", "x.cfg ", "\tx.cfg"] {
        let refused = browsers.download(id, "/", vec![name.into()], local.path(), &[]);
        let Err(BrowseError::BadName { reason }) = refused else {
            panic!("{name:?}: {refused:?}")
        };
        assert!(reason.contains(name), "{name:?}: {reason}");
        let fetched = browsers.fetch(id, &format!("/{name}"), local.path(), false);
        assert!(
            matches!(fetched, Err(BrowseError::BadName { .. })),
            "{name:?}: {fetched:?}"
        );
    }
    assert_eq!(fs::read_dir(local.path()).unwrap().count(), 0);
}

/// A server with SCP only, serving a new folder, and a browser on it.
async fn scp_only() -> (
    TestSshServer,
    TempDir,
    FileBrowsers,
    BrowserId,
    Option<String>,
) {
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
    let hint = match next(&mut events).await {
        BrowserEvent::TransferOnly {
            reason,
            hint,
            folder,
            ..
        } => {
            assert!(reason.contains("SFTP"), "{reason}");
            assert_eq!(folder.as_deref(), Some("/flash"));
            hint
        }
        other => panic!("expected transfer only, got {other:?}"),
    };
    (server, remote, browsers, id, hint)
}

#[tokio::test]
async fn without_sftp_the_browser_sends_and_fetches_by_path_holding_no_connection() {
    let (server, remote, browsers, id, hint) = scp_only().await;
    assert_eq!(hint, None, "no hint without a Junos platform");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.scp_running(), 0);
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("new.cfg"), b"hostname n\n").unwrap();
    fs::write(remote.path().join("old.cfg"), b"old").unwrap();

    let (added, watch) = browsers
        .send(id, local.path().join("new.cfg"), "/new.cfg")
        .unwrap();
    assert_eq!(added.name, "new.cfg");
    // The transfer says SCP cannot resume (#164).
    assert_eq!(
        added.resume_note.as_deref(),
        Some("SCP cannot resume a transfer: it starts again from the beginning")
    );
    match last(watch).await {
        TransferState::Done { checked, size, .. } => {
            assert!(!checked);
            assert_eq!(size, "the size the device wrote could not be checked");
        }
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(
        fs::read(remote.path().join("new.cfg")).unwrap(),
        b"hostname n\n"
    );
    // Over SCP nothing can be asked: no name is told as there.
    assert!(browsers
        .present(id, "/", vec!["old.cfg".into()])
        .await
        .unwrap()
        .is_empty());

    let (added, watch) = browsers.fetch(id, "/old.cfg", local.path(), false).unwrap();
    assert_eq!(added.local, local.path().join("old.cfg"));
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(fs::read(local.path().join("old.cfg")).unwrap(), b"old");
    assert!(matches!(
        browsers.list(id, "/", "").await,
        Err(BrowseError::NotConnected)
    ));
}

#[tokio::test]
async fn a_refusal_over_scp_is_in_the_devices_words_with_the_hint_under_it() {
    let (server, _remote, browsers, id, _) = scp_only().await;
    server.scp_quirk(ScpQuirk::AdministrativelyDisabled);
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"a").unwrap();
    let (_, watch) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    match last(watch).await {
        TransferState::Failed { reason, hint, .. } => {
            assert!(reason.contains("Administratively disabled"), "{reason}");
            assert!(
                hint.as_deref()
                    .is_some_and(|hint| hint.contains("ip scp server enable")),
                "{hint:?}"
            );
        }
        other => panic!("expected failed, got {other:?}"),
    }
}

#[tokio::test]
async fn a_failed_scp_connection_does_not_leave_the_next_send_waiting() {
    let (server, _remote, browsers, id, _) = scp_only().await;
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"a").unwrap();
    // The device drops every connection: the transfer cannot connect. The
    // server stays, holding its port: once dropped, another test's
    // listener could take the port and answer, or hold, the connection
    // (#394).
    server
        .quirks()
        .misbehave_at(Stage::Login, Misbehaviour::Close);
    let (_, watch) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    assert!(matches!(last(watch).await, TransferState::Failed { .. }));
    let (_, watch) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    assert!(
        matches!(last(watch).await, TransferState::Failed { .. }),
        "tried again rather than left waiting"
    );
}

#[tokio::test]
async fn the_test_shell_turns_scp_off_and_on_for_the_smoke_test() {
    let (server, _remote, browsers, id, _) = scp_only().await;
    let manager = support::manager();
    let (session, mut shell) = manager.open(
        enodix_core::session::SessionTarget::Ssh(server.target()),
        enodix_core::session::TerminalSize { cols: 80, rows: 24 },
    );
    support::next_state(&mut shell).await;
    support::next_state(&mut shell).await;
    support::output_ending_with(&mut shell, support::PROMPT).await;
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.cfg"), b"a").unwrap();

    manager.write(session, b"scp off\r".to_vec()).unwrap();
    support::output_ending_with(&mut shell, support::PROMPT).await;
    let (_, watch) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    assert!(matches!(
        last(watch).await,
        TransferState::Failed { hint: Some(_), .. }
    ));

    manager.write(session, b"scp on\r".to_vec()).unwrap();
    support::output_ending_with(&mut shell, support::PROMPT).await;
    let (_, watch) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    manager.close(session).unwrap();
}

/// A server with SCP only, serving a new folder.
async fn scp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    (server, remote)
}

/// The one-time-code user's login at `server` (a password, then a code).
fn otp_target(server: &TestSshServer) -> SshTarget {
    let mut target = server.target();
    target.username = OTP_USERNAME.into();
    target
}

/// Opens a browser on an SCP-only device as the tab does, answering its
/// first login's questions: a host key with `decision`, the one-time code.
async fn open_scp(
    browsers: &FileBrowsers,
    target: SshTarget,
    known_hosts: KnownHosts,
    decision: HostKeyDecision,
) -> (BrowserId, UnboundedReceiver<BrowserEvent>) {
    let (id, mut events) = browsers.open(HOST, target, known_hosts, None, None);
    loop {
        match next(&mut events).await {
            BrowserEvent::HostKey { .. } => browsers.decide_host_key(id, decision),
            BrowserEvent::Prompt { .. } => browsers.answer(id, vec![ONE_TIME_CODE.into()]),
            BrowserEvent::TransferOnly { .. } => return (id, events),
            other => panic!("expected transfer only, got {other:?}"),
        }
    }
}

/// A local file `name` holding `bytes`, in `folder`.
fn local_file(folder: &TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// Waits for the transfer to show as connecting.
async fn until_connecting(watch: &mut TransferWatch) {
    tokio::time::timeout(WAIT, async {
        while TransferState::from(&watch.status()) != TransferState::Connecting {
            watch.changed().await;
        }
    })
    .await
    .expect("the transfer connects");
}

/// The tab's next event, which must be the one-time code's question (the
/// password typed is not asked again).
async fn code_asked(events: &mut UnboundedReceiver<BrowserEvent>) {
    match next(events).await {
        BrowserEvent::Prompt { prompt } => {
            let asked: Vec<&str> = prompt.questions.iter().map(|q| q.text.as_str()).collect();
            assert_eq!(asked, [CODE_QUESTION]);
        }
        other => panic!("expected the code's question, got {other:?}"),
    }
}

/// No event comes for a while.
async fn nothing_asked(events: &mut UnboundedReceiver<BrowserEvent>) {
    tokio::time::sleep(Duration::from_millis(200)).await;
    if let Ok(event) = events.try_recv() {
        panic!("nothing should be asked, got {event:?}");
    }
}

#[tokio::test]
async fn over_scp_each_send_asks_the_one_time_code_and_goes_through_once_answered() {
    let (server, remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"hostname a\n");

    for round in 1..=2 {
        let (_, mut watch) = browsers.send(id, path.clone(), "/a.cfg").unwrap();
        until_connecting(&mut watch).await;
        code_asked(&mut events).await;
        assert_eq!(
            TransferState::from(&watch.status()),
            TransferState::Connecting,
            "it waits for the answer"
        );
        browsers.answer(id, vec![ONE_TIME_CODE.into()]);
        assert!(
            matches!(last(watch).await, TransferState::Done { .. }),
            "send {round}"
        );
    }
    assert_eq!(
        fs::read(remote.path().join("a.cfg")).unwrap(),
        b"hostname a\n"
    );
    // The tab's login and one for each send.
    assert_eq!(server.logins(), 3);
}

#[tokio::test]
async fn over_scp_at_two_at_once_each_transfer_asks_its_own_code_and_a_rejected_one_is_not_retried()
{
    let (server, remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    // Over SCP one at a time is the default: two is a choice.
    assert_eq!(browsers.parallel(id), 1);
    browsers.set_parallel(id, 2);
    let local = TempDir::new().unwrap();
    let a = local_file(&local, "a.cfg", b"a");
    let b = local_file(&local, "b.cfg", b"b");
    let logins = server.logins();

    let (_, first) = browsers.send(id, a, "/a.cfg").unwrap();
    let (_, second) = browsers.send(id, b, "/b.cfg").unwrap();
    // Both connect together; the tab asks one question at a time, of
    // whichever connected first: the first gets the right code, the second
    // a wrong one.
    code_asked(&mut events).await;
    browsers.answer(id, vec![ONE_TIME_CODE.into()]);
    code_asked(&mut events).await;
    browsers.answer(id, vec!["000000".into()]);
    let ends = [last(first).await, last(second).await];
    let done = ends
        .iter()
        .filter(|end| matches!(end, TransferState::Done { .. }))
        .count();
    let failed = ends
        .iter()
        .filter(|end| matches!(end, TransferState::Failed { .. }))
        .count();
    assert_eq!((done, failed), (1, 1), "{ends:?}");
    // Nothing asks again for the rejected one, the limit stays, and the
    // device saw one more login, not a retry.
    nothing_asked(&mut events).await;
    assert_eq!(browsers.parallel(id), 2);
    assert_eq!(server.logins(), logins + 1);
    let there = ["a.cfg", "b.cfg"]
        .iter()
        .filter(|name| remote.path().join(name).exists())
        .count();
    assert_eq!(there, 1);
}

#[tokio::test]
async fn a_cancelled_question_fails_that_transfer_alone_and_the_next_one_asks_again() {
    let (server, remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    let local = TempDir::new().unwrap();
    let a = local_file(&local, "a.cfg", b"a");
    let b = local_file(&local, "b.cfg", b"b");

    let (_, first) = browsers.send(id, a, "/a.cfg").unwrap();
    let (_, second) = browsers.send(id, b, "/b.cfg").unwrap();
    code_asked(&mut events).await;
    browsers.cancel(id);
    match last(first).await {
        TransferState::Failed {
            reason, partial, ..
        } => {
            assert_eq!(reason, "the login was cancelled");
            assert_eq!(partial, "no partial file was left");
        }
        other => panic!("expected failed, got {other:?}"),
    }
    code_asked(&mut events).await;
    browsers.answer(id, vec![ONE_TIME_CODE.into()]);
    assert!(matches!(last(second).await, TransferState::Done { .. }));
    assert!(!remote.path().join("a.cfg").exists());
    assert_eq!(fs::read(remote.path().join("b.cfg")).unwrap(), b"b");
}

/// The next question of a browser's transfers, which must be a host key.
async fn key_asked(events: &mut UnboundedReceiver<BrowserEvent>) -> HostKeyQuestion {
    match next(events).await {
        BrowserEvent::HostKey { question } => question,
        other => panic!("expected a host-key question, got {other:?}"),
    }
}

/// Trust once is for the key that was shown: a device replaced while the tab
/// is open is asked about, and until it is trusted each transfer asks.
#[tokio::test]
async fn a_new_host_key_is_asked_about_until_it_is_trusted() {
    let (mut server, remote) = scp_server().await;
    fs::write(remote.path().join("old.cfg"), b"old").unwrap();
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        server.target(),
        KnownHosts::in_memory(),
        HostKeyDecision::TrustOnce,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");
    let (_, send) = browsers.send(id, path.clone(), "/a.cfg").unwrap();
    assert!(matches!(last(send).await, TransferState::Done { .. }));
    nothing_asked(&mut events).await;

    server.replace_with_new_host_key().await;
    server.serve_scp(remote.path());

    // Refused, the key fails that transfer with the refusal's reason; the
    // next one asks again.
    let (_, refused) = browsers.send(id, path.clone(), "/b.cfg").unwrap();
    let (_, next_send) = browsers.send(id, path, "/c.cfg").unwrap();
    key_asked(&mut events).await;
    browsers.decide_host_key(id, HostKeyDecision::Cancel);
    match last(refused).await {
        TransferState::Failed { reason, .. } => assert!(reason.contains("host key"), "{reason}"),
        other => panic!("expected failed, got {other:?}"),
    }
    key_asked(&mut events).await;
    browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
    assert!(matches!(last(next_send).await, TransferState::Done { .. }));
    assert!(!remote.path().join("b.cfg").exists());
    assert!(remote.path().join("c.cfg").exists());

    let (_, fetch) = browsers.fetch(id, "/old.cfg", local.path(), false).unwrap();
    assert!(matches!(last(fetch).await, TransferState::Done { .. }));
    nothing_asked(&mut events).await;
}

/// A late decision on one transfer's host key (a second click on its
/// card) that reaches the core once the next transfer has asked is not
/// taken for that one (#98): the transfers' questions never share an id,
/// so the decision names a question that no longer waits, and is dropped.
/// Taken, its Trust once would have trusted a key that nobody was shown
/// (with an id per connection, both questions were 1).
#[tokio::test]
async fn a_late_decision_on_one_transfer_s_host_key_does_not_decide_the_next_one_s() {
    let (mut server, remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        server.target(),
        KnownHosts::in_memory(),
        HostKeyDecision::TrustOnce,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");

    server.replace_with_new_host_key().await;
    server.serve_scp(remote.path());
    let (_, first) = browsers.send(id, path.clone(), "/a.cfg").unwrap();
    let old = key_asked(&mut events).await;
    browsers.decide_host_key_question(id, old.id, HostKeyDecision::TrustOnce);
    assert!(matches!(last(first).await, TransferState::Done { .. }));

    server.replace_with_new_host_key().await;
    server.serve_scp(remote.path());
    let (_, second) = browsers.send(id, path.clone(), "/b.cfg").unwrap();
    let new = key_asked(&mut events).await;
    assert_ne!(new.id, old.id);
    browsers.decide_host_key_question(id, old.id, HostKeyDecision::TrustOnce);
    browsers.decide_host_key_question(id, new.id, HostKeyDecision::Cancel);
    assert!(matches!(last(second).await, TransferState::Failed { .. }));

    // Nor is the new key noted as trusted.
    let (_, third) = browsers.send(id, path, "/c.cfg").unwrap();
    key_asked(&mut events).await;
    browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
    assert!(matches!(last(third).await, TransferState::Done { .. }));
}

#[tokio::test]
async fn a_stored_profile_with_remembered_keys_asks_nothing_per_transfer() {
    let (server, _remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        server.target(),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");
    for _ in 0..2 {
        let (_, watch) = browsers.send(id, path.clone(), "/a.cfg").unwrap();
        assert!(matches!(last(watch).await, TransferState::Done { .. }));
    }
    nothing_asked(&mut events).await;
}

#[tokio::test]
async fn an_unknown_key_trusted_and_remembered_is_asked_only_once() {
    let (server, _remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        server.target(),
        KnownHosts::in_memory(),
        HostKeyDecision::TrustAndRemember,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");
    for _ in 0..2 {
        let (_, watch) = browsers.send(id, path.clone(), "/a.cfg").unwrap();
        assert!(matches!(last(watch).await, TransferState::Done { .. }));
    }
    nothing_asked(&mut events).await;
}

#[tokio::test]
async fn a_question_left_open_longer_than_the_stall_limit_does_not_fail_the_transfer() {
    let (server, remote) = scp_server().await;
    let mut target = otp_target(&server);
    // The stall limit is three connect timeouts: 3 s.
    target.connect_timeout = Duration::from_secs(1);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        open_scp(&browsers, target, known_hosts(), HostKeyDecision::Cancel).await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");

    let (_, mut watch) = browsers.send(id, path, "/a.cfg").unwrap();
    until_connecting(&mut watch).await;
    code_asked(&mut events).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(
        TransferState::from(&watch.status()),
        TransferState::Connecting
    );
    browsers.answer(id, vec![ONE_TIME_CODE.into()]);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert!(remote.path().join("a.cfg").exists());
}

#[tokio::test]
async fn a_transfer_cancelled_while_it_asks_takes_its_question_off_the_tab() {
    let (server, _remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "a.cfg", b"a");
    let (added, watch) = browsers.send(id, path, "/a.cfg").unwrap();
    code_asked(&mut events).await;
    assert!(browsers.cancel_transfer(added.id));
    assert!(matches!(last(watch).await, TransferState::Cancelled { .. }));
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::QuestionClosed
    ));
}

#[tokio::test]
async fn closing_the_browser_with_a_question_open_cancels_the_transfer_and_the_next_asks_the_new_one(
) {
    let (server, remote) = scp_server().await;
    let browsers = FileBrowsers::new();
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    let local = TempDir::new().unwrap();
    let a = local_file(&local, "a.cfg", b"a");
    let b = local_file(&local, "b.cfg", b"b");
    let (_, first) = browsers.send(id, a, "/a.cfg").unwrap();
    let (_, second) = browsers.send(id, b, "/b.cfg").unwrap();
    code_asked(&mut events).await;

    // A Reconnect: the browser closes and a new one opens.
    browsers.close(id);
    assert!(matches!(last(first).await, TransferState::Cancelled { .. }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        TransferState::from(&second.status()),
        TransferState::Waiting,
        "it waits for the new browser"
    );
    let (id, mut events) = open_scp(
        &browsers,
        otp_target(&server),
        known_hosts(),
        HostKeyDecision::Cancel,
    )
    .await;
    code_asked(&mut events).await;
    browsers.answer(id, vec![ONE_TIME_CODE.into()]);
    assert!(matches!(last(second).await, TransferState::Done { .. }));
    assert_eq!(fs::read(remote.path().join("b.cfg")).unwrap(), b"b");

    // Closing the tab gives a question up too.
    let (_, third) = browsers
        .send(id, local.path().join("a.cfg"), "/a.cfg")
        .unwrap();
    code_asked(&mut events).await;
    browsers.close_host(HOST);
    assert!(matches!(last(third).await, TransferState::Cancelled { .. }));
}

// Two Files tabs to one host, one in each window (#167).

/// A second browser on the same server and host, as another window's tab.
async fn second_tab(server: &TestSshServer, browsers: &FileBrowsers) -> BrowserId {
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
    // Kept: its events are not read again, and dropping the receiver would
    // end it.
    std::mem::forget(events);
    id
}

#[tokio::test]
async fn two_tabs_to_one_host_share_its_limit_whichever_window_they_are_in() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    for n in 0..4 {
        fs::write(local.path().join(format!("f{n}.bin")), b"some bytes").unwrap();
    }
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    browsers.set_parallel(first, 2);
    assert_eq!(browsers.parallel(second), 2, "the limit is the host's");
    server.sftp_quirks().hold_from(0);

    let mut watches = Vec::new();
    for (id, names) in [
        (first, ["f0.bin", "f1.bin"]),
        (second, ["f2.bin", "f3.bin"]),
    ] {
        for name in names {
            let added = browsers
                .upload(id, "/", vec![local.path().join(name)])
                .unwrap();
            watches.extend(added.into_iter().map(|(_, watch)| watch));
        }
    }

    // Two run at once, whichever tab asked; the other two wait.
    tokio::time::timeout(WAIT, async {
        loop {
            let running = watches
                .iter()
                .filter(|watch| {
                    matches!(
                        TransferState::from(&watch.status()),
                        TransferState::Running { .. }
                    )
                })
                .count();
            if running == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("two uploads run");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let waiting = watches
        .iter()
        .filter(|watch| matches!(TransferState::from(&watch.status()), TransferState::Waiting))
        .count();
    assert_eq!(waiting, 2);
    server.sftp_quirks().release();
    for watch in watches {
        assert!(matches!(last(watch).await, TransferState::Done { .. }));
    }
}

#[tokio::test]
async fn closing_one_windows_tab_leaves_the_other_windows_tab_to_the_host_connected() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.txt"), b"a").unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    assert_eq!(browsers.owned_by(1), 1);

    browsers.close_host_of(HOST, 1);

    assert_eq!(browsers.owned_by(1), 0);
    assert_eq!(browsers.owned_by(2), 1, "the other window's tab stays");
    assert!(browsers.list(second, "/", "").await.is_ok());

    browsers.close_host_of(HOST, 2);
    assert_eq!(browsers.owned_by(2), 0);
}

#[tokio::test]
async fn a_window_going_away_closes_only_its_own_browsers() {
    let remote = TempDir::new().unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);

    browsers.close_owner(2);

    assert_eq!(browsers.owned_by(2), 0);
    assert_eq!(browsers.owned_by(1), 1);
    assert!(browsers.list(first, "/", "").await.is_ok());
}

/// Starts an upload of `name` from `browser` and waits until it has sent
/// some bytes (the server holds it from 512 KiB).
async fn running_upload(
    browsers: &FileBrowsers,
    browser: BrowserId,
    local: &Path,
    name: &str,
    sent: bool,
) -> TransferWatch {
    let (_, mut watch) = browsers
        .upload(browser, "/", vec![local.join(name)])
        .unwrap()
        .pop()
        .unwrap();
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Running { done, .. } if done > 0 || !sent
        ) {
            watch.changed().await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the upload of {name} runs, it is {:?}",
            TransferState::from(&watch.status())
        )
    });
    watch
}

#[tokio::test]
async fn closing_a_tab_cancels_its_own_transfers_and_leaves_the_other_windows_tab_its_own() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    for name in ["a.bin", "b.bin"] {
        fs::write(local.path().join(name), vec![3u8; 2 * 1024 * 1024]).unwrap();
    }
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    browsers.set_parallel(first, 3);
    server.sftp_quirks().hold_from(512 * 1024);
    let a = running_upload(&browsers, first, local.path(), "a.bin", true).await;
    let b = running_upload(&browsers, second, local.path(), "b.bin", false).await;

    browsers.close_host_of(HOST, 1);
    server.sftp_quirks().release();

    match last(a).await {
        TransferState::Cancelled { partial, .. } => {
            assert_eq!(partial, "the partial file was removed from the device")
        }
        other => panic!("expected cancelled, got {other:?}"),
    }
    assert!(!remote.path().join("a.bin").exists(), "no partial file");
    assert!(matches!(last(b).await, TransferState::Done { .. }));
    assert_eq!(
        fs::metadata(remote.path().join("b.bin")).unwrap().len(),
        2 * 1024 * 1024
    );

    // The other tab closing cancels what is left of its own, nothing more.
    browsers.close_host_of(HOST, 2);
    assert_eq!(browsers.owned_by(2), 0);
}

#[tokio::test]
async fn closing_the_other_windows_tab_later_cancels_only_the_transfers_it_owns() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    for name in ["a.bin", "b.bin"] {
        fs::write(local.path().join(name), vec![3u8; 2 * 1024 * 1024]).unwrap();
    }
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    browsers.set_parallel(first, 3);
    server.sftp_quirks().hold_from(512 * 1024);
    let a = running_upload(&browsers, first, local.path(), "a.bin", true).await;
    let b = running_upload(&browsers, second, local.path(), "b.bin", false).await;

    // The second tab goes first; the first tab's upload is untouched.
    browsers.close_host_of(HOST, 2);
    server.sftp_quirks().release();
    assert!(matches!(last(b).await, TransferState::Cancelled { .. }));
    assert!(!remote.path().join("b.bin").exists(), "no partial file");
    assert!(matches!(last(a).await, TransferState::Done { .. }));
}

/// #348: the host's link is the newest browser's, so the first window's
/// upload runs over the second window's connection. Closing the second
/// window's tab mid-upload leaves it running to the end, its queued one
/// starts after it, and the second connection ends once nothing uses it.
#[tokio::test]
async fn closing_the_other_windows_tab_mid_upload_leaves_this_windows_transfers_running() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![5u8; 1024 * 1024]).unwrap();
    fs::write(local.path().join("next.bin"), b"queued behind it").unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    assert_eq!(server.connections_alive(), 2);
    // About a second for the whole file: it cannot finish before the close.
    server.sftp_quirks().throttle(1024 * 1024);
    let big = running_upload(&browsers, first, local.path(), "big.bin", true).await;
    let (_, next) = browsers
        .upload(first, "/", vec![local.path().join("next.bin")])
        .unwrap()
        .pop()
        .unwrap();

    browsers.close_host_of(HOST, 2);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        matches!(
            TransferState::from(&big.status()),
            TransferState::Running { .. }
        ),
        "still running after the other tab closed: {:?}",
        TransferState::from(&big.status())
    );

    match last(big).await {
        TransferState::Done { .. } => {}
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(
        fs::metadata(remote.path().join("big.bin")).unwrap().len(),
        1024 * 1024
    );
    assert!(matches!(last(next).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("next.bin")).unwrap(),
        b"queued behind it"
    );
    // The closed tab's connection ends once its last transfer let go; the
    // first tab's stays.
    tokio::time::timeout(WAIT, async {
        while server.connections_alive() != 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the closed tab's connection ends");
    assert!(browsers.list(first, "/", "").await.is_ok());
}

/// #348: with no transfer running, the host's waiting ones go on over the
/// tab left open, without anything new being added.
#[tokio::test]
async fn waiting_transfers_go_on_over_the_tab_left_open_when_the_newest_closes() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("held.bin"), vec![1u8; 1024 * 1024]).unwrap();
    fs::write(local.path().join("after.bin"), b"after the held one").unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    server.sftp_quirks().hold_from(512 * 1024);
    // Window 2's upload holds the queue (limit 1); window 1's waits behind.
    let held = running_upload(&browsers, second, local.path(), "held.bin", true).await;
    let (_, after) = browsers
        .upload(first, "/", vec![local.path().join("after.bin")])
        .unwrap()
        .pop()
        .unwrap();

    browsers.close_host_of(HOST, 2);
    server.sftp_quirks().release();

    assert!(matches!(last(held).await, TransferState::Cancelled { .. }));
    assert!(matches!(last(after).await, TransferState::Done { .. }));
    assert_eq!(
        fs::read(remote.path().join("after.bin")).unwrap(),
        b"after the held one"
    );
    tokio::time::timeout(WAIT, async {
        while server.connections_alive() != 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the closed tab's connection ends");
}

#[tokio::test]
async fn a_window_closed_mid_upload_leaves_no_partial_file() {
    for other_window_has_a_tab in [false, true] {
        let remote = TempDir::new().unwrap();
        let local = TempDir::new().unwrap();
        fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
        let (server, browsers, first, _events) = connected(remote.path()).await;
        browsers.set_owner(first, 1);
        if other_window_has_a_tab {
            let second = second_tab(&server, &browsers).await;
            browsers.set_owner(second, 2);
        }
        server.sftp_quirks().hold_from(512 * 1024);
        let watch = running_upload(&browsers, first, local.path(), "big.bin", true).await;

        browsers.close_owner(1);
        server.sftp_quirks().release();

        match last(watch).await {
            TransferState::Cancelled { partial, .. } => {
                assert_eq!(partial, "the partial file was removed from the device")
            }
            other => panic!("expected cancelled, got {other:?}"),
        }
        assert!(!remote.path().join("big.bin").exists());
        assert_eq!(browsers.owned_by(1), 0);
    }
}

#[tokio::test]
async fn a_transfer_started_before_a_reconnect_is_still_cancelled_with_its_tab() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let other_window = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(other_window, 2);
    server.sftp_quirks().hold_from(512 * 1024);
    let watch = running_upload(&browsers, first, local.path(), "big.bin", true).await;

    // The reconnect: the tab's browser is closed and a new one opened.
    browsers.close(first);
    let reconnected = second_tab(&server, &browsers).await;
    browsers.set_owner(reconnected, 1);

    browsers.close_host_of(HOST, 1);
    server.sftp_quirks().release();

    match last(watch).await {
        TransferState::Cancelled { partial, .. } => {
            assert_eq!(partial, "the partial file was removed from the device")
        }
        other => panic!("expected cancelled, got {other:?}"),
    }
    assert!(!remote.path().join("big.bin").exists(), "no partial file");
    assert_eq!(browsers.owned_by(1), 0);
    assert!(browsers.list(other_window, "/", "").await.is_ok());
}

#[tokio::test]
async fn a_tab_of_another_window_mid_reconnect_keeps_its_waiting_transfers_when_this_one_closes() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    for name in ["a.bin", "b.bin"] {
        fs::write(local.path().join(name), vec![3u8; 2 * 1024 * 1024]).unwrap();
    }
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let second = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(second, 2);
    // One at a time on the host: the other window's upload waits its turn.
    server.sftp_quirks().hold_from(512 * 1024);
    let a = running_upload(&browsers, first, local.path(), "a.bin", true).await;
    let (_, b) = browsers
        .upload(second, "/", vec![local.path().join("b.bin")])
        .unwrap()
        .pop()
        .unwrap();

    // The other window's tab reconnects: its browser is closed and the new
    // one has not opened yet (a question, or a failed login).
    browsers.close(second);
    browsers.close_host_of(HOST, 1);
    server.sftp_quirks().release();

    assert!(matches!(last(a).await, TransferState::Cancelled { .. }));
    let third = second_tab(&server, &browsers).await;
    browsers.set_owner(third, 2);
    let end = last(b).await;
    assert!(matches!(end, TransferState::Done { .. }), "{end:?}");
    assert_eq!(
        fs::metadata(remote.path().join("b.bin")).unwrap().len(),
        2 * 1024 * 1024
    );
    // Finished transfers are forgotten.
    browsers.close_host_of(HOST, 2);
    assert_eq!(browsers.owned_by(2), 0);
}

#[tokio::test]
async fn a_resumed_transfer_still_belongs_to_its_tab_after_a_prune() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    fs::write(local.path().join("small.bin"), b"small").unwrap();
    let (server, browsers, other_window, _events) = connected(remote.path()).await;
    let first = second_tab(&server, &browsers).await;
    browsers.set_owner(first, 1);
    browsers.set_owner(other_window, 2);
    server.sftp_quirks().hold_from(512 * 1024);
    let (big, mut watch) = browsers
        .upload(first, "/", vec![local.path().join("big.bin")])
        .unwrap()
        .pop()
        .unwrap();
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Running { done, .. } if done > 0
        ) {
            watch.changed().await;
        }
    })
    .await
    .unwrap();

    // The transfer stops, keeping its partial file, and the tab reconnects
    // (a running transfer would hold its connection to the end, #348).
    browsers.cancel_transfer(big.id);
    server.sftp_quirks().release();
    let end = last(watch).await;
    assert!(
        matches!(
            end,
            TransferState::Cancelled {
                resumable: true,
                ..
            }
        ),
        "{end:?}"
    );
    browsers.close(first);
    let reconnected = second_tab(&server, &browsers).await;
    browsers.set_owner(reconnected, 1);

    // Another transfer is added, which prunes; then the first is resumed.
    let (_, small) = browsers
        .upload(reconnected, "/", vec![local.path().join("small.bin")])
        .unwrap()
        .pop()
        .unwrap();
    assert!(matches!(last(small).await, TransferState::Done { .. }));
    server.sftp_quirks().hold_from(512 * 1024);
    let (_, mut again) = browsers.resume(big.id).unwrap();
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&again.status()),
            TransferState::Running { .. }
        ) {
            again.changed().await;
        }
    })
    .await
    .unwrap();

    browsers.close_host_of(HOST, 1);
    server.sftp_quirks().release();

    let end = last(again).await;
    assert!(matches!(end, TransferState::Cancelled { .. }), "{end:?}");
    assert!(browsers.list(other_window, "/", "").await.is_ok());
}
