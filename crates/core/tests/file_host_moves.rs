//! The Files tab's transfers follow a host that is renamed or moved while
//! its tab is open (#463), through `enodix_core::files::FileBrowsers`
//! against the test SSH server: what runs and what waits, a tab in another
//! window, one that ended and can go on, a browser still logging in, a
//! folder's many hosts at once, and an id taken over from a host that is
//! gone, whose transfers must not reach the other's device.

mod support;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::files::{
    follow, BrowserEvent, BrowserId, FileBrowsers, TransferId, TransferState, TransferWatch,
};
use enodix_core::session::SshTarget;
use enodix_core::workspace::{HostId, HostMove};
use support::{known_hosts, TestSshServer, CODE_QUESTION, ONE_TIME_CODE, OTP_USERNAME, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

/// Where the device stops taking a file until it is released, and a file's
/// size.
const HELD_AT: u64 = 512 * 1024;
const SIZE: usize = 2 * 1024 * 1024;

type Events = UnboundedReceiver<BrowserEvent>;

async fn next(events: &mut Events) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

async fn served(remote: &Path) -> TestSshServer {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    server
}

/// A tab of `window` on `host`, connected, running one transfer at a time.
async fn tab(
    browsers: &FileBrowsers,
    host: &str,
    window: u64,
    target: SshTarget,
) -> (BrowserId, Events) {
    let (id, mut events) = browsers.open(host, target, known_hosts(), Some("/".into()), None);
    browsers.set_owner(id, window);
    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
    browsers.set_parallel(id, 1);
    (id, events)
}

/// Local files of [`SIZE`] bytes.
fn local_files(names: &[&str]) -> TempDir {
    let local = TempDir::new().unwrap();
    for name in names {
        fs::write(local.path().join(name), vec![3u8; SIZE]).unwrap();
    }
    local
}

fn upload(
    browsers: &FileBrowsers,
    browser: BrowserId,
    local: &TempDir,
    name: &str,
) -> (TransferId, TransferWatch) {
    let (added, watch) = browsers
        .upload(browser, "/", vec![local.path().join(name)])
        .unwrap()
        .pop()
        .unwrap();
    (added.id, watch)
}

/// Waits until the device took some of the file.
async fn under_way(watch: &mut TransferWatch) {
    tokio::time::timeout(WAIT, async {
        while !matches!(
            TransferState::from(&watch.status()),
            TransferState::Running { done, .. } if done > 0
        ) {
            watch.changed().await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let state = TransferState::from(&watch.status());
        panic!("the upload runs, it is {state:?}")
    });
}

/// Waits until the device holds some of the file `name`, which is on its
/// way under a temporary name: the engine counts bytes as they are sent,
/// before the device has written them.
async fn some_arrived(remote: &TempDir, name: &str) {
    let part = format!(".{name}.part-");
    let arrived = || {
        fs::read_dir(remote.path()).unwrap().any(|entry| {
            let entry = entry.unwrap();
            entry.file_name().to_string_lossy().starts_with(&part)
                && fs::metadata(entry.path()).is_ok_and(|file| file.len() > 0)
        })
    };
    tokio::time::timeout(WAIT, async {
        while !arrived() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("some of the file arrives");
}

fn waits(watch: &TransferWatch) -> bool {
    matches!(TransferState::from(&watch.status()), TransferState::Waiting)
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

async fn assert_done(watch: TransferWatch) {
    let state = last(watch).await;
    assert!(matches!(state, TransferState::Done { .. }), "{state:?}");
}

async fn assert_cancelled(watch: TransferWatch) {
    let state = last(watch).await;
    assert!(
        matches!(state, TransferState::Cancelled { .. }),
        "{state:?}"
    );
}

/// Renames hosts of the workspace at `/ws`, by their old and new ids.
fn rename(browsers: &FileBrowsers, moves: &[(&str, &str)]) {
    let moves: Vec<HostMove> = moves
        .iter()
        .map(|(from, to)| HostMove {
            from: HostId::new(*from),
            to: HostId::new(*to),
        })
        .collect();
    browsers.move_hosts(Path::new("/ws"), &moves);
}

fn size_of(remote: &TempDir, name: &str) -> Option<u64> {
    Some(fs::metadata(remote.path().join(name)).ok()?.len())
}

#[tokio::test]
async fn transfers_go_on_after_a_rename_and_over_the_connection_made_again() {
    let remote = TempDir::new().unwrap();
    let local = local_files(&["a.bin", "b.bin", "c.bin"]);
    let server = served(remote.path()).await;
    let browsers = FileBrowsers::new();
    let (first, mut events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
    server.sftp_quirks().hold_from(HELD_AT);
    let (_, mut a) = upload(&browsers, first, &local, "a.bin");
    let (_, b) = upload(&browsers, first, &local, "b.bin");
    under_way(&mut a).await;

    rename(&browsers, &[("r1.yaml", "core1.yaml")]);

    // Another one added now runs after those that waited, one at a time.
    assert_eq!(browsers.parallel(first), 1);
    let (_, c) = upload(&browsers, first, &local, "c.bin");
    assert!(waits(&b) && waits(&c));
    // The connection is lost: the running one fails, the others wait for
    // the tab, which connects to the host by its new id.
    server.sever_connections();
    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Lost { .. }), "{event:?}");
    assert!(matches!(last(a).await, TransferState::Failed { .. }));
    server.sftp_quirks().release();
    assert!(waits(&b) && waits(&c));
    let (_second, _events) = tab(&browsers, "core1.yaml", 1, server.target()).await;

    assert_done(b).await;
    assert_done(c).await;
    assert_eq!(size_of(&remote, "b.bin"), Some(SIZE as u64));
    assert_eq!(size_of(&remote, "c.bin"), Some(SIZE as u64));
}

#[tokio::test]
async fn closing_a_renamed_hosts_tab_cancels_its_own_and_leaves_the_other_windows() {
    let remote = TempDir::new().unwrap();
    let local = local_files(&["a.bin", "b.bin", "c.bin"]);
    let server = served(remote.path()).await;
    let browsers = FileBrowsers::new();
    let (first, _first_events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
    let (second, _second_events) = tab(&browsers, "r1.yaml", 2, server.target()).await;
    browsers.set_parallel(first, 2);
    server.sftp_quirks().hold_from(HELD_AT);
    let (_, mut a) = upload(&browsers, first, &local, "a.bin");
    under_way(&mut a).await;
    let (_, b) = upload(&browsers, second, &local, "b.bin");
    let (_, c) = upload(&browsers, second, &local, "c.bin");

    rename(&browsers, &[("r1.yaml", "core1.yaml")]);
    browsers.close_tab("core1.yaml", 1, first);
    server.sftp_quirks().release();

    assert_cancelled(a).await;
    assert!(!remote.path().join("a.bin").exists(), "no partial file");
    assert_done(b).await;
    assert_done(c).await;
    assert_eq!(browsers.owned_by(1), 0);
    assert_eq!(browsers.owned_by(2), 1);
}

#[tokio::test]
async fn a_tab_that_closes_as_its_host_is_renamed_closes_under_either_id() {
    let remote = TempDir::new().unwrap();
    let local = local_files(&["a.bin"]);
    let server = served(remote.path()).await;
    let browsers = FileBrowsers::new();
    let (first, _events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
    server.sftp_quirks().hold_from(HELD_AT);
    let (_, mut a) = upload(&browsers, first, &local, "a.bin");
    under_way(&mut a).await;

    rename(&browsers, &[("r1.yaml", "core1.yaml")]);
    // The window was not told of the new id yet.
    browsers.close_tab("r1.yaml", 1, first);
    server.sftp_quirks().release();

    assert_cancelled(a).await;
    assert_eq!(browsers.owned_by(1), 0);
}

#[tokio::test]
async fn a_transfer_stopped_before_or_after_a_rename_goes_on_from_its_part() {
    for stopped_before in [true, false] {
        let remote = TempDir::new().unwrap();
        let local = local_files(&["a.bin"]);
        let server = served(remote.path()).await;
        let browsers = FileBrowsers::new();
        let (first, _events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
        server.sftp_quirks().hold_from(HELD_AT);
        let (id, mut watch) = upload(&browsers, first, &local, "a.bin");
        under_way(&mut watch).await;
        some_arrived(&remote, "a.bin").await;
        let renamed = || rename(&browsers, &[("r1.yaml", "core1.yaml")]);
        if !stopped_before {
            renamed();
        }
        assert!(browsers.cancel_transfer(id));
        server.sftp_quirks().release();
        assert_cancelled(watch).await;
        if stopped_before {
            renamed();
        }

        // Over the connection made again under the new id.
        browsers.close(first);
        let (_second, _events) = tab(&browsers, "core1.yaml", 1, server.target()).await;
        let offer = browsers.check_resume(id).await.expect("its part is there");
        assert!(offer.bytes > 0, "{offer:?}");
        assert_done(browsers.resume(id).unwrap().1).await;
        assert_eq!(size_of(&remote, "a.bin"), Some(SIZE as u64));
    }
}

#[tokio::test]
async fn a_browser_still_logging_in_takes_the_transfers_of_the_renamed_host() {
    let remote = TempDir::new().unwrap();
    let local = local_files(&["a.bin", "b.bin"]);
    let server = served(remote.path()).await;
    let browsers = FileBrowsers::new();
    let (first, mut events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
    server.sftp_quirks().hold_from(HELD_AT);
    let (_, mut a) = upload(&browsers, first, &local, "a.bin");
    let (_, b) = upload(&browsers, first, &local, "b.bin");
    under_way(&mut a).await;
    server.sever_connections();
    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Lost { .. }), "{event:?}");
    assert!(matches!(last(a).await, TransferState::Failed { .. }));
    server.sftp_quirks().release();

    let mut target = server.target();
    target.username = OTP_USERNAME.into();
    let (second, mut events) =
        browsers.open("r1.yaml", target, known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Prompt { prompt } => {
            assert_eq!(prompt.questions[0].text, CODE_QUESTION);
        }
        other => panic!("expected the code's question, got {other:?}"),
    }
    rename(&browsers, &[("r1.yaml", "core1.yaml")]);
    browsers.answer(second, vec![ONE_TIME_CODE.into()]);

    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
    assert_done(b).await;
}

#[tokio::test]
async fn an_id_taken_over_sends_nothing_of_the_host_that_had_it() {
    // `old.yaml` was deleted with its tab open; `r1.yaml` is renamed to it.
    let (gone_files, kept_files) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (gone, kept) = (
        served(gone_files.path()).await,
        served(kept_files.path()).await,
    );
    let local = local_files(&["a.bin", "b.bin", "c.bin", "d.bin"]);
    let browsers = FileBrowsers::new();
    let (stale, _stale_events) = tab(&browsers, "old.yaml", 1, gone.target()).await;
    let (moving, _events) = tab(&browsers, "r1.yaml", 1, kept.target()).await;
    gone.sftp_quirks().hold_from(HELD_AT);
    kept.sftp_quirks().hold_from(HELD_AT);
    let (_, mut a) = upload(&browsers, stale, &local, "a.bin");
    let (_, b) = upload(&browsers, stale, &local, "b.bin");
    let (_, mut c) = upload(&browsers, moving, &local, "c.bin");
    let (_, d) = upload(&browsers, moving, &local, "d.bin");
    under_way(&mut a).await;
    under_way(&mut c).await;

    rename(&browsers, &[("r1.yaml", "old.yaml")]);
    // The tab that showed the id until now closes after it.
    browsers.close_tab("old.yaml", 1, stale);
    gone.sftp_quirks().release();
    kept.sftp_quirks().release();

    assert_cancelled(a).await;
    assert_cancelled(b).await;
    assert_done(c).await;
    assert_done(d).await;
    assert_eq!(size_of(&gone_files, "a.bin"), None, "no partial file");
    assert_eq!(size_of(&kept_files, "a.bin"), None);
    assert_eq!(size_of(&kept_files, "b.bin"), None);
    assert_eq!(size_of(&kept_files, "d.bin"), Some(SIZE as u64));
    // What came with the rename is the tab's to close.
    assert_eq!(browsers.owned_by(1), 1);
    browsers.close_tab("old.yaml", 1, moving);
    assert_eq!(browsers.owned_by(1), 0);
}

#[tokio::test]
async fn the_hosts_of_a_renamed_folder_keep_their_transfers_apart() {
    const HOSTS: usize = 12;
    let remote = TempDir::new().unwrap();
    let names: Vec<String> = (0..HOSTS)
        .flat_map(|n| [format!("run{n}.bin"), format!("wait{n}.bin")])
        .collect();
    let local = local_files(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let server = served(remote.path()).await;
    let browsers = FileBrowsers::new();
    server.sftp_quirks().hold_from(HELD_AT);
    let mut tabs = Vec::new();
    for n in 0..HOSTS {
        let (id, events) = tab(&browsers, &format!("lab/r{n}.yaml"), 1, server.target()).await;
        let (_, mut running) = upload(&browsers, id, &local, &format!("run{n}.bin"));
        under_way(&mut running).await;
        let (_, waiting) = upload(&browsers, id, &local, &format!("wait{n}.bin"));
        tabs.push((id, events, running, waiting));
    }

    // The folder is renamed, with many hosts that have no tab in it. Two
    // ids change places too: no edit does that, and nothing may be lost.
    let ids: Vec<(String, String)> = (0..1000)
        .map(|n| match n {
            0 => ("lab/r0.yaml".into(), "lab/r1.yaml".into()),
            1 => ("lab/r1.yaml".into(), "lab/r0.yaml".into()),
            n => (format!("lab/r{n}.yaml"), format!("core/r{n}.yaml")),
        })
        .collect();
    let moves: Vec<(&str, &str)> = ids
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    rename(&browsers, &moves);

    // Every second tab closes, by its new id, and only its transfers end.
    for (n, (id, ..)) in tabs.iter().enumerate().filter(|(n, _)| n % 2 == 1) {
        browsers.close_tab(moves[n].1, 1, *id);
    }
    server.sftp_quirks().release();
    for (n, (_, _events, running, waiting)) in tabs.into_iter().enumerate() {
        if n % 2 == 1 {
            assert_cancelled(running).await;
            assert_cancelled(waiting).await;
            assert_eq!(size_of(&remote, &format!("run{n}.bin")), None);
        } else {
            assert_done(running).await;
            assert_done(waiting).await;
            assert_eq!(size_of(&remote, &format!("wait{n}.bin")), Some(SIZE as u64));
        }
    }
    assert_eq!(browsers.owned_by(1), HOSTS / 2);
}

#[tokio::test]
async fn a_host_reached_over_scp_keeps_sending_after_a_rename() {
    let remote = TempDir::new().unwrap();
    let local = local_files(&["a.bin", "b.bin"]);
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open("r1.yaml", server.target(), known_hosts(), None, None);
    let event = next(&mut events).await;
    assert!(
        matches!(event, BrowserEvent::TransferOnly { .. }),
        "{event:?}"
    );
    let send = |name: &str| {
        let sent = browsers.send(id, local.path().join(name), &format!("/{name}"));
        sent.unwrap().1
    };

    let a = send("a.bin");
    rename(&browsers, &[("r1.yaml", "core1.yaml")]);
    let b = send("b.bin");

    assert_done(a).await;
    assert_done(b).await;
    assert_eq!(size_of(&remote, "b.bin"), Some(SIZE as u64));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_as_a_transfer_ends_leaves_none_of_the_others_waiting() {
    const FILES: usize = 80;
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let names: Vec<String> = (0..FILES).map(|n| format!("f{n}.bin")).collect();
    for name in &names {
        fs::write(local.path().join(name), b"small").unwrap();
    }
    let server = served(remote.path()).await;
    let browsers = Arc::new(FileBrowsers::new());
    let (id, _events) = tab(&browsers, "r1.yaml", 1, server.target()).await;
    // Renamed there and back all the time, so that some rename comes just
    // as the only transfer running ends and the next one is to start.
    let stop = Arc::new(AtomicBool::new(false));
    let renaming = tokio::task::spawn_blocking({
        let (browsers, stop) = (browsers.clone(), stop.clone());
        move || {
            while !stop.load(Ordering::Relaxed) {
                rename(&browsers, &[("r1.yaml", "core1.yaml")]);
                rename(&browsers, &[("core1.yaml", "r1.yaml")]);
            }
        }
    });

    let watches: Vec<_> = names
        .iter()
        .map(|name| upload(&browsers, id, &local, name).1)
        .collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    stop.store(true, Ordering::Relaxed);
    renaming.await.unwrap();

    for watch in watches {
        assert_done(watch).await;
    }
}
