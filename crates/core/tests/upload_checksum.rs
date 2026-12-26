//! Checking an upload's checksum on the device (#166), against the test SSH
//! server answering checksum commands: the Files tab over SFTP and over
//! SCP, and the file job. Verified, failed (the checksum differs), not
//! verified (the device's error, no checksum to read, a command that would
//! not run), a failed one never counted as sent nor copied back (#522: the
//! temporary name, the file job run again, Synchronise), switched off per host and per folder, the path quoted as SCP
//! quotes it, what each built-in platform runs and how its answer is read,
//! the definition's keys and digest, and pre-flight.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::files::{
    command_line, follow, parse_checksum, Algorithm, BrowserEvent, BrowserId, FileBrowsers,
    SyncMode, SyncPlan, SyncReason, TransferState, TransferWatch, UploadCheck, Verification,
};
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    UploadVerification,
};
use enodix_core::platform::{built_in_platform, PlatformDefinition};
use enodix_core::session::{AgentApprovals, HostKeyDecision, RemoteForwardApprovals, X11Approvals};
use enodix_core::workspace::{HostId, Workspace};
use sha2::Digest;
use support::checksum::{Answer, Format};
use support::{known_hosts, TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const HOST: &str = "r1";

fn built_in(name: &str) -> PlatformDefinition {
    built_in_platform(name)
        .unwrap_or_else(|| panic!("no built-in platform {name}"))
        .definition()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn next(events: &mut UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// A server serving `remote` over SFTP, answering checksum commands as
/// `answer` says, and a browser on it that checks uploads as `check`
/// says.
async fn connected(
    remote: &Path,
    answer: Answer,
    check: UploadCheck,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    server.serve_checksums(remote, answer);
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open_checking(
        HOST,
        server.target(),
        known_hosts(),
        Some("/".into()),
        None,
        check,
        Vec::new(),
    );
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

/// Uploads a local file `name` holding `bytes` into `/` and gives its last
/// state.
async fn upload(browsers: &FileBrowsers, id: BrowserId, name: &str, bytes: &[u8]) -> TransferState {
    let local = TempDir::new().unwrap();
    fs::write(local.path().join(name), bytes).unwrap();
    let mut added = browsers
        .upload(id, "/", vec![local.path().join(name)])
        .unwrap();
    last(added.pop().unwrap().1).await
}

fn checks(server: &TestSshServer) -> Vec<String> {
    server
        .exec_commands()
        .into_iter()
        .map(|command| String::from_utf8_lossy(&command).into_owned())
        .collect()
}

/// `command`, which asks about the temporary name of an upload
/// (`/.a.bin.part-0123456789`), as it would ask about the file itself.
fn of_the_file(command: &str) -> String {
    let (before, rest) = command
        .split_once("/.")
        .unwrap_or_else(|| panic!("not a temporary name: {command}"));
    let (name, token) = rest.split_once(".part-").expect("a temporary name");
    assert!(token[..10].chars().all(|c| c.is_ascii_hexdigit()));
    format!("{before}/{name}{}", &token[10..])
}

const BYTES: &[u8] = b"hostname r1\nend\n";

#[tokio::test]
async fn each_built_in_platform_runs_its_own_command_and_reads_its_own_answer() {
    // (platform, how the device prints, the command line, the checksum)
    let cases = [
        ("ios", Format::Ios, "verify /md5 /a.bin", Algorithm::Md5),
        (
            "eos",
            Format::Coreutils,
            "bash sha256sum /a.bin",
            Algorithm::Sha256,
        ),
        (
            "nxos",
            Format::Bare,
            "show file /a.bin sha256sum",
            Algorithm::Sha256,
        ),
        (
            "junos",
            Format::Junos,
            "file checksum sha-256 /a.bin",
            Algorithm::Sha256,
        ),
        (
            "srlinux",
            Format::Coreutils,
            "bash sha256sum /a.bin",
            Algorithm::Sha256,
        ),
    ];
    for (platform, format, command, algorithm) in cases {
        let remote = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in(platform)), true);
        let (server, browsers, id, _events) =
            connected(remote.path(), Answer::Correct(format), check).await;
        match upload(&browsers, id, "a.bin", BYTES).await {
            TransferState::Done {
                verification,
                hashes,
                ..
            } => {
                let hashes = hashes.expect("the local hashes");
                let hash = match algorithm {
                    Algorithm::Md5 => hex(&md5::compute(BYTES).0),
                    Algorithm::Sha256 => hex(&sha2::Sha256::digest(BYTES)),
                };
                assert_eq!(algorithm.of(&hashes), hash, "{platform}");
                assert_eq!(
                    verification,
                    Verification::Verified { algorithm, hash },
                    "{platform}"
                );
            }
            other => panic!("{platform}: expected done, got {other:?}"),
        }
        // Under its temporary name, before it gets its own (#522).
        let ran: Vec<String> = checks(&server).iter().map(|c| of_the_file(c)).collect();
        assert_eq!(ran, [command], "{platform}");
    }
}

#[tokio::test]
async fn a_platform_with_no_checksum_command_is_not_verified_and_says_why() {
    let remote = TempDir::new().unwrap();
    let mut bare = built_in("eos");
    bare.checksum_command = None;
    let check = UploadCheck::of(Some(&bare), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Bare), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => match verification {
            Verification::NotVerified { reason } => {
                assert!(reason.contains("eos has no checksum command"), "{reason}")
            }
            other => panic!("expected not verified, got {other:?}"),
        },
        other => panic!("expected done, got {other:?}"),
    }
    assert!(checks(&server).is_empty(), "nothing was run");
    // A host with no platform at all.
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(None, true);
    let (_server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Bare), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("no platform"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
}

#[tokio::test]
async fn a_checksum_that_differs_fails_the_transfer_with_both_values() {
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (_server, browsers, id, _events) =
        connected(remote.path(), Answer::Wrong(Format::Coreutils), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Failed {
            reason,
            partial,
            resumable,
            ..
        } => {
            let sent = hex(&sha2::Sha256::digest(BYTES));
            assert!(reason.contains("SHA-256"), "{reason}");
            assert!(reason.contains(&sent), "the file's value: {reason}");
            let first = if sent.starts_with('0') { '1' } else { '0' };
            let device = format!("{first}{}", &sent[1..]);
            assert!(reason.contains(&device), "the device's value: {reason}");
            assert!(partial.contains("removed from the device"), "{partial}");
            assert!(!resumable);
        }
        other => panic!("expected failed, got {other:?}"),
    }
    // It never got the file's name, and nothing is left of it (#522).
    assert_eq!(listed(remote.path()), [""; 0]);
}

/// The names in `folder`, hidden ones too.
fn listed(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Sends `bytes` over the file `name` of the device.
async fn send_over(
    browsers: &FileBrowsers,
    id: BrowserId,
    name: &str,
    bytes: &[u8],
) -> (enodix_core::files::TransferId, TransferWatch, TempDir) {
    let local = TempDir::new().unwrap();
    fs::write(local.path().join(name), bytes).unwrap();
    let (added, watch) = browsers
        .send(id, local.path().join(name), &format!("/{name}"))
        .unwrap();
    (added.id, watch, local)
}

/// #522: the file that was there stays while the new one is checked, and
/// when the check fails.
#[tokio::test]
async fn a_checksum_that_differs_leaves_the_file_that_was_there() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.bin"), b"the old file\n").unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (_server, browsers, id, _events) =
        connected(remote.path(), Answer::Wrong(Format::Coreutils), check).await;
    let (_, watch, _local) = send_over(&browsers, id, "a.bin", BYTES).await;
    match last(watch).await {
        TransferState::Failed { checksum, .. } => assert!(checksum.is_some()),
        other => panic!("expected failed, got {other:?}"),
    }
    assert_eq!(listed(remote.path()), ["a.bin"]);
    let kept = fs::read(remote.path().join("a.bin")).unwrap();
    assert_eq!(kept, b"the old file\n");
}

/// #522: cancelled while the device works the checksum out, the new file
/// does not get the name; what was sent is kept to go on from, as for any
/// transfer of the tab.
#[tokio::test]
async fn an_upload_cancelled_while_it_is_checked_is_not_put_in_place() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.bin"), b"the old file\n").unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (server, browsers, id, _events) = connected(remote.path(), Answer::Silent, check).await;
    let (transfer, watch, _local) = send_over(&browsers, id, "a.bin", BYTES).await;
    tokio::time::timeout(WAIT, async {
        while checks(&server).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the check starts");
    browsers.cancel_transfer(transfer);
    match last(watch).await {
        TransferState::Cancelled { resumable, .. } => assert!(resumable),
        other => panic!("expected cancelled, got {other:?}"),
    }
    let kept = fs::read(remote.path().join("a.bin")).unwrap();
    assert_eq!(kept, b"the old file\n");

    server.serve_checksums(remote.path(), Answer::Correct(Format::Coreutils));
    let (_, watch) = browsers.resume(transfer).unwrap();
    match last(watch).await {
        TransferState::Done { verification, .. } => assert!(
            matches!(verification, Verification::Verified { .. }),
            "{verification:?}"
        ),
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(listed(remote.path()), ["a.bin"]);
    assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
}

/// #522: a device whose command cannot open the temporary name is asked
/// again about the file once it is in place, so it stays as verified as it
/// was.
#[tokio::test]
async fn a_device_that_cannot_read_the_temporary_name_is_asked_about_the_file() {
    for good in [true, false] {
        let remote = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in("eos")), true);
        let answer = match good {
            true => Answer::NotHidden(Format::Coreutils),
            false => Answer::NotHiddenWrong(Format::Coreutils),
        };
        let (server, browsers, id, _events) = connected(remote.path(), answer, check).await;
        match (good, upload(&browsers, id, "a.bin", BYTES).await) {
            (true, TransferState::Done { verification, .. }) => assert!(
                matches!(verification, Verification::Verified { .. }),
                "{verification:?}"
            ),
            (false, TransferState::Failed { partial, .. }) => {
                assert_eq!(partial, "the file as it was sent is on the device")
            }
            (_, other) => panic!("good {good}: {other:?}"),
        }
        let ran = checks(&server);
        assert_eq!(ran.len(), 2, "{ran:?}");
        assert_eq!(of_the_file(&ran[0]), "bash sha256sum /a.bin");
        assert_eq!(ran[1], "bash sha256sum /a.bin");
        assert_eq!(listed(remote.path()), ["a.bin"]);
    }
}

/// #522: a file whose upload failed its checksum where it could only be
/// written to its own name. Synchronise never brings it back: not both ways
/// (its time is the newer one), not as a mirror down, not once the local
/// file is gone, not from a plan made before. It is sent again, and is a
/// file like any other once that went through.
#[tokio::test]
async fn synchronise_never_copies_back_a_file_whose_upload_failed_its_checksum() {
    for keep_times in [true, false] {
        let remote = TempDir::new().unwrap();
        let local = TempDir::new().unwrap();
        let good = local.path().join("a.bin");
        fs::write(&good, BYTES).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&good)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(5000))
            .unwrap();
        let check = UploadCheck::of(Some(&built_in("eos")), true);
        let (server, browsers, id, _events) =
            connected(remote.path(), Answer::Wrong(Format::Coreutils), check).await;
        server.sftp_quirks().refuse_rename();
        browsers.set_keep_times(id, keep_times);
        // A plan from before the upload, that would fetch the file.
        fs::write(remote.path().join("a.bin"), vec![b'x'; BYTES.len()]).unwrap();
        let sync = |mode| browsers.plan_sync(id, local.path(), "/", mode, false);
        let before = sync(SyncMode::Both).await.unwrap();
        assert_eq!(before.down_count, 1, "{before:?}");
        fs::remove_file(remote.path().join("a.bin")).unwrap();

        let (_, watch) = browsers.send(id, good.clone(), "/a.bin").unwrap();
        match last(watch).await {
            TransferState::Failed { partial, .. } => {
                assert_eq!(partial, "the file as it was sent is on the device")
            }
            other => panic!("expected failed, got {other:?}"),
        }
        // The bytes it damaged.
        let on_device = remote.path().join("a.bin");
        let time = fs::metadata(&on_device).unwrap().modified().unwrap();
        fs::write(&on_device, vec![b'x'; BYTES.len()]).unwrap();
        let written = fs::OpenOptions::new().write(true).open(&on_device).unwrap();
        written.set_modified(time).unwrap();

        let (started, _) = browsers
            .start_sync(before.id, false, false, false)
            .await
            .unwrap();
        let summary = browsers.folder_summary(started.run).await.unwrap();
        assert_eq!((summary.done, summary.skipped_count), (0, 1), "{summary:?}");
        assert_eq!(fs::read(&good).unwrap(), BYTES);

        let left_alone = |plan: &SyncPlan| {
            assert_eq!((plan.down_count, plan.up_count, plan.same), (0, 0, 0));
            assert_eq!(plan.skipped.len(), 1, "{plan:?}");
            let reason = &plan.skipped[0].reason;
            assert!(reason.contains("failed its checksum"), "{reason}");
        };
        left_alone(&sync(SyncMode::Down).await.unwrap());
        let up = sync(SyncMode::Up).await.unwrap();
        assert_eq!((up.up_count, up.down_count), (1, 0));
        assert_eq!(up.up[0].reason, SyncReason::FailedCheck);

        // Another time on the device: written since, by nobody knows whom.
        let since = std::time::SystemTime::now() - Duration::from_secs(1000);
        written.set_modified(since).unwrap();
        left_alone(&sync(SyncMode::Both).await.unwrap());
        written.set_modified(time).unwrap();

        // Gone here: still not fetched.
        let aside = TempDir::new().unwrap();
        fs::rename(&good, aside.path().join("a.bin")).unwrap();
        left_alone(&sync(SyncMode::Both).await.unwrap());
        left_alone(&sync(SyncMode::Down).await.unwrap());
        fs::rename(aside.path().join("a.bin"), &good).unwrap();

        // Both ways sends it again: over it, as the device cannot rename.
        server.serve_checksums(remote.path(), Answer::Correct(Format::Coreutils));
        let both = sync(SyncMode::Both).await.unwrap();
        assert_eq!((both.up_count, both.down_count), (1, 0), "{both:?}");
        assert_eq!(both.up[0].reason, SyncReason::FailedCheck);
        let (started, _) = browsers
            .start_sync(both.id, false, false, false)
            .await
            .unwrap();
        let summary = browsers.folder_summary(started.run).await.unwrap();
        assert_eq!(summary.done, 1, "{summary:?}");
        assert_eq!(fs::read(&on_device).unwrap(), BYTES);
        assert_eq!(sync(SyncMode::Both).await.unwrap().same, 1);
    }
}

/// A device that cannot rename, so that an upload has its own name before it
/// is checked, a Files tab on it, and a local folder with an older `a.bin`
/// to synchronise with its `/`.
struct Direct {
    server: TestSshServer,
    remote: TempDir,
    local: TempDir,
    browsers: FileBrowsers,
    id: BrowserId,
    _events: UnboundedReceiver<BrowserEvent>,
}

impl Direct {
    async fn new(answer: Answer, bytes: &[u8]) -> Self {
        let remote = TempDir::new().unwrap();
        let local = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in("eos")), true);
        let (server, browsers, id, _events) = connected(remote.path(), answer, check).await;
        server.sftp_quirks().refuse_rename();
        browsers.set_keep_times(id, false);
        let device = Self {
            server,
            remote,
            local,
            browsers,
            id,
            _events,
        };
        fs::write(device.here(), bytes).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(5000);
        let file = fs::OpenOptions::new().write(true).open(device.here());
        file.unwrap().set_modified(old).unwrap();
        device
    }

    fn answer(&self, answer: Answer) {
        self.server.serve_checksums(self.remote.path(), answer);
    }

    fn here(&self) -> std::path::PathBuf {
        self.local.path().join("a.bin")
    }

    fn there(&self) -> std::path::PathBuf {
        self.remote.path().join("a.bin")
    }

    /// Sends `a.bin`, over the one on the device if there is one.
    fn send(&self) -> (enodix_core::files::TransferId, TransferWatch) {
        let sent = self.browsers.send_in_place(self.id, self.here(), "/a.bin");
        let (added, watch) = sent.unwrap();
        (added.id, watch)
    }

    async fn plan(&self, mode: SyncMode) -> SyncPlan {
        let plan = self
            .browsers
            .plan_sync(self.id, self.local.path(), "/", mode, false);
        plan.await.unwrap()
    }

    /// A plan made before the upload, that fetches `a.bin` from the device,
    /// where one of `size` bytes was.
    async fn plan_that_fetches(&self, size: usize) -> SyncPlan {
        fs::write(self.there(), vec![b'x'; size]).unwrap();
        let plan = self.plan(SyncMode::Both).await;
        assert_eq!((plan.down_count, plan.skipped_count), (1, 0), "{plan:?}");
        plan
    }

    /// Waits until the device was asked for `count` checksums in all.
    async fn asked(&self, count: usize) {
        tokio::time::timeout(WAIT, async {
            while checks(&self.server).len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the check starts");
    }

    /// The plan `plan` run: how many files it copied, and why it left some.
    async fn run(&self, plan: SyncPlan) -> (usize, Vec<String>) {
        let started = self.browsers.start_sync(plan.id, false, false, false);
        let run = started.await.unwrap().0.run;
        let summary = self.browsers.folder_summary(run).await.unwrap();
        assert_eq!(summary.failed_count, 0, "{summary:?}");
        let skipped = summary.skipped.into_iter().map(|skipped| skipped.reason);
        (summary.done, skipped.collect())
    }

    /// Asserts that `a.bin` is left alone in `mode`, and that `words` say why.
    async fn left_alone(&self, mode: SyncMode, words: &str) {
        let plan = self.plan(mode).await;
        let copied = (plan.down_count, plan.up_count, plan.same);
        assert_eq!(copied, (0, 0, 0), "{plan:?}");
        assert_eq!(plan.skipped.len(), 1, "{plan:?}");
        assert!(plan.skipped[0].reason.contains(words), "{plan:?}");
    }

    /// Asserts that `a.bin` would be sent again in `mode`.
    async fn sent_again(&self, mode: SyncMode) {
        let plan = self.plan(mode).await;
        assert_eq!((plan.down_count, plan.up_count), (0, 1), "{plan:?}");
        assert_eq!(plan.up[0].reason, SyncReason::FailedCheck);
    }
}

const FAILED: &str = "last upload failed its checksum";
const CHECKING: &str = "is still being checked";

/// #659: an upload over the file in place that is cut short leaves a part of
/// it there, with the newer time. Synchronise never brings that back, and
/// sends the file again.
#[tokio::test]
async fn synchronise_never_copies_back_a_file_cut_short_in_place() {
    let whole = vec![b'n'; 3 * 1024 * 1024];
    let device = Direct::new(Answer::Correct(Format::Coreutils), &whole).await;
    fs::write(device.there(), b"the old one").unwrap();
    device.server.sftp_quirks().full_after(1024 * 1024);
    match last(device.send().1).await {
        TransferState::Failed { partial, .. } => {
            assert!(partial.contains("under the file's own name"), "{partial}")
        }
        other => panic!("expected failed, got {other:?}"),
    }
    let left = fs::metadata(device.there()).unwrap().len();
    assert!(left < whole.len() as u64, "{left}");
    device.left_alone(SyncMode::Down, "was cut short").await;
    device.sent_again(SyncMode::Up).await;
    device.sent_again(SyncMode::Both).await;

    device.server.sftp_quirks().full_after(u64::MAX);
    let plan = device.plan(SyncMode::Both).await;
    assert_eq!(device.run(plan).await, (1, Vec::new()));
    assert_eq!(fs::read(device.there()).unwrap(), whole);
    assert_eq!(device.plan(SyncMode::Both).await.same, 1);

    // Cut short once more: one that arrives whole settles it, also where the
    // device gives no checksum.
    device.server.sftp_quirks().full_after(1024 * 1024);
    assert!(matches!(
        last(device.send().1).await,
        TransferState::Failed { .. }
    ));
    device.sent_again(SyncMode::Both).await;
    device.server.sftp_quirks().full_after(u64::MAX);
    device.answer(Answer::NoChecksum);
    assert!(matches!(
        last(device.send().1).await,
        TransferState::Done { .. }
    ));
    assert_eq!(device.plan(SyncMode::Down).await.skipped_count, 0);
}

/// #522: while the device works out the checksum of a file that has its name
/// already, nobody knows whether it is good: Synchronise leaves it alone, in
/// every direction and from a plan made before.
#[tokio::test]
async fn a_file_whose_upload_is_being_checked_is_left_alone() {
    let device = Direct::new(Answer::Silent, BYTES).await;
    let before = device.plan_that_fetches(BYTES.len()).await;
    let (transfer, watch) = device.send();
    device.asked(1).await;

    let (copied, skipped) = device.run(before).await;
    assert_eq!((copied, skipped.len()), (0, 1), "{skipped:?}");
    assert!(skipped[0].contains(CHECKING), "{skipped:?}");
    for mode in [SyncMode::Both, SyncMode::Down, SyncMode::Up] {
        device.left_alone(mode, CHECKING).await;
    }
    let aside = device.local.path().with_extension("aside");
    fs::rename(device.here(), &aside).unwrap();
    device.left_alone(SyncMode::Down, CHECKING).await;
    fs::rename(&aside, device.here()).unwrap();

    // Nor does a file job that cannot check it count it as there.
    let temp = TempDir::new().unwrap();
    let host = host_file(&device.server, "checked", "verify_uploads: off\n");
    let files = [
        ("_platforms.yaml", PLATFORMS.to_string()),
        ("Site/r1.yaml", host),
    ];
    let workspace = make_workspace(&temp, &files);
    let job = plan_with(&workspace, "/", &device.here(), false);
    match &run_job(&workspace, job).await.hosts[0].state {
        HostState::Failed { reason } => {
            assert!(reason.contains("never checked to its end"), "{reason}")
        }
        other => panic!("expected failed, got {other:?}"),
    }

    // The check is cut short: a file like any other that was not verified.
    device.browsers.cancel_transfer(transfer);
    match last(watch).await {
        TransferState::Done { verification, .. } => assert!(
            matches!(verification, Verification::NotVerified { .. }),
            "{verification:?}"
        ),
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(device.plan(SyncMode::Down).await.skipped_count, 0);
}

/// #522: a copy that waited in the list, or was half-way, while the upload
/// failed its check: it is not put in place.
#[tokio::test]
async fn a_copy_started_before_the_upload_failed_its_check_is_not_put_in_place() {
    // In the list behind the upload.
    let device = Direct::new(Answer::Wrong(Format::Coreutils), BYTES).await;
    let before = device.plan_that_fetches(BYTES.len()).await;
    device.browsers.set_parallel(device.id, 1);
    device.server.sftp_quirks().hold_from(0);
    let (_, watch) = device.send();
    let running = device.run(before);
    tokio::pin!(running);
    let waited = tokio::time::timeout(Duration::from_millis(300), &mut running).await;
    assert!(waited.is_err(), "the copy waits for the upload");
    device.server.sftp_quirks().release();
    let (copied, skipped) = running.await;
    assert!(matches!(last(watch).await, TransferState::Failed { .. }));
    assert_eq!((copied, skipped.len()), (0, 1), "{skipped:?}");
    assert!(skipped[0].contains(FAILED), "{skipped:?}");
    assert_eq!(fs::read(device.here()).unwrap(), BYTES);

    // Under way when another tab sends the file.
    let bytes = vec![b'g'; 100_000];
    let device = Direct::new(Answer::Wrong(Format::Coreutils), &bytes).await;
    let (other, mut events) = device.browsers.open_checking(
        "r2",
        device.server.target(),
        known_hosts(),
        Some("/".into()),
        None,
        UploadCheck::of(Some(&built_in("eos")), true),
        Vec::new(),
    );
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
    let before = device.plan_that_fetches(bytes.len()).await;
    device.server.sftp_quirks().throttle(30_000);
    let running = device.run(before);
    tokio::pin!(running);
    let waited = tokio::time::timeout(Duration::from_millis(300), &mut running).await;
    assert!(waited.is_err(), "the copy is under way");
    device.server.sftp_quirks().throttle(1_000_000_000);
    let sent = device
        .browsers
        .send_in_place(other, device.here(), "/a.bin")
        .unwrap();
    assert!(matches!(last(sent.1).await, TransferState::Failed { .. }));
    let (copied, skipped) = running.await;
    assert_eq!((copied, skipped.len()), (0, 1), "{skipped:?}");
    assert!(skipped[0].contains(FAILED), "{skipped:?}");
    assert_eq!(fs::read(device.here()).unwrap(), bytes);
    assert_eq!(listed(device.local.path()), ["a.bin"], "no part is left");
}

/// #522: a damaged file that is sent again stays known as damaged until that
/// went through: not when it is cut half-way (another size is no better), nor
/// when its check is cut short.
#[tokio::test]
async fn a_damaged_file_stays_known_until_it_is_sent_again_and_checked() {
    let device = Direct::new(Answer::Wrong(Format::Coreutils), &vec![b'g'; 600_000]).await;
    let (_, watch) = device.send();
    assert!(matches!(last(watch).await, TransferState::Failed { .. }));
    device.sent_again(SyncMode::Both).await;

    device.server.sftp_quirks().full_after(300_000);
    device.server.sftp_quirks().refuse_remove();
    let (_, watch) = device.send();
    assert!(matches!(last(watch).await, TransferState::Failed { .. }));
    let left = fs::metadata(device.there()).unwrap().len();
    assert!(left < 600_000, "{left} bytes there");
    // What is left is the app's own upload, cut short (#659).
    device.sent_again(SyncMode::Both).await;
    device.left_alone(SyncMode::Down, FAILED).await;
    device.sent_again(SyncMode::Up).await;

    // Synchronise sends it over what is left, on a device that gives no
    // checksum: still not known to be good, and still as it was left.
    device.server.sftp_quirks().full_after(u64::MAX);
    device.server.sftp_quirks().remove_again();
    device.answer(Answer::NoChecksum);
    for mode in [SyncMode::Up, SyncMode::Both] {
        let plan = device.plan(mode).await;
        assert_eq!(device.run(plan).await, (1, Vec::new()));
        assert_eq!(fs::metadata(device.there()).unwrap().len(), 600_000);
        device.left_alone(SyncMode::Down, FAILED).await;
        device.sent_again(SyncMode::Both).await;
    }

    device.answer(Answer::Silent);
    let asked = checks(&device.server).len();
    let (transfer, watch) = device.send();
    device.asked(asked + 1).await;
    device.browsers.cancel_transfer(transfer);
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    device.left_alone(SyncMode::Down, FAILED).await;
    device.sent_again(SyncMode::Both).await;

    device.answer(Answer::Correct(Format::Coreutils));
    let (_, watch) = device.send();
    assert!(matches!(last(watch).await, TransferState::Done { .. }));
    assert_eq!(device.plan(SyncMode::Down).await.skipped_count, 0);
}

/// #522: a damaged file deleted on the device, in the Files tab or by
/// Synchronise, is gone: another one of its name is a file like any other.
#[tokio::test]
async fn a_damaged_file_deleted_on_the_device_is_forgotten() {
    let device = Direct::new(Answer::Wrong(Format::Coreutils), BYTES).await;
    for by_hand in [true, false] {
        let (_, watch) = device.send();
        assert!(matches!(last(watch).await, TransferState::Failed { .. }));
        device.left_alone(SyncMode::Down, FAILED).await;
        let (browsers, id) = (&device.browsers, device.id);
        if by_hand {
            let kind = enodix_core::files::EntryKind::File;
            browsers.delete(id, "/", "a.bin", kind).await.unwrap();
        } else {
            let empty = TempDir::new().unwrap();
            let plan = browsers.plan_sync(id, empty.path(), "/", SyncMode::Up, true);
            let plan = plan.await.unwrap();
            assert_eq!(plan.delete_count, 1, "{plan:?}");
            let started = browsers.start_sync(plan.id, false, true, false).await;
            let run = started.unwrap().0.run;
            let summary = browsers.folder_summary(run).await.unwrap();
            assert_eq!(summary.deleted, 1, "{summary:?}");
        }
        assert!(!device.there().exists());
        device.plan_that_fetches(BYTES.len()).await;
        fs::remove_file(device.there()).unwrap();
    }
}

/// #522: a link to a damaged file is not the file: deleting it leaves the
/// file there, and known.
#[cfg(unix)]
#[tokio::test]
async fn a_deleted_link_to_a_damaged_file_leaves_it_known() {
    let device = Direct::new(Answer::Wrong(Format::Coreutils), BYTES).await;
    let (_, watch) = device.send();
    assert!(matches!(last(watch).await, TransferState::Failed { .. }));
    let link = device.remote.path().join("latest.bin");
    std::os::unix::fs::symlink(device.there(), &link).unwrap();
    let kind = enodix_core::files::EntryKind::Link;
    let deleted = device.browsers.delete(device.id, "/", "latest.bin", kind);
    deleted.await.unwrap();
    assert!(!link.exists() && device.there().exists());
    device.left_alone(SyncMode::Down, FAILED).await;
}

/// #522: a connection lost while the device works out the checksum says so,
/// and how to do without. The copy is kept, not put in place.
#[tokio::test]
async fn a_connection_lost_during_the_check_says_what_it_was_doing() {
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (server, browsers, id, _events) = connected(remote.path(), Answer::Silent, check).await;
    let (_, watch, _local) = send_over(&browsers, id, "a.bin", BYTES).await;
    tokio::time::timeout(WAIT, async {
        while checks(&server).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the check starts");
    server.sever_connections();
    match last(watch).await {
        TransferState::Failed {
            reason, resumable, ..
        } => {
            assert!(reason.contains("worked out the checksum"), "{reason}");
            assert!(reason.contains("Check uploads on the device"), "{reason}");
            assert!(resumable);
        }
        other => panic!("expected failed, got {other:?}"),
    }
    assert!(!remote.path().join("a.bin").exists());
}

/// #522: a damaged file that cannot be noted is said to be so, and without
/// the notes nothing is compared.
#[tokio::test]
async fn a_damaged_file_that_cannot_be_noted_is_said() {
    let remote = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let data = TempDir::new().unwrap();
    // A folder where the notes would be.
    fs::create_dir(data.path().join("failed_uploads")).unwrap();
    let server = TestSshServer::start().await;
    server.serve_sftp(remote.path());
    server.serve_checksums(remote.path(), Answer::Wrong(Format::Coreutils));
    server.sftp_quirks().refuse_rename();
    let _ = known_hosts();
    let hosts = enodix_core::known_hosts::KnownHosts::in_data_folder(data.path());
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open_checking(
        HOST,
        server.target(),
        hosts,
        Some("/".into()),
        None,
        UploadCheck::of(Some(&built_in("eos")), true),
        Vec::new(),
    );
    loop {
        match next(&mut events).await {
            BrowserEvent::Connected { .. } => break,
            BrowserEvent::HostKey { .. } => {
                browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
            }
            other => panic!("expected a listing, got {other:?}"),
        }
    }
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Failed { partial, .. } => {
            assert!(partial.contains("could not be noted"), "{partial}");
            assert!(partial.contains("do not copy it back"), "{partial}");
        }
        other => panic!("expected failed, got {other:?}"),
    }
    let plan = browsers.plan_sync(id, local.path(), "/", SyncMode::Down, false);
    let refused = plan.await.unwrap_err().to_string();
    assert!(refused.contains("nothing is compared"), "{refused}");
}

#[tokio::test]
async fn an_error_from_the_device_or_no_checksum_to_read_is_not_verified_and_not_failed() {
    let cases = [
        (
            Answer::Text("% Invalid input detected at '^' marker.".into()),
            "the device answered with an error: % Invalid input",
        ),
        (Answer::NoChecksum, "holds no MD5 checksum"),
        (Answer::Two, "different runs"),
        (Answer::Refuse, "would not run the command"),
    ];
    for (answer, expected) in cases {
        let remote = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in("ios")), true);
        let (_server, browsers, id, _events) = connected(remote.path(), answer, check).await;
        match upload(&browsers, id, "a.bin", BYTES).await {
            TransferState::Done { verification, .. } => match verification {
                Verification::NotVerified { reason } => {
                    assert!(reason.contains(expected), "{expected}: {reason}")
                }
                other => panic!("{expected}: expected not verified, got {other:?}"),
            },
            other => panic!("{expected}: expected done, got {other:?}"),
        }
        assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
    }
}

#[tokio::test]
async fn only_a_bare_safe_path_goes_into_the_command_and_any_other_is_not_checked() {
    assert_eq!(
        command_line("verify /md5 {path}", "flash:x.bin").unwrap(),
        "verify /md5 flash:x.bin"
    );
    assert_eq!(
        command_line("md5sum {path}", "/a/b+c@d~e,f-g_h.bin").unwrap(),
        "md5sum /a/b+c@d~e,f-g_h.bin"
    );
    let refused = [
        "/my file.bin",
        "/it's.bin",
        "/a;b.bin",
        "/a$(x).bin",
        "/a`x`.bin",
        "/a\"b.bin",
        "/a|b.bin",
        "/a\nb.bin",
        "-x.bin",
        "/\u{e9}.bin",
        "",
    ];
    for path in refused {
        let why = command_line("md5sum {path}", path).unwrap_err();
        assert!(why.contains("cannot be trusted"), "{path:?}: {why}");
    }

    // Over SFTP a path is data: each uploads, and nothing but the upload
    // is sent to the device.
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("plain.bin"), BYTES).unwrap();
    for name in [
        "my file.bin",
        "a;b.bin",
        "a$(x).bin",
        "a`x`.bin",
        "it's.bin",
    ] {
        let destination = format!("/{name}");
        let (added, watch) = browsers
            .send(id, local.path().join("plain.bin"), &destination)
            .unwrap();
        assert_eq!(added.remote, destination);
        match last(watch).await {
            TransferState::Done {
                verification: Verification::NotVerified { reason },
                ..
            } => assert!(reason.contains("cannot be trusted"), "{name}: {reason}"),
            other => panic!("{name}: expected not verified, got {other:?}"),
        }
        assert_eq!(fs::read(remote.path().join(name)).unwrap(), BYTES, "{name}");
    }
    assert!(checks(&server).is_empty(), "no checksum command was sent");

    // A plain name still is checked.
    match upload(&browsers, id, "ok.bin", BYTES).await {
        TransferState::Done { verification, .. } => {
            assert!(matches!(verification, Verification::Verified { .. }))
        }
        other => panic!("expected done, got {other:?}"),
    }
    let ran = checks(&server);
    assert_eq!(ran.len(), 1);
    assert_eq!(of_the_file(&ran[0]), "bash sha256sum /ok.bin");
}

#[tokio::test]
async fn frr_checks_a_shell_login_and_a_vtysh_login_is_not_verified() {
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("frr")), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => assert!(
            matches!(verification, Verification::Verified { .. }),
            "{verification:?}"
        ),
        other => panic!("expected done, got {other:?}"),
    }
    let ran = checks(&server);
    assert_eq!(ran.len(), 1);
    assert_eq!(of_the_file(&ran[0]), "sha256sum /a.bin");

    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("frr")), true);
    let answer = Answer::Text("% Unknown command: sha256sum /a.bin".into());
    let (_server, browsers, id, _events) = connected(remote.path(), answer, check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("% Unknown command"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
}

#[tokio::test]
async fn a_device_that_stays_silent_is_not_verified_when_its_quiet_time_is_up() {
    let remote = TempDir::new().unwrap();
    let mut definition = built_in("eos");
    definition.quiet_timeout = Some("1".into());
    let check = UploadCheck::of(Some(&definition), true);
    let (_server, browsers, id, _events) = connected(remote.path(), Answer::Silent, check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("did not answer the command"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
    assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
}

#[tokio::test]
async fn a_device_with_no_sftp_is_checked_over_a_connection_of_its_own() {
    let remote = TempDir::new().unwrap();
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    server.serve_checksums(remote.path(), Answer::Correct(Format::Ios));
    let browsers = FileBrowsers::new();
    let check = UploadCheck::of(Some(&built_in("ios")), true);
    let (id, mut events) = browsers.open_checking(
        HOST,
        server.target(),
        known_hosts(),
        None,
        Some(&built_in("ios")),
        check,
        Vec::new(),
    );
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected a transfer-only browser, got {other:?}"),
    }
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.bin"), BYTES).unwrap();
    let (_, watch) = browsers
        .send(id, local.path().join("a.bin"), "flash:a.bin")
        .unwrap();
    match last(watch).await {
        TransferState::Done {
            verification: Verification::Verified { algorithm, hash },
            checked,
            ..
        } => {
            assert_eq!(algorithm, Algorithm::Md5);
            assert_eq!(hash, hex(&md5::compute(BYTES).0));
            assert!(!checked, "SCP cannot check the size; the checksum did");
        }
        other => panic!("expected verified, got {other:?}"),
    }
    assert_eq!(
        checks(&server),
        ["scp -t flash:a.bin", "verify /md5 flash:a.bin"]
    );
}

#[tokio::test]
async fn an_upload_with_no_check_asked_runs_nothing() {
    let remote = TempDir::new().unwrap();
    let (server, browsers, id, _events) = connected(
        remote.path(),
        Answer::Correct(Format::Coreutils),
        UploadCheck::Off,
    )
    .await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => assert_eq!(verification, Verification::Off),
        other => panic!("expected done, got {other:?}"),
    }
    assert!(checks(&server).is_empty());
}

#[test]
fn the_output_of_each_device_is_read_for_the_one_checksum_in_it() {
    let md5 = "d41d8cd98f00b204e9800998ecf8427e";
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let ios = format!(".........Done!\nverify /md5 (flash:x.bin) = {md5}\n");
    assert_eq!(
        parse_checksum(&ios, Algorithm::Md5, "flash:x.bin").unwrap(),
        md5
    );
    let linux = format!("{sha}  /mnt/flash/x.bin\n");
    assert_eq!(
        parse_checksum(&linux, Algorithm::Sha256, "/mnt/flash/x.bin").unwrap(),
        sha
    );
    let junos = format!("SHA256 (/var/tmp/x.bin) = {sha}\n");
    assert_eq!(
        parse_checksum(&junos, Algorithm::Sha256, "/var/tmp/x.bin").unwrap(),
        sha
    );
    assert_eq!(
        parse_checksum(
            &format!("{}\r\n", sha.to_uppercase()),
            Algorithm::Sha256,
            "x"
        )
        .unwrap(),
        sha
    );
    // A file named for its own hash is not mistaken for it.
    let named = format!("{md5}  /mnt/{md5}\n");
    assert_eq!(
        parse_checksum(&named, Algorithm::Md5, &format!("/mnt/{md5}")).unwrap(),
        md5
    );
    // A checksum of another length, none, two.
    assert!(parse_checksum(&linux, Algorithm::Md5, "x").is_err());
    assert!(parse_checksum("No such file\n", Algorithm::Md5, "x").is_err());
    let two = format!("{md5}\n{}\n", "0".repeat(32));
    assert!(parse_checksum(&two, Algorithm::Md5, "x").is_err());
    // Letters that are not hexadecimal digits are not a checksum.
    assert!(parse_checksum(&"g".repeat(32), Algorithm::Md5, "x").is_err());
}

// ---- the workspace: keys, digest, the host setting ----

fn make_workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    workspace
}

/// A custom platform that checks with `sha256sum`.
const PLATFORMS: &str = "checked:
  prompt: '#'
  file_folder: /images
  checksum_command: 'sha256sum {path}'
  checksum_algorithm: sha256
  error_patterns: '^% '
nocheck:
  prompt: '#'
  file_folder: /images
";

#[test]
fn the_platforms_file_sets_and_clears_the_checksum_command_and_it_is_part_of_the_digest() {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("r1.yaml", "address: 10.0.0.1\nplatform: checked\n".into()),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let checked = workspace.platform("checked").unwrap().clone();
    assert_eq!(
        checked.checksum_command.as_deref(),
        Some("sha256sum {path}")
    );
    assert_eq!(checked.checksum_algorithm.as_deref(), Some("sha256"));
    assert_eq!(
        workspace.platform("nocheck").unwrap().checksum_command,
        None
    );

    // Another command, or another algorithm, is another digest.
    let other = PlatformDefinition {
        checksum_command: Some("md5sum {path}".into()),
        ..checked.clone()
    };
    assert_ne!(other.digest(), checked.digest());
    let other = PlatformDefinition {
        checksum_algorithm: Some("md5".into()),
        ..checked.clone()
    };
    assert_ne!(other.digest(), checked.digest());
    // A definition that does not use the keys digests as it did.
    let none = PlatformDefinition {
        checksum_command: None,
        checksum_algorithm: None,
        ..checked.clone()
    };
    assert_ne!(none.digest(), checked.digest());
    assert_eq!(none.digest(), none.clone().digest());

    // The built-in six: the right algorithm for each command.
    for (name, command, algorithm) in [
        ("ios", Some("verify /md5 {path}"), Some("md5")),
        ("eos", Some("bash sha256sum {path}"), Some("sha256")),
        ("nxos", Some("show file {path} sha256sum"), Some("sha256")),
        (
            "junos",
            Some("file checksum sha-256 {path}"),
            Some("sha256"),
        ),
        ("srlinux", Some("bash sha256sum {path}"), Some("sha256")),
        ("frr", Some("sha256sum {path}"), Some("sha256")),
    ] {
        let definition = built_in(name);
        assert_eq!(definition.checksum_command.as_deref(), command, "{name}");
        assert_eq!(
            definition.checksum_algorithm.as_deref(),
            algorithm,
            "{name}"
        );
        assert_eq!(definition.check(), Ok(()), "{name}");
    }

    // Changing a built-in one is a change the digest shows.
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[(
            "_platforms.yaml",
            "ios:\n  checksum_command: 'verify /sha256 {path}'\n  checksum_algorithm: sha256\n"
                .into(),
        )],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let ios = workspace.platform("ios").unwrap();
    assert_eq!(
        ios.checksum_command.as_deref(),
        Some("verify /sha256 {path}")
    );
    assert_ne!(ios.digest(), built_in("ios").digest());
    // Blank clears a built-in value.
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[("_platforms.yaml", "ios:\n  checksum_command: ''\n".into())],
    );
    assert_eq!(workspace.platform("ios").unwrap().checksum_command, None);
}

#[test]
fn a_checksum_command_without_the_path_or_an_unknown_algorithm_is_refused() {
    let mut definition = built_in("ios");
    definition.checksum_command = Some("verify /md5 flash:x".into());
    assert!(definition.check().unwrap_err().contains("{path}"));
    definition.checksum_command = Some("verify /md5 {path}\nreload".into());
    assert!(definition.check().unwrap_err().contains("one line"));
    definition.checksum_command = Some("verify /md5 {path}".into());
    definition.checksum_algorithm = Some("crc32".into());
    assert!(definition.check().unwrap_err().contains("md5 or sha256"));
    definition.checksum_algorithm = Some("SHA-256".into());
    assert_eq!(definition.check(), Ok(()));
}

#[test]
fn the_host_setting_turns_the_check_off_for_a_host_or_a_folder_and_a_workspace_definition_needs_approval(
) {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("a/_folder.yaml", "verify_uploads: off\n".into()),
            (
                "a/in-folder.yaml",
                "address: 10.0.0.1\nplatform: checked\n".into(),
            ),
            (
                "a/back-on.yaml",
                "address: 10.0.0.2\nplatform: checked\nverify_uploads: true\n".into(),
            ),
            (
                "off.yaml",
                "address: 10.0.0.3\nplatform: checked\nverify_uploads: off\n".into(),
            ),
            ("on.yaml", "address: 10.0.0.4\nplatform: checked\n".into()),
            ("ios.yaml", "address: 10.0.0.5\nplatform: ios\n".into()),
            ("bare.yaml", "address: 10.0.0.6\nplatform: nocheck\n".into()),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let approvals = Approvals::in_memory();
    let check = |id: &str| workspace.upload_check(&HostId::new(id), &approvals);
    assert_eq!(check("a/in-folder.yaml"), UploadCheck::Off);
    assert_eq!(check("off.yaml"), UploadCheck::Off);
    assert!(matches!(
        check("a/back-on.yaml"),
        UploadCheck::Unavailable(_)
    ));
    // Built in: needs no approval.
    assert!(matches!(check("ios.yaml"), UploadCheck::Command(_)));
    match check("bare.yaml") {
        UploadCheck::Unavailable(reason) => assert!(reason.contains("no checksum command")),
        other => panic!("{other:?}"),
    }
    // The workspace's own definition is not run until it is approved.
    match check("on.yaml") {
        UploadCheck::Unavailable(reason) => {
            assert!(reason.contains("not approved"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    approvals
        .approve_platform(workspace.platform("checked").unwrap())
        .unwrap();
    match check("on.yaml") {
        UploadCheck::Command(command) => {
            assert_eq!(command.template, "sha256sum {path}");
            assert_eq!(command.algorithm, Algorithm::Sha256);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(check("a/back-on.yaml"), UploadCheck::Command(_)));
    assert_eq!(check("a/in-folder.yaml"), UploadCheck::Off);

    // The effective setting says where it comes from.
    let resolved = workspace
        .resolve_host(&HostId::new("a/in-folder.yaml"))
        .unwrap();
    assert!(!resolved.settings.verify_uploads.value);
}

// ---- the file job ----

fn host_file(server: &TestSshServer, platform: &str, extra: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\nplatform: {platform}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    use enodix_core::credentials::{CredentialProfile, CredentialStore, ProfileAuth};
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

/// Runs `plan` with the workspace's own definitions approved, as the
/// user's approval in pre-flight would.
async fn run_job(workspace: &Workspace, plan: JobPlan) -> JobReport {
    let approvals = Approvals::in_memory();
    for name in ["checked", "nocheck"] {
        approvals
            .approve_platform(workspace.platform(name).unwrap())
            .unwrap();
    }
    let options = JobOptions {
        parallel: plan.default_parallel,
        approvals,
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), plan, options).unwrap();
    tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("a report") {
                return report;
            }
        }
    })
    .await
    .expect("the job finished")
}

fn plan(workspace: &Workspace, destination: &str, file: &Path) -> JobPlan {
    plan_with(workspace, destination, file, true)
}

fn plan_with(workspace: &Workspace, destination: &str, file: &Path, overwrite: bool) -> JobPlan {
    let store = store(workspace);
    job::plan(
        workspace,
        &Profiles::new(&store, workspace),
        &JobTarget::Folder {
            path: "Site".into(),
        },
        &JobStep::SendFile {
            file: file.to_string_lossy().into_owned(),
            destination: destination.into(),
            overwrite,
        },
    )
    .unwrap()
}

#[tokio::test]
async fn a_file_job_checks_each_host_and_pre_flight_says_which_can_be_checked() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let bytes = b"configuration\n".repeat(1000);
    let file = local.path().join("image.bin");
    fs::write(&file, &bytes).unwrap();
    let mut servers = Vec::new();
    for answer in [
        Answer::Correct(Format::Coreutils),
        Answer::Wrong(Format::Coreutils),
        Answer::Correct(Format::Coreutils),
        Answer::Text("% Invalid input".into()),
    ] {
        let server = TestSshServer::start().await;
        let folder = TempDir::new().unwrap();
        fs::create_dir(folder.path().join("images")).unwrap();
        server.serve_sftp(folder.path());
        server.serve_checksums(folder.path(), answer);
        servers.push((server, folder));
    }
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("Site/good.yaml", host_file(&servers[0].0, "checked", "")),
            ("Site/differs.yaml", host_file(&servers[1].0, "checked", "")),
            (
                "Site/off.yaml",
                host_file(&servers[2].0, "checked", "verify_uploads: off\n"),
            ),
            ("Site/errors.yaml", host_file(&servers[3].0, "checked", "")),
            ("Site/bare.yaml", host_file(&servers[0].0, "nocheck", "")),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let mut planned = plan(&workspace, "", &file);

    // Pre-flight: which hosts are checked, with which command.
    let verification = |plan: &JobPlan, id: &str| {
        plan.hosts
            .iter()
            .find(|host| host.id.as_str() == id)
            .unwrap_or_else(|| panic!("{id} is not planned"))
            .verification
            .clone()
            .expect("a file job plans how each upload is checked")
    };
    assert_eq!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Command {
            command: "sha256sum /images/image.bin".into(),
            algorithm: Algorithm::Sha256
        }
    );
    assert_eq!(
        verification(&planned, "Site/off.yaml"),
        UploadVerification::Off
    );
    assert!(matches!(
        verification(&planned, "Site/bare.yaml"),
        UploadVerification::Unavailable { reason } if reason.contains("no checksum command")
    ));
    // Not approved yet: the host would be refused, and so would its check.
    planned.check_platforms(&Approvals::in_memory());
    assert!(matches!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Unavailable { reason } if reason.contains("not approved")
    ));
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(workspace.platform("checked").unwrap())
        .unwrap();
    planned.check_platforms(&approvals);
    assert!(matches!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Command { .. }
    ));

    let report = run_job(&workspace, planned).await;
    let host = |id: &str| {
        report
            .hosts
            .iter()
            .find(|host| host.id.as_str() == id)
            .unwrap()
    };
    let hash = hex(&sha2::Sha256::digest(&bytes));
    assert_eq!(host("Site/good.yaml").state, HostState::Done);
    assert!(
        host("Site/good.yaml").output.contains(&format!(
            "Verified on the device: its SHA-256 checksum {hash}"
        )),
        "{}",
        host("Site/good.yaml").output
    );
    match &host("Site/differs.yaml").state {
        HostState::Failed { reason } => {
            assert!(reason.contains(&hash), "{reason}");
            assert!(reason.contains("is not the file's"), "{reason}");
            assert!(reason.contains("removed from the device"), "{reason}");
        }
        other => panic!("expected failed, got {other:?}"),
    }
    // It never got the file's name (#522).
    assert_eq!(listed(&servers[1].1.path().join("images")), [""; 0]);
    // Off: sent, nothing run, nothing said.
    assert_eq!(host("Site/off.yaml").state, HostState::Done);
    assert!(!host("Site/off.yaml").output.contains("erified"));
    // A device error is not a failure of the upload.
    assert_eq!(host("Site/errors.yaml").state, HostState::Done);
    assert!(
        host("Site/errors.yaml").output.contains(
            "Not verified on the device: the device answered with an error: % Invalid input"
        ),
        "{}",
        host("Site/errors.yaml").output
    );
    assert_eq!(host("Site/bare.yaml").state, HostState::Done);
    assert!(host("Site/bare.yaml")
        .output
        .contains("Not verified on the device: the platform nocheck has no checksum command"));
    // Connections were all closed.
    tokio::time::timeout(WAIT, async {
        while servers
            .iter()
            .any(|(server, _)| server.connections_open() > 0)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a file connection stayed open");
}

#[tokio::test]
async fn a_file_job_with_a_typed_destination_and_an_unapproved_definition_runs_no_check() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("image.bin");
    fs::write(&file, b"configuration\n").unwrap();
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("images")).unwrap();
    server.serve_sftp(folder.path());
    server.serve_checksums(folder.path(), Answer::Correct(Format::Coreutils));
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("Site/typed.yaml", host_file(&server, "checked", "")),
        ],
    );
    let planned = plan(&workspace, "/images", &file);

    // No approval of the workspace's definition.
    let options = JobOptions {
        parallel: planned.default_parallel,
        approvals: Approvals::in_memory(),
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), planned, options).unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("a report") {
                return report;
            }
        }
    })
    .await
    .expect("the job finished");
    let host = &report.hosts[0];
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    assert!(host.output.contains("Not verified"), "{}", host.output);
    assert!(host.output.contains("not approved"), "{}", host.output);
    assert!(folder.path().join("images/image.bin").exists());
    assert!(checks(&server).is_empty(), "{:?}", checks(&server));
}

#[test]
fn a_path_is_left_out_of_the_answer_as_a_whole_word_and_a_device_error_is_not_read() {
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    // A path that is a piece of the hash's line is not cut out of it.
    assert_eq!(
        parse_checksum(&format!("{sha}  /e3b0\n"), Algorithm::Sha256, "e3b0").unwrap(),
        sha
    );
}

/// #359: a download gone on from a part is hashed whole and compared with
/// the device's checksum where the platform has a command: a part whose
/// middle is not the device's (the tail check cannot see it) fails the
/// download, removes the part and leaves no file; an untouched one is
/// verified. A host that asks for checks but has no checksum command says
/// the resumed download was not checked whole.
#[tokio::test]
async fn a_resumed_download_is_compared_whole_with_the_devices_checksum() {
    for (tamper, platform) in [(false, true), (true, true), (false, false)] {
        let remote = TempDir::new().unwrap();
        let bytes: Vec<u8> = (0..8 * 1024 * 1024u32)
            .map(|n| (n * 7 % 251) as u8)
            .collect();
        fs::write(remote.path().join("big.bin"), &bytes).unwrap();
        let eos = built_in("eos");
        let check = UploadCheck::of(platform.then_some(&eos), true);
        let (server, browsers, id, _events) =
            connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
        let local = TempDir::new().unwrap();
        server.sftp_quirks().hold_from(2 * 1024 * 1024);
        let (added, _watch) = browsers
            .download(id, "/", vec!["big.bin".into()], local.path(), &[])
            .unwrap()
            .pop()
            .unwrap();
        let part = local.path().join(".big.bin.part");
        tokio::time::timeout(WAIT, async {
            while fs::metadata(&part).map(|m| m.len()).unwrap_or(0) < 1024 * 1024 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("part of the file arrives");
        browsers.cancel_transfer(added.id);
        server.sftp_quirks().release();
        tokio::time::sleep(Duration::from_millis(500)).await;
        if tamper {
            let mut held = fs::read(&part).unwrap();
            held[1000] ^= 0xff;
            fs::write(&part, &held).unwrap();
        }

        let (_, watch) = browsers.resume(added.id).unwrap();
        let target = local.path().join("big.bin");
        match (tamper, last(watch).await) {
            (false, TransferState::Done { verification, .. }) if platform => {
                assert!(
                    matches!(verification, Verification::Verified { .. }),
                    "{verification:?}"
                );
                assert_eq!(fs::read(&target).unwrap(), bytes);
            }
            (false, TransferState::Done { verification, .. }) => {
                match &verification {
                    Verification::NotVerified { reason } => {
                        assert!(reason.contains("not checked whole"), "{reason}")
                    }
                    other => panic!("{other:?}"),
                }
                assert_eq!(fs::read(&target).unwrap(), bytes);
            }
            (
                true,
                TransferState::Failed {
                    checksum, partial, ..
                },
            ) => {
                assert!(checksum.is_some(), "the two checksums are shown");
                assert!(partial.contains("removed"), "{partial}");
                assert!(!target.exists());
                assert!(!part.exists());
            }
            (_, other) => panic!("tamper {tamper}: {other:?}"),
        }
    }
}

/// The definition's approval taken back (#211): a Files tab opened before
/// runs its command no more, and says why.
#[tokio::test]
async fn an_open_files_tab_runs_no_check_once_the_definition_is_taken_back() {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("on.yaml", "address: 10.0.0.4\nplatform: checked\n".into()),
        ],
    );
    let approvals = Approvals::in_memory();
    let definition = workspace.platform("checked").unwrap();
    approvals.approve_platform(definition).unwrap();
    let check = workspace.upload_check(&HostId::new("on.yaml"), &approvals);
    let remote = TempDir::new().unwrap();
    let answer = Answer::Correct(Format::Coreutils);
    let (server, browsers, id, _events) = connected(remote.path(), answer, check).await;
    let verification = |state| match state {
        TransferState::Done { verification, .. } => verification,
        other => panic!("expected the upload done, got {other:?}"),
    };
    assert!(matches!(
        verification(upload(&browsers, id, "a.bin", BYTES).await),
        Verification::Verified { .. }
    ));
    let before = checks(&server);

    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &X11Approvals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept.take_back_all().taken, 1);
    match verification(upload(&browsers, id, "b.bin", BYTES).await) {
        Verification::NotVerified { reason } => {
            assert!(
                reason.contains("checked") && reason.contains("not approved"),
                "{reason}"
            );
        }
        other => panic!("expected no check, got {other:?}"),
    }
    assert_eq!(checks(&server), before);
}

/// #522: a file job run again after a checksum failed. On a device that
/// renames, the damaged copy is gone and the file is sent again; on one that
/// can only write to the file's own name it is there with the right size,
/// and never counts as done: not when its checksum can be asked, and not
/// when it cannot.
#[tokio::test]
async fn a_file_job_run_again_never_counts_a_damaged_file_as_done() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let bytes = b"configuration\n".repeat(1000);
    let file = local.path().join("image.bin");
    fs::write(&file, &bytes).unwrap();
    let mut servers = Vec::new();
    for renames in [true, false] {
        let server = TestSshServer::start().await;
        let folder = TempDir::new().unwrap();
        fs::create_dir(folder.path().join("images")).unwrap();
        server.serve_sftp(folder.path());
        server.serve_checksums(folder.path(), Answer::Wrong(Format::Coreutils));
        if !renames {
            server.sftp_quirks().refuse_rename();
        }
        servers.push((server, folder));
    }
    let files = |extra: &str| {
        vec![
            ("_platforms.yaml", PLATFORMS.to_string()),
            (
                "Site/renames.yaml",
                host_file(&servers[0].0, "checked", extra),
            ),
            (
                "Site/direct.yaml",
                host_file(&servers[1].0, "checked", extra),
            ),
        ]
    };
    let workspace = make_workspace(&temp, &files(""));
    let unchecked_folder = TempDir::new().unwrap();
    let unchecked = make_workspace(&unchecked_folder, &files("verify_uploads: off\n"));
    let run = |workspace, overwrite| run_job(workspace, plan_with(workspace, "", &file, overwrite));
    let state = |report: &JobReport, id: &str| {
        let host = report.hosts.iter().find(|host| host.id.as_str() == id);
        host.unwrap().state.clone()
    };
    let reason = |report: &JobReport, id: &str| match state(report, id) {
        HostState::Failed { reason } => reason,
        other => panic!("{id}: expected failed, got {other:?}"),
    };
    let image = |at: usize| servers[at].1.path().join("images/image.bin");

    for _ in 0..3 {
        let report = run(&workspace, false).await;
        let renames = reason(&report, "Site/renames.yaml");
        assert!(
            renames.contains("did not arrive as it was sent"),
            "{renames}"
        );
        assert!(!image(0).exists());
        assert!(reason(&report, "Site/direct.yaml").contains("SHA-256"));
        assert!(image(1).exists());
    }
    let direct = reason(&run(&workspace, false).await, "Site/direct.yaml");
    assert!(direct.contains("is not the file to send"), "{direct}");
    assert!(direct.contains("tick overwrite"), "{direct}");

    // Its checksum cannot be asked: what is known of it still counts.
    servers[1]
        .0
        .serve_checksums(servers[1].1.path(), Answer::Text("% Invalid input".into()));
    let direct = reason(&run(&workspace, false).await, "Site/direct.yaml");
    assert!(
        direct.contains("last upload failed its checksum"),
        "{direct}"
    );
    assert!(direct.contains("% Invalid input"), "{direct}");
    let direct = reason(&run(&unchecked, false).await, "Site/direct.yaml");
    assert!(
        direct.contains("last upload failed its checksum"),
        "{direct}"
    );

    // Found to be the file after all, or sent again: done, and forgotten.
    fs::remove_file(image(0)).unwrap();
    for (server, folder) in &servers {
        server.serve_checksums(folder.path(), Answer::Correct(Format::Coreutils));
    }
    let report = run(&workspace, false).await;
    assert_eq!(state(&report, "Site/renames.yaml"), HostState::Done);
    assert_eq!(state(&report, "Site/direct.yaml"), HostState::AlreadyThere);
    let report = run(&unchecked, false).await;
    assert_eq!(state(&report, "Site/direct.yaml"), HostState::AlreadyThere);

    // Another file of the same size is not the file.
    fs::write(image(0), vec![b'x'; bytes.len()]).unwrap();
    let other = reason(&run(&workspace, false).await, "Site/renames.yaml");
    assert!(other.contains("is not the file to send"), "{other}");
    assert_eq!(fs::read(image(0)).unwrap(), vec![b'x'; bytes.len()]);
    let report = run(&workspace, true).await;
    assert_eq!(state(&report, "Site/renames.yaml"), HostState::Done);
    assert_eq!(fs::read(image(0)).unwrap(), bytes);
}

/// #522: a file already there says in the host's output whether it was
/// checked, and why not.
#[tokio::test]
async fn a_file_already_there_says_whether_it_was_verified() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("image.bin");
    fs::write(&file, BYTES).unwrap();
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("images")).unwrap();
    fs::write(folder.path().join("images/image.bin"), BYTES).unwrap();
    server.serve_sftp(folder.path());
    server.serve_checksums(folder.path(), Answer::Correct(Format::Coreutils));
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("Site/checked.yaml", host_file(&server, "checked", "")),
            ("Site/bare.yaml", host_file(&server, "nocheck", "")),
            (
                "Site/off.yaml",
                host_file(&server, "checked", "verify_uploads: off\n"),
            ),
        ],
    );
    let report = run_job(&workspace, plan_with(&workspace, "", &file, false)).await;
    let not_verified = format!(
        "same size ({} bytes), not verified. Nothing sent.",
        BYTES.len()
    );
    for (id, expected) in [
        (
            "Site/checked.yaml",
            vec!["nothing sent", "Verified on the device: its SHA-256"],
        ),
        (
            "Site/bare.yaml",
            vec![&not_verified, "nocheck has no checksum command"],
        ),
        (
            "Site/off.yaml",
            vec![&not_verified, "checking uploads is off"],
        ),
    ] {
        let host = report.hosts.iter().find(|h| h.id.as_str() == id).unwrap();
        assert_eq!(host.state, HostState::AlreadyThere, "{id}: {}", host.output);
        for words in expected {
            assert!(host.output.contains(words), "{id}: {}", host.output);
        }
    }
}
