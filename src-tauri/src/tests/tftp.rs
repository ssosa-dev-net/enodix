//! The temporary TFTP server's commands (#137), as the TFTP panel calls
//! them: offered addresses, a start on loopback answering any address, a
//! file fetched by a device (the core tests' TFTP client), the log, a
//! second start refused while one runs, and the stop.

use std::time::Duration;

use serde_json::json;
use tauri::async_runtime::block_on;
use tempfile::TempDir;

use super::app::TestApp;
use super::support::tftp;

#[test]
fn the_panel_starts_a_server_a_device_fetches_from_and_stops_it() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("r1.cfg"), b"hostname r1\n").unwrap();

    let offer = app.call("tftp_offer", json!({}));
    assert_eq!(offer["port"], 69);
    assert_eq!(offer["minutes"], 30);
    assert_eq!(offer["maxMinutes"], 120);
    assert!(offer["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["address"] == "127.0.0.1"));
    assert_eq!(app.call("tftp_status", json!({})), json!(null));

    let changed = app.hears("tftp-changed");
    let status = app.call(
        "tftp_start",
        json!({
            "folder": folder.path(),
            "address": "127.0.0.1",
            "port": 0,
            "minutes": 5,
            "allowWrite": false,
            "anyAddress": true,
        }),
    );
    assert_eq!(status["ended"], json!(null));
    assert_eq!(status["peers"], json!(null));
    assert_eq!(status["allowWrite"], false);
    let address: std::net::SocketAddr = status["address"].as_str().unwrap().parse().unwrap();
    assert_ne!(address.port(), 0);
    changed
        .recv_timeout(Duration::from_secs(5))
        .expect("the windows were not told it started");

    let again = app.invoke(
        "tftp_start",
        json!({
            "folder": folder.path(),
            "address": "127.0.0.1",
            "port": 0,
            "minutes": 5,
            "allowWrite": false,
            "anyAddress": true,
        }),
    );
    assert!(again.unwrap_err().to_string().contains("running already"));

    let fetched = block_on(tftp::get(address, "r1.cfg")).unwrap();
    assert_eq!(fetched, b"hostname r1\n");
    let log = app.call("tftp_status", json!({}))["log"].clone();
    assert_eq!(log[0]["file"], "r1.cfg");
    assert_eq!(log[0]["operation"], "read");

    let stopped = app.call("tftp_stop", json!({}));
    assert_eq!(stopped["ended"], "stopped");
    assert_eq!(
        block_on(tftp::get(address, "r1.cfg")).unwrap_err(),
        tftp::Failure::NoReply
    );
}

#[test]
fn a_server_limited_to_the_open_sessions_answers_no_one_without_them() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("r1.cfg"), b"hostname r1\n").unwrap();
    let status = app.call(
        "tftp_start",
        json!({
            "folder": folder.path(),
            "address": "127.0.0.1",
            "port": 0,
            "minutes": 1,
            "allowWrite": true,
            "anyAddress": false,
        }),
    );
    assert_eq!(status["peers"], json!([]));
    assert_eq!(status["peersFollowSessions"], true);
    let address: std::net::SocketAddr = status["address"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        block_on(tftp::get(address, "r1.cfg")).unwrap_err(),
        tftp::Failure::NoReply
    );
    app.call("tftp_stop", json!({}));
}

/// An address the user typed is answered beside the open sessions'
/// devices (#352); a name, which would be looked up here, is refused.
#[test]
fn a_typed_address_is_answered_and_a_name_refused() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("r1.cfg"), b"hostname r1\n").unwrap();
    let start = |also: serde_json::Value| {
        app.invoke(
            "tftp_start",
            json!({
                "folder": folder.path(),
                "address": "127.0.0.1",
                "port": 0,
                "minutes": 1,
                "allowWrite": false,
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

    let status = start(json!([" 127.0.0.1 ", ""])).unwrap();
    assert_eq!(status["peers"], json!(["127.0.0.1"]));
    let address: std::net::SocketAddr = status["address"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        block_on(tftp::get(address, "r1.cfg")).unwrap(),
        b"hostname r1\n"
    );
    app.call("tftp_stop", json!({}));
}

#[test]
fn two_starts_at_once_give_one_server() {
    let app = TestApp::start();
    let folder = TempDir::new().unwrap();
    let start = json!({
        "folder": folder.path(),
        "address": "127.0.0.1",
        "port": 0,
        "minutes": 1,
        "allowWrite": false,
        "anyAddress": true,
    });
    let first = app.invoke_later("tftp_start", start.clone());
    let second = app.invoke_later("tftp_start", start);
    let answers = [first, second].map(|answered| {
        match answered.recv_timeout(Duration::from_secs(10)).unwrap() {
            tauri::ipc::InvokeResponse::Ok(_) => Ok(()),
            tauri::ipc::InvokeResponse::Err(error) => Err(error.0.to_string()),
        }
    });
    assert_eq!(
        answers.iter().filter(|answer| answer.is_ok()).count(),
        1,
        "{answers:?}"
    );
    assert!(answers.iter().any(|answer| answer
        .as_ref()
        .is_err_and(|error| error.contains("running already"))));
    let offer = app.call("tftp_offer", json!({}));
    assert_eq!(offer["maxTotalUpload"], 1024 * 1024 * 1024);
    assert_eq!(offer["maxUploadFiles"], 200);
    app.call("tftp_stop", json!({}));
}
