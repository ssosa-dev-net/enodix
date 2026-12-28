//! The temporary FTP server's commands (#137): a thin adapter over
//! `enodix_core::serve::ftp`. Only these commands start one, from the
//! window's FTP panel: nothing in a workspace or a job reaches them. One
//! server at a time (beside the TFTP and SFTP ones); the last one is kept
//! (stopped) for its log until the next starts. Its changes reach every
//! window as the `ftp-changed` event. The lock is held from the check to the start, so
//! two starts at once cannot both run; quitting the app stops the server
//! (`serve::stop_on_exit`), which closes its connections and removes the
//! partial uploads.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use enodix_core::serve::ftp::{
    FtpOptions, FtpServer, FtpStatus, PassivePorts, DEFAULT_MAX_TOTAL_UPLOAD, DEFAULT_MAX_UPLOAD,
    DEFAULT_MAX_UPLOAD_FILES, DEFAULT_PORT, DEFAULT_TIME_LIMIT, MAX_TIME_LIMIT,
};
use enodix_core::serve::{offer_addresses, OfferedAddress};
use enodix_core::session::{SessionDevice, SessionManager};
use serde::Serialize;
use tauri::State;

use crate::serve::{peers, served, time_limit, Servers};
use crate::AppHandle;

/// Told to every window when the server's state or log changes.
pub const FTP_CHANGED_EVENT: &str = "ftp-changed";

served!(
    FtpServer,
    FtpStatus,
    "FTP",
    "an FTP server is running already: stop it first",
    FTP_CHANGED_EVENT
);

/// The server, running or the last one stopped.
pub type FtpServers = Servers<FtpServer>;

/// What the start form offers.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FtpOffer {
    addresses: Vec<OfferedAddress>,
    /// The one to choose first: the address facing an open session's
    /// device, else the first that is not loopback.
    suggested: Option<IpAddr>,
    /// The open sessions' devices, and how each is reached: only those
    /// reached straight are answered by themselves (#352).
    devices: Vec<SessionDevice>,
    port: u16,
    /// The ports of its passive transfers, for a firewall.
    passive_ports: PassivePorts,
    minutes: u64,
    max_minutes: u64,
    max_upload: u64,
    max_total_upload: u64,
    max_upload_files: u32,
}

/// The machine's addresses, the one facing the open sessions' devices
/// first. No name is looked up (#352).
#[tauri::command]
pub async fn ftp_offer(manager: State<'_, SessionManager>) -> Result<FtpOffer, String> {
    let offer = offer_addresses(&manager);
    Ok(FtpOffer {
        addresses: offer.addresses,
        suggested: offer.suggested,
        devices: offer.devices,
        port: DEFAULT_PORT,
        passive_ports: PassivePorts::DEFAULT,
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
pub async fn ftp_start(
    app: AppHandle,
    manager: State<'_, SessionManager>,
    servers: State<'_, FtpServers>,
    folder: PathBuf,
    address: IpAddr,
    port: u16,
    minutes: u64,
    allow_write: bool,
    any_address: bool,
    also: Option<Vec<String>>,
) -> Result<FtpStatus, String> {
    let time_limit = time_limit(minutes)?;
    let peers = peers(&manager, any_address, also)?;
    let mut options = FtpOptions::new(folder, SocketAddr::new(address, port), peers);
    options.time_limit = time_limit;
    options.allow_write = allow_write;
    servers.start(app, FtpServer::start(options)).await
}

/// The server's state and log; `None` if none was started.
#[tauri::command]
pub async fn ftp_status(servers: State<'_, FtpServers>) -> Result<Option<FtpStatus>, String> {
    Ok(servers.status().await)
}

/// Stops the server; once this returns its port is closed and its
/// connections too.
#[tauri::command]
pub async fn ftp_stop(servers: State<'_, FtpServers>) -> Result<Option<FtpStatus>, String> {
    Ok(servers.stop().await)
}
