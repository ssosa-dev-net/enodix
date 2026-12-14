//! The temporary TFTP server's commands (#137): a thin adapter over
//! `enodix_core::serve`. Only these commands start one, from the window's
//! TFTP panel: nothing in a workspace or a job reaches them. One server at
//! a time; the last one is kept (stopped) for its log until the next
//! starts. Its changes reach every window as the `tftp-changed` event.
//! The lock is held from the check to the start, so two starts at once
//! cannot both run; quitting the app stops the server ([`stop_on_exit`]),
//! which removes the partial uploads.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::serve::tftp::{
    TftpOptions, TftpServer, TftpStatus, DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD,
    DEFAULT_MAX_UPLOAD_FILES, DEFAULT_PORT, DEFAULT_TIME_LIMIT, MAX_TIME_LIMIT,
};
use enodix_core::serve::{address_facing, machine_addresses, Peers};
use enodix_core::session::{DeviceReach, SessionDevice, SessionManager};
use serde::Serialize;
use tauri::{Emitter, Manager, State};
use tokio::sync::Mutex;

use crate::AppHandle;

/// Told to every window when the server's state or log changes.
pub const TFTP_CHANGED_EVENT: &str = "tftp-changed";

/// How often, at most, the windows are told of a change (a transfer's
/// progress changes the log at every block).
const CHANGES_EVERY: Duration = Duration::from_millis(250);

/// How long quitting waits for the server to stop.
const STOP_ON_EXIT_WAIT: Duration = Duration::from_secs(3);

/// The server, running or the last one stopped.
#[derive(Default)]
pub struct TftpServers(Mutex<Option<Arc<TftpServer>>>);

/// An address the server can listen on.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedAddress {
    address: IpAddr,
    interface: String,
    /// It faces the device of an open session.
    faces_a_device: bool,
}

/// What the start form offers.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TftpOffer {
    addresses: Vec<OfferedAddress>,
    /// The one to choose first: the address facing an open session's
    /// device, else the first that is not loopback.
    suggested: Option<IpAddr>,
    /// The open sessions' devices, and how each is reached: only those
    /// reached straight are answered by themselves (#352).
    devices: Vec<SessionDevice>,
    port: u16,
    minutes: u64,
    max_minutes: u64,
    max_upload: u64,
    max_total_upload: u64,
    max_upload_files: u32,
}

/// The machine's addresses, the one facing the open sessions' devices
/// first. No name is looked up: only the addresses the sessions reached
/// straight are known (#352).
#[tauri::command]
pub async fn tftp_offer(manager: State<'_, SessionManager>) -> Result<TftpOffer, String> {
    let devices = manager.session_devices();
    let mut facing = Vec::new();
    for device in &devices {
        if let DeviceReach::Direct { address } = device.reach {
            if let Some(local) = address_facing(address) {
                if !facing.contains(&local) {
                    facing.push(local);
                }
            }
        }
    }
    let mut addresses: Vec<OfferedAddress> = machine_addresses()
        .into_iter()
        .map(|entry| OfferedAddress {
            faces_a_device: facing.contains(&entry.address),
            address: entry.address,
            interface: entry.interface,
        })
        .collect();
    for local in &facing {
        if !addresses.iter().any(|entry| entry.address == *local) {
            addresses.push(OfferedAddress {
                address: *local,
                interface: String::new(),
                faces_a_device: true,
            });
        }
    }
    let suggested = facing
        .iter()
        .find(|address| !address.is_loopback())
        .or(facing.first())
        .copied()
        .or_else(|| {
            addresses
                .iter()
                .find(|entry| !entry.address.is_loopback())
                .or(addresses.first())
                .map(|entry| entry.address)
        });
    Ok(TftpOffer {
        addresses,
        suggested,
        devices,
        port: DEFAULT_PORT,
        minutes: DEFAULT_TIME_LIMIT.as_secs() / 60,
        max_minutes: MAX_TIME_LIMIT.as_secs() / 60,
        max_upload: DEFAULT_MAX_UPLOAD,
        max_total_upload: DEFAULT_MAX_TOTAL_UPLOAD,
        max_upload_files: DEFAULT_MAX_UPLOAD_FILES,
    })
}

/// Starts the server, unless one runs. `any_address`: answer every
/// address, not only the open sessions' devices; else also `also`, the
/// addresses the user typed (#352).
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn tftp_start(
    app: AppHandle,
    manager: State<'_, SessionManager>,
    servers: State<'_, TftpServers>,
    folder: PathBuf,
    address: IpAddr,
    port: u16,
    minutes: u64,
    allow_write: bool,
    any_address: bool,
    also: Option<Vec<String>>,
) -> Result<TftpStatus, String> {
    if minutes == 0 {
        return Err("the time limit must be at least a minute".into());
    }
    let peers = if any_address {
        Peers::Any
    } else {
        Peers::OpenSessions {
            sessions: manager.inner().clone(),
            also: typed_addresses(also.unwrap_or_default())?,
        }
    };
    // Held until the new server is in place: a second start waits, then
    // finds it running.
    let mut slot = servers.0.lock().await;
    if slot.as_ref().is_some_and(|server| server.listening()) {
        return Err("a TFTP server is running already: stop it first".into());
    }
    let mut options = TftpOptions::new(folder, SocketAddr::new(address, port), peers);
    options.time_limit = Duration::from_secs(minutes.saturating_mul(60)).min(MAX_TIME_LIMIT);
    options.allow_write = allow_write;
    let server = Arc::new(
        TftpServer::start(options)
            .await
            .map_err(|error| error.to_string())?,
    );
    let status = server.status();
    *slot = Some(server.clone());
    drop(slot);
    tauri::async_runtime::spawn(tell_windows(app, server));
    Ok(status)
}

/// The addresses the user typed, each an IP address (no name: nothing is
/// looked up).
fn typed_addresses(typed: Vec<String>) -> Result<Vec<IpAddr>, String> {
    typed
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .map(|text| {
            text.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .map_err(|_| format!("{text} is not an IP address"))
        })
        .collect()
}

/// Tells the windows of every change of `server`, until it has stopped.
async fn tell_windows(app: AppHandle, server: Arc<TftpServer>) {
    let _ = app.emit(TFTP_CHANGED_EVENT, ());
    let mut changes = server.changes();
    loop {
        tokio::select! {
            changed = changes.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            _ = server.stopped() => {}
        }
        let _ = app.emit(TFTP_CHANGED_EVENT, ());
        if !server.listening() {
            break;
        }
        tokio::time::sleep(CHANGES_EVERY).await;
    }
    // The last of its log.
    tokio::time::sleep(CHANGES_EVERY).await;
    let _ = app.emit(TFTP_CHANGED_EVENT, ());
}

/// The server's state and log; `None` if none was started.
#[tauri::command]
pub async fn tftp_status(servers: State<'_, TftpServers>) -> Result<Option<TftpStatus>, String> {
    Ok(servers
        .0
        .lock()
        .await
        .as_ref()
        .map(|server| server.status()))
}

/// Stops the server; once this returns its port is closed.
#[tauri::command]
pub async fn tftp_stop(servers: State<'_, TftpServers>) -> Result<Option<TftpStatus>, String> {
    let server = servers.0.lock().await.clone();
    let Some(server) = server else {
        return Ok(None);
    };
    server.stop().await;
    Ok(Some(server.status()))
}

/// Stops the server as the app quits: its port closes, and the partial
/// files of the uploads going on are removed (only those it made, through
/// their folders), even if a transfer has not ended yet.
pub fn stop_on_exit(app: &AppHandle) {
    let Some(servers) = app.try_state::<TftpServers>() else {
        return;
    };
    tauri::async_runtime::block_on(async {
        let server = servers.0.lock().await.clone();
        if let Some(server) = server {
            if tokio::time::timeout(STOP_ON_EXIT_WAIT, server.stop())
                .await
                .is_err()
            {
                eprintln!("the TFTP server had not stopped when the app closed");
            }
            server.remove_partials();
        }
    });
}
