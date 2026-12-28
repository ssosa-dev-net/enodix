//! What the temporary servers' commands share (#137): the one server of a
//! kind that runs, and telling every window of its changes until it has
//! stopped. The TFTP (`tftp.rs`), SFTP
//! (`sftp.rs`) and FTP (`ftp.rs`) commands are thin adapters over
//! `enodix_core::serve`; only they start a server, from their panels.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use enodix_core::serve::{typed_addresses, Peers, ServerWatch, MAX_TIME_LIMIT};
use enodix_core::session::SessionManager;
use tauri::{Emitter, Manager};
use tokio::sync::Mutex;

use crate::AppHandle;

/// How often, at most, the windows are told of a change (a transfer's
/// progress changes the log at every block).
const CHANGES_EVERY: Duration = Duration::from_millis(250);

/// How long quitting waits for a server to stop.
const STOP_ON_EXIT_WAIT: Duration = Duration::from_secs(3);

/// Tells the windows of every change of the server `watch` follows, as
/// `event`, until it has stopped.
async fn tell_windows(app: AppHandle, watch: ServerWatch, event: &'static str) {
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

/// A temporary server of the core, of one kind.
pub trait Served: Send + Sync + 'static {
    type Status: Send;
    /// Its protocol, as messages name it.
    const NAME: &'static str;
    /// What a second start is told.
    const RUNNING: &'static str;
    /// Told to every window when its state or log changes.
    const CHANGED_EVENT: &'static str;

    fn status(&self) -> Self::Status;
    fn listening(&self) -> bool;
    fn watch(&self) -> ServerWatch;
    fn stop(&self) -> impl Future<Output = ()> + Send;
    fn remove_partials(&self) -> usize;
}

/// [`Served`] for a server of the core, by its own methods.
macro_rules! served {
    ($server:ident, $status:ident, $name:literal, $running:literal, $event:ident) => {
        impl crate::serve::Served for $server {
            type Status = $status;
            const NAME: &'static str = $name;
            const RUNNING: &'static str = $running;
            const CHANGED_EVENT: &'static str = $event;

            fn status(&self) -> $status {
                $server::status(self)
            }
            fn listening(&self) -> bool {
                $server::listening(self)
            }
            fn watch(&self) -> enodix_core::serve::ServerWatch {
                $server::watch(self)
            }
            async fn stop(&self) {
                $server::stop(self).await;
            }
            fn remove_partials(&self) -> usize {
                $server::remove_partials(self)
            }
        }
    };
}
pub(crate) use served;

/// The server of one kind, running or the last one stopped.
pub struct Servers<S>(Mutex<Option<Arc<S>>>);

impl<S> Default for Servers<S> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<S: Served> Servers<S> {
    /// Starts a server with `starting`, unless one runs.
    pub async fn start<E: ToString>(
        &self,
        app: AppHandle,
        starting: impl Future<Output = Result<S, E>>,
    ) -> Result<S::Status, String> {
        // Held until the new server is in place: a second start waits, then
        // finds it running.
        let mut slot = self.0.lock().await;
        if slot.as_ref().is_some_and(|server| server.listening()) {
            return Err(S::RUNNING.into());
        }
        let server = Arc::new(starting.await.map_err(|error| error.to_string())?);
        let status = server.status();
        *slot = Some(server.clone());
        drop(slot);
        tauri::async_runtime::spawn(tell_windows(app, server.watch(), S::CHANGED_EVENT));
        Ok(status)
    }

    /// The server's state and log; `None` if none was started.
    pub async fn status(&self) -> Option<S::Status> {
        self.0.lock().await.as_ref().map(|server| server.status())
    }

    /// Stops the server; once this returns its port is closed.
    pub async fn stop(&self) -> Option<S::Status> {
        let server = self.0.lock().await.clone()?;
        server.stop().await;
        Some(server.status())
    }
}

/// Stops the server of one kind as the app quits: its port and connections
/// close, and the partial files of the uploads going on are removed (only
/// those it made, through their folders), even if a transfer or a connection
/// has not ended yet.
pub fn stop_on_exit<S: Served>(app: &AppHandle) {
    let Some(servers) = app.try_state::<Servers<S>>() else {
        return;
    };
    tauri::async_runtime::block_on(async {
        let server = servers.0.lock().await.clone();
        if let Some(server) = server {
            if tokio::time::timeout(STOP_ON_EXIT_WAIT, server.stop())
                .await
                .is_err()
            {
                eprintln!("the {} server had not stopped when the app closed", S::NAME);
            }
            server.remove_partials();
        }
    });
}

/// How long a server started for `minutes` runs.
pub fn time_limit(minutes: u64) -> Result<Duration, String> {
    if minutes == 0 {
        return Err("the time limit must be at least a minute".into());
    }
    Ok(Duration::from_secs(minutes.saturating_mul(60)).min(MAX_TIME_LIMIT))
}

/// Whom a server answers: every address with `any_address`, else the open
/// sessions' devices and `also`, the addresses the user typed (#352).
pub fn peers(
    manager: &SessionManager,
    any_address: bool,
    also: Option<Vec<String>>,
) -> Result<Peers, String> {
    if any_address {
        return Ok(Peers::Any);
    }
    Ok(Peers::OpenSessions {
        sessions: manager.clone(),
        also: typed_addresses(&also.unwrap_or_default())?,
    })
}
