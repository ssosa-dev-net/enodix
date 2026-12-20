//! The temporary SFTP server's commands (#137): a thin adapter over
//! `enodix_core::serve::sftp`. Only these commands start one, from the
//! window's SFTP panel: nothing in a workspace or a job reaches them. One
//! server at a time (beside a TFTP server); the last one is kept (stopped)
//! for its log until the next starts. Its changes reach every window as the
//! `sftp-changed` event. The lock is held from the check to the start, so
//! two starts at once cannot both run; quitting the app stops the server
//! ([`stop_on_exit`]), which closes its connections and removes the
//! partial uploads.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::serve::sftp::{
    SftpOptions, SftpServer, SftpStatus, DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD,
    DEFAULT_MAX_UPLOAD_FILES, DEFAULT_PORT, DEFAULT_TIME_LIMIT, MAX_TIME_LIMIT,
};
use enodix_core::serve::{offer_addresses, typed_addresses, OfferedAddress, Peers};
use enodix_core::session::{SessionDevice, SessionManager};
use serde::Serialize;
use tauri::{Manager, State};
use tokio::sync::Mutex;

use crate::serve::{tell_windows, STOP_ON_EXIT_WAIT};
use crate::AppHandle;

/// Told to every window when the server's state or log changes.
pub const SFTP_CHANGED_EVENT: &str = "sftp-changed";

/// The server, running or the last one stopped.
#[derive(Default)]
pub struct SftpServers(Mutex<Option<Arc<SftpServer>>>);

/// What the start form offers.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpOffer {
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
/// first. No name is looked up (#352).
#[tauri::command]
pub async fn sftp_offer(manager: State<'_, SessionManager>) -> Result<SftpOffer, String> {
    let offer = offer_addresses(&manager);
    Ok(SftpOffer {
        addresses: offer.addresses,
        suggested: offer.suggested,
        devices: offer.devices,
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
pub async fn sftp_start(
    app: AppHandle,
    manager: State<'_, SessionManager>,
    servers: State<'_, SftpServers>,
    folder: PathBuf,
    address: IpAddr,
    port: u16,
    minutes: u64,
    allow_write: bool,
    any_address: bool,
    also: Option<Vec<String>>,
) -> Result<SftpStatus, String> {
    if minutes == 0 {
        return Err("the time limit must be at least a minute".into());
    }
    let peers = if any_address {
        Peers::Any
    } else {
        Peers::OpenSessions {
            sessions: manager.inner().clone(),
            also: typed_addresses(&also.unwrap_or_default())?,
        }
    };
    // Held until the new server is in place: a second start waits, then
    // finds it running.
    let mut slot = servers.0.lock().await;
    if slot.as_ref().is_some_and(|server| server.listening()) {
        return Err("an SFTP server is running already: stop it first".into());
    }
    let mut options = SftpOptions::new(folder, SocketAddr::new(address, port), peers);
    options.time_limit = Duration::from_secs(minutes.saturating_mul(60)).min(MAX_TIME_LIMIT);
    options.allow_write = allow_write;
    let server = Arc::new(
        SftpServer::start(options)
            .await
            .map_err(|error| error.to_string())?,
    );
    let status = server.status();
    *slot = Some(server.clone());
    drop(slot);
    tauri::async_runtime::spawn(tell_windows(app, server.watch(), SFTP_CHANGED_EVENT));
    Ok(status)
}

/// The server's state and log; `None` if none was started.
#[tauri::command]
pub async fn sftp_status(servers: State<'_, SftpServers>) -> Result<Option<SftpStatus>, String> {
    Ok(servers
        .0
        .lock()
        .await
        .as_ref()
        .map(|server| server.status()))
}

/// Stops the server; once this returns its port is closed and its
/// connections too.
#[tauri::command]
pub async fn sftp_stop(servers: State<'_, SftpServers>) -> Result<Option<SftpStatus>, String> {
    let server = servers.0.lock().await.clone();
    let Some(server) = server else {
        return Ok(None);
    };
    server.stop().await;
    Ok(Some(server.status()))
}

/// Stops the server as the app quits: its connections and port close, and
/// the partial files of the uploads going on are removed (only those it
/// made, through their folders), even if a connection has not ended yet.
pub fn stop_on_exit(app: &AppHandle) {
    let Some(servers) = app.try_state::<SftpServers>() else {
        return;
    };
    tauri::async_runtime::block_on(async {
        let server = servers.0.lock().await.clone();
        if let Some(server) = server {
            if tokio::time::timeout(STOP_ON_EXIT_WAIT, server.stop())
                .await
                .is_err()
            {
                eprintln!("the SFTP server had not stopped when the app closed");
            }
            server.remove_partials();
        }
    });
}
