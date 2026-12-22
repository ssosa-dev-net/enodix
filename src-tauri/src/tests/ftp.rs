//! The temporary FTP server's commands (#137), as the FTP panel calls
//! them: offered addresses, a start on loopback answering any address with
//! a one-time login, a file fetched by a device (the core tests' device
//! client), the log, a second start refused while one runs, and the stop.

use std::time::Duration;

use serde_json::json;
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::TestApp;
use super::support::ftp_device::{FtpDevice, Unreached, Way};

#[test]
fn the_panel_starts_a_server_a_device_logs_in_to_and_stops_it() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("r1.cfg"), b"hostname r1\n").unwrap();

    let offer = app.call("ftp_offer", json!({}));
    assert_eq!(offer["port"], 21);
    assert_eq!(
        offer["passivePorts"],
        json!({ "first": 28021, "last": 28036 })
    );
    assert_eq!(offer["minutes"], 30);
    assert_eq!(offer["maxMinutes"], 120);
    assert!(offer["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["address"] == "127.0.0.1"));
    assert_eq!(app.call("ftp_status", json!({})), json!(null));

    let changed = app.hears("ftp-changed");
    let start = json!({
        "folder": folder.path(),
        "address": "127.0.0.1",
        "port": 0,
        "minutes": 5,
        "allowWrite": false,
        "anyAddress": true,
    });
    let status = app.call("ftp_start", start.clone());
    assert_eq!(status["ended"], json!(null));
    assert_eq!(status["peers"], json!(null));
    assert_eq!(status["allowWrite"], false);
    assert_eq!(status["passivePorts"], offer["passivePorts"]);
    let username = status["username"].as_str().unwrap().to_string();
    let password = status["password"].as_str().unwrap().to_string();
    let address: std::net::SocketAddr = status["address"].as_str().unwrap().parse().unwrap();
    assert_ne!(address.port(), 0);
    changed
        .recv_timeout(Duration::from_secs(5))
        .expect("the windows were not told it started");

    let again = app.invoke("ftp_start", start);
    assert!(again.unwrap_err().to_string().contains("running already"));

    let fetched = block_on(async {
        let mut device = FtpDevice::logged_in(address, &username, &password).await;
        device.get(Way::Pasv, "RETR /r1.cfg").await.unwrap()
    });
    assert_eq!(fetched, b"hostname r1\n");
    let log = app.call("ftp_status", json!({}))["log"].clone();
    assert!(log
        .as_array()
        .unwrap()
        .iter()
        .any(|line| line["operation"] == "fetch" && line["file"] == "/r1.cfg"));

    let stopped = app.call("ftp_stop", json!({}));
    assert_eq!(stopped["ended"], "stopped");
    assert!(matches!(
        block_on(FtpDevice::connect(address)),
        Err(Unreached::Refused)
    ));
}

/// Limited to the open sessions, with none open, it closes every
/// connection unanswered; a typed name is refused (nothing is looked up).
#[test]
fn a_server_limited_to_the_open_sessions_answers_no_one_without_them() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    let start = |also: serde_json::Value| {
        app.invoke(
            "ftp_start",
            json!({
                "folder": folder.path(),
                "address": "127.0.0.1",
                "port": 0,
                "minutes": 1,
                "allowWrite": true,
                "anyAddress": false,
                "also": also,
            }),
        )
    };
    let refused = start(json!(["router.example"])).unwrap_err().to_string();
    assert!(
        refused.contains("router.example is not an IP address"),
        "{refused}"
    );
    let status = start(json!([])).unwrap();
    assert_eq!(status["peers"], json!([]));
    assert_eq!(status["peersFollowSessions"], true);
    let address: std::net::SocketAddr = status["address"].as_str().unwrap().parse().unwrap();
    assert!(matches!(
        block_on(FtpDevice::connect(address)),
        Err(Unreached::Closed)
    ));
    app.call("ftp_stop", json!({}));
}
