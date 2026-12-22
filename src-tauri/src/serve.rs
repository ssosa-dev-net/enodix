//! What the temporary servers' commands share (#137): telling every window
//! of a server's changes, until it has stopped. The TFTP (`tftp.rs`), SFTP
//! (`sftp.rs`) and FTP (`ftp.rs`) commands are thin adapters over
//! `enodix_core::serve`; only they start a server, from their panels.

use std::time::Duration;

use enodix_core::serve::ServerWatch;
use tauri::Emitter;

use crate::AppHandle;

/// How often, at most, the windows are told of a change (a transfer's
/// progress changes the log at every block).
const CHANGES_EVERY: Duration = Duration::from_millis(250);

/// How long quitting waits for a server to stop.
pub const STOP_ON_EXIT_WAIT: Duration = Duration::from_secs(3);

/// Tells the windows of every change of the server `watch` follows, as
/// `event`, until it has stopped.
pub async fn tell_windows(app: AppHandle, watch: ServerWatch, event: &'static str) {
    let _ = app.emit(event, ());
    let mut changes = watch.changes();
    loop {
        tokio::select! {
            changed = changes.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            _ = watch.stopped() => {}
        }
        let _ = app.emit(event, ());
        if !watch.listening() {
            break;
        }
        tokio::time::sleep(CHANGES_EVERY).await;
    }
    // The last of its log.
    tokio::time::sleep(CHANGES_EVERY).await;
    let _ = app.emit(event, ());
}
