//! The temporary FTP server (#137), driven over sockets the way a device
//! drives it (`support::ftp_device`): the one-time login, files fetched,
//! listed and sent over passive and active data connections, and
//! everything a hostile device could try (paths outside the folder, links,
//! a data connection to or from another host, guessing the password),
//! observed as what the device gets back, the files in the folder and the
//! server's log.

mod support;

use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enodix_core::serve::ftp::{
    FtpLogEntry, FtpOperation, FtpOptions, FtpOutcome, FtpServer, FtpStartError, FtpStatus,
    PassivePorts, MAX_COMMAND_LINE, MAX_CONNECTIONS_PER_ADDRESS, MAX_FAILED_LOGINS, MAX_TIME_LIMIT,
    MAX_WAITING_LOGINS_PER_ADDRESS,
};
use enodix_core::serve::{Peers, ServerEnd};
use enodix_core::session::{
    SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, TerminalSize,
};
use support::ftp_device::{socket_from, Data, FtpDevice, Unreached, Way};
use support::telnet::TestTelnetServer;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LOOPBACK: &str = "127.0.0.1:0";
const ALL_WAYS: [Way; 4] = [Way::Pasv, Way::Epsv, Way::Port, Way::Eprt];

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

/// Its passive ports are the system's choice, so that tests running at the
/// same time do not share the few there are.
fn options(folder: &Folder, peers: Peers) -> FtpOptions {
    let mut options = FtpOptions::new(&folder.served, LOOPBACK.parse().unwrap(), peers);
    options.passive_ports = PassivePorts::ANY;
    options
}

fn taking_uploads(folder: &Folder) -> FtpOptions {
    let mut options = options(folder, Peers::Any);
    options.allow_write = true;
    options
}

async fn start(options: FtpOptions) -> FtpServer {
    FtpServer::start(options).await.unwrap()
}

/// A device logged in to `server` with the login it shows, in binary.
async fn device(server: &FtpServer) -> FtpDevice {
    let status = server.status();
    let mut device =
        FtpDevice::logged_in(server.address(), &status.username, &status.password).await;
    assert_eq!(device.say("TYPE I").await.code, 200);
    device
}

/// The log's last line for `file` and `operation`.
fn last_line(status: &FtpStatus, operation: FtpOperation, file: &str) -> FtpLogEntry {
    status
        .log
        .iter()
        .rev()
        .find(|entry| entry.operation == operation && entry.file == file)
        .unwrap_or_else(|| panic!("no {operation:?} line for {file:?}: {:?}", status.log))
        .clone()
}

fn refused(line: &FtpLogEntry) -> String {
    match &line.outcome {
        FtpOutcome::Refused { reason } => reason.clone(),
        other => panic!("not refused: {other:?}"),
    }
}

fn failed(line: &FtpLogEntry) -> String {
    match &line.outcome {
        FtpOutcome::Failed { reason, .. } => reason.clone(),
        other => panic!("not failed: {other:?}"),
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

/// Waits until `done` of the server's state holds.
async fn until(server: &FtpServer, what: &str, done: impl Fn(&FtpStatus) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(&server.status()) {
        assert!(Instant::now() < end, "never {what}: {:?}", server.status());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether the server closed `socket` without sending a byte.
async fn closed_silently(socket: &mut TcpStream) -> bool {
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(20), socket.read(&mut byte))
        .await
        .expect("not closed");
    matches!(read, Ok(0) | Err(_))
}

#[tokio::test]
async fn a_device_logs_in_with_the_one_time_password_and_fetches_a_file() {
    let folder = folder();
    let image: Vec<u8> = (0..300_000u32).map(|n| (n * 7 % 251) as u8).collect();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    fs::create_dir(folder.served.join("images")).unwrap();
    fs::write(folder.served.join("images").join("ios.bin"), &image).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();
    assert_eq!(status.ended, None);
    assert!(!status.allow_write);
    assert_eq!(status.username.len(), 8);
    assert_eq!(status.password.len(), 16);

    let mut device = device(&server).await;
    assert_eq!(device.say("SYST").await.code, 215);
    let features = device.say("FEAT").await;
    assert_eq!(features.code, 211);
    for feature in ["EPSV", "EPRT", "SIZE"] {
        assert!(features.text.contains(feature), "{features:?}");
    }
    assert_eq!(device.say("noop").await.code, 200);
    let size = device.say("SIZE images/ios.bin").await;
    assert_eq!((size.code, size.text.as_str()), (213, "300000"));

    for way in ALL_WAYS {
        let config = device.get(way, "RETR /r1.cfg").await.unwrap();
        assert_eq!(config, b"hostname r1\n", "{way:?}");
        let fetched = device.get(way, "RETR images/ios.bin").await.unwrap();
        assert!(fetched == image, "{way:?}");
    }
    let status = server.status();
    let line = last_line(&status, FtpOperation::Fetch, "/images/ios.bin");
    assert_eq!(line.outcome, FtpOutcome::Sent { bytes: 300_000 });
    assert!(!line.ascii);
    assert_eq!(
        last_line(&status, FtpOperation::Login, &status.username).outcome,
        FtpOutcome::LoggedIn
    );
    assert_eq!(status.connections, 1);

    assert_eq!(device.say("QUIT").await.code, 221);
    assert_eq!(device.reply().await, None);
    until(&server, "closed", |status| status.connections == 0).await;
}

/// On the IPv6 loopback, if this computer has one.
#[tokio::test]
async fn over_ipv6_a_device_uses_epsv_and_eprt() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    if std::net::TcpListener::bind("[::1]:0").is_err() {
        eprintln!("skipped: this computer has no IPv6 loopback");
        return;
    }
    let mut options = options(&folder, Peers::Only(vec!["::1".parse().unwrap()]));
    options.address = "[::1]:0".parse().unwrap();
    let server = start(options).await;
    let mut device = device(&server).await;

    for way in [Way::Epsv, Way::Eprt] {
        let config = device.get(way, "RETR r1.cfg").await.unwrap();
        assert_eq!(config, b"hostname r1\n", "{way:?}");
    }
    assert_eq!(device.say("PASV").await.code, 425);
    assert_eq!(device.say("EPSV 1").await.code, 522);
    assert_eq!(device.say("EPSV 2").await.code, 229);
    assert_eq!(device.say("PORT 127,0,0,1,200,10").await.code, 504);
}

#[tokio::test]
async fn folders_are_listed_and_changed_within_the_one_served() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    fs::write(folder.served.join("half.bin.enodix-partial"), b"half").unwrap();
    fs::create_dir(folder.served.join("images")).unwrap();
    fs::write(folder.served.join("images").join("ios.bin"), b"image").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut device = device(&server).await;

    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    for command in ["LIST", "LIST -la", "LIST /", "LIST -l ."] {
        let listed = text(device.get(Way::Pasv, command).await.unwrap());
        let lines: Vec<&str> = listed.split_terminator("\r\n").collect();
        assert_eq!(lines.len(), 2, "{command}: {listed}");
        assert!(lines[0].starts_with('d') && lines[0].ends_with(" images"));
        assert!(lines[1].starts_with("-rw") && lines[1].ends_with(" r1.cfg"));
        assert!(lines[1].contains(" 12 "), "{listed}");
    }
    assert_eq!(
        text(device.get(Way::Port, "NLST").await.unwrap()),
        "r1.cfg\r\n"
    );
    // The names are such as RETR takes.
    assert_eq!(
        text(device.get(Way::Pasv, "NLST images").await.unwrap()),
        "images/ios.bin\r\n"
    );
    let file = text(device.get(Way::Pasv, "LIST images/ios.bin").await.unwrap());
    assert!(file.ends_with(" ios.bin\r\n"), "{file}");

    assert_eq!(device.say("PWD").await.text, "\"/\" is the folder");
    assert_eq!(device.say("CWD images").await.code, 250);
    assert_eq!(device.say("PWD").await.text, "\"/images\" is the folder");
    assert_eq!(
        device.get(Way::Pasv, "RETR ios.bin").await.unwrap(),
        b"image"
    );
    assert_eq!(
        device.get(Way::Pasv, "RETR ../r1.cfg").await.unwrap(),
        b"hostname r1\n"
    );
    assert_eq!(device.say("CWD ..").await.code, 250);
    assert_eq!(device.say("PWD").await.text, "\"/\" is the folder");
    for command in ["CWD ..", "CWD /..", "CWD r1.cfg", "CWD missing"] {
        assert_eq!(device.say(command).await.code, 550, "{command}");
    }
    assert_eq!(device.say("PWD").await.text, "\"/\" is the folder");
    assert_eq!(
        last_line(&server.status(), FtpOperation::List, "/images").outcome,
        FtpOutcome::Listed {
            entries: 1,
            cut: false
        }
    );
}

#[tokio::test]
async fn an_ascii_transfer_changes_no_byte_and_says_so() {
    let folder = folder();
    let image = b"\x7fELF\r\n\n\r\0\xff\n";
    fs::write(folder.served.join("ios.bin"), image).unwrap();
    let server = start(taking_uploads(&folder)).await;
    let status = server.status();
    // ASCII is FTP's own default, for a device that names no type.
    let mut device =
        FtpDevice::logged_in(server.address(), &status.username, &status.password).await;

    let data = device.data(Way::Pasv).await;
    assert_eq!(device.say("RETR ios.bin").await.code, 150);
    assert_eq!(data.read().await, image);
    let done = device.reply().await.unwrap();
    assert_eq!(done.code, 226);
    assert!(done.text.contains("TYPE I"), "{done:?}");
    let line = last_line(&server.status(), FtpOperation::Fetch, "/ios.bin");
    assert!(line.ascii);
    assert_eq!(line.outcome, FtpOutcome::Sent { bytes: 11 });

    let asked = device.say("TYPE A").await;
    assert_eq!(asked.code, 200);
    assert!(asked.text.contains("TYPE I"), "{asked:?}");
    let done = device.put(Way::Pasv, "sent.bin", image).await;
    assert_eq!(done.code, 226);
    assert!(done.text.contains("TYPE I"), "{done:?}");
    assert_eq!(fs::read(folder.served.join("sent.bin")).unwrap(), image);
    assert!(last_line(&server.status(), FtpOperation::Upload, "/sent.bin").ascii);

    // Binary: no warning.
    assert_eq!(device.say("TYPE I").await.code, 200);
    let done = device.put(Way::Pasv, "binary.bin", image).await;
    assert_eq!(done.text, "saved as binary.bin");
    assert!(!last_line(&server.status(), FtpOperation::Upload, "/binary.bin").ascii);
    for wrong in ["TYPE E", "TYPE", "TYPE L 7"] {
        assert_eq!(device.say(wrong).await.code, 504, "{wrong}");
    }
}

#[tokio::test]
async fn nothing_is_served_before_the_login_and_no_other_login_is_taken() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let status = server.status();
    let mut stranger = FtpDevice::connect(server.address()).await.unwrap();

    for command in [
        "PASV",
        "EPSV",
        "PORT 127,0,0,1,200,10",
        "EPRT |1|127.0.0.1|50000|",
        "RETR r1.cfg",
        "STOR r1.cfg",
        "LIST",
        "NLST",
        "CWD /",
        "PWD",
        "SIZE r1.cfg",
        "TYPE I",
        "ABOR",
        "SITE HELP",
    ] {
        assert_eq!(stranger.say(command).await.code, 530, "{command}");
    }
    assert_eq!(stranger.say("PASS x").await.code, 503);
    assert_eq!(stranger.login("anonymous", "a@b.example").await.code, 530);
    assert_eq!(
        stranger.login(&status.username, "wrong").await.code,
        530,
        "a wrong password"
    );
    // The third wrong login ends the connection.
    assert_eq!(stranger.login("root", &status.password).await.code, 421);
    assert_eq!(stranger.reply().await, None);

    let status = server.status();
    assert_eq!(status.failed_logins, 3);
    let line = last_line(&status, FtpOperation::Login, "anonymous");
    assert!(refused(&line).contains("wrong user name or password"));
    // What was typed as a password is not in the log.
    assert!(!status.log.iter().any(|line| {
        line.file.contains("a@b.example") || format!("{:?}", line.outcome).contains("a@b.example")
    }));
}

#[tokio::test]
async fn an_address_that_fails_to_log_in_too_often_is_refused_until_the_server_stops() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let mut left = MAX_FAILED_LOGINS;
    while left > 0 {
        let mut device = FtpDevice::connect(server.address()).await.unwrap();
        for _ in 0..left.min(3) {
            assert_ne!(device.login("admin", "guess").await.code, 230);
            left -= 1;
        }
    }
    let status = server.status();
    assert_eq!(status.barred, ["127.0.0.1".parse::<IpAddr>().unwrap()]);
    assert!(matches!(
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));
}

#[tokio::test]
async fn each_start_has_its_own_login() {
    let folder = folder();
    let first = start(options(&folder, Peers::Any)).await.status();
    let second = start(options(&folder, Peers::Any)).await.status();
    assert_ne!(first.username, second.username);
    assert_ne!(first.password, second.password);
}

/// The FTP bounce attack: a server told to connect to another host. It
/// never does, nor to a service of the device itself.
#[tokio::test]
async fn an_active_data_connection_goes_only_to_the_devices_own_address() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut device = device(&server).await;
    let victim = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let port = victim.local_addr().unwrap().port();
    let [high, low] = port.to_be_bytes();

    for command in [
        format!("PORT 127,0,0,2,{high},{low}"),
        format!("EPRT |1|127.0.0.2|{port}|"),
        format!("EPRT |2|::ffff:127.0.0.2|{port}|"),
        "PORT 127,0,0,1,0,22".to_string(),
        "EPRT |1|127.0.0.1|1023|".to_string(),
        "PORT 127,0,0,1,0,0".to_string(),
    ] {
        // One accepted before does not stay in place of the one refused.
        let own = device.data(Way::Port).await;
        let reply = device.say(&command).await;
        assert_eq!(reply.code, 504, "{command}: {reply:?}");
        assert_eq!(device.say("RETR r1.cfg").await.code, 425, "{command}");
        assert!(!refused(&last_line(&server.status(), FtpOperation::Other, &command)).is_empty());
        drop(own);
    }
    for command in ["PORT 1,2,3", "PORT", "EPRT x", "EPRT |1|127.0.0.1|99999|"] {
        assert_eq!(device.say(command).await.code, 501, "{command}");
    }
    assert_eq!(device.say("EPRT |3|x|50000|").await.code, 522);
    let reached = tokio::time::timeout(Duration::from_millis(500), victim.accept()).await;
    assert!(reached.is_err(), "the server connected to another host");
}

/// Commands refused do not hide the attempts at another host after them,
/// and the log says where it stops.
#[tokio::test]
async fn an_attempt_at_another_host_is_logged_after_any_number_of_refusals() {
    let folder = folder();
    let server = start(options(&folder, Peers::Any)).await;
    let mut device = device(&server).await;
    for number in 0..40 {
        assert_eq!(device.say(&format!("XJUNK {number}")).await.code, 502);
    }
    for port in 0..40 {
        let bounce = format!("PORT 192,0,2,1,200,{port}");
        assert_eq!(device.say(&bounce).await.code, 504);
    }
    let log = server.status().log;
    let of = |verb: &str| -> Vec<String> {
        log.iter()
            .filter(|line| line.file.starts_with(verb))
            .map(refused)
            .collect()
    };
    for (verb, logged) in [("XJUNK", 32), ("PORT", 8)] {
        let lines = of(verb);
        assert_eq!(lines.len(), logged, "{verb}");
        let (last, before) = lines.split_last().unwrap();
        assert!(last.contains("not logged"), "{last}");
        assert!(!before.iter().any(|line| line.contains("not logged")));
    }
}

#[tokio::test]
async fn a_passive_port_takes_only_the_device_it_was_opened_for() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut device = device(&server).await;
    let port = device.passive_port(Way::Pasv).await;
    let passive = SocketAddr::new(server.address().ip(), port);

    // Another address: closed at once, and the port waits on.
    let mut stranger = socket_from("127.0.0.2:0".parse().unwrap(), passive)
        .await
        .unwrap();
    assert!(closed_silently(&mut stranger).await);
    let status = server.status();
    assert_eq!(status.strangers, 1);
    let line = last_line(&status, FtpOperation::Connect, &format!("port {port}"));
    assert_eq!(line.peer.ip(), "127.0.0.2".parse::<IpAddr>().unwrap());
    assert!(refused(&line).contains("another address"));

    // The device's own connection: the port closes behind it.
    let own = TcpStream::connect(passive).await.unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(passive).await.is_ok() {
        assert!(Instant::now() < end, "the passive port stayed open");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(device.say("RETR r1.cfg").await.code, 150);
    assert_eq!(Data::Made(own).read().await, b"hostname r1\n");
    assert_eq!(device.reply().await.unwrap().code, 226);
    // One transfer each.
    assert_eq!(device.say("RETR r1.cfg").await.code, 425);
}

#[tokio::test]
async fn a_passive_port_not_used_is_closed_after_a_short_wait() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let mut options = options(&folder, Peers::Any);
    options.data_wait = Duration::from_secs(1);
    options.address.set_ip(support::own_loopback());
    let server = start(options).await;
    let mut device = device(&server).await;
    let port = device.passive_port(Way::Epsv).await;
    let passive = SocketAddr::new(server.address().ip(), port);

    until(&server, "given up", |status| {
        status.log.iter().any(|line| {
            matches!(&line.outcome, FtpOutcome::Refused { reason } if reason.contains("firewall"))
        })
    })
    .await;
    assert!(TcpStream::connect(passive).await.is_err());
    assert_eq!(device.say("RETR r1.cfg").await.code, 425);

    // Asked for, but the device never connects: the transfer fails.
    device.passive_port(Way::Pasv).await;
    assert_eq!(device.say("RETR r1.cfg").await.code, 150);
    assert_eq!(device.reply().await.unwrap().code, 425);
    assert!(
        failed(&last_line(&server.status(), FtpOperation::Fetch, "/r1.cfg"))
            .contains("no data connection")
    );

    // A new PASV closes the port of the one before.
    let first = device.passive_port(Way::Pasv).await;
    device.passive_port(Way::Pasv).await;
    let first = SocketAddr::new(server.address().ip(), first);
    assert!(TcpStream::connect(first).await.is_err());
}

/// The few ports a firewall is told of: a transfer after another uses the
/// same one again, though the connection before lingers there.
#[tokio::test]
async fn the_passive_ports_are_those_told_and_used_again_at_once() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let own = support::own_loopback();
    let port = std::net::TcpListener::bind((own, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut options = options(&folder, Peers::Any);
    options.address.set_ip(own);
    options.passive_ports = PassivePorts {
        first: port,
        last: port,
    };
    let server = start(options).await;
    let mut device = device(&server).await;
    for _ in 0..10 {
        assert_eq!(device.passive_port(Way::Pasv).await, port);
        let passive = SocketAddr::new(server.address().ip(), port);
        let data = Data::Made(TcpStream::connect(passive).await.unwrap());
        assert_eq!(device.say("RETR r1.cfg").await.code, 150);
        assert_eq!(data.read().await, b"hostname r1\n");
        assert_eq!(device.reply().await.unwrap().code, 226);
    }
    // The only port is taken: said, not hung.
    let mut other = self::device(&server).await;
    device.passive_port(Way::Pasv).await;
    assert_eq!(other.say("PASV").await.code, 425);
}

#[tokio::test]
async fn paths_that_leave_the_folder_or_name_a_device_are_refused() {
    let folder = folder();
    fs::write(folder.served.join("a.txt"), b"a").unwrap();
    let server = start(taking_uploads(&folder)).await;
    let secret = folder.outside.join("secret.txt");
    let absolute = secret.to_string_lossy().into_owned();
    let forward = absolute.replace('\\', "/");
    let mut device = device(&server).await;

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
        "a.txt\0.cfg",
    ] {
        for command in ["RETR", "STOR", "LIST", "NLST"] {
            let refused = device.get(Way::Pasv, &format!("{command} {path}")).await;
            assert_eq!(refused.unwrap_err().code, 550, "{command} {path}");
        }
        for command in ["SIZE", "CWD"] {
            let reply = device.say(&format!("{command} {path}")).await;
            assert_eq!(reply.code, 550, "{command} {path}");
        }
    }
    // Not text at all.
    device.send(b"RETR \xc3\x28\r\n").await;
    assert_eq!(device.reply().await.unwrap().code, 501);
    let line = last_line(&server.status(), FtpOperation::Fetch, "../secret.txt");
    assert!(refused(&line).contains("outside"));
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

#[tokio::test]
async fn links_and_junctions_out_of_the_folder_are_refused_and_never_listed() {
    let folder = folder();
    let elsewhere = folder.outside.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("image.bin"), b"outside").unwrap();
    fs::write(folder.served.join("ok.cfg"), b"ok").unwrap();
    folder_link(&elsewhere, &folder.served.join("out"));
    let server = start(taking_uploads(&folder)).await;
    let mut device = device(&server).await;

    for command in ["RETR out/image.bin", "LIST out", "STOR out/new.bin"] {
        let refused = device.get(Way::Pasv, command).await;
        assert_eq!(refused.unwrap_err().code, 550, "{command}");
    }
    assert_eq!(device.say("CWD out").await.code, 550);
    assert_eq!(device.say("SIZE out/image.bin").await.code, 550);
    let line = last_line(&server.status(), FtpOperation::Fetch, "/out/image.bin");
    assert!(refused(&line).contains("link"));
    assert!(!elsewhere.join("new.bin").exists());
    assert_eq!(device.get(Way::Pasv, "NLST").await.unwrap(), b"ok.cfg\r\n");
    let listed = device.get(Way::Pasv, "LIST").await.unwrap();
    assert!(!String::from_utf8(listed).unwrap().contains("out"));
}

#[tokio::test]
async fn only_what_carries_files_is_served_and_nothing_is_changed() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    fs::create_dir(folder.served.join("images")).unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut device = device(&server).await;

    let refusal = device.get(Way::Pasv, "STOR new.cfg").await.unwrap_err();
    assert_eq!(refusal.code, 550);
    let line = last_line(&server.status(), FtpOperation::Upload, "new.cfg");
    assert!(refused(&line).contains("no uploads"));
    for command in [
        "DELE r1.cfg",
        "RNFR r1.cfg",
        "RNTO r2.cfg",
        "MKD more",
        "RMD images",
        "APPE r1.cfg",
        "STOU",
        "REST 5",
        "SITE CHMOD 777 r1.cfg",
        "SITE EXEC cmd",
        "MDTM 20200101000000 r1.cfg",
        "AUTH TLS",
        "STAT /",
        "XYZZY",
        "",
    ] {
        assert_eq!(device.say(command).await.code, 502, "{command}");
    }
    assert!(!refused(&last_line(
        &server.status(),
        FtpOperation::Other,
        "DELE r1.cfg"
    ))
    .is_empty());
    assert_eq!(names_in(&folder.served), ["images", "r1.cfg"]);
    assert_eq!(
        fs::read(folder.served.join("r1.cfg")).unwrap(),
        b"hostname r1\n"
    );
}

#[tokio::test]
async fn an_upload_is_taken_under_a_free_name_never_replacing_a_file() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(taking_uploads(&folder)).await;
    let mut device = device(&server).await;

    let first = device.put(Way::Pasv, "/r1.cfg", b"hostname r1-new\n").await;
    assert_eq!(first.text, "saved as r1 (2).cfg");
    let second = device.put(Way::Port, "r2.cfg", b"hostname r2\n").await;
    assert_eq!(
        (second.code, second.text.as_str()),
        (226, "saved as r2.cfg")
    );

    assert_eq!(names_in(&folder.served), ["r1 (2).cfg", "r1.cfg", "r2.cfg"]);
    let read = |name: &str| fs::read(folder.served.join(name)).unwrap();
    assert_eq!(read("r1.cfg"), b"hostname r1\n");
    assert_eq!(read("r1 (2).cfg"), b"hostname r1-new\n");
    assert_eq!(read("r2.cfg"), b"hostname r2\n");
    let status = server.status();
    assert_eq!(
        last_line(&status, FtpOperation::Upload, "/r1.cfg").outcome,
        FtpOutcome::Received {
            bytes: 16,
            saved_as: "r1 (2).cfg".into()
        }
    );
    assert_eq!((status.uploaded_files, status.uploaded_bytes), (2, 28));
}

#[tokio::test]
async fn uploads_past_the_size_the_total_or_the_number_allowed_are_refused_and_removed() {
    let folder = folder();
    let mut options = taking_uploads(&folder);
    options.max_upload = 1000;
    options.max_total_upload = 1500;
    options.max_upload_files = 2;
    let server = start(options).await;
    let mut device = device(&server).await;

    let big = device.put(Way::Pasv, "big.bin", &[1u8; 3000]).await;
    assert_eq!(big.code, 552, "{big:?}");
    assert!(big.text.contains("1000 bytes"), "{big:?}");
    assert!(names_in(&folder.served).is_empty());
    assert_eq!(server.status().uploaded_files, 0);

    assert_eq!(
        device.put(Way::Pasv, "one.bin", &[1u8; 1000]).await.code,
        226
    );
    let over = device.put(Way::Pasv, "two.bin", &[1u8; 600]).await;
    assert_eq!(over.code, 552, "{over:?}");
    assert!(over.text.contains("total"), "{over:?}");
    assert_eq!(
        device.put(Way::Pasv, "two.bin", &[1u8; 500]).await.code,
        226
    );
    let more = device.put(Way::Pasv, "three.bin", b"").await;
    assert_eq!(more.code, 452, "{more:?}");
    assert_eq!(names_in(&folder.served), ["one.bin", "two.bin"]);
}

#[tokio::test]
async fn abor_gives_up_a_transfer_and_the_connection_goes_on() {
    let folder = folder();
    // More than the sockets hold on their way.
    fs::write(folder.served.join("big.bin"), vec![5u8; 40_000_000]).unwrap();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(taking_uploads(&folder)).await;
    let mut device = device(&server).await;

    let data = device.data(Way::Pasv).await;
    assert_eq!(device.say("RETR big.bin").await.code, 150);
    // As clients send it: telnet's signals first.
    device.send(b"\xff\xf4\xff\xf2ABOR\r\n").await;
    assert_eq!(device.reply().await.unwrap().code, 426);
    assert_eq!(device.reply().await.unwrap().code, 226);
    drop(data);
    let line = last_line(&server.status(), FtpOperation::Fetch, "/big.bin");
    assert!(failed(&line).contains("gave it up"));

    let upload = device.data(Way::Pasv).await;
    assert_eq!(device.say("STOR half.bin").await.code, 150);
    let mut upload = upload.socket().await;
    upload.write_all(&[1u8; 5000]).await.unwrap();
    device.send(b"ABOR\r\n").await;
    assert_eq!(device.reply().await.unwrap().code, 426);
    assert_eq!(device.reply().await.unwrap().code, 226);
    assert_eq!(names_in(&folder.served), ["big.bin", "r1.cfg"]);

    // Commands sent during a transfer are answered after it.
    let data = device.data(Way::Pasv).await;
    assert_eq!(device.say("ABOR").await.code, 226);
    drop(data);
    let data = device.data(Way::Pasv).await;
    device.send(b"RETR r1.cfg\r\nNOOP\r\nQUIT\r\n").await;
    assert_eq!(device.reply().await.unwrap().code, 150);
    assert_eq!(data.read().await, b"hostname r1\n");
    for code in [226, 200, 221] {
        assert_eq!(device.reply().await.unwrap().code, code);
    }
    assert_eq!(device.reply().await, None);
}

#[tokio::test]
async fn an_upload_the_device_leaves_half_way_is_removed() {
    let folder = folder();
    let server = start(taking_uploads(&folder)).await;
    let mut device = device(&server).await;
    let upload = device.data(Way::Pasv).await;
    assert_eq!(device.say("STOR half.bin").await.code, 150);
    let mut upload = upload.socket().await;
    upload.write_all(&[1u8; 5000]).await.unwrap();
    until(&server, "written", |status| status.uploaded_bytes == 5000).await;
    assert_eq!(names_in(&folder.served), ["half.bin.enodix-partial"]);
    drop(device);
    until(&server, "ended", |status| status.connections == 0).await;
    assert!(names_in(&folder.served).is_empty());
    assert_eq!(server.status().uploaded_files, 0);
}

/// The end of an upload's data says nothing by itself: ABOR, or the end of
/// the device's own connection, comes over another one, a little before or
/// after it.
#[tokio::test]
async fn an_upload_given_up_as_its_data_ends_is_never_saved() {
    let folder = folder();
    let server = start(taking_uploads(&folder)).await;
    let begin = async |device: &mut FtpDevice, size: usize| {
        let upload = device.data(Way::Pasv).await;
        assert_eq!(device.say("STOR half.bin").await.code, 150);
        let mut upload = upload.socket().await;
        upload.write_all(&vec![1u8; size]).await.unwrap();
        upload
    };

    let mut aborting = device(&server).await;
    for round in 0..30 {
        let upload = begin(&mut aborting, [5_000, 200_000][round % 2]).await;
        if round % 3 == 0 {
            drop(upload);
            aborting.send(b"ABOR\r\n").await;
        } else {
            aborting.send(b"ABOR\r\n").await;
            drop(upload);
        }
        for code in [426, 226] {
            assert_eq!(aborting.reply().await.unwrap().code, code, "round {round}");
        }
        assert!(names_in(&folder.served).is_empty(), "round {round}");
        let line = last_line(&server.status(), FtpOperation::Upload, "/half.bin");
        assert!(failed(&line).contains("gave it up"));
    }
    // The device's client died: both of its connections close.
    for round in 0..12 {
        let mut dying = device(&server).await;
        let upload = begin(&mut dying, [5_000, 200_000][round % 2]).await;
        if round % 3 == 0 {
            drop(upload);
            drop(dying);
        } else {
            drop(dying);
            drop(upload);
        }
        until(&server, "ended", |status| status.connections == 1).await;
        assert!(names_in(&folder.served).is_empty(), "round {round}");
    }
    assert_eq!(server.status().uploaded_files, 0);
    // One sent whole still is.
    let whole = aborting.put(Way::Pasv, "whole.bin", &[1u8; 5000]).await;
    assert_eq!(whole.code, 226, "{whole:?}");
    assert_eq!(names_in(&folder.served), ["whole.bin"]);
}

#[tokio::test]
async fn an_address_not_allowed_is_closed_unanswered() {
    let folder = folder();
    let server = start(options(
        &folder,
        Peers::Only(vec!["192.0.2.1".parse().unwrap()]),
    ))
    .await;
    assert!(matches!(
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));
    let status = server.status();
    assert_eq!((status.not_allowed, status.connections), (1, 0));
    assert!(refused(&last_line(&status, FtpOperation::Connect, "")).contains("not allowed"));
}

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
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));

    let telnet = TestTelnetServer::start().await;
    let (id, _events) = connected(&manager, SessionTarget::Telnet(telnet.target())).await;
    let mut device = device(&server).await;
    assert_eq!(
        device.get(Way::Pasv, "RETR image.bin").await.unwrap(),
        b"image"
    );

    manager.close(id).unwrap();
    until(&server, "closed to it", |status| {
        status.peers == Some(vec![])
    })
    .await;
    assert!(matches!(
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));
}

/// A device that logged in while its session was open gets nothing more
/// once it closed, but the file being carried.
#[tokio::test]
async fn a_device_whose_session_closed_only_finishes_the_file_under_way() {
    let folder = folder();
    fs::write(folder.served.join("big.bin"), vec![5u8; 40_000_000]).unwrap();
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
    let mut fetching = device(&server).await;
    let data = fetching.data(Way::Pasv).await;
    assert_eq!(fetching.say("RETR big.bin").await.code, 150);
    let mut asking = device(&server).await;
    let port = asking.passive_port(Way::Pasv).await;

    manager.close(id).unwrap();
    until(&server, "closed to it", |status| {
        status.peers == Some(vec![])
    })
    .await;

    // At its next command, or by itself within a second or so.
    asking.send(b"RETR big.bin\r\n").await;
    let last = asking.closed_within(Duration::from_secs(10)).await;
    let last = last.expect("still served").expect("not told");
    assert_eq!(last.code, 421, "{last:?}");
    let passive = SocketAddr::new(server.address().ip(), port);
    assert!(TcpStream::connect(passive).await.is_err());

    assert_eq!(server.status().connections, 1);
    assert_eq!(data.read().await.len(), 40_000_000);
    assert_eq!(fetching.reply().await.unwrap().code, 226);
    let last = fetching.closed_within(Duration::from_secs(10)).await;
    assert_eq!(last.expect("still served").expect("not told").code, 421);

    until(&server, "ended", |status| status.connections == 0).await;
    let line = last_line(&server.status(), FtpOperation::Other, "");
    assert!(refused(&line).contains("no longer"), "{line:?}");
}

/// The time limit closes the connections, a transfer and a passive port,
/// and the server's port is free again at once.
#[tokio::test]
async fn the_time_limit_closes_everything_and_the_port_is_free_at_once() {
    let folder = folder();
    fs::write(folder.served.join("big.bin"), vec![5u8; 40_000_000]).unwrap();
    let mut limited = taking_uploads(&folder);
    limited.time_limit = Duration::from_secs(3);
    limited.address.set_ip(support::own_loopback());
    let server = start(limited).await;
    let address = server.address();
    let status = server.status();
    assert_eq!(status.stops_at - status.started_at, 3000);

    let mut fetching = device(&server).await;
    let data = fetching.data(Way::Pasv).await;
    assert_eq!(fetching.say("RETR big.bin").await.code, 150);
    let mut sending = device(&server).await;
    let upload = sending.data(Way::Pasv).await;
    assert_eq!(sending.say("STOR half.bin").await.code, 150);
    let mut upload = upload.socket().await;
    upload.write_all(&[1u8; 5000]).await.unwrap();
    let mut idle = device(&server).await;
    let port = idle.passive_port(Way::Pasv).await;

    tokio::time::timeout(Duration::from_secs(10), server.stopped())
        .await
        .expect("still listening after its time limit");

    let status = server.status();
    assert_eq!(status.ended, Some(ServerEnd::TimeUp));
    assert_eq!(status.connections, 0);
    for each in [&mut fetching, &mut sending, &mut idle] {
        let last = each
            .closed_within(Duration::from_secs(5))
            .await
            .expect("a connection stayed open")
            .expect("not told");
        assert_eq!(last.code, 421);
        assert!(last.text.contains("time limit"), "{last:?}");
    }
    let sent = data.read_what_comes().await;
    assert!(sent < 40_000_000, "{sent}");
    let passive = SocketAddr::new(address.ip(), port);
    for closed in [address, passive] {
        assert!(TcpStream::connect(closed).await.is_err(), "{closed} open");
    }
    assert_eq!(names_in(&folder.served), ["big.bin"]);
    for (operation, file) in [
        (FtpOperation::Fetch, "/big.bin"),
        (FtpOperation::Upload, "/half.bin"),
    ] {
        assert!(failed(&last_line(&status, operation, file)).contains("time limit"));
    }

    // Free for it again at once, though the connections it closed linger
    // there in TIME_WAIT.
    let mut again = options(&folder, Peers::Any);
    again.address = address;
    let again = FtpServer::start(again)
        .await
        .expect("the port cannot be listened on again");
    assert_eq!(again.address(), address);
    let mut reader = device(&again).await;
    assert_eq!(reader.say("SIZE big.bin").await.text, "40000000");
}

#[tokio::test]
async fn a_longer_time_limit_than_allowed_is_cut() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.time_limit = Duration::from_secs(24 * 60 * 60);
    let status = start(options).await.status();
    assert_eq!(
        Duration::from_millis(status.stops_at - status.started_at),
        MAX_TIME_LIMIT
    );
}

#[tokio::test]
async fn a_server_cannot_start_on_a_missing_folder_or_a_taken_port() {
    let folder = folder();
    let missing = FtpServer::start(FtpOptions::new(
        folder.served.join("missing"),
        LOOPBACK.parse().unwrap(),
        Peers::Any,
    ))
    .await;
    assert!(matches!(missing, Err(FtpStartError::Folder(_))));

    let first = start(options(&folder, Peers::Any)).await;
    let mut second = options(&folder, Peers::Any);
    second.address = first.address();
    match FtpServer::start(second).await {
        Err(FtpStartError::Listen { reason, .. }) => {
            assert!(reason.contains("in use"), "{reason}")
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a second server listens on the same port"),
    }
}

#[tokio::test]
async fn a_connection_is_bounded_in_time_and_in_what_it_says() {
    let folder = folder();
    let mut options = options(&folder, Peers::Any);
    options.login_wait = Duration::from_secs(4);
    options.idle_timeout = Duration::from_secs(2);
    let server = start(options).await;

    // Talking does not give more time to log in.
    let connected = Instant::now();
    let mut waiting = FtpDevice::connect(server.address()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(waiting.say("NOOP").await.code, 200);
    let last = waiting.closed_within(Duration::from_secs(20)).await;
    assert_eq!(last.unwrap().unwrap().code, 421);
    // A second wait after the command would have taken 7 seconds.
    assert!(connected.elapsed() < Duration::from_secs(6));
    assert!(
        refused(&last_line(&server.status(), FtpOperation::Login, ""))
            .contains("no login within 4 seconds")
    );

    // Logged in, and silent.
    let mut idle = device(&server).await;
    let last = idle.closed_within(Duration::from_secs(20)).await;
    assert_eq!(last.unwrap().unwrap().code, 421);

    // A line that does not end.
    let mut endless = device(&server).await;
    endless.send(&vec![b'A'; MAX_COMMAND_LINE + 100]).await;
    let last = endless.closed_within(Duration::from_secs(1)).await;
    assert!(last.is_some(), "still open");
}

#[tokio::test]
async fn connections_not_logged_in_cannot_take_the_places_of_devices_that_did() {
    let folder = folder();
    fs::write(folder.served.join("r1.cfg"), b"hostname r1\n").unwrap();
    let server = start(options(&folder, Peers::Any)).await;
    let mut first = device(&server).await;

    let mut waiting = Vec::new();
    for _ in 0..MAX_WAITING_LOGINS_PER_ADDRESS {
        waiting.push(FtpDevice::connect(server.address()).await.unwrap());
    }
    assert!(matches!(
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));
    let status = server.status();
    assert_eq!(status.dropped, 1);
    assert!(refused(&last_line(&status, FtpOperation::Connect, "")).contains("not logged in yet"));
    assert_eq!(
        first.get(Way::Pasv, "RETR r1.cfg").await.unwrap(),
        b"hostname r1\n"
    );

    drop(waiting);
    until(&server, "gone", |status| status.connections == 1).await;
    let mut devices = vec![first];
    while devices.len() < MAX_CONNECTIONS_PER_ADDRESS {
        devices.push(device(&server).await);
    }
    assert!(matches!(
        FtpDevice::connect(server.address()).await,
        Err(Unreached::Closed)
    ));
}
