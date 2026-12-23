//! The uploads that failed their check, noted per device (#522): kept with
//! the known hosts ([`KnownHosts::failed_uploads`]), so that every Files
//! tab, job and copy of the app that reaches a device sees them.
//!
//! Only a file at its own name is noted. An SFTP upload checked under its
//! temporary name is removed when it is not what was sent, and needs none.

use std::time::{SystemTime, UNIX_EPOCH};

use super::transfer::{Link, LinkInner};
use crate::known_hosts::{FailedUpload, KnownHosts};
use crate::session::SshTarget;

/// A device, as the known hosts name it.
#[derive(Clone)]
pub struct Device {
    known_hosts: KnownHosts,
    host: String,
    port: u16,
}

impl Device {
    pub(crate) fn of(target: &SshTarget, known_hosts: &KnownHosts) -> Self {
        Self {
            known_hosts: known_hosts.clone(),
            host: target.host.clone(),
            port: target.port,
        }
    }

    /// Runs `work` off the runtime: it may wait for another copy's save.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(Self) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let device = self.clone();
        tokio::task::spawn_blocking(move || work(device))
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
    }

    async fn failed_uploads(&self) -> Result<Vec<FailedUpload>, String> {
        self.with(|device| {
            device
                .known_hosts
                .failed_uploads(&device.host, device.port)
                .map_err(|error| error.to_string())
        })
        .await
    }
}

/// `time` as the notes keep it.
pub(super) fn seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
}

impl Link {
    fn device(&self) -> Option<Device> {
        match &self.inner {
            LinkInner::Sftp { commands, .. } => {
                let connection = commands.as_ref()?.upgrade()?;
                let (target, known_hosts, _) = connection.opened_with();
                Some(Device::of(target, known_hosts))
            }
            LinkInner::Scp(connect) => connect.device(),
        }
    }

    /// `path` as the notes name it: the device's own name for it, where it
    /// says one.
    async fn noted_path(&self, path: &str) -> String {
        match &self.inner {
            LinkInner::Sftp { sftp, .. } => sftp.canonical(path).await.ok(),
            LinkInner::Scp(_) => None,
        }
        .unwrap_or_else(|| path.to_owned())
    }

    /// The device's uploads that failed their check, by path.
    pub(super) async fn failed_uploads(&self) -> Result<Vec<FailedUpload>, String> {
        match self.device() {
            Some(device) => device.failed_uploads().await,
            None => Ok(Vec::new()),
        }
    }

    /// Whether the file at `path`, of `size` bytes, is one whose upload
    /// failed its check. A record that cannot be read is an error.
    pub(crate) async fn upload_failed_check(&self, path: &str, size: u64) -> Result<bool, String> {
        let failed = self.failed_uploads().await?;
        if failed.is_empty() {
            return Ok(false);
        }
        let path = self.noted_path(path).await;
        Ok(failed
            .iter()
            .any(|upload| upload.path == path && upload.size == size))
    }

    /// Notes that the upload of `size` bytes at `path` failed its check. A
    /// note that cannot be saved is let go: the transfer has failed, and
    /// says so.
    pub(super) async fn note_failed_upload(&self, path: &str, size: u64) {
        let Some(device) = self.device() else {
            return;
        };
        let modified = match self.stat(path).await {
            Ok(Some(entry)) => entry.modified.and_then(seconds),
            _ => None,
        };
        let path = self.noted_path(path).await;
        let _ = device
            .with(move |device| {
                device
                    .known_hosts
                    .note_failed_upload(&device.host, device.port, &path, size, modified)
                    .map_err(|error| error.to_string())
            })
            .await;
    }

    /// Forgets the note of the file at `path`: it was sent again, or was
    /// found to be what it should be. Costs the device nothing when there is
    /// no note of it at all.
    pub(crate) async fn forget_failed_upload(&self, path: &str) {
        let Some(device) = self.device() else {
            return;
        };
        if !matches!(device.failed_uploads().await, Ok(failed) if !failed.is_empty()) {
            return;
        }
        let path = self.noted_path(path).await;
        let _ = device
            .with(move |device| {
                device
                    .known_hosts
                    .forget_failed_upload(&device.host, device.port, &path)
                    .map_err(|error| error.to_string())
            })
            .await;
    }
}
