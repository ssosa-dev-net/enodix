//! Several transfers to one host at a time (#167), through
//! `enodix_core::files::Transfers` against the test SSH server: up to the
//! host's limit run together (observed as how many have started while the
//! device holds their writes, not by timing), a limit of 1 keeps the order,
//! two transfers to one path never run together, a device that refuses an
//! extra connection is run on fewer with one notice, and cancelling one
//! leaves the others running.

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::files::{
    Connect, ConnectFailure, Connecting, FileConnection, Files, Link, Outcome, Status, Transfer,
    TransferWatch, Transfers, PARALLEL_DEFAULT, PARALLEL_MAX,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

const HOST: &str = "r1";

async fn files_at(server: &TestSshServer) -> Files {
    FileConnection::open_unattended(server.target(), known_hosts())
        .await
        .unwrap()
        .start_files(None)
        .await
        .unwrap()
}

/// An engine with [`HOST`] on SFTP, and the folder served.
async fn sftp_engine() -> (TestSshServer, TempDir, Transfers) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_sftp(remote.path());
    let transfers = Transfers::new();
    transfers.connect(HOST, Link::from(files_at(&server).await));
    (server, remote, transfers)
}

fn local_file(folder: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// How many of `watches` have left the waiting list and not ended.
fn started(watches: &[TransferWatch]) -> usize {
    watches
        .iter()
        .filter(|watch| !matches!(watch.status(), Status::Waiting | Status::Finished(_)))
        .count()
}

/// Waits until exactly `count` have started, then a moment more to see no
/// other does.
async fn started_settles_at(watches: &[TransferWatch], count: usize) {
    tokio::time::timeout(WAIT, async {
        while started(watches) < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the transfers start");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(started(watches), count);
}

async fn all_done(watches: Vec<TransferWatch>) {
    for watch in watches {
        match tokio::time::timeout(WAIT, watch.outcome())
            .await
            .expect("the transfer ends")
        {
            Outcome::Done(_) => {}
            other => panic!("not done: {other:?}"),
        }
    }
}

#[test]
fn the_limit_starts_at_three_and_is_held_between_one_and_eight() {
    let transfers = Transfers::new();
    assert_eq!(transfers.parallel(HOST), PARALLEL_DEFAULT);
    assert_eq!(PARALLEL_DEFAULT, 3);
    transfers.set_parallel(HOST, 0);
    assert_eq!(transfers.parallel(HOST), 1);
    transfers.set_parallel(HOST, 100);
    assert_eq!(transfers.parallel(HOST), PARALLEL_MAX);
    transfers.set_parallel(HOST, 5);
    assert_eq!(transfers.parallel(HOST), 5);
}

#[tokio::test]
async fn transfers_overlap_up_to_the_limit() {
    let (server, remote, transfers) = sftp_engine().await;
    let local = TempDir::new().unwrap();
    server.sftp_quirks().hold_from(0);
    let watches: Vec<TransferWatch> = (0..5)
        .map(|n| {
            let file = local_file(&local, &format!("f{n}.bin"), b"some bytes");
            transfers
                .add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
                .1
        })
        .collect();
    // Three run at once while the device holds them; two wait.
    started_settles_at(&watches, 3).await;
    assert_eq!(transfers.running_all(HOST).len(), 3);
    assert_eq!(transfers.waiting(HOST).len(), 2);
    // The first three, in the order added.
    for watch in &watches[3..] {
        assert!(matches!(watch.status(), Status::Waiting));
    }
    server.sftp_quirks().release();
    all_done(watches).await;
    for n in 0..5 {
        assert_eq!(
            fs::read(remote.path().join(format!("f{n}.bin"))).unwrap(),
            b"some bytes"
        );
    }
}

#[tokio::test]
async fn raising_the_limit_starts_waiting_transfers_at_once() {
    let (server, _remote, transfers) = sftp_engine().await;
    let local = TempDir::new().unwrap();
    transfers.set_parallel(HOST, 1);
    server.sftp_quirks().hold_from(0);
    let watches: Vec<TransferWatch> = (0..4)
        .map(|n| {
            let file = local_file(&local, &format!("f{n}.bin"), b"x");
            transfers
                .add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
                .1
        })
        .collect();
    started_settles_at(&watches, 1).await;
    transfers.set_parallel(HOST, 4);
    started_settles_at(&watches, 4).await;
    server.sftp_quirks().release();
    all_done(watches).await;
}

#[tokio::test]
async fn a_limit_of_one_keeps_the_order() {
    let (server, remote, transfers) = sftp_engine().await;
    let local = TempDir::new().unwrap();
    transfers.set_parallel(HOST, 1);
    server.sftp_quirks().hold_from(0);
    let watches: Vec<TransferWatch> = (0..4)
        .map(|n| {
            let file = local_file(&local, &format!("f{n}.bin"), b"x");
            transfers
                .add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
                .1
        })
        .collect();
    started_settles_at(&watches, 1).await;
    // The first is the one running.
    assert!(!matches!(watches[0].status(), Status::Waiting));
    server.sftp_quirks().release();
    // Watching until all end: never two started and unfinished at once,
    // and each starts only after the one before it ended.
    tokio::time::timeout(WAIT, async {
        loop {
            let alive = started(&watches);
            assert!(alive <= 1, "{alive} ran together");
            for pair in watches.windows(2) {
                if !matches!(pair[0].status(), Status::Finished(_)) {
                    assert!(matches!(pair[1].status(), Status::Waiting));
                }
            }
            if watches
                .iter()
                .all(|watch| matches!(watch.status(), Status::Finished(_)))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("they end");
    for n in 0..4 {
        assert!(remote.path().join(format!("f{n}.bin")).exists());
    }
}

#[tokio::test]
async fn one_remote_path_is_never_written_by_two_transfers_at_once() {
    let (server, remote, transfers) = sftp_engine().await;
    let first = TempDir::new().unwrap();
    let second = TempDir::new().unwrap();
    let other = TempDir::new().unwrap();
    server.sftp_quirks().hold_from(0);
    let a = local_file(&first, "same.cfg", b"first");
    let b = local_file(&second, "same.cfg", b"second");
    let c = local_file(&other, "other.cfg", b"third");
    let watches: Vec<TransferWatch> = vec![
        transfers.add(HOST, Transfer::upload(a, "/same.cfg")).1,
        transfers.add(HOST, Transfer::upload(b, "/same.cfg")).1,
        transfers.add(HOST, Transfer::upload(c, "/other.cfg")).1,
    ];
    // The second waits for the first though there is room; the third, to
    // another path, goes by it.
    started_settles_at(&watches, 2).await;
    assert!(matches!(watches[1].status(), Status::Waiting));
    assert!(!matches!(watches[2].status(), Status::Waiting));
    server.sftp_quirks().release();
    all_done(watches).await;
    // The one added last wrote last.
    assert_eq!(fs::read(remote.path().join("same.cfg")).unwrap(), b"second");
}

#[tokio::test]
async fn cancelling_one_leaves_the_others_running() {
    let (server, remote, transfers) = sftp_engine().await;
    let local = TempDir::new().unwrap();
    server.sftp_quirks().hold_from(0);
    let added: Vec<_> = (0..3)
        .map(|n| {
            let file = local_file(&local, &format!("f{n}.bin"), b"some bytes");
            transfers.add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
        })
        .collect();
    let watches: Vec<TransferWatch> = added.iter().map(|(_, watch)| watch.clone()).collect();
    started_settles_at(&watches, 3).await;
    assert!(transfers.cancel(added[1].0));
    // The cancelled one winds down (it removes its partial file over the
    // held connection) while the others stay running.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!matches!(watches[0].status(), Status::Finished(_)));
    assert!(!matches!(watches[2].status(), Status::Finished(_)));
    server.sftp_quirks().release();
    let mut watches = watches.into_iter();
    let (one, two, three) = (
        watches.next().unwrap(),
        watches.next().unwrap(),
        watches.next().unwrap(),
    );
    assert!(matches!(
        tokio::time::timeout(WAIT, two.outcome()).await.unwrap(),
        Outcome::Cancelled { .. }
    ));
    all_done(vec![one, three]).await;
    assert!(remote.path().join("f0.bin").exists());
    assert!(remote.path().join("f2.bin").exists());
    assert!(!remote.path().join("f1.bin").exists());
}

/// SCP connections that refuse the third attempt once, as a device that
/// takes two sessions at a time does, and hold the first two a moment so
/// that they still run when it is refused.
struct Refusing {
    inner: Files,
    calls: AtomicUsize,
    refused: Mutex<Option<usize>>,
}

impl Connect for Refusing {
    fn connect(&self) -> Connecting<'_> {
        Box::pin(async move {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 3 {
                *self.refused.lock().unwrap() = Some(call);
                return Err(ConnectFailure::Refused(
                    "the device closed the connection before the login began".into(),
                ));
            }
            if call < 3 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            match &self.inner {
                Files::Scp(scp) => Connect::connect(scp).await,
                Files::Sftp { .. } => unreachable!("an SCP-only server"),
            }
        })
    }
}

#[tokio::test]
async fn a_refused_extra_connection_falls_back_to_fewer_and_says_so_once() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let inner = files_at(&server).await;
    let refusing = Refusing {
        inner,
        calls: AtomicUsize::new(0),
        refused: Mutex::new(None),
    };
    let transfers = Transfers::new();
    let notices = Arc::new(Mutex::new(Vec::<String>::new()));
    let heard = notices.clone();
    transfers.on_notice(HOST, 1, move |text| heard.lock().unwrap().push(text));
    let again = notices.clone();
    transfers.on_notice(HOST, 2, move |text| again.lock().unwrap().push(text));
    transfers.connect(HOST, Link::scp(refusing));
    // Over SCP the default is one at a time: three is asked for here.
    assert_eq!(transfers.parallel(HOST), 1);
    transfers.set_parallel(HOST, 3);
    let local = TempDir::new().unwrap();
    let watches: Vec<TransferWatch> = (0..5)
        .map(|n| {
            let file = local_file(&local, &format!("f{n}.bin"), b"some bytes");
            transfers
                .add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
                .1
        })
        .collect();
    // No transfer fails: the refused one waits its turn.
    all_done(watches).await;
    for n in 0..5 {
        assert_eq!(
            fs::read(remote.path().join(format!("f{n}.bin"))).unwrap(),
            b"some bytes"
        );
    }
    assert_eq!(transfers.parallel(HOST), 2);
    // Once, told to each of the host's two tabs.
    let said = notices.lock().unwrap().clone();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("2 at a time"), "{said:?}");
}

#[tokio::test]
async fn a_failed_connection_with_nothing_else_running_still_fails() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    struct Never;
    impl Connect for Never {
        fn connect(&self) -> Connecting<'_> {
            Box::pin(async { Err(ConnectFailure::Failed("no route".into())) })
        }
    }
    let transfers = Transfers::new();
    transfers.connect(HOST, Link::scp(Never));
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "a.bin", b"x");
    let (_, watch) = transfers.add(HOST, Transfer::upload(file, "/a.bin"));
    assert!(matches!(
        tokio::time::timeout(WAIT, watch.outcome()).await.unwrap(),
        Outcome::Failed { .. }
    ));
    assert_eq!(transfers.parallel(HOST), PARALLEL_DEFAULT);
}

/// Counts its attempts; the second one fails as a wrong password does, the
/// first one holds a moment so that it still runs.
struct WrongPassword {
    inner: Files,
    calls: AtomicUsize,
    fail: fn() -> ConnectFailure,
}

impl Connect for WrongPassword {
    fn connect(&self) -> Connecting<'_> {
        Box::pin(async move {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 2 {
                return Err((self.fail)());
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
            match &self.inner {
                Files::Scp(scp) => Connect::connect(scp).await,
                Files::Sftp { .. } => unreachable!("an SCP-only server"),
            }
        })
    }
}

#[tokio::test]
async fn a_failed_login_with_another_transfer_running_is_one_attempt_and_one_failure() {
    for fail in [
        (|| ConnectFailure::Failed("authentication failed".into())) as fn() -> ConnectFailure,
        || ConnectFailure::Failed("the one-time code was rejected".into()),
        || ConnectFailure::Failed("no route to host".into()),
    ] {
        let server = TestSshServer::start().await;
        let remote = TempDir::new().unwrap();
        server.serve_scp(remote.path());
        let connect = WrongPassword {
            inner: files_at(&server).await,
            calls: AtomicUsize::new(0),
            fail,
        };
        let transfers = Transfers::new();
        transfers.set_parallel(HOST, 2);
        let connect = Arc::new(connect);
        struct Shared(Arc<WrongPassword>);
        impl Connect for Shared {
            fn connect(&self) -> Connecting<'_> {
                self.0.connect()
            }
        }
        transfers.connect(HOST, Link::scp(Shared(connect.clone())));
        let local = TempDir::new().unwrap();
        let watches: Vec<TransferWatch> = (0..2)
            .map(|n| {
                let file = local_file(&local, &format!("f{n}.bin"), b"x");
                transfers
                    .add(HOST, Transfer::upload(file, format!("/f{n}.bin")))
                    .1
            })
            .collect();
        let mut failed = 0;
        for watch in watches {
            match tokio::time::timeout(WAIT, watch.outcome()).await.unwrap() {
                Outcome::Failed { .. } => failed += 1,
                Outcome::Done(_) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(failed, 1);
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Two attempts, one for each transfer: the failed one is not tried
        // again, and the limit stays.
        assert_eq!(connect.calls.load(Ordering::SeqCst), 2);
        assert_eq!(transfers.parallel(HOST), 2);
    }
}

#[tokio::test]
async fn a_download_and_an_upload_of_one_local_file_exclude_each_other() {
    let (server, remote, transfers) = sftp_engine().await;
    fs::write(remote.path().join("r.bin"), b"remote").unwrap();
    let local = TempDir::new().unwrap();
    let file = local_file(&local, "Same.bin", b"local");
    server.sftp_quirks().hold_from(0);
    // The download writes the file the upload reads (on Windows, spelled
    // in another case).
    let other_case = if cfg!(windows) {
        local.path().join("SAME.BIN")
    } else {
        file.clone()
    };
    let up = transfers.add(HOST, Transfer::upload(file, "/up.bin")).1;
    let down = transfers
        .add(HOST, Transfer::download("/r.bin", other_case))
        .1;
    let watches = vec![up, down];
    started_settles_at(&watches, 1).await;
    assert!(matches!(watches[1].status(), Status::Waiting));
    server.sftp_quirks().release();
    all_done(watches).await;
}

#[tokio::test]
async fn the_default_is_three_over_sftp_and_one_over_scp() {
    let (_server, _remote, transfers) = sftp_engine().await;
    assert_eq!(transfers.parallel(HOST), 3);
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_scp(folder.path());
    let scp = Transfers::new();
    scp.connect(HOST, Link::from(files_at(&server).await));
    assert_eq!(scp.parallel(HOST), 1);
}

/// SCP connections whose first attempt panics, as a fault in the code
/// handling a device's bytes would; the later ones connect.
struct PanicsOnce {
    inner: Files,
    calls: AtomicUsize,
}

impl Connect for PanicsOnce {
    fn connect(&self) -> Connecting<'_> {
        Box::pin(async move {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("a fault on the device's bytes");
            }
            match &self.inner {
                Files::Scp(scp) => Connect::connect(scp).await,
                Files::Sftp { .. } => unreachable!("an SCP-only server"),
            }
        })
    }
}

#[tokio::test]
async fn a_transfer_that_panics_fails_with_a_reason_and_the_hosts_queue_goes_on() {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    let transfers = Transfers::new();
    transfers.connect(
        HOST,
        Link::scp(PanicsOnce {
            inner: files_at(&server).await,
            calls: AtomicUsize::new(0),
        }),
    );
    // SCP's one at a time: the second waits behind the one that panics.
    assert_eq!(transfers.parallel(HOST), 1);
    let local = TempDir::new().unwrap();
    let (_, first) = transfers.add(
        HOST,
        Transfer::upload(local_file(&local, "a.bin", b"a"), "/a.bin"),
    );
    let (_, second) = transfers.add(
        HOST,
        Transfer::upload(local_file(&local, "b.bin", b"b"), "/b.bin"),
    );

    match tokio::time::timeout(WAIT, first.outcome()).await.unwrap() {
        Outcome::Failed { error, partial } => {
            let said = format!("{error}; {partial}");
            assert!(said.contains("fault in the app"), "{said}");
            assert!(said.contains("a fault on the device's bytes"), "{said}");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
    all_done(vec![second]).await;
    assert_eq!(fs::read(remote.path().join("b.bin")).unwrap(), b"b");
    assert!(!transfers.busy(HOST), "nothing left running");

    // And later ones still run.
    let (_, third) = transfers.add(
        HOST,
        Transfer::upload(local_file(&local, "c.bin", b"c"), "/c.bin"),
    );
    all_done(vec![third]).await;
}
