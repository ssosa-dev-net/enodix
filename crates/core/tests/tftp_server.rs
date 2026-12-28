//! The temporary TFTP server (#137), driven by a TFTP client the way a
//! device drives it (`support::tftp`): files fetched and sent, options,
//! and everything a hostile device could try (names outside the folder,
//! links, an address not allowed, too many requests), observed as the
//! packets the device gets back, the files in the folder and the server's
//! log.

mod support;

use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::serve::tftp::{
    TftpEnd, TftpOperation, TftpOptions, TftpOutcome, TftpServer, TftpStatus, FIRST_ANSWER_WAIT,
    MAX_TRANSFERS_PER_ADDRESS, REQUESTS_PER_ADDRESS,
};
use enodix_core::serve::{address_facing, machine_addresses, Peers};
use enodix_core::session::{
    DeviceReach, JumpHost, Proxy, ProxyAddress, ProxyKind, SessionDevice, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshTarget, TerminalSize,
};
use support::proxies::TestProxy;
use support::telnet::TestTelnetServer;
use support::tftp;
use support::TestSshServer;
use tempfile::TempDir;

const LOOPBACK: &str = "127.0.0.1:0";

/// TFTP's codes for a missing file, an access refused, a full disk and an
/// illegal operation.
const NOT_FOUND: u16 = 1;
const ACCESS: u16 = 2;
const DISK_FULL: u16 = 3;
const ILLEGAL: u16 = 4;

/// A folder to serve (`served`, inside a temporary one that also holds
/// `secret.txt`, outside it).
struct Folder {
    _temp: TempDir,
    served: std::path::PathBuf,
    outside: std::path::PathBuf,
}

fn folder() -> Folder {
    let temp = TempDir::new().unwrap();
    let served = temp.path().join("served");
    fs::create_dir(&served).unwrap();
    fs::write(temp.path().join("secret.txt"), b"not for devices").unwrap();
    Folder {
        outside: temp.path().to_path_buf(),
        served,
        _temp: temp,
    }
}

fn options(folder: &Folder, peers: Peers) -> TftpOptions {
    TftpOptions::new(&folder.served, LOOPBACK.parse().unwrap(), peers)
}

async fn start(options: TftpOptions) -> TftpServer {
    TftpServer::start(options).await.unwrap()
}

/// Bytes that differ from block to block.
fn content(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i * 7 + i / 512) as u8).collect()
}

/// The log's last line for `file`.
fn last_for(status: &TftpStatus, file: &str) -> TftpOutcome {
    status
        .log
        .iter()
        .rev()
        .find(|entry| entry.file == file)
        .unwrap_or_else(|| panic!("no log line for {file:?}: {:?}", status.log))
        .outcome
        .clone()
}

/// Waits until the log's line for `file` is no longer in progress.
async fn settled(server: &TftpServer, file: &str) -> TftpOutcome {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let outcome = last_for(&server.status(), file);
        if !matches!(outcome, TftpOutcome::InProgress { .. }) {
            return outcome;
        }
        assert!(Instant::now() < until, "{file} still in progress");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn refused(outcome: &TftpOutcome) -> String {
    match outcome {
        TftpOutcome::Refused { reason } => reason.clone(),
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_device_fetches_a_file_and_the_log_says_so() {
    let folder = folder();
    let image = content(512 * 3 + 100);
    fs::write(folder.served.join("c2900.bin"), &image).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    assert!(server.listening());

    let fetched = tftp::get(server.address(), "c2900.bin").await.unwrap();

    assert_eq!(fetched, image);
    let status = server.status();
    let entry = status.log.last().unwrap();
    assert_eq!(entry.operation, TftpOperation::Read);
    assert_eq!(entry.peer.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
    assert_eq!(
        settled(&server, "c2900.bin").await,
        TftpOutcome::Sent {
            bytes: image.len() as u64
        }
    );
}

#[tokio::test]
async fn a_file_of_whole_blocks_and_an_empty_file_are_fetched_whole() {
    let folder = folder();
    let whole = content(1024);
    fs::write(folder.served.join("whole.bin"), &whole).unwrap();
    fs::write(folder.served.join("empty.cfg"), b"").unwrap();
    fs::create_dir(folder.served.join("configs")).unwrap();
    fs::write(
        folder.served.join("configs").join("r1.cfg"),
        b"hostname r1\n",
    )
    .unwrap();
    let server = start(options(&folder, Peers::Any)).await;

    assert_eq!(
        tftp::get(server.address(), "whole.bin").await.unwrap(),
        whole
    );
    assert_eq!(tftp::get(server.address(), "empty.cfg").await.unwrap(), b"");
    assert_eq!(
        tftp::get(server.address(), "configs/r1.cfg").await.unwrap(),
        b"hostname r1\n"
    );
    assert_eq!(
        tftp::get(server.address(), "configs\\r1.cfg")
            .await
            .unwrap(),
        b"hostname r1\n"
    );
    let missing = tftp::get(server.address(), "missing.bin")
        .await
        .unwrap_err();
    assert_eq!(missing.code(), Some(NOT_FOUND));
    assert_eq!(
        refused(&settled(&server, "missing.bin").await),
        "no such file"
    );
}

#[tokio::test]
async fn the_block_size_transfer_size_and_timeout_options_are_answered() {
    let folder = folder();
    let image = content(20_000);
    fs::write(folder.served.join("ios.bin"), &image).unwrap();
    let server = start(options(&folder, Peers::Any)).await;

    let (data, acknowledged) = tftp::get_with(
        server.address(),
        "ios.bin",
        &[("blksize", "1428"), ("tsize", "0"), ("timeout", "5")],
    )
    .await
    .unwrap();
    assert_eq!(data, image);
    assert_eq!(
        acknowledged,
        vec![
            ("blksize".to_string(), "1428".to_string()),
            ("timeout".to_string(), "5".to_string()),
            ("tsize".to_string(), "20000".to_string()),
        ]
    );

    // A block size above the server's largest gets the largest; one RFC
    // 2348 does not allow, and a timeout above the largest, are ignored.
    let (data, acknowledged) = tftp::get_with(server.address(), "ios.bin", &[("BLKSIZE", "65464")])
        .await
        .unwrap();
    assert_eq!(data, image);
    assert_eq!(
        acknowledged,
        vec![("blksize".to_string(), "8192".to_string())]
    );
    let (data, acknowledged) = tftp::get_with(
        server.address(),
        "ios.bin",
        &[("blksize", "4"), ("timeout", "11"), ("windowsize", "8")],
    )
    .await
    .unwrap();
    assert_eq!(data, image);
    assert!(acknowledged.is_empty(), "{acknowledged:?}");
}

#[tokio::test]
async fn uploads_are_refused_unless_the_user_allowed_them() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;

    let failure = tftp::put(server.address(), "running.cfg", b"hostname r1\n")
        .await
        .unwrap_err();

    assert_eq!(failure.code(), Some(ACCESS));
    assert!(!folder.served.join("running.cfg").exists());
    let status = server.status();
    assert!(!status.allow_write);
    assert_eq!(status.log.last().unwrap().operation, TftpOperation::Write);
    assert!(refused(&last_for(&status, "running.cfg")).contains("no uploads"));
}

#[tokio::test]
async fn an_upload_never_replaces_a_file() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"the original").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let config = content(1500);

    tftp::put(server.address(), "r1.cfg", &config)
        .await
        .unwrap();
    assert_eq!(
        settled(&server, "r1.cfg").await,
        TftpOutcome::Received {
            bytes: 1500,
            saved_as: "r1 (2).cfg".into()
        }
    );
    tftp::put(server.address(), "r1.cfg", b"again")
        .await
        .unwrap();
    assert_eq!(
        settled(&server, "r1.cfg").await,
        TftpOutcome::Received {
            bytes: 5,
            saved_as: "r1 (3).cfg".into()
        }
    );
    tftp::put(server.address(), "new.cfg", b"").await.unwrap();

    assert_eq!(
        fs::read(folder.served.join("r1.cfg")).unwrap(),
        b"the original"
    );
    assert_eq!(fs::read(folder.served.join("r1 (2).cfg")).unwrap(), config);
    assert_eq!(
        fs::read(folder.served.join("r1 (3).cfg")).unwrap(),
        b"again"
    );
    assert_eq!(fs::read(folder.served.join("new.cfg")).unwrap(), b"");
}

#[tokio::test]
async fn an_upload_with_options_is_taken_into_an_existing_folder_only() {
    let folder = folder();
    fs::create_dir(folder.served.join("backups")).unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let config = content(5000);

    let acknowledged = tftp::put_with(
        server.address(),
        "backups/r2.cfg",
        &config,
        &[("blksize", "1024"), ("tsize", "5000")],
    )
    .await
    .unwrap();

    assert_eq!(
        acknowledged,
        vec![
            ("blksize".to_string(), "1024".to_string()),
            ("tsize".to_string(), "5000".to_string()),
        ]
    );
    assert_eq!(
        fs::read(folder.served.join("backups").join("r2.cfg")).unwrap(),
        config
    );
    let failure = tftp::put(server.address(), "nowhere/r2.cfg", b"x")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(NOT_FOUND));
    assert!(!folder.served.join("nowhere").exists());
}

#[tokio::test]
async fn an_upload_over_the_size_cap_is_refused_and_removed() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    options.max_upload = 1000;
    let server = start(options).await;

    // Announced too large: refused before a file is made.
    let failure = tftp::put_with(
        server.address(),
        "big.bin",
        &content(10),
        &[("tsize", "5000")],
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code(), Some(DISK_FULL));
    assert!(refused(&settled(&server, "big.bin").await).contains("too large"));

    // Not announced: stopped at the cap, the part removed.
    let failure = tftp::put(server.address(), "huge.bin", &content(3000))
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(DISK_FULL));
    assert!(matches!(
        settled(&server, "huge.bin").await,
        TftpOutcome::Failed { .. }
    ));
    assert!(!folder.served.join("huge.bin").exists());
    assert_eq!(fs::read_dir(&folder.served).unwrap().count(), 0);
}

#[tokio::test]
async fn names_outside_the_folder_or_of_devices_are_refused() {
    let folder = folder();
    fs::write(folder.served.join("ok.cfg"), b"ok").unwrap();
    let outside = folder.outside.join("secret.txt");
    let absolute = outside.to_string_lossy().into_owned();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    for name in [
        "../secret.txt",
        "..\\secret.txt",
        "sub/../../secret.txt",
        absolute.as_str(),
        "/etc/passwd",
        "C:\\Windows\\win.ini",
        "C:secret.txt",
        "\\\\server\\share\\x",
        "ok.cfg:hidden",
        "CON",
        "nul.txt",
        "COM1",
        "ok.cfg.",
        "",
    ] {
        let failure = tftp::get(server.address(), name).await.unwrap_err();
        assert!(
            matches!(failure.code(), Some(ACCESS) | Some(NOT_FOUND)),
            "{name:?}: {failure:?}"
        );
        let reason = refused(&settled(&server, name).await);
        assert_ne!(reason, "", "{name:?}");
        let failure = tftp::put(server.address(), name, b"overwritten")
            .await
            .unwrap_err();
        assert!(failure.code().is_some(), "{name:?}: {failure:?}");
    }
    assert_eq!(fs::read(&outside).unwrap(), b"not for devices");
    assert_eq!(fs::read(folder.served.join("ok.cfg")).unwrap(), b"ok");
    let entries: Vec<_> = fs::read_dir(&folder.served)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("ok.cfg")]);
}

/// Makes `link` a link to the folder `target`: a junction on Windows
/// (no privileges needed), a symbolic link elsewhere.
fn folder_link(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Makes `link` a link to the file `target`, if the system lets this
/// account (Windows needs Developer Mode or privileges for one).
fn file_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, link).is_ok();
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link).is_ok();
}

#[tokio::test]
async fn links_and_junctions_out_of_the_folder_are_refused() {
    let folder = folder();
    let elsewhere = folder.outside.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("image.bin"), b"outside").unwrap();
    folder_link(&elsewhere, &folder.served.join("out"));
    let file_linked = file_link(
        &folder.outside.join("secret.txt"),
        &folder.served.join("secret.txt"),
    );
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    let failure = tftp::get(server.address(), "out/image.bin")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(ACCESS));
    assert!(refused(&settled(&server, "out/image.bin").await).contains("link"));
    let failure = tftp::put(server.address(), "out/new.bin", b"x")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(ACCESS));
    assert!(!elsewhere.join("new.bin").exists());

    if file_linked {
        let failure = tftp::get(server.address(), "secret.txt").await.unwrap_err();
        assert_eq!(failure.code(), Some(ACCESS));
        assert!(refused(&settled(&server, "secret.txt").await).contains("link"));
    }
}

/// Of `names`, those the folder has as 8.3 short names of its files: a
/// volume may make none (`fsutil 8dot3name`).
#[cfg(windows)]
fn short_names<'a>(folder: &Path, names: &[&'a str]) -> Vec<&'a str> {
    names
        .iter()
        .copied()
        .filter(|name| fs::symlink_metadata(folder.join(name)).is_ok())
        .collect()
}

#[cfg(windows)]
#[tokio::test]
async fn a_file_or_folder_is_never_served_by_its_short_name() {
    let folder = folder();
    let served = &folder.served;
    fs::write(served.join("r1.cfg.enodix-partial"), b"half").unwrap();
    fs::write(served.join(" leading.txt"), b"hidden").unwrap();
    fs::create_dir(served.join(" cfgs")).unwrap();
    fs::write(served.join(" cfgs").join("r2.cfg"), b"inside").unwrap();
    let files = short_names(served, &["R1CFG~1.ENO", "LEADIN~1.TXT"]);
    let folders = short_names(served, &["CFGS~1"]);
    if files.is_empty() && folders.is_empty() {
        eprintln!("skipped: this volume makes no 8.3 short names");
        return;
    }
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    let mut names: Vec<String> = files.iter().map(|name| name.to_string()).collect();
    names.extend(folders.iter().map(|name| format!("{name}/r2.cfg")));
    for name in &names {
        let failure = tftp::get(server.address(), name).await.unwrap_err();
        assert_eq!(failure.code(), Some(ACCESS), "{name}: {failure:?}");
        assert!(refused(&settled(&server, name).await).contains("own name"));
    }
    for name in &folders {
        let upload = format!("{name}/new.cfg");
        let failure = tftp::put(server.address(), &upload, b"x")
            .await
            .unwrap_err();
        assert_eq!(failure.code(), Some(ACCESS), "{upload}: {failure:?}");
    }
    let inside: Vec<_> = fs::read_dir(served.join(" cfgs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(inside, vec![std::ffi::OsString::from("r2.cfg")]);
}

#[tokio::test]
async fn an_address_not_allowed_gets_no_reply_and_is_logged() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let other: IpAddr = "192.0.2.1".parse().unwrap();
    let server = start(options(&folder, Peers::Only(vec![other]))).await;

    assert!(tftp::ignored(server.address(), "image.bin").await);
    let status = server.status();
    assert_eq!(status.peers, Some(vec![other]));
    assert!(refused(&last_for(&status, "image.bin")).contains("not allowed"));
}

fn open_sessions(manager: &SessionManager) -> Peers {
    Peers::OpenSessions {
        sessions: manager.clone(),
        also: Vec::new(),
    }
}

/// Opens `target` in `manager` and waits until it has connected.
async fn connected(manager: &SessionManager, target: SessionTarget) -> (SessionId, SessionEvents) {
    let (id, mut events) = manager.open(target, TerminalSize { cols: 80, rows: 24 });
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connecting
    );
    assert_eq!(
        support::next_state(&mut events).await,
        SessionState::Connected
    );
    (id, events)
}

fn loopback() -> IpAddr {
    "127.0.0.1".parse().unwrap()
}

/// The device of a session reached straight is answered at the address
/// its socket is connected to, not at what its name resolves to here
/// (#352): `localhost` may stand for `::1` too, which is not answered.
#[tokio::test]
async fn limited_to_the_open_sessions_it_answers_their_devices_only() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let manager = support::manager();
    let server = start(options(&folder, open_sessions(&manager))).await;
    assert!(server.status().peers_follow_sessions);
    assert_eq!(server.status().peers, Some(vec![]));

    // No session: 127.0.0.1 is not answered.
    assert!(tftp::ignored(server.address(), "image.bin").await);

    // A session to a device on 127.0.0.1, by name, opens: it is answered
    // at once.
    let device = TestTelnetServer::start().await;
    let mut target = device.target();
    target.host = "localhost".into();
    let (id, _events) = connected(&manager, SessionTarget::Telnet(target)).await;
    assert_eq!(
        manager.session_devices(),
        vec![SessionDevice {
            host: "localhost".into(),
            reach: DeviceReach::Direct {
                address: loopback()
            },
        }]
    );
    assert_eq!(server.status().peers, Some(vec![loopback()]));
    assert_eq!(
        tftp::get(server.address(), "image.bin").await.unwrap(),
        b"image"
    );

    // It closes: no longer.
    manager.close(id).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while server.status().peers != Some(vec![]) {
        assert!(
            Instant::now() < until,
            "the closed session's address is still allowed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(tftp::ignored(server.address(), "image.bin").await);
}

/// An SSH session reached straight gives its socket's address too.
#[tokio::test]
async fn an_ssh_session_reached_straight_is_answered() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let device = TestSshServer::start().await;
    let manager = support::manager();
    let _session = connected(&manager, SessionTarget::Ssh(device.target())).await;
    assert_eq!(manager.device_addresses(), vec![loopback()]);
    let server = start(options(&folder, open_sessions(&manager))).await;
    assert_eq!(
        tftp::get(server.address(), "image.bin").await.unwrap(),
        b"image"
    );
}

fn bastion(server: &TestSshServer) -> JumpHost {
    let target = server.target();
    JumpHost {
        name: "bastion".into(),
        host: target.host,
        port: target.port,
        username: target.username,
        auth: target.auth,
        legacy_crypto: false,
        connect_timeout: target.connect_timeout,
        owner: None,
    }
}

/// A session through a jump host or a proxy allows nothing by itself
/// (#352): what its device sends from is not known here, and the address
/// it was given may be another machine's on this network. An address the
/// user typed is answered.
#[tokio::test]
async fn sessions_through_a_jump_host_or_a_proxy_allow_nothing_by_themselves() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let manager = support::manager();
    let jump = TestSshServer::start().await;

    // Telnet and SSH through the jump host, to devices on 127.0.0.1.
    let telnet = TestTelnetServer::start().await;
    let mut target = telnet.target();
    target.jump_hosts = vec![bastion(&jump)];
    let _telnet = connected(&manager, SessionTarget::Telnet(target)).await;
    let ssh = TestSshServer::start().await;
    let target = SshTarget {
        jump_hosts: vec![bastion(&jump)],
        ..ssh.target()
    };
    let _ssh = connected(&manager, SessionTarget::Ssh(target)).await;
    assert_eq!(jump.forwarded(), 2);

    // Telnet through a SOCKS5 proxy, to a device on 127.0.0.1.
    let proxied = TestTelnetServer::start().await;
    let proxy = TestProxy::socks5().await;
    let mut target = proxied.target();
    target.proxy = Some(Proxy::new(ProxyAddress {
        kind: ProxyKind::Socks5,
        host: "127.0.0.1".into(),
        port: proxy.port(),
    }));
    let _proxied = connected(&manager, SessionTarget::Telnet(target)).await;
    assert_eq!(proxy.connections(), 1);

    let reaches: Vec<DeviceReach> = manager
        .session_devices()
        .into_iter()
        .map(|device| device.reach)
        .collect();
    assert_eq!(
        reaches,
        vec![DeviceReach::JumpHost, DeviceReach::Proxy],
        "{:?}",
        manager.session_devices()
    );
    assert!(manager.device_addresses().is_empty());

    let server = start(options(&folder, open_sessions(&manager))).await;
    assert_eq!(server.status().peers, Some(vec![]));
    assert!(tftp::ignored(server.address(), "image.bin").await);
    server.stop().await;

    // The address the user typed for them.
    let typed = Peers::OpenSessions {
        sessions: manager.clone(),
        also: vec![loopback()],
    };
    let server = start(options(&folder, typed)).await;
    assert_eq!(server.status().peers, Some(vec![loopback()]));
    assert_eq!(
        tftp::get(server.address(), "image.bin").await.unwrap(),
        b"image"
    );
}

#[tokio::test]
async fn the_time_limit_stops_it_and_frees_the_port() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let mut options = options(&folder, Peers::Any);
    // Its port is listened on again below.
    options.address.set_ip(support::own_loopback());
    options.time_limit = Duration::from_millis(1500);
    let server = start(options).await;
    let address = server.address();
    let status = server.status();
    assert_eq!(status.stops_at - status.started_at, 1500);
    assert_eq!(tftp::get(address, "image.bin").await.unwrap(), b"image");

    tokio::time::timeout(Duration::from_secs(5), server.stopped())
        .await
        .expect("still listening after its time limit");

    assert!(!server.listening());
    assert_eq!(server.status().ended, Some(TftpEnd::TimeUp));
    assert!(tftp::ignored(address, "image.bin").await);
    std::net::UdpSocket::bind(address).expect("the port is still held");
}

#[tokio::test]
async fn a_longer_time_limit_than_allowed_is_cut() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.time_limit = Duration::from_secs(24 * 60 * 60);
    let server = start(options).await;
    let status = server.status();
    assert_eq!(
        Duration::from_millis(status.stops_at - status.started_at),
        enodix_core::serve::tftp::MAX_TIME_LIMIT
    );
}

#[tokio::test]
async fn stopping_ends_the_transfers_going_on() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(4096)).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = tftp::device().await;
    device
        .send_to(&tftp::request(1, "image.bin", &[]), server.address())
        .await
        .unwrap();
    let (first, _) = tftp::receive(&device, tftp::WAIT).await.unwrap();
    assert_eq!(&first[..4], &[0, 3, 0, 1]);
    assert_eq!(server.status().transfers, 1);

    tokio::time::timeout(Duration::from_secs(5), server.stop())
        .await
        .expect("the stop did not end");

    // The device is told (after the block it never acknowledged, which
    // may come again first).
    let mut told = false;
    while let Some((packet, _)) = tftp::receive(&device, Duration::from_secs(2)).await {
        if packet[..2] == [0, 5] {
            told = true;
            break;
        }
    }
    assert!(told, "the device was not told the server stopped");
    let status = server.status();
    assert_eq!(status.ended, Some(TftpEnd::Stopped));
    assert_eq!(status.transfers, 0);
    assert!(matches!(
        last_for(&status, "image.bin"),
        TftpOutcome::Failed { .. }
    ));
}

#[tokio::test]
async fn a_device_that_stops_answering_is_given_up_and_its_upload_removed() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(4096)).unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    // A fetch whose options and first block are acknowledged, and no more.
    let reader = tftp::device().await;
    reader
        .send_to(
            &tftp::request(1, "image.bin", &[("timeout", "1")]),
            server.address(),
        )
        .await
        .unwrap();
    let (oack, port) = tftp::receive(&reader, tftp::WAIT).await.unwrap();
    assert_eq!(&oack[..2], &[0, 6]);
    reader.send_to(&[0, 4, 0, 0], port).await.unwrap();
    let (first, _) = tftp::receive(&reader, tftp::WAIT).await.unwrap();
    assert_eq!(&first[..4], &[0, 3, 0, 1]);
    reader.send_to(&[0, 4, 0, 1], port).await.unwrap();

    // An upload that sends one full block and no more.
    let writer = tftp::device().await;
    writer
        .send_to(
            &tftp::request(2, "half.cfg", &[("timeout", "1")]),
            server.address(),
        )
        .await
        .unwrap();
    let (_, port) = tftp::receive(&writer, tftp::WAIT).await.unwrap();
    let mut block = vec![0, 3, 0, 1];
    block.extend_from_slice(&content(512));
    writer.send_to(&block, port).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(folder.served.join("half.cfg.enodix-partial").exists());
    assert!(!folder.served.join("half.cfg").exists());

    let failed = settled(&server, "image.bin").await;
    assert!(
        matches!(&failed, TftpOutcome::Failed { reason, .. } if reason.contains("stopped answering")),
        "{failed:?}"
    );
    assert!(matches!(
        settled(&server, "half.cfg").await,
        TftpOutcome::Failed { .. }
    ));
    assert!(!folder.served.join("half.cfg.enodix-partial").exists());
    assert_eq!(fs::read_dir(&folder.served).unwrap().count(), 1);
    assert_eq!(server.status().transfers, 0);
}

/// A request nobody answers (its address forged) holds its place for
/// [`FIRST_ANSWER_WAIT`] at most, whatever its `timeout`, and is sent its
/// first packet a few times only (#352).
#[tokio::test]
async fn a_request_never_answered_is_given_up_soon() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(8192 * 4)).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let forged = tftp::device().await;
    let started = Instant::now();
    forged
        .send_to(
            &tftp::request(1, "image.bin", &[("timeout", "10"), ("blksize", "8192")]),
            server.address(),
        )
        .await
        .unwrap();
    let mut sent = 0;
    while tftp::receive(&forged, Duration::from_millis(1500))
        .await
        .is_some()
    {
        sent += 1;
    }
    let failed = settled(&server, "image.bin").await;
    assert!(
        matches!(&failed, TftpOutcome::Failed { reason, .. } if reason.contains("no answer within")),
        "{failed:?}"
    );
    assert!(
        started.elapsed() < FIRST_ANSWER_WAIT + Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!((1..=3).contains(&sent), "sent {sent} times");
    assert_eq!(server.status().transfers, 0);
}

/// Forged requests from a device's address, which nobody answers, never
/// keep the device out (#352): each replaces the one before, and the
/// device's own request replaces the last.
#[tokio::test]
async fn forged_requests_leave_the_real_device_served() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(4096)).unwrap();
    let server = start(options(&folder, Peers::Any)).await;

    let mut forged = Vec::new();
    for _ in 0..MAX_TRANSFERS_PER_ADDRESS * 2 {
        let socket = tftp::device().await;
        socket
            .send_to(
                &tftp::request(1, "image.bin", &[("timeout", "10")]),
                server.address(),
            )
            .await
            .unwrap();
        forged.push(socket);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // One unanswered transfer from the address at a time.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        server.status().transfers <= 1,
        "{}",
        server.status().transfers
    );

    assert_eq!(
        tftp::get(server.address(), "image.bin").await,
        Ok(content(4096))
    );
    let replaced = server
        .status()
        .log
        .iter()
        .filter(|entry| {
            matches!(&entry.outcome, TftpOutcome::Failed { reason, .. } if reason.contains("took its place"))
        })
        .count();
    assert_eq!(replaced, forged.len());
    assert!(!server.status().log.iter().any(
        |entry| matches!(&entry.outcome, TftpOutcome::Refused { reason } if reason.contains("busy"))
    ));
    server.stop().await;
}

/// Requests nobody answers, from many addresses, do not keep a device out
/// either: the oldest makes room. Only on Linux is all of 127.0.0.0/8 there.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn unanswered_requests_from_many_addresses_leave_the_device_served() {
    use enodix_core::serve::tftp::MAX_TRANSFERS;
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(4096)).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut silent = Vec::new();
    for n in 0..MAX_TRANSFERS {
        let socket = tokio::net::UdpSocket::bind(format!("127.0.1.{}:0", n + 1))
            .await
            .unwrap();
        let request = tftp::request(1, "image.bin", &[]);
        socket.send_to(&request, server.address()).await.unwrap();
        silent.push(socket);
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(server.status().transfers, MAX_TRANSFERS);
    assert_eq!(
        tftp::get(server.address(), "image.bin").await,
        Ok(content(4096))
    );
    server.stop().await;
}

/// The same request again from the device's port, while it is not
/// answered yet, is the device asking again: the transfer goes on.
#[tokio::test]
async fn a_request_sent_again_is_not_a_second_transfer() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = tftp::device().await;
    let request = tftp::request(1, "image.bin", &[]);
    device.send_to(&request, server.address()).await.unwrap();
    let (first, port) = tftp::receive(&device, tftp::WAIT).await.unwrap();
    assert_eq!(&first[..4], &[0, 3, 0, 1]);
    device.send_to(&request, server.address()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    device.send_to(&[0, 4, 0, 1], port).await.unwrap();
    assert_eq!(
        settled(&server, "image.bin").await,
        TftpOutcome::Sent { bytes: 5 }
    );
    let lines = server
        .status()
        .log
        .iter()
        .filter(|entry| entry.file == "image.bin")
        .count();
    assert_eq!(lines, 1);
}

/// Transfers the device has answered count towards its cap.
#[tokio::test]
async fn transfers_at_once_from_one_address_are_capped() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), content(4096)).unwrap();
    let server = start(options(&folder, Peers::Any)).await;

    // Each acknowledges its first block, then waits.
    let mut devices = Vec::new();
    for _ in 0..MAX_TRANSFERS_PER_ADDRESS {
        let device = tftp::device().await;
        device
            .send_to(&tftp::request(1, "image.bin", &[]), server.address())
            .await
            .unwrap();
        let (packet, port) = tftp::receive(&device, tftp::WAIT).await.unwrap();
        assert_eq!(&packet[..4], &[0, 3, 0, 1]);
        device.send_to(&[0, 4, 0, 1], port).await.unwrap();
        let (packet, _) = tftp::receive(&device, tftp::WAIT).await.unwrap();
        assert_eq!(&packet[..4], &[0, 3, 0, 2]);
        devices.push(device);
    }
    let failure = tftp::get(server.address(), "image.bin").await.unwrap_err();
    assert_eq!(failure.code(), Some(0), "{failure:?}");
    assert!(server.status().log.iter().any(
        |entry| matches!(&entry.outcome, TftpOutcome::Refused { reason } if reason.contains("busy"))
    ));
    server.stop().await;
}

#[tokio::test]
async fn transfers_over_for_the_device_never_make_its_next_requests_busy() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    // Each request goes out as soon as the last acknowledgement of the
    // one before is sent, with no pause between: more than the cap, from
    // one address, none of them refused busy.
    let rounds = MAX_TRANSFERS_PER_ADDRESS * 3;
    for round in 0..rounds {
        let name = format!("r{round}.cfg");
        fs::write(folder.served.join(&name), format!("hostname r{round}\n")).unwrap();
        assert_eq!(
            tftp::get(server.address(), &name).await,
            Ok(format!("hostname r{round}\n").into_bytes()),
            "fetch {round}"
        );
    }
    // An upload waits a moment after its last acknowledgement, in case
    // that was lost: the device is done with it, and its next requests
    // are not refused for it.
    for round in 0..MAX_TRANSFERS_PER_ADDRESS + 1 {
        assert_eq!(
            tftp::put(server.address(), &format!("up{round}.cfg"), b"backup\n").await,
            Ok(()),
            "upload {round}"
        );
    }
    assert_eq!(
        tftp::get(server.address(), "up0.cfg").await,
        Ok(b"backup\n".to_vec())
    );
    assert!(!server.status().log.iter().any(
        |entry| matches!(&entry.outcome, TftpOutcome::Refused { reason } if reason.contains("busy"))
    ));
    server.stop().await;
}

#[tokio::test]
async fn many_requests_from_one_address_are_dropped_past_the_rate() {
    let folder = folder();
    fs::write(folder.served.join("small.cfg"), b"small").unwrap();
    let server = start(options(&folder, Peers::Any)).await;

    // Fetched one after the other, well within the rate.
    for _ in 0..10 {
        assert_eq!(
            tftp::get(server.address(), "small.cfg").await.unwrap(),
            b"small"
        );
    }

    // Then a flood, from one socket.
    let device = tftp::device().await;
    let flood = REQUESTS_PER_ADDRESS as usize + 15;
    for _ in 0..flood {
        device
            .send_to(&tftp::request(1, "missing.cfg", &[]), server.address())
            .await
            .unwrap();
    }
    let mut replies = 0;
    while tftp::receive(&device, Duration::from_millis(1500))
        .await
        .is_some()
    {
        replies += 1;
    }
    assert_eq!(replies, REQUESTS_PER_ADDRESS as usize - 10);
    let status = server.status();
    assert_eq!(status.dropped, 25);
    let notices = status
        .log
        .iter()
        .filter(|entry| matches!(&entry.outcome, TftpOutcome::Refused { reason } if reason.contains("too many requests")))
        .count();
    assert_eq!(notices, 1, "one line for the flood, not one per request");
    // Still listening for the rest.
    assert!(server.listening());
}

#[tokio::test]
async fn packets_that_are_no_proper_request_are_refused() {
    let folder = folder();
    fs::write(folder.served.join("a.cfg"), b"a").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = tftp::device().await;

    let mut mail = 1u16.to_be_bytes().to_vec();
    mail.extend_from_slice(b"a.cfg\0mail\0");
    let mut no_zero = 1u16.to_be_bytes().to_vec();
    no_zero.extend_from_slice(b"a.cfg\0octet");
    let data = vec![0, 3, 0, 1, b'x'];
    for packet in [mail, no_zero, data, vec![0, 1], vec![0u8; 2000]] {
        device.send_to(&packet, server.address()).await.unwrap();
        let (reply, _) = tftp::receive(&device, tftp::WAIT)
            .await
            .expect("no reply to a bad request");
        assert_eq!(&reply[..4], &[0, 5, 0, ILLEGAL as u8], "{packet:?}");
    }
    assert!(server.listening());
    assert_eq!(tftp::get(server.address(), "a.cfg").await.unwrap(), b"a");
}

#[tokio::test]
async fn a_server_cannot_start_on_a_missing_folder_or_a_taken_port() {
    let folder = folder();
    let missing = TftpOptions::new(
        folder.served.join("missing"),
        LOOPBACK.parse().unwrap(),
        Peers::Any,
    );
    assert!(TftpServer::start(missing).await.is_err());

    let first = start(options(&folder, Peers::Any)).await;
    let taken = TftpOptions::new(&folder.served, first.address(), Peers::Any);
    let error = TftpServer::start(taken).await.err().unwrap();
    assert!(error.to_string().contains("in use"), "{error}");
}

#[test]
fn the_machine_has_addresses_and_one_faces_each_device() {
    let addresses = machine_addresses();
    assert!(addresses
        .iter()
        .any(|entry| entry.address == "127.0.0.1".parse::<IpAddr>().unwrap()));
    // Loopback last.
    let first_loopback = addresses
        .iter()
        .position(|entry| entry.address.is_loopback())
        .unwrap();
    assert!(addresses[first_loopback..]
        .iter()
        .all(|entry| entry.address.is_loopback()));
    assert_eq!(
        address_facing("127.0.0.1".parse().unwrap()),
        Some("127.0.0.1".parse().unwrap())
    );
}

#[tokio::test]
async fn uploads_together_are_capped_in_bytes_and_in_files() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    options.max_total_upload = 3000;
    options.max_upload_files = 2;
    let server = start(options).await;
    let status = server.status();
    assert_eq!(
        (status.max_total_upload, status.max_upload_files),
        (3000, 2)
    );

    tftp::put(server.address(), "one.cfg", &content(2000))
        .await
        .unwrap();
    // Announced past what is left: refused before a file is made.
    let failure = tftp::put_with(
        server.address(),
        "big.cfg",
        &content(10),
        &[("tsize", "1500")],
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code(), Some(DISK_FULL));
    assert!(refused(&settled(&server, "big.cfg").await).contains("left of the server's total"));
    // Not announced: stopped at the total, removed, and given back.
    let failure = tftp::put(server.address(), "two.cfg", &content(1500))
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(DISK_FULL));
    assert!(!folder.served.join("two.cfg").exists());
    let status = server.status();
    assert_eq!((status.uploaded_bytes, status.uploaded_files), (2000, 1));

    tftp::put(server.address(), "three.cfg", &content(500))
        .await
        .unwrap();
    let failure = tftp::put(server.address(), "four.cfg", b"x")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(DISK_FULL));
    assert!(refused(&settled(&server, "four.cfg").await).contains("2 uploads"));
    let status = server.status();
    assert_eq!((status.uploaded_bytes, status.uploaded_files), (2500, 2));
    let mut names: Vec<_> = fs::read_dir(&folder.served)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, vec!["one.cfg", "three.cfg"]);
}

#[tokio::test]
async fn partial_files_found_at_start_are_reported_never_deleted_nor_served() {
    let folder = folder();
    fs::create_dir(folder.served.join("backups")).unwrap();
    // One left by a run that was killed, and one of the user's own.
    fs::write(
        folder
            .served
            .join("backups")
            .join("r2 (2).cfg.enodix-partial"),
        b"half",
    )
    .unwrap();
    fs::write(folder.served.join("x.enodix-partial"), b"the user's").unwrap();
    fs::write(folder.served.join("r1.cfg"), b"whole").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    let status = server.status();
    assert_eq!(
        status.partials_left,
        vec!["backups/r2 (2).cfg.enodix-partial", "x.enodix-partial"]
    );
    let said = &status.log[0];
    assert!(said.file.contains("x.enodix-partial"), "{said:?}");
    assert!(refused(&said.outcome).contains("left from an earlier run"));
    assert_eq!(
        fs::read(folder.served.join("x.enodix-partial")).unwrap(),
        b"the user's"
    );
    assert!(folder
        .served
        .join("backups")
        .join("r2 (2).cfg.enodix-partial")
        .exists());

    let failure = tftp::get(server.address(), "x.enodix-partial")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(ACCESS));
    let failure = tftp::put(server.address(), "x.enodix-partial", b"over")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(ACCESS));
    // An upload of the same name goes beside it, never over it.
    tftp::put(server.address(), "x", b"new").await.unwrap();
    server.stop().await;
    assert_eq!(
        fs::read(folder.served.join("x.enodix-partial")).unwrap(),
        b"the user's"
    );
    assert_eq!(fs::read(folder.served.join("x")).unwrap(), b"new");
}

#[tokio::test]
async fn the_partial_files_of_uploads_going_on_are_removed_as_the_app_quits() {
    let folder = folder();
    fs::write(folder.served.join("mine.enodix-partial"), b"the user's").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let writer = tftp::device().await;
    writer
        .send_to(&tftp::request(2, "half.cfg", &[]), server.address())
        .await
        .unwrap();
    let (_, port) = tftp::receive(&writer, tftp::WAIT).await.unwrap();
    let mut block = vec![0, 3, 0, 1];
    block.extend_from_slice(&content(512));
    writer.send_to(&block, port).await.unwrap();
    tftp::receive(&writer, tftp::WAIT).await.unwrap();
    assert!(folder.served.join("half.cfg.enodix-partial").exists());

    // What the shell does as the app quits, before the transfer ends.
    assert_eq!(server.remove_partials(), 1);
    server.stop().await;

    assert!(!folder.served.join("half.cfg.enodix-partial").exists());
    assert!(!folder.served.join("half.cfg").exists());
    assert_eq!(
        fs::read(folder.served.join("mine.enodix-partial")).unwrap(),
        b"the user's"
    );
}

#[tokio::test]
async fn an_upload_onto_a_link_never_writes_through_it() {
    let folder = folder();
    let secret = folder.outside.join("secret.txt");
    let linked = file_link(&secret, &folder.served.join("r1.cfg"));
    let elsewhere = folder.outside.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    folder_link(&elsewhere, &folder.served.join("backups"));
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;

    // A link (junction) in the middle: refused.
    let failure = tftp::put(server.address(), "backups/r1.cfg", b"through")
        .await
        .unwrap_err();
    assert_eq!(failure.code(), Some(ACCESS));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    if linked {
        // A link as the name itself: neither read nor written through.
        let failure = tftp::get(server.address(), "r1.cfg").await.unwrap_err();
        assert_eq!(failure.code(), Some(ACCESS));
        tftp::put(server.address(), "r1.cfg", b"new").await.unwrap();
        assert_eq!(
            settled(&server, "r1.cfg").await,
            TftpOutcome::Received {
                bytes: 3,
                saved_as: "r1 (2).cfg".into()
            }
        );
        assert_eq!(fs::read(&secret).unwrap(), b"not for devices");
    }
}

#[tokio::test]
async fn requests_from_addresses_not_allowed_are_counted_and_logged_once() {
    let folder = folder();
    let other: IpAddr = "192.0.2.1".parse().unwrap();
    let server = start(options(&folder, Peers::Only(vec![other]))).await;
    let device = tftp::device().await;

    for _ in 0..REQUESTS_PER_ADDRESS + 10 {
        device
            .send_to(&tftp::request(1, "image.bin", &[]), server.address())
            .await
            .unwrap();
    }
    let until = Instant::now() + Duration::from_secs(5);
    while server.status().not_allowed < u64::from(REQUESTS_PER_ADDRESS) + 10 {
        assert!(Instant::now() < until, "{:?}", server.status().not_allowed);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(tftp::receive(&device, Duration::from_millis(300))
        .await
        .is_none());
    let status = server.status();
    assert_eq!(status.log.len(), 1, "{:?}", status.log);
    assert!(refused(&status.log[0].outcome).contains("not allowed"));
    // Not counted as too fast: that budget is the allowed addresses'.
    assert_eq!(status.dropped, 0);
}

#[cfg(windows)]
#[tokio::test]
async fn no_other_socket_can_bind_beside_the_server() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
    socket.set_reuse_address(true).unwrap();
    assert!(socket.bind(&server.address().into()).is_err());
}
