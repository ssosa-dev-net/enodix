//! The local names of downloads in the Files tab (#524), through
//! `enodix_core::files::FileBrowsers` against test SSH servers: two devices'
//! files of one name in one folder are both kept, and a file that came while
//! a download ran is replaced only when the user said yes to that very file.
//! What may not be replaced stays, and the download gets a numbered name.

mod support;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use enodix_core::files::{
    Added, BrowserEvent, BrowserId, FileBrowsers, TransferState, TransferWatch,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

const NAME: &str = "startup.cfg";
const SECOND: &str = "startup (2).cfg";

/// A device with files, and a tab open on it.
struct Device {
    server: TestSshServer,
    remote: TempDir,
    id: BrowserId,
}

impl Device {
    /// A tab of `browsers` on a new device, the host `host`, which holds
    /// [`NAME`] with `text`.
    async fn open(browsers: &FileBrowsers, host: &str, text: &str, scp: bool) -> Self {
        let server = TestSshServer::start().await;
        let remote = TempDir::new().unwrap();
        fs::write(remote.path().join(NAME), text).unwrap();
        if scp {
            server.serve_scp(remote.path());
        } else {
            server.serve_sftp(remote.path());
        }
        let start = (!scp).then(|| "/".to_owned());
        let (id, mut events) = browsers.open(host, server.target(), known_hosts(), start, None);
        let event = tokio::time::timeout(WAIT, events.recv())
            .await
            .expect("the tab opens in time")
            .expect("an event");
        assert!(
            matches!(
                event,
                BrowserEvent::Connected { .. } | BrowserEvent::TransferOnly { .. }
            ),
            "{event:?}"
        );
        Self { server, remote, id }
    }

    /// Downloads [`NAME`] into `into` as the tab does: the names there are
    /// asked about, and the answer is yes.
    fn download(&self, browsers: &FileBrowsers, into: &Path) -> (Added, TransferWatch) {
        let names = [NAME.to_owned()];
        let replace = browsers.existing_locally(into, &names);
        browsers
            .download(self.id, "/", names.to_vec(), into, &replace)
            .unwrap()
            .remove(0)
    }

    /// Holds the device's reads, so that a download runs until released.
    fn hold(&self) {
        self.server.sftp_quirks().hold_from(0);
    }

    fn release(&self) {
        self.server.sftp_quirks().release();
    }
}

async fn end(mut watch: TransferWatch) -> TransferState {
    tokio::time::timeout(WAIT, async {
        loop {
            let state = TransferState::from(&watch.status());
            if matches!(
                state,
                TransferState::Done { .. }
                    | TransferState::Failed { .. }
                    | TransferState::Cancelled { .. }
            ) {
                return state;
            }
            watch.changed().await;
        }
    })
    .await
    .expect("the transfer ends in time")
}

/// Waits until the download's part is in `folder`.
async fn part_there(folder: &Path, part: &str) {
    tokio::time::timeout(WAIT, async {
        while !folder.join(part).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the download runs");
}

/// What the row of a finished download says about where the file is.
fn placed(state: TransferState) -> Option<String> {
    match state {
        TransferState::Done { placed, .. } => placed,
        other => panic!("expected done, got {other:?}"),
    }
}

/// Every file of `folder` with its text, sorted.
fn files(folder: &Path) -> Vec<(String, String)> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn file(name: &str, text: &str) -> (String, String) {
    (name.to_owned(), text.to_owned())
}

#[tokio::test]
async fn two_devices_files_of_one_name_are_both_there_at_the_end() {
    let browsers = FileBrowsers::new();
    let slow = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    let quick = Device::open(&browsers, "switch-b", "hostname b\n", false).await;
    let local = TempDir::new().unwrap();
    slow.hold();

    let (first, first_watch) = slow.download(&browsers, local.path());
    assert_eq!(first.saved_as, None);
    assert_eq!(first.local, local.path().join(NAME));
    // The second is told its name as it is added.
    let (second, second_watch) = quick.download(&browsers, local.path());
    assert_eq!(second.name, NAME);
    assert_eq!(second.saved_as.as_deref(), Some(SECOND));
    assert_eq!(second.local, local.path().join(SECOND));

    let note = placed(end(second_watch).await).expect("its name is said");
    // Not with the file's name first: the tab starts it with a capital.
    assert_eq!(
        note,
        format!(
            "the name {NAME} was taken here, or another download was on its way to it: \
             this file was saved as {SECOND}"
        )
    );
    slow.release();
    assert_eq!(placed(end(first_watch).await), None);
    assert_eq!(
        files(local.path()),
        [file(SECOND, "hostname b\n"), file(NAME, "hostname a\n")]
    );
}

#[tokio::test]
async fn a_name_on_its_way_is_not_asked_about_and_gets_a_number_even_over_an_old_file() {
    let browsers = FileBrowsers::new();
    let slow = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    let quick = Device::open(&browsers, "switch-b", "hostname b\n", false).await;
    let local = TempDir::new().unwrap();
    fs::write(local.path().join(NAME), "old").unwrap();
    slow.hold();

    let names = [NAME.to_owned()];
    assert_eq!(browsers.existing_locally(local.path(), &names), names);
    let (_, first) = slow.download(&browsers, local.path());
    assert!(browsers.existing_locally(local.path(), &names).is_empty());
    // Even with a yes, which was to the old file.
    let (second, watch) = browsers
        .download(quick.id, "/", names.to_vec(), local.path(), &names)
        .unwrap()
        .remove(0);
    assert_eq!(second.saved_as.as_deref(), Some(SECOND));
    end(watch).await;
    slow.release();
    assert_eq!(placed(end(first).await), None);
    assert_eq!(
        files(local.path()),
        [file(SECOND, "hostname b\n"), file(NAME, "hostname a\n")]
    );
}

#[tokio::test]
async fn a_name_is_free_again_once_its_download_ended_or_was_taken_off_the_list() {
    let browsers = FileBrowsers::new();
    let device = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    browsers.set_parallel(device.id, 1);
    fs::write(device.remote.path().join("big.bin"), "big").unwrap();
    let local = TempDir::new().unwrap();
    device.hold();
    let (big, big_watch) = browsers
        .download(device.id, "/", vec!["big.bin".into()], local.path(), &[])
        .unwrap()
        .remove(0);

    let (waiting, watch) = device.download(&browsers, local.path());
    assert!(browsers.cancel_transfer(waiting.id));
    end(watch).await;
    let (again, watch) = device.download(&browsers, local.path());
    assert_eq!(again.saved_as, None);

    assert!(browsers.cancel_transfer(big.id));
    device.release();
    end(big_watch).await;
    assert_eq!(placed(end(watch).await), None);
    // Done, and there: the next is asked about, and replaces it.
    fs::write(device.remote.path().join(NAME), "hostname a2\n").unwrap();
    let (next, watch) = device.download(&browsers, local.path());
    assert_eq!(next.saved_as, None);
    assert_eq!(placed(end(watch).await), None);
    assert_eq!(files(local.path()), [file(NAME, "hostname a2\n")]);
}

#[tokio::test]
async fn a_file_that_came_while_the_download_ran_stays() {
    for scp in [false, true] {
        let browsers = FileBrowsers::new();
        let device = Device::open(&browsers, "switch-a", "hostname a\n", scp).await;
        let then = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        fs::File::options()
            .write(true)
            .open(device.remote.path().join(NAME))
            .unwrap()
            .set_modified(then)
            .unwrap();
        browsers.set_keep_times_scp(device.id, true);
        let local = TempDir::new().unwrap();
        // Over SCP nothing is held: the file comes between the add and the
        // first poll of the transfer, which this thread runs.
        if !scp {
            device.hold();
        }
        let (added, watch) = if scp {
            browsers
                .fetch(device.id, &format!("/{NAME}"), local.path(), false)
                .unwrap()
        } else {
            device.download(&browsers, local.path())
        };
        assert_eq!(added.saved_as, None);
        if !scp {
            part_there(local.path(), ".startup.cfg.part").await;
        }
        fs::write(local.path().join(NAME), "mine").unwrap();
        fs::write(local.path().join(SECOND), "mine too").unwrap();
        device.release();

        let note = placed(end(watch).await).expect("its name is said");
        assert!(note.ends_with("saved as startup (3).cfg"), "{note}");
        assert_eq!(
            files(local.path()),
            [
                file(SECOND, "mine too"),
                file("startup (3).cfg", "hostname a\n"),
                file(NAME, "mine"),
            ],
            "scp: {scp}"
        );
        // The device's time goes to the file that was saved.
        let modified = |name: &str| -> SystemTime {
            let metadata = fs::metadata(local.path().join(name)).unwrap();
            metadata.modified().unwrap()
        };
        assert_eq!(modified("startup (3).cfg"), then, "scp: {scp}");
        assert_ne!(modified(NAME), then, "scp: {scp}");
    }
}

#[tokio::test]
async fn a_yes_is_for_the_file_that_was_there_then() {
    for changed in [false, true] {
        let browsers = FileBrowsers::new();
        let device = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
        let local = TempDir::new().unwrap();
        fs::write(local.path().join(NAME), "old").unwrap();
        device.hold();
        let (added, watch) = device.download(&browsers, local.path());
        assert_eq!(added.saved_as, None);
        part_there(local.path(), ".startup.cfg.part").await;
        if changed {
            fs::write(local.path().join(NAME), "somebody's work").unwrap();
        }
        device.release();
        let note = placed(end(watch).await);
        assert_eq!(note.is_some(), changed, "{note:?}");
        let expected = if changed {
            vec![file(SECOND, "hostname a\n"), file(NAME, "somebody's work")]
        } else {
            vec![file(NAME, "hostname a\n")]
        };
        assert_eq!(files(local.path()), expected);
    }
}

#[tokio::test]
async fn a_file_nobody_was_asked_about_stays() {
    let browsers = FileBrowsers::new();
    let device = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    let local = TempDir::new().unwrap();
    // It came between the question and the answer: it is not in `replace`.
    fs::write(local.path().join(NAME), "mine").unwrap();
    let (added, watch) = browsers
        .download(device.id, "/", vec![NAME.into()], local.path(), &[])
        .unwrap()
        .remove(0);
    assert_eq!(added.saved_as.as_deref(), Some(SECOND));
    end(watch).await;
    assert_eq!(
        files(local.path()),
        [file(SECOND, "hostname a\n"), file(NAME, "mine")]
    );
}

#[tokio::test]
async fn a_local_folder_of_that_name_is_never_replaced() {
    let browsers = FileBrowsers::new();
    let device = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    let local = TempDir::new().unwrap();
    fs::create_dir(local.path().join(NAME)).unwrap();
    let (added, watch) = device.download(&browsers, local.path());
    assert_eq!(added.saved_as.as_deref(), Some(SECOND));
    assert!(placed(end(watch).await).is_some());
    assert!(local.path().join(NAME).is_dir());
    assert_eq!(
        fs::read_to_string(local.path().join(SECOND)).unwrap(),
        "hostname a\n"
    );
}

#[tokio::test]
async fn a_resumed_download_does_not_replace_what_came_since() {
    let browsers = FileBrowsers::new();
    let device = Device::open(&browsers, "switch-a", "x", false).await;
    let text = "interface Vlan1\n".repeat(200_000);
    fs::write(device.remote.path().join(NAME), &text).unwrap();
    let local = TempDir::new().unwrap();
    device.server.sftp_quirks().hold_from(1024 * 1024);
    let (added, watch) = device.download(&browsers, local.path());
    let part = local.path().join(".startup.cfg.part");
    tokio::time::timeout(WAIT, async {
        while fs::metadata(&part).map_or(0, |part| part.len()) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("part of the file comes");
    browsers.cancel_transfer(added.id);
    device.release();
    let end_state = end(watch).await;
    assert!(
        matches!(
            end_state,
            TransferState::Cancelled {
                resumable: true,
                ..
            }
        ),
        "{end_state:?}"
    );

    // Another download has the name by now.
    fs::write(local.path().join(NAME), "mine").unwrap();
    let (again, watch) = browsers.resume(added.id).unwrap();
    assert_eq!(again.name, NAME);
    assert!(placed(end(watch).await).is_some());
    assert_eq!(
        files(local.path()),
        [file(SECOND, &text), file(NAME, "mine")]
    );
}

#[tokio::test]
async fn two_devices_folders_of_one_name_are_both_there_at_the_end() {
    let browsers = FileBrowsers::new();
    let slow = Device::open(&browsers, "switch-a", "hostname a\n", false).await;
    let quick = Device::open(&browsers, "switch-b", "hostname b\n", false).await;
    for (device, text) in [(&slow, "log a"), (&quick, "log b")] {
        fs::create_dir(device.remote.path().join("logs")).unwrap();
        fs::write(device.remote.path().join("logs/today.txt"), text).unwrap();
    }
    let local = TempDir::new().unwrap();
    slow.hold();
    let mut runs = Vec::new();
    for device in [&slow, &quick] {
        let plan = browsers
            .plan_download_folder(device.id, "/", "logs", local.path())
            .await
            .unwrap();
        runs.push(browsers.start_folder(plan.id, false).await.unwrap().0.run);
    }
    let summary = tokio::time::timeout(WAIT, browsers.folder_summary(runs[1]))
        .await
        .expect("it ends in time")
        .unwrap();
    assert_eq!((summary.done, summary.renamed_count), (1, 1));
    assert_eq!(summary.renamed[0].path, "logs/today.txt");
    let reason = &summary.renamed[0].reason;
    assert!(reason.ends_with("saved as today (2).txt"), "{reason}");

    slow.release();
    let summary = tokio::time::timeout(WAIT, browsers.folder_summary(runs[0]))
        .await
        .expect("it ends in time")
        .unwrap();
    assert_eq!((summary.done, summary.renamed_count), (1, 0));
    assert_eq!(
        files(&local.path().join("logs")),
        [file("today (2).txt", "log b"), file("today.txt", "log a")]
    );
}
