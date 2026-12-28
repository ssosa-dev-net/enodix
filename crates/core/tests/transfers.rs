//! The transfer engine against the test SSH server: files up and down over
//! SFTP and SCP byte for byte, the waiting list per host, progress, cancel
//! and partial files, hashes, the size check, "is it there", the stall
//! rule, a lost connection, and SCP's connection per transfer.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enodix_core::files::{
    Done, FileConnection, Files, Hashes, Link, Lost, Outcome, Partial, Placed, Presence,
    ResumeError, ResumeKind, SizeCheck, Status, Transfer, TransferError, TransferId, TransferWatch,
    Transfers,
};
use enodix_core::session::{Keepalive, SshTarget};
use sha2::Digest;
use support::links::{is_link, link_chain, linked};
use support::scp::ScpQuirk;
use support::sftp::SftpQuirks;
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

const HOST: &str = "router1";
const MIB: usize = 1024 * 1024;

/// A server serving a new temporary folder over SFTP.
async fn sftp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    (server, folder)
}

/// A server serving a new temporary folder over SCP only.
async fn scp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_scp(folder.path());
    (server, folder)
}

async fn files_at(target: SshTarget) -> Files {
    FileConnection::open_unattended(target, known_hosts())
        .await
        .unwrap()
        .start_files(None)
        .await
        .unwrap()
}

/// An engine with [`HOST`] linked to `target`'s files.
async fn engine_at(target: SshTarget) -> Transfers {
    let transfers = Transfers::new();
    transfers.connect(HOST, Link::from(files_at(target).await));
    transfers
}

async fn engine(server: &TestSshServer) -> Transfers {
    engine_at(server.target()).await
}

/// `server`'s target with a short connect timeout, so that the stall limit
/// (three connect timeouts) is short.
fn impatient(server: &TestSshServer) -> SshTarget {
    let mut target = server.target();
    target.connect_timeout = Duration::from_secs(1);
    // The test server stops answering keepalives with everything else when
    // it holds a request: with the default (one a second) the connection
    // would be found lost just before the stall rule fires.
    target.keepalive = Keepalive::Every(Duration::from_secs(30));
    target
}

/// Bytes that do not repeat in short runs.
fn content(size: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// A local file holding `bytes`.
fn local_file(folder: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// How the transfer ended. Some take ten seconds by themselves (a slow link
/// played, a stall waited for), so the limit is far above that.
async fn outcome(watch: TransferWatch) -> Outcome {
    tokio::time::timeout(WAIT * 6, watch.outcome())
        .await
        .expect("the transfer did not end")
}

fn done(outcome: Outcome) -> Done {
    match outcome {
        Outcome::Done(done) => done,
        other => panic!("not done: {other:?}"),
    }
}

/// Waits until the transfer has moved at least one byte.
async fn moving(watch: &mut TransferWatch) {
    let waited = tokio::time::timeout(WAIT, async {
        loop {
            if let Status::Running { done, .. } = watch.status() {
                if done > 0 {
                    return;
                }
            }
            if watch.changed().await.is_none() {
                panic!("ended before moving: {:?}", watch.status());
            }
        }
    })
    .await;
    assert!(waited.is_ok(), "never moved: {:?}", watch.status());
}

async fn until(what: &str, check: impl Fn() -> bool) {
    let waited = tokio::time::timeout(WAIT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "{what}");
}

fn hashes_of(bytes: &[u8]) -> Hashes {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect();
    Hashes {
        md5: hex(&md5::compute(bytes).0),
        sha256: hex(&sha2::Sha256::digest(bytes)),
    }
}

fn exists(folder: &TempDir, name: &str) -> bool {
    folder.path().join(name).exists()
}

/// How many entries of `folder` are hidden files (the temporary names an
/// upload is written under).
fn leftovers(folder: &TempDir) -> usize {
    fs::read_dir(folder.path())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with('.')
        })
        .count()
}

#[tokio::test]
async fn a_file_goes_up_and_comes_back_byte_for_byte_over_sftp() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(6 * MIB + 17);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let sent = done(outcome(watch).await);
    assert_eq!(sent.bytes, bytes.len() as u64);
    assert_eq!(sent.size, SizeCheck::Checked);
    assert_eq!(sent.hashes, Some(hashes_of(&bytes)));
    assert!(fs::read(remote.path().join("image.bin")).unwrap() == bytes);

    let back = local.path().join("back.bin");
    let (_, watch) = transfers.add(HOST, Transfer::download("/image.bin", &back));
    let fetched = done(outcome(watch).await);
    assert_eq!(fetched.bytes, bytes.len() as u64);
    assert_eq!(fetched.size, SizeCheck::Checked);
    assert_eq!(fetched.hashes, None);
    assert!(fs::read(&back).unwrap() == bytes);
}

#[tokio::test]
async fn a_file_goes_up_and_comes_back_byte_for_byte_over_scp() {
    let (server, remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(6 * MIB + 17);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "flash:image.bin"));
    let sent = done(outcome(watch).await);
    assert_eq!(sent.bytes, bytes.len() as u64);
    assert_eq!(sent.size, SizeCheck::NotChecked, "SCP cannot check");
    assert_eq!(
        sent.size.to_string(),
        "the size the device wrote could not be checked"
    );
    assert_eq!(sent.hashes, Some(hashes_of(&bytes)));
    assert!(fs::read(remote.path().join("image.bin")).unwrap() == bytes);

    let back = local.path().join("back.bin");
    let (_, watch) = transfers.add(HOST, Transfer::download("flash:image.bin", &back));
    let fetched = done(outcome(watch).await);
    assert_eq!(fetched.size, SizeCheck::Checked, "against the header");
    assert!(fs::read(&back).unwrap() == bytes);
}

#[tokio::test]
async fn an_upload_gives_the_local_files_md5_and_sha256() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "abc.txt", b"abc");
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/abc.txt"));
    let hashes = done(outcome(watch).await).hashes.unwrap();
    assert_eq!(hashes.md5, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        hashes.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[tokio::test]
async fn transfers_for_one_host_run_one_after_the_other_in_order() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(8 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;
    // These tests are about one transfer after another (#167).
    transfers.set_parallel(HOST, 1);
    server.sftp_quirks().hold_from(MIB as u64);

    let (first, mut first_watch) = transfers.add(HOST, Transfer::upload(&path, "/a.bin"));
    let (second, second_watch) = transfers.add(HOST, Transfer::upload(&path, "/b.bin"));
    let (third, mut third_watch) = transfers.add(HOST, Transfer::upload(&path, "/c.bin"));
    moving(&mut first_watch).await;
    assert_eq!(transfers.running(HOST), Some(first));
    assert_eq!(transfers.waiting(HOST), vec![second, third]);
    assert_eq!(second_watch.status(), Status::Waiting);

    // A waiting one is removed.
    assert!(transfers.cancel(second));
    assert_eq!(transfers.waiting(HOST), vec![third]);
    assert_eq!(
        outcome(second_watch).await,
        Outcome::Cancelled {
            partial: Partial::Nothing
        }
    );

    server.sftp_quirks().release();
    // The third starts only once the first has ended.
    while third_watch.status() == Status::Waiting {
        third_watch.changed().await.unwrap();
    }
    assert!(matches!(
        first_watch.status(),
        Status::Finished(Outcome::Done(_))
    ));
    done(outcome(first_watch).await);
    done(outcome(third_watch).await);
    assert!(exists(&remote, "a.bin") && exists(&remote, "c.bin"));
    assert!(!exists(&remote, "b.bin"), "the removed one never ran");
    assert_eq!(transfers.running(HOST), None);
}

#[tokio::test]
async fn transfers_for_two_hosts_run_at_the_same_time() {
    let (first, _first_folder) = sftp_server().await;
    let (second, _second_folder) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = Transfers::new();
    transfers.connect("r1", Link::from(files_at(first.target()).await));
    transfers.connect("r2", Link::from(files_at(second.target()).await));
    first.sftp_quirks().hold_from(MIB as u64);
    second.sftp_quirks().hold_from(MIB as u64);

    let (_, mut one) = transfers.add("r1", Transfer::upload(&path, "/image.bin"));
    let (_, mut two) = transfers.add("r2", Transfer::upload(&path, "/image.bin"));
    moving(&mut one).await;
    moving(&mut two).await;
    assert!(matches!(one.status(), Status::Running { .. }));
    assert!(matches!(two.status(), Status::Running { .. }));

    first.sftp_quirks().release();
    second.sftp_quirks().release();
    done(outcome(one).await);
    done(outcome(two).await);
}

#[tokio::test]
async fn progress_arrives_while_a_transfer_runs_and_ends_with_its_outcome() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let size = 8 * MIB as u64;
    let path = local_file(&local, "image.bin", &content(size as usize));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (_, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    moving(&mut watch).await;
    let Status::Running {
        done: so_far,
        total,
    } = watch.status()
    else {
        unreachable!()
    };
    assert_eq!(total, Some(size));
    assert!(so_far < size, "held part way: {so_far}");

    server.sftp_quirks().release();
    let mut last = watch.status();
    let mut before = so_far;
    while let Some(status) = tokio::time::timeout(WAIT, watch.changed()).await.unwrap() {
        if let Status::Running { done, .. } = status {
            assert!(done >= before, "progress went back");
            before = done;
        }
        last = status;
    }
    match last {
        Status::Finished(Outcome::Done(done)) => assert_eq!(done.bytes, size),
        other => panic!("ended with {other:?}"),
    }
}

#[tokio::test]
async fn a_caller_that_never_reads_the_progress_does_not_hold_transfers_up() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(3 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;

    let watches: Vec<TransferWatch> = ["/a.bin", "/b.bin", "/c.bin"]
        .into_iter()
        .map(|remote| transfers.add(HOST, Transfer::upload(&path, remote)).1)
        .collect();
    until("the transfers ended", || {
        transfers.running(HOST).is_none() && transfers.waiting(HOST).is_empty()
    })
    .await;
    for watch in watches {
        assert!(matches!(watch.status(), Status::Finished(Outcome::Done(_))));
    }
    for name in ["a.bin", "b.bin", "c.bin"] {
        assert!(fs::read(remote.path().join(name)).unwrap() == bytes);
    }
}

#[tokio::test]
async fn cancelling_the_running_sftp_upload_removes_its_remote_file() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    moving(&mut watch).await;
    assert!(!exists(&remote, "image.bin"), "not at its name until whole");
    assert_eq!(leftovers(&remote), 1, "written under a temporary name");
    assert!(transfers.cancel(id));
    server.sftp_quirks().release();

    let partial = Partial::RemovedFromDevice;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert!(!exists(&remote, "image.bin"));
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn when_the_device_refuses_the_remove_the_outcome_says_the_file_remains() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);
    server.sftp_quirks().refuse_remove();

    let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    moving(&mut watch).await;
    transfers.cancel(id);
    server.sftp_quirks().release();

    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    assert!(
        matches!(partial, Partial::RemainsOnDevice { .. }),
        "{partial:?}"
    );
    // It names the temporary file that remains, not the target.
    let text = partial.to_string();
    assert!(
        text.starts_with(
            "a partial file remains on the device; it could not be removed \
             (permission denied: /.image.bin.part-"
        ),
        "{text}"
    );
    assert!(!exists(&remote, "image.bin"));
    assert_eq!(leftovers(&remote), 1);
}

#[tokio::test]
async fn a_cancelled_scp_upload_says_a_partial_file_may_remain() {
    let (server, _remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(4 * MIB));
    let transfers = engine(&server).await;

    let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, "flash:image.bin"));
    moving(&mut watch).await;
    transfers.cancel(id);

    let partial = outcome(watch).await;
    assert_eq!(
        partial,
        Outcome::Cancelled {
            partial: Partial::MayRemainOnDevice
        }
    );
    let Outcome::Cancelled { partial } = partial else {
        unreachable!()
    };
    assert_eq!(
        partial.to_string(),
        "a partial file may remain on the device (SCP cannot remove it)"
    );
}

#[tokio::test]
async fn a_cancelled_sftp_download_leaves_no_local_file() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), content(8 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (id, mut watch) = transfers.add(HOST, Transfer::download("/image.bin", &target));
    moving(&mut watch).await;
    assert!(!target.exists(), "not at its name until whole");
    assert!(local.path().join(".image.bin.part").exists());
    transfers.cancel(id);

    let partial = Partial::RemovedLocally;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert!(!target.exists());
    assert!(!local.path().join(".image.bin.part").exists());
    server.sftp_quirks().release();
}

#[tokio::test]
async fn a_cancelled_scp_download_leaves_no_local_file() {
    let (server, remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    fs::write(remote.path().join("image.bin"), content(4 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;

    let (id, mut watch) = transfers.add(HOST, Transfer::download("flash:image.bin", &target));
    moving(&mut watch).await;
    let Status::Running { total, .. } = watch.status() else {
        unreachable!()
    };
    assert_eq!(total, Some(4 * MIB as u64), "the header's size");
    transfers.cancel(id);

    let partial = Partial::RemovedLocally;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert!(!target.exists());
}

#[tokio::test]
async fn a_remote_file_shorter_than_the_local_one_fails_the_sftp_upload() {
    let (server, remote) = sftp_server().await;
    server.sftp_quirks().keep_at_most(100_000);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(300_000));
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert_eq!(
        error,
        TransferError::SizeOnDevice {
            sent: 300_000,
            found: 100_000
        }
    );
    assert_eq!(
        error.to_string(),
        "the device holds 100000 bytes of the 300000 sent"
    );
    assert_eq!(partial, Partial::RemovedFromDevice);
    assert!(!exists(&remote, "image.bin"));
}

#[tokio::test]
async fn is_it_there_answers_with_the_size_or_absent_over_sftp_and_cannot_tell_over_scp() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"twelve bytes").unwrap();
    let files = files_at(server.target()).await;
    assert_eq!(
        files.presence("/image.bin").await.unwrap(),
        Presence::Exists { size: Some(12) }
    );
    assert_eq!(
        files.presence("/missing.bin").await.unwrap(),
        Presence::Absent
    );
    let link = Link::from(files);
    assert_eq!(
        link.presence("/image.bin").await.unwrap(),
        Presence::Exists { size: Some(12) }
    );

    let (scp, _scp_folder) = scp_server().await;
    let files = files_at(scp.target()).await;
    assert_eq!(
        files.presence("flash:image.bin").await.unwrap(),
        Presence::CannotTell
    );
    assert_eq!(
        Link::from(files).presence("flash:x").await.unwrap(),
        Presence::CannotTell
    );
}

/// A transfer against a server that stops answering: it fails as stalled
/// after three connect timeouts (one second each here).
async fn stalls(transfers: &Transfers, transfer: Transfer) -> (TransferError, Partial) {
    let started = Instant::now();
    let (_, watch) = transfers.add(HOST, transfer);
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    let limit = Duration::from_secs(3);
    assert_eq!(error, TransferError::Stalled { after: limit });
    assert!(started.elapsed() >= limit, "after {:?}", started.elapsed());
    assert_eq!(
        error.to_string(),
        "no byte moved for 3 s: the device stopped answering"
    );
    (error, partial)
}

#[tokio::test]
async fn an_sftp_upload_that_stops_moving_fails_after_the_stall_time() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine_at(impatient(&server)).await;
    server.sftp_quirks().hold_from(MIB as u64);

    stalls(&transfers, Transfer::upload(&path, "/image.bin")).await;
}

#[tokio::test]
async fn an_sftp_download_that_stops_moving_fails_after_the_stall_time() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), content(8 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine_at(impatient(&server)).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (_, partial) = stalls(&transfers, Transfer::download("/image.bin", &target)).await;
    assert_eq!(partial, Partial::RemovedLocally);
    assert!(!target.exists());
}

#[tokio::test]
async fn an_scp_fetch_that_stops_moving_fails_after_the_stall_time() {
    let (server, remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    fs::write(remote.path().join("image.bin"), content(4 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine_at(impatient(&server)).await;

    let (_, partial) = stalls(&transfers, Transfer::download("flash:image.bin", &target)).await;
    assert_eq!(partial, Partial::RemovedLocally);
}

#[tokio::test]
async fn a_cut_connection_fails_the_running_transfer_at_once_and_the_rest_wait() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    // These tests are about one transfer after another (#167).
    transfers.set_parallel(HOST, 1);
    server.sftp_quirks().hold_from(MIB as u64);

    let (_, mut first) = transfers.add(HOST, Transfer::upload(&path, "/a.bin"));
    let (second, second_watch) = transfers.add(HOST, Transfer::upload(&path, "/b.bin"));
    moving(&mut first).await;
    let cut = Instant::now();
    server.sever_connections();

    let Outcome::Failed { error, partial } = outcome(first).await else {
        panic!("not failed")
    };
    assert!(
        cut.elapsed() < Duration::from_secs(5),
        "after {:?}",
        cut.elapsed()
    );
    assert!(matches!(error, TransferError::Lost(_)), "{error:?}");
    assert!(
        error.to_string().starts_with("the connection was lost: "),
        "{error}"
    );
    assert!(
        matches!(partial, Partial::RemainsOnDevice { .. }),
        "{partial:?}"
    );

    // The second waits for a new link.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(second_watch.status(), Status::Waiting);
    assert_eq!(transfers.waiting(HOST), vec![second]);
    assert!(!transfers.is_connected(HOST));

    server.sftp_quirks().release();
    transfers.connect(HOST, Link::from(files_at(server.target()).await));
    assert!(transfers.is_connected(HOST));
    done(outcome(second_watch).await);
    assert!(exists(&remote, "b.bin"));
}

#[tokio::test]
async fn over_scp_each_transfer_makes_its_own_connection() {
    let (server, remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(MIB));
    let transfers = engine(&server).await;
    let before = server.logins();

    let (_, first) = transfers.add(HOST, Transfer::upload(&path, "flash:a.bin"));
    let (_, second) = transfers.add(HOST, Transfer::upload(&path, "flash:b.bin"));
    done(outcome(first).await);
    done(outcome(second).await);
    assert_eq!(server.logins() - before, 2);
    assert!(exists(&remote, "a.bin") && exists(&remote, "b.bin"));
    until("the connections closed", || server.connections_alive() == 0).await;
}

#[tokio::test]
async fn over_sftp_queued_transfers_share_the_open_connection() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(MIB));
    let transfers = engine(&server).await;
    let before = server.logins();

    let (_, first) = transfers.add(HOST, Transfer::upload(&path, "/a.bin"));
    let (_, second) = transfers.add(HOST, Transfer::upload(&path, "/b.bin"));
    done(outcome(first).await);
    done(outcome(second).await);
    assert_eq!(server.logins(), before, "no new login");
    assert_eq!(server.connections_alive(), 1);
}

#[tokio::test]
async fn transfers_wait_until_the_host_has_a_link() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", b"hello");
    let transfers = Transfers::new();

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/hello.txt"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(watch.status(), Status::Waiting);
    assert!(!transfers.is_connected(HOST));

    transfers.connect(HOST, Link::from(files_at(server.target()).await));
    done(outcome(watch).await);
    assert_eq!(fs::read(remote.path().join("hello.txt")).unwrap(), b"hello");
}

#[tokio::test]
async fn a_missing_local_file_fails_the_upload_and_leaves_nothing() {
    let (server, remote) = sftp_server().await;
    let missing: &Path = Path::new("no such folder/image.bin");
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(missing, "/image.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(matches!(error, TransferError::Local(_)), "{error:?}");
    assert!(error.to_string().starts_with("could not open "), "{error}");
    assert_eq!(partial, Partial::Nothing);
    assert!(!exists(&remote, "image.bin"));
}

#[tokio::test]
async fn closing_a_host_cancels_its_running_and_waiting_transfers() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    // These tests are about one transfer after another (#167).
    transfers.set_parallel(HOST, 1);
    server.sftp_quirks().hold_from(MIB as u64);

    let (_, mut first) = transfers.add(HOST, Transfer::upload(&path, "/a.bin"));
    let (_, second) = transfers.add(HOST, Transfer::upload(&path, "/b.bin"));
    moving(&mut first).await;
    transfers.close(HOST);
    server.sftp_quirks().release();

    let removed = Partial::RemovedFromDevice;
    assert_eq!(
        outcome(first).await,
        Outcome::Cancelled { partial: removed }
    );
    let nothing = Partial::Nothing;
    assert_eq!(
        outcome(second).await,
        Outcome::Cancelled { partial: nothing }
    );
    assert!(!transfers.is_connected(HOST));
    assert!(!exists(&remote, "a.bin") && !exists(&remote, "b.bin"));
}

#[tokio::test]
async fn a_refused_scp_fetch_leaves_an_existing_local_file_as_it_was() {
    let (server, _remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let kept = local_file(&local, "image.bin", b"the user's own file");
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::download("flash:missing.bin", &kept));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(matches!(error, TransferError::Scp(_)), "{error:?}");
    assert_eq!(partial, Partial::Nothing);
    assert_eq!(fs::read(&kept).unwrap(), b"the user's own file");
}

#[tokio::test]
async fn an_empty_file_comes_down_over_scp() {
    let (server, remote) = scp_server().await;
    fs::write(remote.path().join("empty.txt"), b"").unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("empty.txt");
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::download("flash:empty.txt", &target));
    assert_eq!(done(outcome(watch).await).bytes, 0);
    assert_eq!(fs::read(&target).unwrap(), b"");
}

#[tokio::test]
async fn an_scp_upload_that_stops_moving_fails_after_the_stall_time() {
    let (server, _remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(4 * MIB));
    let transfers = engine_at(impatient(&server)).await;

    // The test server's SCP, reading nothing, blocks its whole connection
    // (a channel nobody reads), so its keepalives stop too: the connection
    // is found not answering at the same moment as the stall.
    let started = Instant::now();
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "flash:image.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(
        matches!(
            error,
            TransferError::Stalled { .. } | TransferError::Lost(Lost::NotAnswering)
        ),
        "{error:?}"
    );
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert_eq!(partial, Partial::MayRemainOnDevice);
}

/// A caller's own way of connecting for SCP whose connection fails.
struct Refusing;

impl enodix_core::files::Connect for Refusing {
    fn connect(&self) -> enodix_core::files::Connecting<'_> {
        Box::pin(async { Err("the login was cancelled".to_owned().into()) })
    }
}

/// A caller's own way of connecting for SCP whose user says no to the
/// first question, then connects unattended.
struct DecliningOnce {
    declined: std::sync::atomic::AtomicBool,
    target: SshTarget,
}

impl enodix_core::files::Connect for DecliningOnce {
    fn connect(&self) -> enodix_core::files::Connecting<'_> {
        Box::pin(async move {
            if !self
                .declined
                .swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(enodix_core::files::ConnectFailure::Declined(
                    "the login was cancelled".into(),
                ));
            }
            enodix_core::files::FileConnection::open_unattended(
                self.target.clone(),
                support::known_hosts(),
            )
            .await
            .map_err(|error| error.to_string().into())
        })
    }
}

#[tokio::test]
async fn a_declined_scp_connection_fails_that_transfer_alone_and_the_next_one_connects() {
    let (server, remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "hello.txt", b"hello");
    let transfers = Transfers::new();
    transfers.connect(
        HOST,
        Link::scp(DecliningOnce {
            declined: Default::default(),
            target: server.target(),
        }),
    );

    let (_, first) = transfers.add(HOST, Transfer::upload(&path, "flash:a.txt"));
    let (_, second) = transfers.add(HOST, Transfer::upload(&path, "flash:b.txt"));
    let Outcome::Failed { error, partial } = outcome(first).await else {
        panic!("not failed")
    };
    assert_eq!(
        error,
        TransferError::Declined("the login was cancelled".into())
    );
    assert_eq!(error.to_string(), "the login was cancelled");
    assert_eq!(partial, Partial::Nothing);
    done(outcome(second).await);
    assert!(transfers.is_connected(HOST));
    assert!(exists(&remote, "b.txt"));
    assert!(!exists(&remote, "a.txt"));
}

#[tokio::test]
async fn a_failed_scp_connection_fails_the_transfer_and_the_rest_wait() {
    let (server, remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "hello.txt", b"hello");
    let transfers = Transfers::new();
    transfers.connect(HOST, Link::scp(Refusing));

    let (_, first) = transfers.add(HOST, Transfer::upload(&path, "flash:a.txt"));
    let (second, second_watch) = transfers.add(HOST, Transfer::upload(&path, "flash:b.txt"));
    let Outcome::Failed { error, partial } = outcome(first).await else {
        panic!("not failed")
    };
    assert_eq!(
        error.to_string(),
        "could not connect for the transfer: the login was cancelled"
    );
    assert_eq!(partial, Partial::Nothing);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(transfers.waiting(HOST), vec![second]);
    assert!(!transfers.is_connected(HOST));

    transfers.connect(HOST, Link::from(files_at(server.target()).await));
    done(outcome(second_watch).await);
    assert!(exists(&remote, "b.txt"));
}

// --- A failed overwrite keeps the file that was there (#168) ----------------

#[tokio::test]
async fn a_cancelled_sftp_upload_over_a_file_leaves_that_file_as_it_was() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    moving(&mut watch).await;
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        b"the old image"
    );
    transfers.cancel(id);
    server.sftp_quirks().release();

    let partial = Partial::RemovedFromDevice;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        b"the old image"
    );
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn a_failed_sftp_upload_over_a_file_leaves_that_file_as_it_was() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    server.sftp_quirks().keep_at_most(100_000);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(300_000));
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(
        matches!(error, TransferError::SizeOnDevice { .. }),
        "{error:?}"
    );
    assert_eq!(partial, Partial::RemovedFromDevice);
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        b"the old image"
    );
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn an_sftp_upload_over_a_file_replaces_it_and_leaves_nothing_behind() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let transfers = engine(&server).await;

    // Nothing there; a file there (the device does not rename over it, so
    // the old file is moved aside, never deleted first); a device that
    // renames over a file.
    for (round, replaces) in [(0, false), (1, false), (2, true)] {
        if replaces {
            server.sftp_quirks().rename_replaces();
        }
        let new = content(300_000 + round);
        let path = local_file(&local, "image.bin", &new);
        let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
        let finished = done(outcome(watch).await);
        assert_eq!(finished.placed, Placed::Renamed, "round {round}");
        assert_eq!(finished.placed.note(), None);
        assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), new);
        assert_eq!(leftovers(&remote), 0, "round {round}");
    }
}

/// The upload to `/logs` failed because a folder has that name, which is
/// where it was with what it held, and nothing else is on the device.
fn stopped_at_the_folder(outcome: Outcome, remote: &TempDir) {
    let Outcome::Failed { error, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        error,
        TransferError::FolderThere {
            path: "/logs".into()
        }
    );
    assert!(
        error
            .to_string()
            .contains("a folder with that name is there"),
        "{error}"
    );
    assert_eq!(
        fs::read(remote.path().join("logs/today.txt")).unwrap(),
        b"log"
    );
    assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn an_upload_to_a_folders_name_says_so_and_the_folder_stays() {
    // A device as OpenSSH's; one that renames over a file; one that does not
    // rename; one that does not say what is a folder.
    let quirks: [fn(&SftpQuirks); 4] = [
        |_| {},
        SftpQuirks::rename_replaces,
        SftpQuirks::refuse_rename,
        SftpQuirks::stat_without_type,
    ];
    for quirk in quirks {
        let (server, remote) = sftp_server().await;
        fs::create_dir(remote.path().join("logs")).unwrap();
        fs::write(remote.path().join("logs/today.txt"), b"log").unwrap();
        quirk(server.sftp_quirks());
        let local = TempDir::new().unwrap();
        let path = local_file(&local, "logs", &content(300_000));
        let transfers = engine(&server).await;
        let upload = Transfer::upload(&path, "/logs").keep_part(true);
        let (_, watch) = transfers.add(HOST, upload);
        stopped_at_the_folder(outcome(watch).await, &remote);
    }
}

#[tokio::test]
async fn a_folder_that_came_during_the_upload_stays() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "logs", &content(4 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);
    let (_, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/logs"));
    moving(&mut watch).await;
    fs::create_dir(remote.path().join("logs")).unwrap();
    fs::write(remote.path().join("logs/today.txt"), b"log").unwrap();
    server.sftp_quirks().release();
    stopped_at_the_folder(outcome(watch).await, &remote);
}

#[tokio::test]
async fn a_file_is_still_replaced_on_a_device_that_does_not_say_what_is_a_folder() {
    let (result, files) = overwrite_with(SftpQuirks::stat_without_type).await;
    assert_eq!(done(result).placed, Placed::Renamed);
    assert_eq!(files, [("image.bin".to_owned(), content(300_000))]);
}

#[cfg(unix)]
#[tokio::test]
async fn an_upload_to_the_name_of_a_link_to_a_folder_leaves_the_link() {
    for follows in [true, false] {
        folder_behind_a_link_stays(follows).await;
    }
}

#[cfg(unix)]
async fn folder_behind_a_link_stays(follows: bool) {
    let (server, remote) = sftp_server().await;
    if !follows {
        server.sftp_quirks().realpath_keeps_links();
    }
    fs::create_dir(remote.path().join("disk")).unwrap();
    std::os::unix::fs::symlink("disk", remote.path().join("logs")).unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "logs", &content(300_000));
    let transfers = engine(&server).await;
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/logs"));
    let result = outcome(watch).await;
    assert!(
        matches!(
            &result,
            Outcome::Failed {
                error: TransferError::FolderThere { path },
                partial: Partial::Nothing
            } if path == "/logs"
        ),
        "{result:?}"
    );
    assert_eq!(
        fs::read_link(remote.path().join("logs")).unwrap(),
        Path::new("disk")
    );
}

/// Every name in `folder`, sorted.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// That `remote`, a [`link_chain`], still has both links, and beside them
/// only the file they lead to, holding `bytes`.
fn both_links_stay(remote: &TempDir, bytes: &[u8]) {
    let etc = remote.path().join("etc");
    assert!(is_link(&remote.path().join("link.cfg")));
    assert!(is_link(&etc.join("current.cfg")));
    assert_eq!(names_in(remote.path()), ["etc", "link.cfg"]);
    assert_eq!(names_in(&etc), ["current.cfg", "run.cfg"]);
    assert_eq!(fs::read(etc.join("run.cfg")).unwrap(), bytes);
}

/// #639: an upload used to rename its copy over the link, which left a plain
/// file there and the linked file as it was.
#[tokio::test]
async fn an_upload_to_the_name_of_a_link_replaces_the_file_it_leads_to() {
    for replaces in [false, true] {
        let (server, remote) = sftp_server().await;
        if !link_chain(&remote) {
            return;
        }
        if replaces {
            server.sftp_quirks().rename_replaces();
        }
        let local = TempDir::new().unwrap();
        let path = local_file(&local, "link.cfg", &content(300_000));
        let transfers = engine(&server).await;
        let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/link.cfg"));
        let finished = done(outcome(watch).await);
        assert_eq!(finished.placed, Placed::Renamed);
        assert_eq!(finished.size, SizeCheck::Checked);
        both_links_stay(&remote, &content(300_000));

        // A link whose file is gone gets it back.
        fs::remove_file(remote.path().join("etc/run.cfg")).unwrap();
        let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/link.cfg"));
        assert_eq!(done(outcome(watch).await).placed, Placed::Renamed);
        both_links_stay(&remote, &content(300_000));
    }
}

/// #639: where the device does not say what a link leads to, the file behind
/// it can only be written in place, which the transfer must allow.
#[tokio::test]
async fn a_link_the_device_does_not_follow_is_written_through_only_when_allowed() {
    let (server, remote) = sftp_server().await;
    if !link_chain(&remote) {
        return;
    }
    server.sftp_quirks().realpath_keeps_links();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "link.cfg", &content(300_000));
    let transfers = engine(&server).await;
    let upload = |in_place| {
        let upload = Transfer::upload(&path, "/link.cfg").in_place(in_place);
        outcome(transfers.add(HOST, upload).1)
    };
    let link = || "/link.cfg".to_owned();

    let error = TransferError::LinkInPlace { path: link() };
    let partial = Partial::Nothing;
    assert_eq!(upload(false).await, Outcome::Failed { error, partial });
    both_links_stay(&remote, b"a\n");

    let finished = done(upload(true).await);
    assert_eq!(finished.placed, Placed::InPlaceThroughLink);
    let note = finished.placed.note().unwrap();
    assert!(note.contains("the link at that name"), "{note}");
    both_links_stay(&remote, &content(300_000));

    // With nothing behind it there is nothing to write in place.
    fs::remove_file(remote.path().join("etc/run.cfg")).unwrap();
    let error = TransferError::LinkToNothing { path: link() };
    let partial = Partial::Nothing;
    assert_eq!(upload(true).await, Outcome::Failed { error, partial });
    assert_eq!(names_in(remote.path()), ["etc", "link.cfg"]);
    assert!(is_link(&remote.path().join("link.cfg")));
}

/// #639: a partial file at its own name is removed, but behind a link that
/// would remove the link.
#[tokio::test]
async fn a_cancelled_write_through_a_link_leaves_the_link() {
    let (server, remote) = sftp_server().await;
    if !link_chain(&remote) {
        return;
    }
    server.sftp_quirks().realpath_keeps_links();
    server.sftp_quirks().hold_from(2 * MIB as u64);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "link.cfg", &content(8 * MIB));
    let transfers = engine(&server).await;
    let upload = Transfer::upload(&path, "/link.cfg").in_place(true);
    let (id, mut watch) = transfers.add(HOST, upload.keep_part(true));
    moving(&mut watch).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    let partial = Partial::RemainsBehindLink;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert!(is_link(&remote.path().join("link.cfg")));
    assert!(remote.path().join("etc/run.cfg").exists());
    assert_eq!(names_in(remote.path()), ["etc", "link.cfg"]);
}

/// #639: the link is looked at again just before the copy is put in place.
#[tokio::test]
async fn a_link_turned_to_another_file_during_the_upload_fails_it() {
    let (server, remote) = sftp_server().await;
    if !link_chain(&remote) {
        return;
    }
    let other = remote.path().join("etc/other.cfg");
    fs::write(&other, "another file\n").unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "link.cfg", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);
    let (_, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/link.cfg"));
    moving(&mut watch).await;
    let current = remote.path().join("etc/current.cfg");
    fs::remove_file(&current).unwrap();
    assert!(linked("other.cfg", &current));
    server.sftp_quirks().release();

    let error = TransferError::LinkMoved {
        path: "/link.cfg".into(),
    };
    let partial = Partial::RemovedFromDevice;
    assert_eq!(outcome(watch).await, Outcome::Failed { error, partial });
    assert_eq!(fs::read(&other).unwrap(), b"another file\n");
    fs::remove_file(&other).unwrap();
    both_links_stay(&remote, b"a\n");
}

/// An upload to `/link.cfg` cancelled with its part kept; the engine's id of
/// it, and the part.
async fn cancelled_with_a_part(
    server: &TestSshServer,
    transfers: &Transfers,
    path: &Path,
) -> (TransferId, String) {
    server.sftp_quirks().hold_from(2 * MIB as u64);
    let upload = Transfer::upload(path, "/link.cfg").keep_part(true);
    let (id, mut watch) = transfers.add(HOST, upload);
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    match outcome(watch).await {
        Outcome::Cancelled { partial } => (id, kept(&partial)),
        other => panic!("not cancelled: {other:?}"),
    }
}

/// #639: the part lies beside the file the link leads to, and goes on there.
#[tokio::test]
async fn a_cancelled_upload_through_a_link_goes_on_from_its_part() {
    for turned in [None, Some(true), Some(false)] {
        let (server, remote) = sftp_server().await;
        if !link_chain(&remote) {
            return;
        }
        let local = TempDir::new().unwrap();
        let bytes = content(8 * MIB);
        let path = local_file(&local, "link.cfg", &bytes);
        let transfers = engine(&server).await;
        let (id, part) = cancelled_with_a_part(&server, &transfers, &path).await;
        assert!(part.starts_with("/etc/.run.cfg.part-"), "{part}");
        assert!(transfers.check_resume(id).await.unwrap().bytes > 0);

        let link = remote.path().join("link.cfg");
        if let Some(to_another) = turned {
            // Another file has the name since: behind the link, or itself.
            fs::remove_file(&link).unwrap();
            let other = if to_another { "other.cfg" } else { "link.cfg" };
            fs::write(remote.path().join(other), "another file\n").unwrap();
            assert!(!to_another || linked(other, &link));
        }
        let (_, watch) = transfers.resume(id).unwrap();
        if turned.is_none() {
            assert_eq!(done(outcome(watch).await).placed, Placed::Renamed);
            both_links_stay(&remote, &bytes);
            continue;
        }
        let error = TransferError::LinkMoved {
            path: "/link.cfg".into(),
        };
        let partial = Partial::Kept { part };
        assert_eq!(outcome(watch).await, Outcome::Failed { error, partial });
        assert_eq!(is_link(&link), turned == Some(true));
        assert_eq!(fs::read(&link).unwrap(), b"another file\n");
    }
}

/// #639: a part made while nothing had the name does not replace a link that
/// has it since.
#[tokio::test]
async fn a_part_does_not_replace_a_link_that_came_to_its_name() {
    let (server, remote) = sftp_server().await;
    server.sftp_quirks().realpath_keeps_links();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "link.cfg", &content(8 * MIB));
    let transfers = engine(&server).await;
    let (id, part) = cancelled_with_a_part(&server, &transfers, &path).await;
    if !link_chain(&remote) {
        return;
    }
    assert!(transfers.check_resume(id).await.unwrap().bytes > 0);
    let (_, watch) = transfers.resume(id).unwrap();
    let error = TransferError::LinkInPlace {
        path: "/link.cfg".into(),
    };
    let partial = Partial::Kept { part };
    assert_eq!(outcome(watch).await, Outcome::Failed { error, partial });
    assert!(is_link(&remote.path().join("link.cfg")));
    assert_eq!(fs::read(remote.path().join("link.cfg")).unwrap(), b"a\n");
}

/// #639: the file behind a link may be writable in a folder that is not.
#[tokio::test]
async fn a_file_behind_a_link_in_a_closed_folder_is_written_in_place_when_allowed() {
    // Also once the engine knows that the device renames.
    for renamed_before in [false, true] {
        let (server, remote) = sftp_server().await;
        if !link_chain(&remote) {
            return;
        }
        server.sftp_quirks().close_folder("etc");
        let local = TempDir::new().unwrap();
        let path = local_file(&local, "link.cfg", &content(300_000));
        let transfers = engine(&server).await;
        if renamed_before {
            let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/new.cfg"));
            done(outcome(watch).await);
            fs::remove_file(remote.path().join("new.cfg")).unwrap();
        }
        let upload = |in_place| {
            let upload = Transfer::upload(&path, "/link.cfg").in_place(in_place);
            outcome(transfers.add(HOST, upload).1)
        };
        let result = upload(false).await;
        assert!(
            matches!(
                &result,
                Outcome::Failed {
                    error: TransferError::NoCopyBehindLink { path, target, .. },
                    partial: Partial::Nothing,
                } if path == "/link.cfg" && target == "/etc/run.cfg"
            ),
            "{result:?}"
        );
        both_links_stay(&remote, b"a\n");
        let finished = done(upload(true).await);
        assert_eq!(finished.placed, Placed::InPlaceThroughLink);
        both_links_stay(&remote, &content(300_000));
    }
}

/// #639: `foo.service -> /dev/null` is how systemd turns a unit off.
#[cfg(unix)]
#[tokio::test]
async fn an_upload_does_not_replace_a_pipe_behind_a_link() {
    use std::os::unix::fs::FileTypeExt;
    for follows in [true, false] {
        let (server, remote) = sftp_server().await;
        let pipe = remote.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        assert!(linked("pipe", &remote.path().join("link.cfg")));
        if !follows {
            server.sftp_quirks().realpath_keeps_links();
        }
        let local = TempDir::new().unwrap();
        let path = local_file(&local, "link.cfg", &content(300_000));
        let transfers = engine(&server).await;
        let upload = Transfer::upload(&path, "/link.cfg").in_place(true);
        let (_, watch) = transfers.add(HOST, upload);
        let error = TransferError::LinkToNoFile {
            path: "/link.cfg".into(),
        };
        let partial = Partial::Nothing;
        assert_eq!(outcome(watch).await, Outcome::Failed { error, partial });
        assert_eq!(names_in(remote.path()), ["link.cfg", "pipe"]);
        assert!(fs::metadata(&pipe).unwrap().file_type().is_fifo());
    }
}

/// #639: a link and the file it leads to are two names of one file, and
/// uploads to both at once must not take each other's file away.
#[tokio::test]
async fn uploads_to_a_link_and_to_its_file_at_once_both_succeed() {
    for follows in [true, false] {
        let (server, remote) = sftp_server().await;
        if !link_chain(&remote) {
            return;
        }
        if !follows {
            server.sftp_quirks().realpath_keeps_links();
        }
        let run = remote.path().join("etc/run.cfg");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&run, fs::Permissions::from_mode(0o600)).unwrap();
        }
        // Where the link is written in place, its size may be looked at
        // once the other file is there: only the same size goes then.
        let local = TempDir::new().unwrap();
        let sizes = [2_000, if follows { 3_000 } else { 2_000 }];
        let to_link = local_file(&local, "a", &content(sizes[0]));
        let to_file = local_file(&local, "b", &content(sizes[1]));
        let transfers = engine(&server).await;
        let watches: Vec<_> = (0..60)
            .map(|n| {
                let upload = match n % 2 {
                    0 => Transfer::upload(&to_link, "/link.cfg").in_place(!follows),
                    _ => Transfer::upload(&to_file, "/etc/run.cfg"),
                };
                transfers.add(HOST, upload).1
            })
            .collect();
        for watch in watches {
            done(outcome(watch).await);
        }
        let size = fs::metadata(&run).unwrap().len() as usize;
        assert!(sizes.contains(&size), "{size}");
        both_links_stay(&remote, &content(size));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&run).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "a private file stays private");
        }
    }
}

/// #639: only uploads through a link are put in place alone. A request the
/// device never answers holds up no upload that goes through none.
#[tokio::test]
async fn an_upload_that_is_stuck_at_its_end_holds_up_no_other() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("a.cfg"), "old").unwrap();
    let local = TempDir::new().unwrap();
    let stuck = local_file(&local, "a.cfg", &content(8 * MIB));
    let other = local_file(&local, "b.cfg", &content(300_000));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);
    let (_, mut first) = transfers.add(HOST, Transfer::upload(&stuck, "/a.cfg"));
    moving(&mut first).await;
    // The rename over the old file fails, and what is there is asked then.
    server.sftp_quirks().never_answer("a.cfg");
    server.sftp_quirks().release();
    let part_is_whole = || part_size(remote.path(), ".a.cfg.part-") == Some(8 * MIB as u64);
    until("the first is not whole", part_is_whole).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&other, "/b.cfg"));
    assert_eq!(done(outcome(watch).await).placed, Placed::Renamed);
    assert!(matches!(first.status(), Status::Running { .. }));
}

/// #639: a copy that waits while an upload through a link is put in place is
/// whole, and is kept when the connection is lost meanwhile.
#[cfg(unix)]
#[tokio::test]
async fn a_copy_that_waits_for_its_place_is_kept_when_the_connection_is_lost() {
    use std::io::Write;
    let (server, remote) = sftp_server().await;
    assert!(link_chain(&remote));
    let local = TempDir::new().unwrap();
    let to_link = local_file(&local, "link.cfg", &content(8 * MIB));
    // Read from a pipe, the copy ends when the test says so.
    let pipe = local.path().join("b.cfg");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let transfers = engine(&server).await;
    let upload = Transfer::upload(&pipe, "/b.cfg").keep_part(true);
    let (_, mut waits) = transfers.add(HOST, upload);
    let opening = tokio::task::spawn_blocking(move || fs::File::options().write(true).open(pipe));
    let mut source = opening.await.unwrap().unwrap();
    source.write_all(&content(1_000)).unwrap();
    moving(&mut waits).await;

    server.sftp_quirks().hold_from(2 * MIB as u64);
    let (_, mut first) = transfers.add(HOST, Transfer::upload(&to_link, "/link.cfg"));
    moving(&mut first).await;
    // Where the link leads is asked again just before the file is put in
    // place, and never answered.
    server.sftp_quirks().never_answer("run.cfg");
    server.sftp_quirks().release();
    let etc = remote.path().join("etc");
    let part_is_whole = || part_size(&etc, ".run.cfg.part-") == Some(8 * MIB as u64);
    until("the first is not whole", part_is_whole).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    drop(source);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let status = waits.status();
    assert!(matches!(status, Status::Running { .. }), "{status:?}");
    server.cut_connections().await;
    match outcome(waits).await {
        Outcome::Failed {
            error: TransferError::Lost(_),
            partial,
        } => assert!(kept(&partial).starts_with("/.b.cfg.part-")),
        other => panic!("not lost: {other:?}"),
    }
    assert_eq!(part_size(remote.path(), ".b.cfg.part-"), Some(1_000));
}

/// The size of the file in `folder` whose name starts with `prefix`.
fn part_size(folder: &Path, prefix: &str) -> Option<u64> {
    let name = names_in(folder)
        .into_iter()
        .find(|name| name.starts_with(prefix))?;
    fs::metadata(folder.join(name)).ok().map(|part| part.len())
}

/// What is on the device after an upload over "the old image", with the
/// server failing renames as `quirk` says: the outcome, and every file in
/// the folder with its bytes.
async fn overwrite_with(quirk: impl FnOnce(&SftpQuirks)) -> (Outcome, Vec<(String, Vec<u8>)>) {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(300_000));
    let transfers = engine(&server).await;
    quirk(server.sftp_quirks());
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let result = outcome(watch).await;
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(remote.path())
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    (result, files)
}

fn the_old_image_alone() -> Vec<(String, Vec<u8>)> {
    vec![("image.bin".to_owned(), b"the old image".to_vec())]
}

// With the old file there and a device that does not rename over a file, the
// renames asked are: 1 the probe, 2 the new file over the old (refused, as
// the old is there), 3 the old file aside, 4 the new file in, 5 the old file
// back after a failed 4.

#[tokio::test]
async fn a_device_that_cannot_rename_is_asked_about_before_a_byte_is_sent() {
    let (result, files) = overwrite_with(|quirks| quirks.refuse_rename()).await;
    let Outcome::Failed { error, partial } = result else {
        panic!("{result:?}")
    };
    assert_eq!(
        error,
        TransferError::OnlyInPlace {
            path: "/image.bin".into()
        }
    );
    assert_eq!(partial, Partial::Nothing);
    assert_eq!(files, the_old_image_alone());
}

#[tokio::test]
async fn the_old_file_is_whole_when_moving_it_aside_fails() {
    let (result, files) = overwrite_with(|quirks| quirks.fail_rename_at(3)).await;
    let Outcome::Failed { partial, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(partial, Partial::RemovedFromDevice);
    assert_eq!(files, the_old_image_alone());
}

#[tokio::test]
async fn the_old_file_is_put_back_when_the_new_one_cannot_be_renamed_in() {
    let (result, files) = overwrite_with(|quirks| quirks.fail_rename_at(4)).await;
    let Outcome::Failed { partial, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(partial, Partial::RemovedFromDevice);
    assert_eq!(files, the_old_image_alone());
}

#[tokio::test]
async fn both_files_are_named_when_the_old_one_cannot_be_put_back() {
    let (result, files) = overwrite_with(|quirks| quirks.fail_renames_from(4)).await;
    let Outcome::Failed { partial, .. } = result else {
        panic!("{result:?}")
    };
    let Partial::BothKept { old, new } = partial else {
        panic!("{partial:?}")
    };
    assert!(old.starts_with("/.image.bin.old-"), "{old}");
    assert!(new.starts_with("/.image.bin.part-"), "{new}");
    let bytes = |name: &str| {
        files
            .iter()
            .find(|(each, _)| each == name.trim_start_matches('/'))
            .map(|(_, bytes)| bytes.clone())
    };
    assert_eq!(bytes(&old), Some(b"the old image".to_vec()));
    assert_eq!(bytes(&new), Some(content(300_000)));
    assert_eq!(files.len(), 2);
}

#[tokio::test]
async fn an_old_file_that_cannot_be_deleted_afterwards_is_named() {
    let (result, files) = overwrite_with(|quirks| quirks.refuse_remove()).await;
    let Outcome::Done(finished) = result else {
        panic!("{result:?}")
    };
    let Placed::OldKept { name } = &finished.placed else {
        panic!("{:?}", finished.placed)
    };
    assert!(name.starts_with("/.image.bin.old-"), "{name}");
    assert!(finished.placed.note().unwrap().contains("kept as"));
    let bytes = |wanted: &str| {
        files
            .iter()
            .find(|(each, _)| each == wanted.trim_start_matches('/'))
            .map(|(_, bytes)| bytes.clone())
    };
    assert_eq!(bytes("/image.bin"), Some(content(300_000)));
    assert_eq!(bytes(name), Some(b"the old image".to_vec()));
}

#[tokio::test]
async fn a_device_that_cannot_rename_overwrites_in_place_when_allowed_or_for_a_new_file() {
    let (server, remote) = sftp_server().await;
    server.sftp_quirks().refuse_rename();
    let local = TempDir::new().unwrap();
    let new = content(300_000);
    let path = local_file(&local, "image.bin", &new);
    let transfers = engine(&server).await;

    // A new file: nothing to lose, written in place as before.
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let finished = done(outcome(watch).await);
    assert_eq!(finished.placed, Placed::InPlace);
    assert!(finished.placed.note().unwrap().contains("cannot rename"));
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), new);
    assert_eq!(leftovers(&remote), 0);

    // An existing file: refused until the transfer allows it.
    let newer = content(310_000);
    let path = local_file(&local, "image.bin", &newer);
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    assert!(matches!(
        outcome(watch).await,
        Outcome::Failed {
            error: TransferError::OnlyInPlace { .. },
            ..
        }
    ));
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), new);
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin").in_place(true));
    assert_eq!(done(outcome(watch).await).placed, Placed::InPlace);
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), newer);
    assert_eq!(leftovers(&remote), 0);
}

/// Written over in place, the old file is gone: what came of the new one
/// stays, as the guide says, and nothing is removed (#659).
#[tokio::test]
async fn an_overwrite_in_place_that_fails_or_is_cancelled_leaves_the_partial_file() {
    let whole = content(8 * MIB);
    // What fails it: a cancel, or a device that is full.
    for (cancelled, renames) in [(true, true), (true, false), (false, true), (false, false)] {
        for new_file in [false, true] {
            let (server, remote) = sftp_server().await;
            let target = remote.path().join("image.bin");
            if !new_file {
                fs::write(&target, b"the old image").unwrap();
            } else if renames {
                // That one is written beside its name.
                continue;
            }
            let quirks = server.sftp_quirks();
            if !renames {
                quirks.refuse_rename();
            }
            match cancelled {
                true => quirks.hold_from(2 * MIB as u64),
                false => quirks.full_after(2 * MIB as u64),
            }
            let local = TempDir::new().unwrap();
            let path = local_file(&local, "image.bin", &whole);
            let transfers = engine(&server).await;
            let upload = Transfer::upload(&path, "/image.bin").keep_part(true);
            let upload = match renames {
                true => upload.write_in_place(true),
                false => upload.in_place(true),
            };
            let (id, mut watch) = transfers.add(HOST, upload);
            if cancelled {
                moving(&mut watch).await;
                transfers.cancel(id);
                quirks.release();
            }
            let result = outcome(watch).await;
            let case = format!("cancelled {cancelled}, renames {renames}, new {new_file}");
            let (Outcome::Cancelled { partial } | Outcome::Failed { partial, .. }) = &result else {
                panic!("{case}: {result:?}")
            };
            if new_file {
                assert_eq!(partial, &Partial::RemovedFromDevice, "{case}");
                assert!(!target.exists(), "{case}");
                continue;
            }
            assert_eq!(partial, &Partial::RemainsInPlace, "{case}");
            let left = fs::read(&target).unwrap();
            assert!(left.len() < whole.len(), "{case}: {}", left.len());
            assert_ne!(left, b"the old image", "{case}");
            assert_eq!(leftovers(&remote), 0, "{case}");
        }
    }
}

#[tokio::test]
async fn a_probe_file_that_cannot_be_removed_is_named_in_the_outcome() {
    // A device that neither renames nor lets this login delete.
    let (server, remote) = sftp_server().await;
    server.sftp_quirks().refuse_rename();
    server.sftp_quirks().refuse_remove();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(300_000));
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/new.bin"));
    let finished = done(outcome(watch).await);
    let Placed::InPlaceLeaving { name } = &finished.placed else {
        panic!("{:?}", finished.placed)
    };
    assert!(name.starts_with("/.new.bin.part-"), "{name}");
    assert!(finished.placed.note().unwrap().contains(name.as_str()));
    assert!(remote.path().join(name.trim_start_matches('/')).exists());

    fs::write(remote.path().join("old.bin"), b"the old file").unwrap();
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/old.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(
        matches!(error, TransferError::OnlyInPlace { .. }),
        "{error:?}"
    );
    let Partial::RemainsOnDevice { reason } = partial else {
        panic!("{partial:?}")
    };
    assert!(reason.contains("/.old.bin.part-"), "{reason}");
    assert_eq!(
        fs::read(remote.path().join("old.bin")).unwrap(),
        b"the old file"
    );
}

#[tokio::test]
async fn a_full_device_says_it_may_have_no_room_for_a_second_copy_and_the_old_file_stays() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    server.sftp_quirks().full_after(100_000);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(300_000));
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(
        matches!(error, TransferError::NoRoomForCopy { .. }),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains("no room for a second copy"), "{text}");
    assert!(text.contains("overwrite it in place"), "{text}");
    assert_eq!(partial, Partial::RemovedFromDevice);
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        b"the old image"
    );
    assert_eq!(leftovers(&remote), 0);

    // The user's choice: written over the file in place, whatever the
    // device can do, with nothing beside it.
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    let transfers = engine(&server).await;
    let (_, watch) = transfers.add(
        HOST,
        Transfer::upload(&path, "/image.bin").write_in_place(true),
    );
    assert_eq!(done(outcome(watch).await).placed, Placed::InPlace);
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        content(300_000)
    );
    assert_eq!(leftovers(&remote), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_replaced_file_keeps_the_permissions_it_had() {
    use std::os::unix::fs::PermissionsExt;
    let (server, remote) = sftp_server().await;
    let old = remote.path().join("run.sh");
    fs::write(&old, b"old").unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o750)).unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "run.sh", b"new");
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/run.sh"));
    done(outcome(watch).await);
    assert_eq!(fs::read(&old).unwrap(), b"new");
    let mode = fs::metadata(&old).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o750);

    // Not a setuid or setgid bit: the new file is another account's.
    fs::set_permissions(&old, fs::Permissions::from_mode(0o6755)).unwrap();
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/run.sh"));
    done(outcome(watch).await);
    let mode = fs::metadata(&old).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o755);
}

#[tokio::test]
async fn the_temporary_name_stays_in_the_folder_whatever_the_name_is() {
    let (server, remote) = sftp_server().await;
    fs::create_dir(remote.path().join("sub dir")).unwrap();
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "any", &content(8 * MIB));
    let long = format!("{}.bin", "n".repeat(240));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    for name in ["it's a file.bin", "-rf ;`x`.bin", long.as_str()] {
        let target = format!("/sub dir/{name}");
        let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, target.clone()));
        moving(&mut watch).await;
        // Hidden, beside the target, with its name whole or cut short, and
        // nothing outside the folder.
        let folder = fs::read_dir(remote.path().join("sub dir")).unwrap();
        let names: Vec<String> = folder
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(
            names[0].starts_with('.') && names[0].contains(".part-"),
            "{names:?}"
        );
        assert!(names[0].len() <= 255, "{}", names[0].len());
        assert_eq!(
            fs::read_dir(remote.path()).unwrap().count(),
            1,
            "only the folder is at the top"
        );
        transfers.cancel(id);
        server.sftp_quirks().release();
        outcome(watch).await;
        server.sftp_quirks().hold_from(MIB as u64);
    }
    server.sftp_quirks().release();
}

#[tokio::test]
async fn a_cancelled_or_failed_download_leaves_the_file_that_was_there() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), content(8 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local_file(&local, "image.bin", b"the old copy");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(MIB as u64);

    let (id, mut watch) = transfers.add(HOST, Transfer::download("/image.bin", &target));
    moving(&mut watch).await;
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    assert!(local.path().join(".image.bin.part").exists());
    transfers.cancel(id);
    server.sftp_quirks().release();
    assert_eq!(
        outcome(watch).await,
        Outcome::Cancelled {
            partial: Partial::RemovedLocally
        }
    );
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    assert!(!local.path().join(".image.bin.part").exists());

    // A download that fails at once: the old copy stays too.
    let (server, _remote) = sftp_server().await;
    let transfers = engine(&server).await;
    let (_, watch) = transfers.add(HOST, Transfer::download("/missing.bin", &target));
    assert!(matches!(outcome(watch).await, Outcome::Failed { .. }));
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    assert_eq!(leftovers_local(&local), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_download_over_a_file_keeps_the_permissions_it_had() {
    use std::os::unix::fs::PermissionsExt;
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("run.sh"), b"new").unwrap();
    let local = TempDir::new().unwrap();
    let target = local_file(&local, "run.sh", b"old");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::download("/run.sh", &target));
    done(outcome(watch).await);
    assert_eq!(fs::read(&target).unwrap(), b"new");
    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o600);
}

/// Hidden entries of a local folder.
fn leftovers_local(folder: &TempDir) -> usize {
    leftovers(folder)
}

#[tokio::test]
async fn a_finished_download_replaces_the_file_and_leaves_no_part_file() {
    for scp in [false, true] {
        let (server, remote) = if scp {
            scp_server().await
        } else {
            sftp_server().await
        };
        let new = content(300_000);
        fs::write(remote.path().join("image.bin"), &new).unwrap();
        let local = TempDir::new().unwrap();
        let target = local_file(&local, "image.bin", b"the old copy");
        // A file that is called like the part file is not touched either.
        fs::write(local.path().join(".image.bin.part"), b"not ours").unwrap();
        let transfers = engine(&server).await;
        let remote_path = if scp { "flash:image.bin" } else { "/image.bin" };

        let (_, watch) = transfers.add(HOST, Transfer::download(remote_path, &target));
        let finished = done(outcome(watch).await);
        assert_eq!(finished.placed, Placed::Renamed);
        assert_eq!(fs::read(&target).unwrap(), new, "scp: {scp}");
        assert_eq!(
            fs::read(local.path().join(".image.bin.part")).unwrap(),
            b"not ours"
        );
        assert_eq!(leftovers_local(&local), 1, "only the file that was there");
    }
}

#[tokio::test]
async fn a_cancelled_scp_download_leaves_the_file_that_was_there() {
    let (server, remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    fs::write(remote.path().join("image.bin"), content(4 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local_file(&local, "image.bin", b"the old copy");
    let transfers = engine(&server).await;

    let (id, mut watch) = transfers.add(HOST, Transfer::download("flash:image.bin", &target));
    moving(&mut watch).await;
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    transfers.cancel(id);

    let partial = Partial::RemovedLocally;
    assert_eq!(outcome(watch).await, Outcome::Cancelled { partial });
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    assert_eq!(leftovers_local(&local), 0);
}

#[tokio::test]
async fn an_scp_upload_cannot_rename_and_says_it_was_written_in_place() {
    let (server, remote) = scp_server().await;
    let local = TempDir::new().unwrap();
    let new = content(100_000);
    let path = local_file(&local, "image.bin", &new);
    let transfers = engine(&server).await;

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "flash:image.bin"));
    let finished = done(outcome(watch).await);
    assert_eq!(finished.placed, Placed::InPlace);
    assert!(finished.placed.note().unwrap().contains("cannot rename"));
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), new);
    // No temporary name was made on a device that cannot rename.
    assert_eq!(leftovers(&remote), 0);
}

// ---- #164: the stall rule counts bytes, and a transfer goes on from its part

/// The kept part's name out of an outcome's `Partial`.
fn kept(partial: &Partial) -> String {
    match partial {
        Partial::Kept { part } => part.clone(),
        other => panic!("not kept: {other:?}"),
    }
}

/// The only temporary upload file in the served folder.
fn remote_part(folder: &TempDir) -> PathBuf {
    let parts: Vec<PathBuf> = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".image.bin.part-")
        })
        .collect();
    assert_eq!(parts.len(), 1, "{parts:?}");
    parts.into_iter().next().unwrap()
}

#[tokio::test]
async fn a_slow_link_that_keeps_answering_does_not_stall_an_upload() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine_at(impatient(&server)).await;
    // 160 KiB a second: the file takes over six seconds, twice the stall
    // limit, and each request waits behind many others, but an answer
    // arrives every fifth of a second.
    server.sftp_quirks().throttle(160 * 1024);

    let started = Instant::now();
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let finished = done(outcome(watch).await);
    assert!(
        started.elapsed() > Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(finished.size, SizeCheck::Checked);
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), bytes);
}

#[tokio::test]
async fn a_slow_link_that_keeps_answering_does_not_stall_a_download() {
    let (server, remote) = sftp_server().await;
    let bytes = content(MIB);
    fs::write(remote.path().join("image.bin"), &bytes).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine_at(impatient(&server)).await;
    server.sftp_quirks().throttle(160 * 1024);

    let started = Instant::now();
    let (_, watch) = transfers.add(HOST, Transfer::download("/image.bin", &target));
    done(outcome(watch).await);
    assert!(
        started.elapsed() > Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(fs::read(&target).unwrap(), bytes);
}

#[tokio::test]
async fn the_stall_clock_starts_at_the_last_byte_the_device_sent() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(2 * MIB));
    let transfers = engine_at(impatient(&server)).await;
    // 512 KiB go through in about three seconds, then the device goes
    // quiet: the transfer fails three seconds after that, not three
    // seconds after it started.
    server.sftp_quirks().throttle(160 * 1024);
    server.sftp_quirks().hold_from(512 * 1024);

    let started = Instant::now();
    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    let Outcome::Failed { error, .. } = outcome(watch).await else {
        panic!("not failed")
    };
    assert_eq!(
        error,
        TransferError::Stalled {
            after: Duration::from_secs(3)
        }
    );
    assert!(
        started.elapsed() >= Duration::from_millis(5800),
        "failed after {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn an_upload_cut_by_the_link_goes_on_from_the_part_the_device_holds() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(8 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.sever_connections();
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(matches!(error, TransferError::Lost(_)), "{error:?}");
    let part = kept(&partial);
    assert!(part.starts_with("/.image.bin.part-"), "{part}");
    assert!(partial.to_string().contains("can go on from it"));
    assert_eq!(transfers.resume_kind(id), ResumeKind::Available);
    assert!(!exists(&remote, "image.bin"));

    // Nothing to check against until the host has a link again.
    assert_eq!(
        transfers.check_resume(id).await,
        Err(ResumeError::NotConnected)
    );
    server.sftp_quirks().release();
    // The severed session's requests that were waiting go through.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let held = fs::metadata(remote_part(&remote)).unwrap().len();
    assert!(held > 0 && held < bytes.len() as u64, "{held}");
    transfers.connect(HOST, Link::from(files_at(server.target()).await));
    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!(offer.bytes, held);
    assert_eq!(offer.total, bytes.len() as u64);
    assert!(offer.compared > 0);

    let (again, watch) = transfers.resume(id).unwrap();
    assert_ne!(again, id);
    let finished = done(outcome(watch).await);
    assert_eq!(finished.bytes, bytes.len() as u64);
    assert_eq!(finished.size, SizeCheck::Checked);
    assert_eq!(finished.hashes, Some(hashes_of(&bytes)));
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), bytes);
    assert_eq!(leftovers(&remote), 0, "the part became the file");
    // The offer is spent.
    assert_eq!(transfers.resume(id).err(), Some(ResumeError::Nothing));
}

#[tokio::test]
async fn a_cancelled_upload_goes_on_over_a_file_it_was_to_replace() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), b"the old image").unwrap();
    let local = TempDir::new().unwrap();
    let bytes = content(8 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    kept(&partial);
    // The old file stays whole until the new one is.
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        b"the old image"
    );

    let (_, watch) = transfers.resume(id).unwrap();
    done(outcome(watch).await);
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), bytes);
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn a_cancelled_download_goes_on_from_its_part_file() {
    let (server, remote) = sftp_server().await;
    let bytes = content(8 * MIB);
    fs::write(remote.path().join("image.bin"), &bytes).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::download("/image.bin", &target).keep_part(true),
    );
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    let part = PathBuf::from(kept(&partial));
    assert_eq!(part, local.path().join(".image.bin.part"));
    let held = fs::metadata(&part).unwrap().len();
    assert!(held > 0 && held < bytes.len() as u64, "{held}");
    assert!(!target.exists());
    server.sftp_quirks().release();

    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!(offer.bytes, held);
    let (_, watch) = transfers.resume(id).unwrap();
    let finished = done(outcome(watch).await);
    assert_eq!(finished.size, SizeCheck::Checked);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert!(!part.exists());
}

/// A part that cannot be opened when its download goes on (another program
/// holds it) is still there, and can be gone on from later.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_part_that_cannot_be_opened_is_still_offered() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;

    let (server, remote) = sftp_server().await;
    // The file starts as a program, so that the part can be one that runs:
    // nobody can write to it then, root neither.
    let shell = fs::read("/bin/sh").unwrap();
    let mut bytes = shell.clone();
    bytes.extend(content(8 * MIB));
    fs::write(remote.path().join("image.bin"), &bytes).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::download("/image.bin", &target).keep_part(true),
    );
    moving(&mut watch).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    let part = PathBuf::from(kept(&partial));
    server.sftp_quirks().release();
    fs::write(&part, &shell).unwrap();
    fs::set_permissions(&part, fs::Permissions::from_mode(0o755)).unwrap();
    let mut running = std::process::Command::new(&part)
        .arg0("sh")
        .args(["-c", "read line"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let (again, watch) = transfers.resume(id).unwrap();
    let ended = outcome(watch).await;
    running.kill().unwrap();
    running.wait().unwrap();
    let Outcome::Failed { error, partial } = ended else {
        panic!("not failed")
    };
    assert!(matches!(error, TransferError::Local { .. }), "{error:?}");
    assert_eq!(PathBuf::from(kept(&partial)), part);

    let (_, watch) = transfers.resume(again).unwrap();
    done(outcome(watch).await);
    assert_eq!(fs::read(&target).unwrap(), bytes);
}

#[tokio::test]
async fn a_download_cut_by_the_link_goes_on_after_the_host_is_linked_again() {
    let (server, remote) = sftp_server().await;
    let bytes = content(8 * MIB);
    fs::write(remote.path().join("image.bin"), &bytes).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::download("/image.bin", &target).keep_part(true),
    );
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.sever_connections();
    let Outcome::Failed { error, partial } = outcome(watch).await else {
        panic!("not failed")
    };
    assert!(matches!(error, TransferError::Lost(_)), "{error:?}");
    kept(&partial);
    server.sftp_quirks().release();

    // Resumed before the link is back: it waits for it.
    let (_, watch) = transfers.resume(id).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(watch.status(), Status::Waiting);
    transfers.connect(HOST, Link::from(files_at(server.target()).await));
    done(outcome(watch).await);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert!(!local.path().join(".image.bin.part").exists());
}

#[tokio::test]
async fn a_part_that_is_not_the_file_starts_over_and_says_why() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(8 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    outcome(watch).await;

    // Someone changed the file on the device: its last byte differs.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let part = remote_part(&remote);
    let mut held = fs::read(&part).unwrap();
    let last = held.len() - 1;
    held[last] ^= 0xff;
    fs::write(&part, &held).unwrap();

    // #359: the offer is to send the whole file again, with why.
    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!(offer.bytes, 0);
    assert_eq!(offer.total, bytes.len() as u64);
    let why = offer.starts_over.expect("it starts over");
    assert!(why.contains("are not the local file"), "{why}");
    let (_, watch) = transfers.resume(id).unwrap();
    let finished = done(outcome(watch).await);
    let restarted = finished.restarted.expect("it says it started over");
    assert!(restarted.contains("are not the local file"), "{restarted}");
    assert_eq!(finished.hashes, Some(hashes_of(&bytes)));
    assert_eq!(fs::read(remote.path().join("image.bin")).unwrap(), bytes);
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn a_part_longer_than_the_local_file_starts_over() {
    let (server, _remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    outcome(watch).await;

    // The local file was replaced by a shorter one.
    fs::write(&path, content(100)).unwrap();
    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!((offer.bytes, offer.total), (0, 100));
    let why = offer.starts_over.expect("it starts over");
    assert!(
        why.contains("the local file") && why.contains("changed"),
        "{why}"
    );
}

/// Sets the modification time of `path` to `seconds` after 1970.
fn set_time(path: &Path, seconds: u64) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

/// #359: a local file rewritten near its start since the part was made
/// (the same size, the same bytes where the part ends) is not spliced: the
/// part records the file's size and time, and the resume starts over.
#[tokio::test]
async fn an_upload_whose_local_file_changed_only_at_its_start_starts_over() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let bytes = content(8 * MIB);
    let path = local_file(&local, "image.bin", &bytes);
    set_time(&path, 1_700_000_000);
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    outcome(watch).await;

    let mut rewritten = bytes.clone();
    rewritten[..16].copy_from_slice(b"a new first line");
    fs::write(&path, &rewritten).unwrap();
    set_time(&path, 1_700_000_100);
    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!(offer.bytes, 0);
    assert!(offer.starts_over.is_some(), "{offer:?}");

    let (_, watch) = transfers.resume(id).unwrap();
    let finished = done(outcome(watch).await);
    assert!(finished.restarted.is_some());
    assert_eq!(
        fs::read(remote.path().join("image.bin")).unwrap(),
        rewritten
    );
}

/// #359: the device's file replaced meanwhile by one that shares the bytes
/// at the part's end (a configuration rewritten near its start) is not
/// spliced: old head, new tail. The resume starts over and says why.
#[tokio::test]
async fn a_download_whose_device_file_changed_only_at_its_start_starts_over() {
    let (server, remote) = sftp_server().await;
    let bytes = content(8 * MIB);
    let on_device = remote.path().join("image.bin");
    fs::write(&on_device, &bytes).unwrap();
    set_time(&on_device, 1_700_000_000);
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::download("/image.bin", &target).keep_part(true),
    );
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    kept(&partial);
    server.sftp_quirks().release();

    let mut rewritten = bytes.clone();
    rewritten[..16].copy_from_slice(b"a new first line");
    fs::write(&on_device, &rewritten).unwrap();
    set_time(&on_device, 1_700_000_100);
    let offer = transfers.check_resume(id).await.unwrap();
    assert_eq!(offer.bytes, 0);
    let why = offer.starts_over.expect("it starts over");
    assert!(why.contains("changed"), "{why}");

    let (_, watch) = transfers.resume(id).unwrap();
    let finished = done(outcome(watch).await);
    assert!(finished.restarted.is_some());
    assert_eq!(fs::read(&target).unwrap(), rewritten);
    assert!(!local.path().join(".image.bin.part").exists());
}

#[tokio::test]
async fn without_keep_part_a_cancelled_transfer_leaves_nothing_to_go_on_from() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    moving(&mut watch).await;
    transfers.cancel(id);
    server.sftp_quirks().release();
    assert_eq!(
        outcome(watch).await,
        Outcome::Cancelled {
            partial: Partial::RemovedFromDevice
        }
    );
    assert_eq!(transfers.resume_kind(id), ResumeKind::Nothing);
    assert_eq!(transfers.resume(id).err(), Some(ResumeError::Nothing));
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn closing_the_host_removes_a_part_that_would_have_been_kept() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (_, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    transfers.close(HOST);
    server.sftp_quirks().release();
    assert_eq!(
        outcome(watch).await,
        Outcome::Cancelled {
            partial: Partial::RemovedFromDevice
        }
    );
    assert_eq!(leftovers(&remote), 0);
}

#[tokio::test]
async fn scp_cannot_resume_and_the_transfer_says_so() {
    let (server, _remote) = scp_server().await;
    server.scp_quirk(ScpQuirk::StallMidway);
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(4 * MIB));
    let transfers = engine(&server).await;

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::upload(&path, "flash:image.bin").keep_part(true),
    );
    moving(&mut watch).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    assert_eq!(partial, Partial::MayRemainOnDevice);
    assert_eq!(transfers.resume_kind(id), ResumeKind::Scp);
    assert_eq!(transfers.check_resume(id).await, Err(ResumeError::Scp));
    assert_eq!(transfers.resume(id).err(), Some(ResumeError::Scp));
    assert_eq!(
        ResumeError::Scp.to_string(),
        "SCP cannot resume a transfer: it starts again from the beginning"
    );
}

// ---- #164: closing the host, eviction and a new try remove the kept parts

#[tokio::test]
async fn cancelling_then_closing_the_host_leaves_no_upload_part_on_the_device() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    kept(&partial);
    server.sftp_quirks().release();
    assert_eq!(leftovers(&remote), 1);

    transfers.close(HOST);
    let started = Instant::now();
    while transfers.busy(HOST) || leftovers(&remote) > 0 {
        assert!(started.elapsed() < WAIT, "the part is still on the device");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(transfers.resume_kind(id), ResumeKind::Nothing);
}

#[tokio::test]
async fn cancelling_then_closing_the_host_removes_the_local_part_of_a_download() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), content(8 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let target = local.path().join("image.bin");
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) = transfers.add(
        HOST,
        Transfer::download("/image.bin", &target).keep_part(true),
    );
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    let Outcome::Cancelled { partial } = outcome(watch).await else {
        panic!("not cancelled")
    };
    let part = PathBuf::from(kept(&partial));
    server.sftp_quirks().release();
    assert!(part.exists());

    transfers.close(HOST);
    assert!(!part.exists());
    assert_eq!(transfers.resume_kind(id), ResumeKind::Nothing);
}

#[tokio::test]
async fn a_new_transfer_to_the_same_target_removes_the_part_kept_before() {
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", &content(8 * MIB));
    let transfers = engine(&server).await;
    server.sftp_quirks().hold_from(2 * MIB as u64);

    let (id, mut watch) =
        transfers.add(HOST, Transfer::upload(&path, "/image.bin").keep_part(true));
    moving(&mut watch).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    transfers.cancel(id);
    kept(&match outcome(watch).await {
        Outcome::Cancelled { partial } => partial,
        other => panic!("{other:?}"),
    });
    server.sftp_quirks().release();
    assert_eq!(leftovers(&remote), 1);

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "/image.bin"));
    done(outcome(watch).await);
    let started = Instant::now();
    while leftovers(&remote) > 0 {
        assert!(started.elapsed() < WAIT, "the older part is still there");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(transfers.resume_kind(id), ResumeKind::Nothing);
}

#[tokio::test]
async fn an_ended_transfer_pushed_out_of_those_remembered_loses_its_part() {
    let (server, remote) = sftp_server().await;
    fs::write(remote.path().join("image.bin"), content(16 * MIB)).unwrap();
    let local = TempDir::new().unwrap();
    let transfers = engine(&server).await;
    let mut parts = Vec::new();
    for n in 0..66 {
        let target = local.path().join(format!("copy{n}.bin"));
        let (id, mut watch) = transfers.add(
            HOST,
            Transfer::download("/image.bin", &target).keep_part(true),
        );
        moving(&mut watch).await;
        transfers.cancel(id);
        let Outcome::Cancelled { partial } = outcome(watch).await else {
            panic!("not cancelled")
        };
        parts.push((id, PathBuf::from(kept(&partial))));
    }
    assert!(!parts[0].1.exists(), "the oldest part is still there");
    assert_eq!(transfers.resume_kind(parts[0].0), ResumeKind::Nothing);
    let (id, part) = parts.last().unwrap();
    assert!(part.exists());
    assert_eq!(transfers.resume_kind(*id), ResumeKind::Available);
}

/// The permission bits of the only hidden file in `folder`.
#[cfg(unix)]
fn mode_of_the_hidden_file(folder: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let hidden = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| entry.file_name().to_string_lossy().starts_with('.'))
        .expect("a hidden file");
    hidden.metadata().unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[tokio::test]
async fn the_copy_beside_a_private_file_is_private_while_it_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let private = |path: &Path| {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    };
    let (server, remote) = sftp_server().await;
    let local = TempDir::new().unwrap();
    let transfers = engine(&server).await;

    fs::write(remote.path().join("up.cfg"), b"old").unwrap();
    private(&remote.path().join("up.cfg"));
    let path = local_file(&local, "up.cfg", &content(8 * MIB));
    server.sftp_quirks().hold_from(MIB as u64);
    let (_, mut watch) = transfers.add(HOST, Transfer::upload(&path, "/up.cfg"));
    moving(&mut watch).await;
    assert_eq!(mode_of_the_hidden_file(remote.path()), 0o600);
    server.sftp_quirks().release();
    done(outcome(watch).await);

    fs::write(remote.path().join("down.cfg"), content(8 * MIB)).unwrap();
    let target = local_file(&local, "down.cfg", b"old");
    private(&target);
    server.sftp_quirks().hold_from(MIB as u64);
    let (_, mut watch) = transfers.add(HOST, Transfer::download("/down.cfg", &target));
    moving(&mut watch).await;
    assert_eq!(mode_of_the_hidden_file(local.path()), 0o600);
    server.sftp_quirks().release();
    done(outcome(watch).await);
}

// A file with a hole: no such size on a Windows disk without its room.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_download_larger_than_the_free_space_here_is_refused_before_it_starts() {
    let (server, remote) = sftp_server().await;
    let huge = fs::File::create(remote.path().join("huge.bin")).unwrap();
    huge.set_len(8 << 40).unwrap();
    let local = TempDir::new().unwrap();
    let target = local_file(&local, "huge.bin", b"the old copy");
    let transfers = engine(&server).await;
    let transfer = Transfer::download("/huge.bin", &target).keep_part(true);
    let (_, watch) = transfers.add(HOST, transfer);
    match outcome(watch).await {
        Outcome::Failed { error, partial } => {
            assert!(matches!(error, TransferError::NoRoomHere(_)), "{error:?}");
            assert!(error.to_string().contains("free space"), "{error}");
            assert_eq!(partial, Partial::Nothing);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read(&target).unwrap(), b"the old copy");
    assert_eq!(leftovers_local(&local), 0);
}
