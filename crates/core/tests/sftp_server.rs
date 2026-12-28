//! The temporary SFTP server (#137), driven by an SSH client the way a
//! device drives it (`support::sftp_device`): the one-time login, files
//! fetched, listed and sent, and everything a hostile device could try
//! (paths outside the folder, links, a shell, a forward, an address not
//! allowed, guessing the password), observed as what the device gets
//! back, the files in the folder and the server's log.

mod support;

use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enodix_core::serve::sftp::{
    SftpOperation, SftpOptions, SftpOutcome, SftpServer, SftpStartError, SftpStatus,
    MAX_CONNECTIONS_PER_ADDRESS, MAX_FAILED_LOGINS, MAX_SESSIONS_IN_ALL, MAX_SFTP_SESSIONS,
    MAX_TIME_LIMIT, MAX_WAITING_LOGINS_PER_ADDRESS,
};
use enodix_core::serve::{Peers, ServerEnd};
use enodix_core::session::{
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
};
use russh::keys::{Algorithm, PrivateKey};
use russh::{cipher, kex, Preferred};
use russh_sftp::protocol::{
    Close, FSetStat, FileAttributes, Open, OpenFlags, Packet, Read, StatusCode, Write,
};
use support::sftp_device::{RawSftp, SftpDevice, Takes, Unreached};
use support::telnet::TestTelnetServer;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const LOOPBACK: &str = "127.0.0.1:0";

/// A folder to serve (`served`, inside a temporary one that also holds
/// `secret.txt`, outside it).
struct Folder {
    _temp: TempDir,
    served: PathBuf,
    outside: PathBuf,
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

/// Puts `image.bin`, `len` bytes of zeros, in the folder. It is closed
/// again: on Windows the server does not open a file open for writing.
fn image_of(folder: &Folder, len: u64) {
    let image = fs::File::create(folder.served.join("image.bin")).unwrap();
    image.set_len(len).unwrap();
}

fn options(folder: &Folder, peers: Peers) -> SftpOptions {
    SftpOptions::new(&folder.served, LOOPBACK.parse().unwrap(), peers)
}

async fn start(options: SftpOptions) -> SftpServer {
    SftpServer::start(options).await.unwrap()
}

/// A device logged in to `server` with the login it shows.
async fn device(server: &SftpServer) -> SftpDevice {
    let status = server.status();
    SftpDevice::logged_in(server.address(), &status.username, &status.password).await
}

/// The log's last line for `file` (a path or a user name) and `operation`.
fn last_for(status: &SftpStatus, operation: SftpOperation, file: &str) -> SftpOutcome {
    status
        .log
        .iter()
        .rev()
        .find(|entry| entry.operation == operation && entry.file == file)
        .unwrap_or_else(|| panic!("no {operation:?} line for {file:?}: {:?}", status.log))
        .outcome
        .clone()
}

/// Waits until the log's line for `file` is no longer in progress.
async fn settled(server: &SftpServer, operation: SftpOperation, file: &str) -> SftpOutcome {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let found = server
            .status()
            .log
            .iter()
            .rev()
            .find(|entry| entry.operation == operation && entry.file == file)
            .map(|entry| entry.outcome.clone());
        if let Some(outcome) = found {
            if !matches!(outcome, SftpOutcome::InProgress { .. }) {
                return outcome;
            }
        }
        assert!(Instant::now() < until, "{file} not settled");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn refused(outcome: &SftpOutcome) -> String {
    match outcome {
        SftpOutcome::Refused { reason } => reason.clone(),
        other => panic!("not refused: {other:?}"),
    }
}

/// The names in `folder`, sorted.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_device_logs_in_with_the_one_time_password_and_fetches_a_file() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    fs::create_dir(folder.served.join("images")).unwrap();
    fs::write(
        folder.served.join("images").join("ios.bin"),
        vec![7u8; 200_000],
    )
    .unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();
    assert_eq!(status.ended, None);
    assert!(!status.allow_write);
    assert_eq!(status.username.len(), 8);
    assert_eq!(status.password.len(), 16);
    let algorithms: Vec<&str> = status
        .host_keys
        .iter()
        .map(|key| key.algorithm.as_str())
        .collect();
    assert_eq!(
        algorithms,
        ["ssh-ed25519", "ecdsa-sha2-nistp256", "ssh-rsa"]
    );

    let device = device(&server).await;
    // The key the device saw is one the panel shows.
    let seen = device.host_key().expect("no host key seen");
    assert!(
        status.host_keys.iter().any(|key| key.fingerprint == seen),
        "{seen} not among {:?}",
        status.host_keys
    );
    let sftp = device.sftp().await.unwrap();
    assert_eq!(sftp.canonicalize(".").await.unwrap(), "/");
    assert_eq!(sftp.read("/r1.cfg").await.unwrap(), b"hostname r1\n");
    assert_eq!(
        sftp.read("images/ios.bin").await.unwrap(),
        vec![7u8; 200_000]
    );
    let mut listed: Vec<(String, bool)> = sftp
        .read_dir("/")
        .await
        .unwrap()
        .map(|entry| (entry.file_name(), entry.file_type().is_dir()))
        .collect();
    listed.sort();
    assert_eq!(
        listed,
        [("images".to_string(), true), ("r1.cfg".to_string(), false)]
    );
    let metadata = sftp.metadata("/images/ios.bin").await.unwrap();
    assert_eq!(metadata.size, Some(200_000));
    assert!(sftp.metadata("/images").await.unwrap().is_dir());

    let status = server.status();
    assert_eq!(
        last_for(&status, SftpOperation::Login, &status.username),
        SftpOutcome::LoggedIn
    );
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "/r1.cfg").await,
        SftpOutcome::Sent { bytes: 12 }
    );
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "images/ios.bin").await,
        SftpOutcome::Sent { bytes: 200_000 }
    );
    assert_eq!(
        last_for(&status, SftpOperation::List, "/"),
        SftpOutcome::Listed {
            entries: 2,
            cut: false
        }
    );
    assert_eq!(status.connections, 1);
}

#[tokio::test]
async fn a_wrong_password_user_name_or_any_key_is_refused() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();

    let mut device = SftpDevice::connect(server.address()).await.unwrap();
    assert!(!device.log_in(&status.username, "wrong password").await);
    assert!(!device.log_in("admin", &status.password).await);
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    assert!(!device.log_in_with_key(&status.username, key).await);
    // A new connection (three tries per connection).
    let mut device = SftpDevice::connect(server.address()).await.unwrap();
    assert!(
        !device
            .log_in(&status.username, &status.password[..15])
            .await
    );
    assert!(device.log_in(&status.username, &status.password).await);

    let status = server.status();
    assert_eq!(status.failed_logins, 3);
    assert!(refused(&last_for(&status, SftpOperation::Login, "admin"))
        .contains("wrong user name or password"));
    assert!(status.barred.is_empty());
}

/// A device has three passwords to try, whatever else it asks before (as
/// OpenSSH asks how it may log in), and no fourth.
#[tokio::test]
async fn the_third_password_of_a_connection_still_counts() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();
    let (user, password) = (status.username.as_str(), status.password.as_str());

    let mut device = SftpDevice::connect(server.address()).await.unwrap();
    assert!(!device.log_in_with_nothing(user).await);
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    assert!(!device.log_in_with_key(user, key).await);
    assert!(!device.log_in(user, "first").await);
    assert!(!device.log_in(user, "second").await);
    assert!(device.log_in(user, password).await);

    let mut device = SftpDevice::connect(server.address()).await.unwrap();
    for guess in ["first", "second", "third"] {
        assert!(!device.log_in(user, guess).await);
    }
    assert!(!device.log_in(user, password).await);
    assert!(device.closed_within(Duration::from_secs(5)).await);
    assert_eq!(server.status().failed_logins, 5);
}

#[tokio::test]
async fn an_address_that_fails_to_log_in_too_often_is_refused_until_the_server_stops() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();
    let mut failed = 0;
    while failed < MAX_FAILED_LOGINS {
        let mut device = SftpDevice::connect(server.address()).await.unwrap();
        for _ in 0..3 {
            if failed < MAX_FAILED_LOGINS {
                assert!(!device.log_in(&status.username, "guess").await);
                failed += 1;
            }
        }
    }
    let status = server.status();
    assert_eq!(status.barred, vec!["127.0.0.1".parse::<IpAddr>().unwrap()]);
    // Even the right password is refused now, and so are new connections.
    match SftpDevice::connect(server.address()).await {
        Err(Unreached::Closed(_)) => {}
        Ok(mut device) => assert!(!device.log_in(&status.username, &status.password).await),
        Err(Unreached::Refused) => panic!("the server stopped listening"),
    }
}

#[tokio::test]
async fn paths_that_leave_the_folder_or_name_a_device_are_refused() {
    let folder = folder();
    fs::write(folder.served.join("a.txt"), b"a").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();
    let secret = folder.outside.join("secret.txt");
    let absolute = secret.to_string_lossy().into_owned();
    let forward = absolute.replace('\\', "/");

    for path in [
        "../secret.txt",
        "/../secret.txt",
        "/sub/../../secret.txt",
        "..\\secret.txt",
        "\\..\\secret.txt",
        absolute.as_str(),
        forward.as_str(),
        "\\\\localhost\\c$\\secret.txt",
        "C:secret.txt",
        "a.txt:stream",
        "CON",
        "/nul.txt",
        "com1",
    ] {
        assert!(sftp.read(path).await.is_err(), "{path} was read");
        assert!(
            sftp.create(path).await.is_err(),
            "{path} was opened for writing"
        );
        assert!(sftp.metadata(path).await.is_err(), "{path} was looked at");
        assert!(sftp.read_dir(path).await.is_err(), "{path} was listed");
    }
    assert!(sftp.canonicalize("..").await.is_err());
    assert!(sftp.canonicalize("/a/../..").await.is_err());
    assert!(refused(&last_for(
        &server.status(),
        SftpOperation::Fetch,
        "../secret.txt"
    ))
    .contains("outside"));
    // Nothing was written anywhere.
    assert_eq!(names_in(&folder.served), ["a.txt"]);
    assert_eq!(names_in(&folder.outside), ["secret.txt", "served"]);
    assert_eq!(fs::read(&secret).unwrap(), b"not for devices");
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
async fn links_and_junctions_out_of_the_folder_are_refused_and_never_listed() {
    let folder = folder();
    let elsewhere = folder.outside.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("image.bin"), b"outside").unwrap();
    fs::write(folder.served.join("ok.cfg"), b"ok").unwrap();
    folder_link(&elsewhere, &folder.served.join("out"));
    let file_linked = file_link(
        &folder.outside.join("secret.txt"),
        &folder.served.join("secret.txt"),
    );
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();

    assert!(sftp.read("/out/image.bin").await.is_err());
    assert!(refused(&last_for(
        &server.status(),
        SftpOperation::Fetch,
        "/out/image.bin"
    ))
    .contains("link"));
    assert!(sftp.read_dir("/out").await.is_err());
    assert!(sftp.metadata("/out").await.is_err());
    assert!(sftp.symlink_metadata("/out").await.is_err());
    assert!(sftp.read_link("/out").await.is_err());
    assert!(sftp.create("/out/new.bin").await.is_err());
    assert!(!elsewhere.join("new.bin").exists());
    let listed: Vec<String> = sftp
        .read_dir("/")
        .await
        .unwrap()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(listed, ["ok.cfg"]);

    if file_linked {
        assert!(sftp.read("/secret.txt").await.is_err());
        assert!(sftp.metadata("/secret.txt").await.is_err());
    }
}

#[tokio::test]
async fn a_read_only_server_takes_no_file_and_changes_nothing() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    fs::create_dir(folder.served.join("images")).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();

    assert!(sftp.create("/new.cfg").await.is_err());
    assert!(sftp.create("/r1.cfg").await.is_err());
    assert!(sftp.write("/r1.cfg", b"changed").await.is_err());
    assert!(sftp.remove_file("/r1.cfg").await.is_err());
    assert!(sftp.rename("/r1.cfg", "/r2.cfg").await.is_err());
    assert!(sftp.create_dir("/more").await.is_err());
    assert!(sftp.remove_dir("/images").await.is_err());
    assert!(sftp.symlink("/link", "/r1.cfg").await.is_err());

    assert_eq!(names_in(&folder.served), ["images", "r1.cfg"]);
    assert_eq!(
        fs::read(folder.served.join("r1.cfg")).unwrap(),
        b"hostname r1\n"
    );
    assert!(refused(&last_for(
        &server.status(),
        SftpOperation::Upload,
        "/new.cfg"
    ))
    .contains("no uploads"));
}

#[tokio::test]
async fn an_upload_is_taken_under_a_free_name_never_replacing_a_file() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();

    let mut file = sftp.create("/r1.cfg").await.unwrap();
    file.write_all(b"hostname r1-new\n").await.unwrap();
    file.close().await.unwrap();
    let mut file = sftp.create("/r2.cfg").await.unwrap();
    file.write_all(b"hostname r2\n").await.unwrap();
    file.close().await.unwrap();

    assert_eq!(
        fs::read(folder.served.join("r1.cfg")).unwrap(),
        b"hostname r1\n"
    );
    assert_eq!(
        fs::read(folder.served.join("r1 (2).cfg")).unwrap(),
        b"hostname r1-new\n"
    );
    assert_eq!(
        fs::read(folder.served.join("r2.cfg")).unwrap(),
        b"hostname r2\n"
    );
    assert_eq!(names_in(&folder.served), ["r1 (2).cfg", "r1.cfg", "r2.cfg"]);
    assert_eq!(
        settled(&server, SftpOperation::Upload, "/r1.cfg").await,
        SftpOutcome::Received {
            bytes: 16,
            saved_as: "r1 (2).cfg".into()
        }
    );
    let status = server.status();
    assert_eq!((status.uploaded_files, status.uploaded_bytes), (2, 28));

    // A file is never changed in place, added to or read back.
    let mut flags = russh_sftp::protocol::OpenFlags::WRITE;
    assert!(sftp.open_with_flags("/r1.cfg", flags).await.is_err());
    flags |= russh_sftp::protocol::OpenFlags::APPEND | russh_sftp::protocol::OpenFlags::CREATE;
    assert!(sftp.open_with_flags("/r1.cfg", flags).await.is_err());
    assert_eq!(names_in(&folder.served), ["r1 (2).cfg", "r1.cfg", "r2.cfg"]);
}

#[tokio::test]
async fn an_upload_over_the_size_cap_is_refused_and_removed() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    options.max_upload = 1000;
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();

    let mut file = sftp.create("/big.bin").await.unwrap();
    let written = async {
        file.write_all(&[1u8; 3000]).await?;
        file.close().await
    }
    .await;
    assert!(written.is_err());
    assert!(matches!(
        settled(&server, SftpOperation::Upload, "/big.bin").await,
        SftpOutcome::Failed { .. }
    ));
    assert!(names_in(&folder.served).is_empty());
    assert_eq!(server.status().uploaded_files, 0);
}

#[tokio::test]
async fn only_sftp_is_served() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;

    assert!(!device.shell().await);
    assert!(!device.exec("scp -f /r1.cfg").await);
    assert!(!device.agent_forwarding().await);
    assert!(!device.forward("127.0.0.1", 22).await);
    assert!(!device.remote_forward().await);
    assert_eq!(device.terminal_and_variable("LANG").await, (false, false));
    // The connection still serves SFTP.
    assert!(device.sftp().await.is_ok());

    let refusals: Vec<String> = server
        .status()
        .log
        .iter()
        .filter(|entry| entry.operation == SftpOperation::Other)
        .map(|entry| entry.file.clone())
        .collect();
    assert!(refusals.contains(&"a shell".to_string()), "{refusals:?}");
    assert!(refusals.contains(&"the command scp -f /r1.cfg".to_string()));
    assert!(refusals.contains(&"port forwarding to 127.0.0.1:22".to_string()));
    assert!(refusals.contains(&"a terminal".to_string()), "{refusals:?}");
    assert!(refusals.contains(&"the environment variable LANG".to_string()));
}

#[tokio::test]
async fn an_address_not_allowed_is_closed_unanswered() {
    let folder = folder();
    let other: IpAddr = "192.0.2.1".parse().unwrap();
    let server = start(options(&folder, Peers::Only(vec![other]))).await;

    assert!(matches!(
        SftpDevice::connect(server.address()).await,
        Err(Unreached::Closed(_))
    ));
    let status = server.status();
    assert_eq!(status.peers, Some(vec![other]));
    assert_eq!(status.not_allowed, 1);
    assert!(refused(&last_for(&status, SftpOperation::Connect, "")).contains("not allowed"));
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

/// Limited to the open sessions, it answers the address a session's socket
/// is connected to (#352), from the moment it connects until it closes.
#[tokio::test]
async fn limited_to_the_open_sessions_it_answers_their_devices_only() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let manager = support::manager();
    let server = start(options(
        &folder,
        Peers::OpenSessions {
            sessions: manager.clone(),
            also: Vec::new(),
        },
    ))
    .await;
    assert!(server.status().peers_follow_sessions);
    assert!(matches!(
        SftpDevice::connect(server.address()).await,
        Err(Unreached::Closed(_))
    ));

    let telnet = TestTelnetServer::start().await;
    let (id, _events) = connected(&manager, SessionTarget::Telnet(telnet.target())).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();
    assert_eq!(sftp.read("/image.bin").await.unwrap(), b"image");

    manager.close(id).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while server.status().peers != Some(vec![]) {
        assert!(
            Instant::now() < until,
            "the closed session's address is still allowed"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(matches!(
        SftpDevice::connect(server.address()).await,
        Err(Unreached::Closed(_))
    ));
}

/// A device that logged in while its session was open gets nothing more
/// once it closed, but the file it has open.
#[tokio::test]
async fn a_device_whose_session_closed_only_finishes_the_file_it_has_open() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), vec![5u8; 300_000]).unwrap();
    let manager = support::manager();
    let server = start(options(
        &folder,
        Peers::OpenSessions {
            sessions: manager.clone(),
            also: Vec::new(),
        },
    ))
    .await;
    let telnet = TestTelnetServer::start().await;
    let (id, _events) = connected(&manager, SessionTarget::Telnet(telnet.target())).await;
    let fetching = device(&server).await;
    let sftp = fetching.sftp().await.unwrap();
    let mut file = sftp.open("/image.bin").await.unwrap();
    let mut start = vec![0u8; 1000];
    file.read_exact(&mut start).await.unwrap();
    let idle = device(&server).await;

    manager.close(id).unwrap();

    assert!(
        idle.closed_within(Duration::from_secs(10)).await,
        "still served"
    );
    // The file goes on, and nothing else is given.
    assert!(sftp.open("/image.bin").await.is_err());
    assert!(sftp.read_dir("/").await.is_err());
    assert!(sftp.metadata("/image.bin").await.is_err());
    let mut rest = Vec::new();
    file.read_to_end(&mut rest).await.unwrap();
    assert_eq!(rest.len(), 299_000);
    file.shutdown().await.unwrap();
    assert!(
        fetching.closed_within(Duration::from_secs(10)).await,
        "still served"
    );
    let line = last_for(&server.status(), SftpOperation::Other, "");
    assert!(refused(&line).contains("no longer"), "{line:?}");
}

#[tokio::test]
async fn the_time_limit_stops_it_and_closes_its_connections() {
    let folder = folder();
    let mut limited = options(&folder, Peers::Any);
    // Its port is listened on again below.
    limited.address.set_ip(support::own_loopback());
    limited.time_limit = Duration::from_secs(3);
    let server = start(limited).await;
    let address = server.address();
    let status = server.status();
    assert_eq!(status.stops_at - status.started_at, 3000);
    let closing = device(&server).await;

    tokio::time::timeout(Duration::from_secs(10), server.stopped())
        .await
        .expect("still listening after its time limit");

    assert!(!server.listening());
    assert_eq!(server.status().ended, Some(ServerEnd::TimeUp));
    assert!(closing.closed_within(Duration::from_secs(5)).await);
    assert_eq!(server.status().connections, 0);
    assert!(matches!(
        SftpDevice::connect(address).await,
        Err(Unreached::Refused)
    ));
    std::net::TcpListener::bind(address).expect("the port is still held");

    // Its port is free for it again at once, though the connection it
    // closed lingers there in TIME_WAIT.
    fs::write(folder.served.join("image.bin"), b"image").unwrap();
    let mut again = options(&folder, Peers::Any);
    again.address = address;
    let again = SftpServer::start(again)
        .await
        .expect("the port cannot be listened on again");
    assert_eq!(again.address(), address);
    let reader = device(&again).await;
    let sftp = reader.sftp().await.unwrap();
    assert_eq!(sftp.read("/image.bin").await.unwrap(), b"image");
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
        MAX_TIME_LIMIT
    );
}

#[tokio::test]
async fn stopping_closes_the_connections_and_removes_the_uploads_going_on() {
    let folder = folder();
    fs::write(folder.served.join("image.bin"), vec![3u8; 100_000]).unwrap();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    options.address.set_ip(support::own_loopback());
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();
    let mut upload = sftp.create("/half.bin").await.unwrap();
    upload.write_all(&[1u8; 5000]).await.unwrap();
    upload.flush().await.unwrap();
    let mut fetch = sftp.open("/image.bin").await.unwrap();
    let mut start = [0u8; 10];
    fetch.read_exact(&mut start).await.unwrap();
    assert!(names_in(&folder.served).contains(&"half.bin.enodix-partial".to_string()));

    tokio::time::timeout(Duration::from_secs(10), server.stop())
        .await
        .expect("the stop did not end");

    assert!(device.closed_within(Duration::from_secs(5)).await);
    let status = server.status();
    assert_eq!(status.ended, Some(ServerEnd::Stopped));
    assert_eq!(status.connections, 0);
    assert_eq!(names_in(&folder.served), ["image.bin"]);
    assert!(matches!(
        settled(&server, SftpOperation::Upload, "/half.bin").await,
        SftpOutcome::Failed { .. }
    ));
    assert!(matches!(
        SftpDevice::connect(status.address).await,
        Err(Unreached::Refused)
    ));
}

#[tokio::test]
async fn each_start_has_its_own_login_and_host_keys() {
    let folder = folder();
    let first = start(options(&folder, Peers::Any)).await;
    let second = start(options(&folder, Peers::Any)).await;
    let (first, second) = (first.status(), second.status());
    assert_ne!(first.username, second.username);
    assert_ne!(first.password, second.password);
    for key in &first.host_keys {
        assert!(!second
            .host_keys
            .iter()
            .any(|other| other.fingerprint == key.fingerprint));
    }
}

#[tokio::test]
async fn a_server_cannot_start_on_a_missing_folder_or_a_taken_port() {
    let folder = folder();
    let missing = SftpServer::start(SftpOptions::new(
        folder.served.join("missing"),
        LOOPBACK.parse().unwrap(),
        Peers::Any,
    ))
    .await;
    assert!(matches!(missing, Err(SftpStartError::Folder(_))));

    let first = start(options(&folder, Peers::Any)).await;
    let taken = SftpServer::start(SftpOptions::new(
        &folder.served,
        first.address(),
        Peers::Any,
    ))
    .await;
    match taken {
        Err(SftpStartError::Listen { reason, .. }) => {
            assert!(reason.contains("in use"), "{reason}")
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a second server listens on the same port"),
    }
}

/// Connects without saying a word, once the server has taken the
/// connection (its identification line read).
async fn silent(server: &SftpServer) -> TcpStream {
    let mut socket = TcpStream::connect(server.address()).await.unwrap();
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\n") {
        let read = tokio::time::timeout(Duration::from_secs(20), socket.read(&mut byte))
            .await
            .expect("no identification line")
            .unwrap();
        assert_eq!(read, 1, "closed before its identification line");
        line.push(byte[0]);
    }
    assert!(line.starts_with(b"SSH-2.0-"), "{line:?}");
    socket
}

/// Whether the server closed `socket` within `wait` (what it sends till
/// then is read and dropped).
async fn closed_by_server_within(socket: &mut TcpStream, wait: Duration) -> bool {
    let until = tokio::time::Instant::now() + wait;
    let mut buffer = [0u8; 4096];
    loop {
        match tokio::time::timeout_at(until, socket.read(&mut buffer)).await {
            Err(_) => return false,
            Ok(Ok(0)) | Ok(Err(_)) => return true,
            Ok(Ok(_)) => continue,
        }
    }
}

#[tokio::test]
async fn a_connection_has_one_wait_to_log_in_from_the_moment_it_is_taken() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.login_wait = Duration::from_secs(4);
    let server = start(options).await;

    // One never says a word; the other sends its identification line
    // late, and then nothing: the wait does not start again then.
    let connected = Instant::now();
    let mut quiet = silent(&server).await;
    let mut late = silent(&server).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    late.write_all(b"SSH-2.0-device\r\n").await.unwrap();

    assert!(closed_by_server_within(&mut quiet, Duration::from_secs(20)).await);
    assert!(closed_by_server_within(&mut late, Duration::from_secs(20)).await);
    let took = connected.elapsed();
    // A second wait after the line would have taken 7 seconds.
    assert!(took < Duration::from_secs(6), "closed after {took:?}");
    let status = server.status();
    let no_login = status
        .log
        .iter()
        .filter(|entry| {
            entry.operation == SftpOperation::Login
                && entry.outcome
                    == SftpOutcome::Refused {
                        reason: "no login within 4 seconds".into(),
                    }
        })
        .count();
    assert_eq!(no_login, 2, "{:?}", status.log);
}

#[tokio::test]
async fn connections_not_logged_in_cannot_take_the_places_of_devices_that_did() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;

    let mut waiting = Vec::new();
    for _ in 0..MAX_WAITING_LOGINS_PER_ADDRESS {
        waiting.push(silent(&server).await);
    }
    // One more not logged in from the same address is closed at once,
    // before a byte.
    let mut over = TcpStream::connect(server.address()).await.unwrap();
    let mut buffer = [0u8; 64];
    let read = tokio::time::timeout(Duration::from_secs(20), over.read(&mut buffer))
        .await
        .expect("not closed");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    let status = server.status();
    assert_eq!(status.dropped, 1);
    assert!(refused(&last_for(&status, SftpOperation::Connect, "")).contains("not logged in yet"));

    // The device that logged in still has its place, and is served.
    let sftp = device.sftp().await.unwrap();
    assert_eq!(sftp.read("r1.cfg").await.unwrap(), b"hostname r1\n");

    // Once those go, another device gets in.
    drop(waiting);
    let until = Instant::now() + Duration::from_secs(20);
    while server.status().connections > 1 {
        assert!(Instant::now() < until, "the silent connections stayed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let other = self::device(&server).await;
    assert!(other.sftp().await.is_ok());
}

/// A device logged in to `server` that takes what it is sent as `takes`
/// says.
async fn device_taking(server: &SftpServer, takes: Takes) -> SftpDevice {
    device_at(server.address(), server, takes).await
}

/// The same, connected to `address` (what forwards to `server`).
async fn device_at(address: std::net::SocketAddr, server: &SftpServer, takes: Takes) -> SftpDevice {
    let status = server.status();
    let mut device = SftpDevice::connect_taking(address, takes).await.unwrap();
    assert!(device.log_in(&status.username, &status.password).await);
    device
}

fn open(path: &str, pflags: OpenFlags) -> Packet {
    Packet::Open(Open {
        id: 1,
        filename: path.into(),
        pflags,
        attrs: FileAttributes::default(),
    })
}

/// Opens `path` as the first thing on `sftp`; its handle.
async fn opened(sftp: &mut RawSftp, path: &str, pflags: OpenFlags) -> String {
    assert!(matches!(sftp.answer().await, Packet::Version(_)));
    sftp.send(vec![open(path, pflags)]).await;
    match sftp.answer().await {
        Packet::Handle(handle) => handle.handle,
        other => panic!("not opened: {other:?}"),
    }
}

/// The handle the server gives first, for a device that does not read it.
const FIRST_HANDLE: &str = "1";

/// The requests that read `count` pieces of `len` bytes, from the start.
fn reads(handle: &str, count: u32, len: u32) -> Vec<Packet> {
    (0..count)
        .map(|piece| {
            Packet::Read(Read {
                id: piece,
                handle: handle.into(),
                offset: u64::from(piece) * u64::from(len),
                len,
            })
        })
        .collect()
}

/// Waits until `server` has no connection.
async fn no_connections(server: &SftpServer, wait: Duration) {
    let until = Instant::now() + wait;
    while server.status().connections > 0 {
        assert!(
            Instant::now() < until,
            "it kept its place: {:?}",
            server.status().log
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Paramiko asks for a whole file ahead (#526): each request in a message
/// of its own, before it reads the first answer.
#[tokio::test]
async fn a_whole_file_may_be_asked_for_before_the_first_answer_is_read() {
    const PIECES: u32 = 5000;
    const PIECE: u32 = 4096;
    let folder = folder();
    let image: Vec<u8> = (0..PIECES * PIECE).map(|at| (at / 1000) as u8).collect();
    fs::write(folder.served.join("image.bin"), &image).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device_taking(&server, Takes::Everything).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;

    for read in reads(&handle, PIECES, PIECE) {
        sftp.send(vec![read]).await;
    }
    let mut fetched = Vec::new();
    for piece in 0..PIECES {
        match sftp.answer().await {
            Packet::Data(data) => {
                assert_eq!(data.id, piece);
                fetched.extend(data.data);
            }
            other => panic!("piece {piece}: {other:?}"),
        }
    }
    assert!(fetched == image, "the file came changed");
    sftp.send(vec![Packet::Close(Close { id: 1, handle })])
        .await;
    assert!(matches!(sftp.answer().await, Packet::Status(_)));
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "/image.bin").await,
        SftpOutcome::Sent {
            bytes: u64::from(PIECES * PIECE)
        }
    );
}

fn close(handle: String) -> Packet {
    Packet::Close(Close { id: 1, handle })
}

/// The status the server answers next on `sftp`.
async fn status(sftp: &mut RawSftp) -> StatusCode {
    match sftp.answer().await {
        Packet::Status(status) => status.status_code,
        other => panic!("no status: {other:?}"),
    }
}

/// Closing a file half read (`sftp` does when stopped with Ctrl+C) is no
/// file sent (#527).
#[tokio::test]
async fn a_fetch_broken_off_says_how_much_of_the_file_was_read() {
    let folder = folder();
    image_of(&folder, 100_000);
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;
    sftp.send(reads(&handle, 3, 10_000)).await;
    for _ in 0..3 {
        assert!(matches!(sftp.answer().await, Packet::Data(_)));
    }
    sftp.send(vec![close(handle)]).await;
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "/image.bin").await,
        SftpOutcome::Failed {
            reason: "the device closed the file with 30000 of 100000 bytes read".into(),
            bytes: 30_000
        }
    );
}

/// A device that resumes reads only the rest (`sftp`'s `reget`): that is
/// the file sent. One that reads the same part twice has not read it all.
#[tokio::test]
async fn a_resumed_fetch_is_sent_and_a_part_read_twice_is_not() {
    let folder = folder();
    image_of(&folder, 100_000);
    let server = start(options(&folder, Peers::Any)).await;
    for (offsets, outcome) in [
        (vec![80_000, 90_000], SftpOutcome::Sent { bytes: 20_000 }),
        // It has all of it already.
        (vec![100_000], SftpOutcome::Sent { bytes: 0 }),
        (
            vec![0, 0],
            SftpOutcome::Failed {
                reason: "the device closed the file with 50000 of 100000 bytes read".into(),
                bytes: 50_000,
            },
        ),
    ] {
        let device = device(&server).await;
        let mut sftp = device.raw_sftp().await;
        let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;
        for offset in offsets {
            sftp.send(vec![Packet::Read(Read {
                id: 2,
                handle: handle.clone(),
                offset,
                len: 50_000,
            })])
            .await;
            match sftp.answer().await {
                Packet::Data(_) => {}
                Packet::Status(end) if offset == 100_000 => {
                    assert_eq!(end.status_code, StatusCode::Eof)
                }
                other => panic!("{other:?}"),
            }
        }
        sftp.send(vec![close(handle)]).await;
        assert_eq!(status(&mut sftp).await, StatusCode::Ok);
        assert_eq!(
            settled(&server, SftpOperation::Fetch, "/image.bin").await,
            outcome
        );
    }
}

/// A session may end with its file open: read whole, it was sent.
#[tokio::test]
async fn a_file_read_whole_and_never_closed_is_sent() {
    let folder = folder();
    image_of(&folder, 100_000);
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;
    sftp.send(reads(&handle, 10, 10_000)).await;
    assert_eq!(sftp.exit_status().await, Some(0));
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "/image.bin").await,
        SftpOutcome::Sent { bytes: 100_000 }
    );
}

/// An offset no file can have stands in for a disk that fails.
#[tokio::test]
async fn a_read_that_failed_is_in_the_log() {
    let folder = folder();
    image_of(&folder, 100_000);
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;
    let mut requests = reads(&handle, 1, 10_000);
    requests.push(Packet::Read(Read {
        id: 2,
        handle: handle.clone(),
        offset: u64::MAX,
        len: 10_000,
    }));
    requests.push(close(handle));
    sftp.send(requests).await;
    assert!(matches!(sftp.answer().await, Packet::Data(_)));
    assert_eq!(status(&mut sftp).await, StatusCode::Failure);
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    match settled(&server, SftpOperation::Fetch, "/image.bin").await {
        SftpOutcome::Failed { reason, bytes } => {
            assert_eq!(bytes, 10_000);
            assert!(
                reason.starts_with("the file could not be read: "),
                "{reason}"
            );
            assert!(reason.ends_with("10000 of 100000 bytes read"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

/// A file asked for and closed before its answers were taken is not sent
/// if they never go.
#[tokio::test]
async fn a_file_closed_before_its_answers_went_is_not_logged_as_sent() {
    // Whether the device ends its session in order, or its connection.
    for in_order in [true, false] {
        let folder = folder();
        fs::write(folder.served.join("r1.cfg"), vec![b'!'; 100_000]).unwrap();
        let server = start(options(&folder, Peers::Any)).await;
        let device = device_taking(&server, Takes::OneByte).await;
        let mut sftp = device.raw_sftp().await;
        sftp.send(vec![open("/r1.cfg", OpenFlags::READ)]).await;
        sftp.send(reads(FIRST_HANDLE, 10, 10_000)).await;
        sftp.send(vec![close(FIRST_HANDLE.into())]).await;
        // Closed, as far as the server can tell with all of it read.
        settled(&server, SftpOperation::Fetch, "/r1.cfg").await;
        if in_order {
            sftp.finish().await;
        } else {
            drop(sftp);
            drop(device);
        }

        let until = Instant::now() + Duration::from_secs(20);
        loop {
            match last_for(&server.status(), SftpOperation::Fetch, "/r1.cfg") {
                SftpOutcome::Failed { bytes, .. } => {
                    assert_eq!(bytes, 0);
                    break;
                }
                other => assert!(Instant::now() < until, "{in_order}: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// What OpenSSH's `scp` sends (9.0 and later, over SFTP): it writes the
/// file, sets the size it has already, closes it, ends the session, and
/// ends itself with the exit status the server gives (#527).
#[tokio::test]
async fn scp_ends_well_both_ways() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;

    let mut sftp = device.raw_sftp().await;
    let flags = OpenFlags::WRITE | OpenFlags::CREATE;
    let handle = opened(&mut sftp, "/one.bin", flags).await;
    let sized = |attrs: FileAttributes| {
        Packet::FSetStat(FSetStat {
            id: 3,
            handle: handle.clone(),
            attrs,
        })
    };
    let size = |size: u64| FileAttributes {
        size: Some(size),
        ..FileAttributes::empty()
    };
    sftp.send(vec![Packet::Write(Write {
        id: 2,
        handle: handle.clone(),
        offset: 0,
        data: vec![7; 5000],
    })])
    .await;
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    sftp.send(vec![sized(size(5000))]).await;
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    // Any other size, or anything else with it, is a change.
    let mode = FileAttributes {
        permissions: Some(0o777),
        ..size(5000)
    };
    for changed in [size(0), size(4999), size(5001), mode] {
        sftp.send(vec![sized(changed)]).await;
        assert_eq!(status(&mut sftp).await, StatusCode::PermissionDenied);
    }
    sftp.send(vec![close(handle.clone())]).await;
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    assert_eq!(sftp.exit_status().await, Some(0));
    assert_eq!(
        fs::read(folder.served.join("one.bin")).unwrap(),
        vec![7; 5000]
    );

    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/one.bin", OpenFlags::READ).await;
    sftp.send(reads(&handle, 1, 5000)).await;
    assert!(matches!(sftp.answer().await, Packet::Data(_)));
    // A size is set on an upload only.
    sftp.send(vec![Packet::FSetStat(FSetStat {
        id: 3,
        handle: handle.clone(),
        attrs: size(5000),
    })])
    .await;
    assert_eq!(status(&mut sftp).await, StatusCode::PermissionDenied);
    sftp.send(vec![close(handle)]).await;
    assert_eq!(status(&mut sftp).await, StatusCode::Ok);
    assert_eq!(sftp.exit_status().await, Some(0));
    assert_eq!(
        settled(&server, SftpOperation::Fetch, "/one.bin").await,
        SftpOutcome::Sent { bytes: 5000 }
    );
}

/// The server closes a session that its device ended in order, as OpenSSH
/// does for each file copied over one shared connection: such a session
/// gives its place back too.
#[tokio::test]
async fn a_device_may_open_one_session_after_another() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    for _ in 0..3 * MAX_SFTP_SESSIONS {
        let mut sftp = device.raw_sftp().await;
        let handle = opened(&mut sftp, "/r1.cfg", OpenFlags::READ).await;
        sftp.send(vec![close(handle)]).await;
        assert_eq!(status(&mut sftp).await, StatusCode::Ok);
        assert_eq!(sftp.exit_status().await, Some(0));
    }

    // At once there are no more than before.
    let mut open = Vec::new();
    for _ in 0..MAX_SFTP_SESSIONS {
        open.push(device.session().await.expect("a session was refused"));
    }
    assert!(device.session().await.is_none(), "one too many");
}

/// russh keeps a little of each session until its connection ends, so a
/// connection has only so many.
#[tokio::test]
async fn a_connection_has_only_so_many_sessions_in_all() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    for number in 0..MAX_SESSIONS_IN_ALL {
        let Some(mut session) = device.session().await else {
            panic!("session {number} was refused: {:?}", server.status().log);
        };
        session.request_shell(true).await.unwrap();
        while session.wait().await.is_some() {}
    }
    assert!(device.session().await.is_none(), "it goes on");
    assert!(device.session().await.is_none(), "it goes on");

    let status = server.status();
    let told: Vec<String> = status
        .log
        .iter()
        .filter(|entry| entry.file == "a session")
        .map(|entry| refused(&entry.outcome))
        .collect();
    assert_eq!(
        told,
        ["this connection had 1000 already: the device has to connect again"],
    );
    // Another connection is served.
    let again = self::device(&server).await;
    assert!(again.sftp().await.is_ok());
}

/// A device that still reads its connection is told why it is disconnected,
/// with answers waiting for it or not.
#[tokio::test]
async fn a_device_is_told_why_it_is_disconnected() {
    let folder = folder();
    image_of(&folder, 64 * 1024 * 1024);
    let mut limited = options(&folder, Peers::Any);
    limited.answer_wait = Duration::from_secs(2);
    let server = start(limited).await;
    let quiet = device(&server).await;
    let reading = device_taking(&server, Takes::OneByte).await;
    let mut sftp = reading.raw_sftp().await;
    sftp.send(vec![open("/image.bin", OpenFlags::READ)]).await;
    sftp.send(reads(FIRST_HANDLE, 1024, 64 * 1024)).await;
    assert_eq!(
        reading.told().await.as_deref(),
        Some("no answer was taken in time")
    );

    server.stop().await;
    assert_eq!(
        quiet.told().await.as_deref(),
        Some("the server was stopped")
    );
}

/// Devices that do not listen hold a stop up for one short wait, not for
/// one each.
#[tokio::test]
async fn devices_that_do_not_listen_hold_a_stop_up_together() {
    let folder = folder();
    image_of(&folder, 64 * 1024 * 1024);
    let server = start(options(&folder, Peers::Any)).await;
    let mut deaf = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_ADDRESS {
        let device = device_taking(&server, Takes::NothingUnread).await;
        let mut sftp = device.raw_sftp().await;
        sftp.send(vec![open("/image.bin", OpenFlags::READ)]).await;
        sftp.send(reads(FIRST_HANDLE, 1024, 64 * 1024)).await;
        deaf.push((device, sftp));
    }
    tokio::time::sleep(Duration::from_secs(1)).await;

    let asked = Instant::now();
    server.stop().await;
    let took = asked.elapsed();
    // Four waits of half a second, one after the other, take two at least.
    assert!(took < Duration::from_secs(2), "it took {took:?}");
    assert_eq!(server.status().connections, 0);
}

/// A device that takes no more answers loses its place, and the log says
/// why; whether its channel has no room left (its keepalives still
/// answered) or it no longer reads its connection.
#[tokio::test]
async fn a_device_that_takes_no_answers_loses_its_place() {
    for takes in [Takes::OneByte, Takes::NothingUnread] {
        let folder = folder();
        image_of(&folder, 64 * 1024 * 1024);
        let mut options = options(&folder, Peers::Any);
        options.answer_wait = Duration::from_secs(2);
        let server = start(options).await;
        let device = device_taking(&server, takes).await;
        let mut sftp = device.raw_sftp().await;
        sftp.send(vec![open("/image.bin", OpenFlags::READ)]).await;
        sftp.send(reads(FIRST_HANDLE, 1024, 64 * 1024)).await;

        no_connections(&server, Duration::from_secs(20)).await;
        let status = server.status();
        assert_eq!(
            refused(&last_for(&status, SftpOperation::Other, "")),
            "it took none of its answers for 2 seconds: its connection is closed",
            "{takes:?}"
        );
        match settled(&server, SftpOperation::Fetch, "/image.bin").await {
            SftpOutcome::Failed { bytes, .. } => assert!(bytes < 64 * 1024 * 1024),
            other => panic!("{takes:?}: {other:?}"),
        }
    }
}

/// Only answers that wait count: a device with none to take keeps its
/// place.
#[tokio::test]
async fn a_device_idle_between_two_files_is_not_closed_for_it() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.answer_wait = Duration::from_secs(1);
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();
    assert_eq!(sftp.read("r1.cfg").await.unwrap(), b"hostname r1\n");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(sftp.read("r1.cfg").await.unwrap(), b"hostname r1\n");
}

#[tokio::test]
async fn a_device_that_asked_ahead_and_went_leaves_its_place() {
    let folder = folder();
    image_of(&folder, 64 * 1024 * 1024);
    let server = start(options(&folder, Peers::Any)).await;
    let device = device_taking(&server, Takes::OneByte).await;
    let mut sftp = device.raw_sftp().await;
    sftp.send(vec![open("/image.bin", OpenFlags::READ)]).await;
    sftp.send(reads(FIRST_HANDLE, 16 * 1024, 4096)).await;
    // The server reads the file for it, until too many answers wait.
    let until = Instant::now() + Duration::from_secs(20);
    while !server
        .status()
        .log
        .iter()
        .any(|entry| matches!(entry.outcome, SftpOutcome::InProgress { bytes } if bytes > 100_000))
    {
        assert!(Instant::now() < until, "{:?}", server.status().log);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(sftp);
    drop(device);

    // Long before the wait for its answers (a minute) is over.
    no_connections(&server, Duration::from_secs(20)).await;
    match settled(&server, SftpOperation::Fetch, "/image.bin").await {
        SftpOutcome::Failed { bytes, .. } => {
            assert!(bytes < 8 * 1024 * 1024, "{bytes} counted as sent")
        }
        other => panic!("{other:?}"),
    }
}

/// A session closed before all its answers were taken (Paramiko's
/// `prefetch`, given up) is no reason to close the connection.
#[tokio::test]
async fn a_session_closed_with_answers_left_does_not_end_the_connection() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), vec![b'!'; 100_000]).unwrap();
    let mut options = options(&folder, Peers::Any);
    options.answer_wait = Duration::from_secs(1);
    let server = start(options).await;
    let device = device_taking(&server, Takes::OneByte).await;
    let mut sftp = device.raw_sftp().await;
    sftp.send(vec![open("/r1.cfg", OpenFlags::READ)]).await;
    sftp.send(reads(FIRST_HANDLE, 10, 10_000)).await;
    sftp.finish().await;

    tokio::time::sleep(Duration::from_secs(3)).await;
    let status = server.status();
    assert_eq!(status.connections, 1, "{:?}", status.log);
    // Nor was the file sent.
    assert!(matches!(
        last_for(&status, SftpOperation::Fetch, "/r1.cfg"),
        SftpOutcome::Failed { bytes: 0, .. }
    ));
    assert!(!device.closed_within(Duration::ZERO).await);
}

/// What was read for a device and never went to it was not sent.
#[tokio::test]
async fn a_file_whose_answers_did_not_go_is_not_logged_as_sent() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), vec![b'!'; 100_000]).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device_taking(&server, Takes::OneByte).await;
    let mut sftp = device.raw_sftp().await;
    sftp.send(vec![open("/r1.cfg", OpenFlags::READ)]).await;
    sftp.send(reads(FIRST_HANDLE, 10, 10_000)).await;
    let until = Instant::now() + Duration::from_secs(20);
    while !server
        .status()
        .log
        .iter()
        .any(|entry| matches!(entry.outcome, SftpOutcome::InProgress { bytes } if bytes == 100_000))
    {
        assert!(Instant::now() < until, "{:?}", server.status().log);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(sftp);
    drop(device);

    match settled(&server, SftpOperation::Fetch, "/r1.cfg").await {
        SftpOutcome::Failed { bytes, .. } => assert_eq!(bytes, 0),
        other => panic!("{other:?}"),
    }
}

/// A script may write a file, close it and then its session, and wait for
/// no answer (Paramiko does so for a file it was not told to close): the
/// file is taken.
#[tokio::test]
async fn an_upload_closed_just_before_its_session_is_taken_whole() {
    const PIECES: u32 = 400;
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let mut sftp = device.raw_sftp().await;
    let flags = OpenFlags::WRITE | OpenFlags::CREATE;
    let handle = opened(&mut sftp, "/r1.cfg", flags).await;
    let mut requests: Vec<Packet> = (0..PIECES)
        .map(|piece| {
            Packet::Write(Write {
                id: piece,
                handle: handle.clone(),
                offset: u64::from(piece) * 1000,
                data: vec![piece as u8; 1000],
            })
        })
        .collect();
    requests.push(Packet::Close(Close { id: 1, handle }));
    sftp.send(requests).await;
    sftp.close().await;
    assert_eq!(
        settled(&server, SftpOperation::Upload, "/r1.cfg").await,
        SftpOutcome::Received {
            bytes: u64::from(PIECES) * 1000,
            saved_as: "r1.cfg".into()
        }
    );
}

/// A stop does not wait for the requests a device has waiting, even if its
/// session closed since, and nothing of them is done after it.
#[tokio::test]
async fn a_stop_drops_the_requests_that_wait() {
    for leaves in [false, true] {
        let folder = folder();
        let mut options = options(&folder, Peers::Any);
        options.allow_write = true;
        let server = start(options).await;
        let device = device_taking(&server, Takes::OneByte).await;
        let mut sftp = device.raw_sftp().await;
        let flags = OpenFlags::WRITE | OpenFlags::CREATE;
        sftp.send(vec![open("/slow.bin", flags)]).await;
        for first in (0..150_000).step_by(1000) {
            let writes = (first..first + 1000)
                .map(|at| {
                    Packet::Write(Write {
                        id: at,
                        handle: FIRST_HANDLE.into(),
                        offset: u64::from(at),
                        data: vec![1],
                    })
                })
                .collect();
            sftp.send(writes).await;
        }
        if leaves {
            sftp.close().await;
            // Heard, as the session goes on without its answers.
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        server.stop().await;
        match last_for(&server.status(), SftpOperation::Upload, "/slow.bin") {
            SftpOutcome::Failed { bytes, .. } => {
                assert!(bytes < 150_000, "all of it was done")
            }
            other => panic!("still going on after the stop: {other:?}"),
        }
        assert!(names_in(&folder.served).is_empty());
    }
}

#[tokio::test]
async fn a_device_that_asks_for_too_much_ahead_is_closed() {
    let folder = folder();
    image_of(&folder, 64 * 1024 * 1024);
    let server = start(options(&folder, Peers::Any)).await;
    let device = device_taking(&server, Takes::OneByte).await;
    let mut sftp = device.raw_sftp().await;
    sftp.send(vec![open("/image.bin", OpenFlags::READ)]).await;
    sftp.send(reads(FIRST_HANDLE, 1024, 64 * 1024)).await;
    // Requests as long as they may be, unanswered: 12 MB in all.
    let long = "x".repeat(200 * 1024);
    let flooding = async {
        for _ in 0..60 {
            if sftp.try_send(reads(&long, 1, 1)).await.is_err() {
                break;
            }
        }
        std::future::pending::<()>().await
    };
    tokio::select! {
        () = flooding => {}
        () = no_connections(&server, Duration::from_secs(15)) => {}
    }
    assert_eq!(
        refused(&last_for(&server.status(), SftpOperation::Other, "")),
        "more than 8 MB of requests waited for an answer: its connection is closed"
    );
}

/// An upload that comes faster than it is written is slowed down, not
/// ended for the requests that wait.
#[tokio::test]
async fn an_upload_faster_than_it_is_written_is_taken_whole() {
    const PIECE: usize = 512;
    const PIECES: u32 = 40_000;
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device_taking(&server, Takes::Everything).await;
    let mut sftp = device.raw_sftp().await;
    let flags = OpenFlags::WRITE | OpenFlags::CREATE;
    let handle = opened(&mut sftp, "/big.bin", flags).await;

    let write = |piece: u32| {
        Packet::Write(Write {
            id: piece,
            handle: handle.clone(),
            offset: u64::from(piece) * PIECE as u64,
            data: vec![piece as u8; PIECE],
        })
    };
    for first in (0..PIECES).step_by(50) {
        sftp.send((first..first + 50).map(write).collect()).await;
    }
    sftp.send(vec![Packet::Close(Close { id: 1, handle })])
        .await;
    for _ in 0..=PIECES {
        assert!(matches!(sftp.answer().await, Packet::Status(_)));
    }

    assert_eq!(
        settled(&server, SftpOperation::Upload, "/big.bin").await,
        SftpOutcome::Received {
            bytes: u64::from(PIECES) * PIECE as u64,
            saved_as: "big.bin".into()
        }
    );
    let taken = fs::read(folder.served.join("big.bin")).unwrap();
    assert!(taken
        .chunks(PIECE)
        .enumerate()
        .all(|(piece, bytes)| bytes.iter().all(|byte| *byte == piece as u8)));
}

/// What comes on a session that serves nothing (yet) holds up nothing.
#[tokio::test]
async fn messages_on_a_session_not_started_do_not_hold_up_the_connection() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let device = device(&server).await;
    let _session = device.talk_on_a_session(2000).await;
    let sftp = device.sftp().await.unwrap();
    assert_eq!(sftp.read("r1.cfg").await.unwrap(), b"hostname r1\n");
}

/// Forwards one connection to `server` at about 800 KB a second, with
/// little room on the way; where it listens.
#[cfg(target_os = "linux")]
async fn slow_line(server: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind(LOOPBACK).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (device, _) = listener.accept().await.unwrap();
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        // Small segments too: the system keeps less for the server then.
        socket.set_recv_buffer_size(16 * 1024).unwrap();
        socket2::SockRef::from(&socket).set_tcp_mss(200).unwrap();
        let server = socket.connect(server).await.unwrap();
        let (mut from_device, mut to_device) = device.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        tokio::spawn(async move { tokio::io::copy(&mut from_device, &mut to_server).await });
        let mut buffer = vec![0u8; 16 * 1024];
        while let Ok(count @ 1..) = from_server.read(&mut buffer).await {
            to_device.write_all(&buffer[..count]).await.unwrap();
            tokio::time::sleep(Duration::from_micros(count as u64 * 1000 / 800)).await;
        }
    });
    address
}

/// On a slow line the connection sends megabytes in one go, and takes no
/// more answers till they are gone: no reason to close it, as the line
/// moves. (Linux only: elsewhere the system may hold most of it itself.)
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_line_is_no_device_that_takes_no_answers() {
    const PIECES: u32 = 200;
    let folder = folder();
    let image = vec![9u8; PIECES as usize * 32_000];
    fs::write(folder.served.join("image.bin"), &image).unwrap();
    let mut options = options(&folder, Peers::Any);
    options.answer_wait = Duration::from_millis(1200);
    let server = start(options).await;
    let line = slow_line(server.address()).await;
    let device = device_at(line, &server, Takes::Everything).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/image.bin", OpenFlags::READ).await;
    sftp.send(reads(&handle, PIECES, 32_000)).await;
    let mut fetched = Vec::new();
    for _ in 0..PIECES {
        match sftp.answer().await {
            Packet::Data(data) => fetched.extend(data.data),
            other => panic!("{other:?}"),
        }
    }
    assert!(fetched == image, "the file came changed");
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
    fs::write(served.join("longconfiguration.txt"), b"plain").unwrap();
    fs::create_dir(served.join(" cfgs")).unwrap();
    fs::write(served.join(" cfgs").join("r2.cfg"), b"inside").unwrap();
    let files = short_names(
        served,
        &[
            "R1CFG~1.ENO",
            "LEADIN~1.TXT",
            "LONGCO~1.TXT",
            // A dotless i, which Windows may fold to an I.
            "r1.cfg.enod\u{131}x-partial",
        ],
    );
    let folders = short_names(served, &["CFGS~1"]);
    if files.is_empty() && folders.is_empty() {
        eprintln!("skipped: this volume makes no 8.3 short names");
        return;
    }
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let sftp = device.sftp().await.unwrap();
    // By its own name, a file is served.
    assert_eq!(sftp.read("longconfiguration.txt").await.unwrap(), b"plain");

    for name in &files {
        assert!(sftp.read(*name).await.is_err(), "{name} was read");
        assert!(sftp.metadata(*name).await.is_err(), "{name} was looked at");
        assert!(
            refused(&last_for(&server.status(), SftpOperation::Fetch, name)).contains("own name")
        );
    }
    for name in &folders {
        let inside = format!("{name}/r2.cfg");
        assert!(sftp.read(&inside).await.is_err(), "{inside} was read");
        assert!(sftp.metadata(*name).await.is_err(), "{name} was looked at");
        assert!(sftp.read_dir(*name).await.is_err(), "{name} was listed");
        let upload = format!("{name}/new.cfg");
        assert!(sftp.create(&upload).await.is_err(), "{upload} was taken");
    }
    assert_eq!(names_in(&served.join(" cfgs")), ["r2.cfg"]);
    assert_eq!(
        fs::read(served.join("r1.cfg.enodix-partial")).unwrap(),
        b"half"
    );
}

/// The key exchanges IOS-XE 17.3 offers, as captured from one: three modern
/// ones, over the NIST curves, and an outdated one.
const IOS_XE_KEX: &[kex::Name] = &[
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_G14_SHA1,
];

#[tokio::test]
async fn a_device_that_exchanges_keys_over_the_nist_curves_alone_fetches_a_file() {
    let folder = folder();
    fs::write(folder.served.join("img.bin"), b"image").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    for one in &IOS_XE_KEX[..3] {
        let algorithms = Preferred {
            kex: vec![*one].into(),
            ..Preferred::default()
        };
        let mut device = SftpDevice::connect_offering(server.address(), Takes::AsRead, algorithms)
            .await
            .unwrap();
        let status = server.status();
        assert!(device.log_in(&status.username, &status.password).await);
        let sftp = device.sftp().await.unwrap();
        assert_eq!(sftp.read("img.bin").await.unwrap(), b"image");
    }
}

/// Outdated algorithms are never taken, and the log says why the device got
/// nothing: it may show only "0 bytes copied" itself.
#[tokio::test]
async fn a_device_with_outdated_algorithms_only_is_refused_and_logged() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let outdated = |algorithms| async {
        let address = server.address();
        let connected = SftpDevice::connect_offering(address, Takes::AsRead, algorithms).await;
        assert!(connected.is_err());
    };
    outdated(Preferred {
        kex: vec![kex::DH_G14_SHA1, kex::DH_G1_SHA1].into(),
        ..Preferred::default()
    })
    .await;
    let reason = refused(&settled(&server, SftpOperation::Connect, "").await);
    assert_eq!(
        reason,
        "no key-exchange algorithm in common with this server, which takes no outdated one; \
         the device offers diffie-hellman-group14-sha1, diffie-hellman-group1-sha1. The TFTP \
         and FTP servers need none"
    );
    outdated(Preferred {
        cipher: vec![cipher::AES_256_CBC, cipher::TRIPLE_DES_CBC].into(),
        ..Preferred::default()
    })
    .await;
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let status = server.status();
        if status.log.iter().any(|line| {
            matches!(&line.outcome, SftpOutcome::Refused { reason }
                if reason.contains("no cipher") && reason.contains("aes256-cbc, 3des-cbc"))
        }) {
            break;
        }
        assert!(Instant::now() < until, "{:?}", status.log);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A write of nothing leaves a file as long as it was, wherever it points.
#[tokio::test]
async fn a_write_without_data_uses_nothing_of_the_total() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.allow_write = true;
    let server = start(options).await;
    let device = device(&server).await;
    let mut sftp = device.raw_sftp().await;
    let handle = opened(&mut sftp, "/r1.cfg", OpenFlags::WRITE | OpenFlags::CREATE).await;
    for (id, offset, data) in [(2, 1 << 20, vec![]), (3, 0, b"hostname r1\n".to_vec())] {
        let handle = handle.clone();
        let write = Write {
            id,
            handle,
            offset,
            data,
        };
        sftp.send(vec![Packet::Write(write)]).await;
        match sftp.answer().await {
            Packet::Status(status) => assert_eq!(status.status_code, StatusCode::Ok),
            other => panic!("{other:?}"),
        }
    }
    sftp.send(vec![Packet::Close(Close { id: 4, handle })])
        .await;
    match settled(&server, SftpOperation::Upload, "/r1.cfg").await {
        SftpOutcome::Received { bytes, .. } => assert_eq!(bytes, 12),
        other => panic!("{other:?}"),
    }
    assert_eq!(server.status().uploaded_bytes, 12);
}
