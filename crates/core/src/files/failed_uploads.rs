//! The uploads that failed their check, noted per device (#522): kept with
//! the known hosts ([`KnownHosts::failed_uploads`]), so that every Files
//! tab, job and copy of the app that reaches a device sees them.
//!
//! So is one that was cut short where it was written over the old file in
//! place (#659), as nothing there is a good copy either.
//!
//! Only a file at its own name is noted, first as being checked and then, if
//! it is not what was sent, as failed. An SFTP upload checked under its
//! temporary name is removed when it is not what was sent, and needs none.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::transfer::{Link, LinkInner, TransferError};
use crate::known_hosts::{FailedUpload, KnownHosts, Sent};
use crate::session::SshTarget;

/// How long a transfer that failed waits for the device to say what it left.
const LEFT_WAIT: Duration = Duration::from_secs(2);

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
    async fn noted_path(&self, path: &str) -> Result<String, TransferError> {
        let LinkInner::Sftp { sftp, .. } = &self.inner else {
            return Ok(path.to_owned());
        };
        match sftp.canonical(path).await {
            Ok(path) => Ok(path),
            Err(_) => match sftp.lost_reason() {
                // What the note is under is not known, not that there is none.
                Some(lost) => Err(TransferError::Lost(lost)),
                None => Ok(path.to_owned()),
            },
        }
    }

    /// The device's uploads that failed their check or are being checked, by
    /// path.
    pub(super) async fn failed_uploads(&self) -> Result<Vec<FailedUpload>, String> {
        match self.device() {
            Some(device) => device.failed_uploads().await,
            None => Ok(Vec::new()),
        }
    }

    /// The note of the file at `path`, if there is one: whatever is there
    /// now, nothing says that it is good. An error when that cannot be told.
    /// Costs the device nothing when it has no notes at all.
    pub(crate) async fn upload_note(
        &self,
        path: &str,
    ) -> Result<Option<FailedUpload>, TransferError> {
        let notes = self.failed_uploads().await.map_err(|error| {
            TransferError::Local(format!(
                "which uploads failed their checksum is not known: {error}"
            ))
        })?;
        if notes.is_empty() {
            return Ok(None);
        }
        let path = self.noted_path(path).await?;
        Ok(notes.into_iter().find(|note| note.path == path))
    }

    /// Before the check of an upload of `size` bytes at `path`: with
    /// `at_its_name`, the file has its own name already, and is noted as
    /// being checked until [`Link::check_ended`] says what came of it.
    pub(super) async fn check_begins(&self, path: &str, size: u64, at_its_name: bool) -> Began {
        let looked = self.upload_note(path).await;
        // Not known: it may have failed before.
        let unknown = looked.is_err();
        let before = looked.ok().flatten();
        if before.is_none() && !at_its_name {
            return Began::default();
        }
        let modified = match self.stat(path).await {
            Ok(Some(entry)) => entry.modified.and_then(seconds),
            _ => None,
        };
        let mut began = Began {
            sent: Some(Sent {
                path: match &before {
                    Some(note) => note.path.clone(),
                    None => self
                        .noted_path(path)
                        .await
                        .unwrap_or_else(|_| path.to_owned()),
                },
                size,
                modified,
                checking: true,
                cut_short: false,
            }),
            failed_before: unknown || before.as_ref().is_some_and(FailedUpload::failed_its_check),
            noted: before.is_some(),
        };
        if at_its_name {
            began.noted |= self.note_upload(began.sent.clone()).await.is_ok();
        }
        began
    }

    /// After that check. A file found to be what was sent, or that nobody
    /// asked to check, has no note any more. One that failed is noted, and so
    /// is one that failed before and was not checked now (`Verdict::Unknown`).
    /// An error when a file that failed is not noted: why.
    pub(super) async fn check_ended(&self, began: Began, verdict: Verdict) -> Result<(), String> {
        let Some(sent) = began.sent else {
            return Ok(());
        };
        let failed = match verdict {
            Verdict::Good => false,
            Verdict::Unknown => began.failed_before,
            Verdict::Bad => true,
        };
        if !failed {
            if began.noted {
                self.forget_upload(&sent.path).await;
            }
            return Ok(());
        }
        let sent = Sent {
            checking: false,
            ..sent
        };
        match self.note_upload(Some(sent)).await {
            // The note that it was being checked stays, and does the same.
            Err(_) if began.noted => Ok(()),
            saved => saved,
        }
    }

    /// The upload to `path`, written over the old file in place, was cut
    /// short: what is there now is noted. Without an answer from the device,
    /// the note says nothing of its size that would fit it.
    pub(super) async fn note_cut_short(&self, path: &str) {
        let until = tokio::time::Instant::now() + LEFT_WAIT;
        let named = tokio::time::timeout_at(until, self.noted_path(path)).await;
        let named = named.ok().and_then(Result::ok);
        let there = tokio::time::timeout_at(until, self.stat(path)).await;
        let there = there.ok().and_then(Result::ok).flatten();
        let path = named.unwrap_or_else(|| path.to_owned());
        let note = async {
            // A file whose check failed before is known by that still.
            let failed = self.failed_uploads().await.is_ok_and(|notes| {
                let of_it = |note: &FailedUpload| note.path == path && note.failed_its_check();
                notes.iter().any(of_it)
            });
            let sent = Sent {
                path: path.clone(),
                size: there.as_ref().and_then(|entry| entry.size).unwrap_or(0),
                modified: there.and_then(|entry| entry.modified.and_then(seconds)),
                checking: false,
                cut_short: !failed,
            };
            self.note_upload(Some(sent)).await
        };
        // Another copy of the app may be saving: it is written once that is
        // done, and the transfer does not wait for it.
        let _ = tokio::time::timeout(LEFT_WAIT, note).await;
    }

    async fn note_upload(&self, sent: Option<Sent>) -> Result<(), String> {
        let (Some(device), Some(sent)) = (self.device(), sent) else {
            return Ok(());
        };
        device
            .with(move |device| {
                device
                    .known_hosts
                    .note_failed_upload(&device.host, device.port, sent)
                    .map_err(|error| error.to_string())
            })
            .await
    }

    /// Forgets the note `path` (as a note names it): the file was sent again,
    /// was deleted, or was found to be what it should be.
    pub(crate) async fn forget_upload(&self, path: &str) {
        let Some(device) = self.device() else {
            return;
        };
        let path = path.to_owned();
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

/// What was noted when the check of an upload began.
#[derive(Default)]
pub(super) struct Began {
    /// The upload; `None` when there is nothing to note or forget.
    sent: Option<Sent>,
    /// The file's upload before this one failed its check, or may have.
    failed_before: bool,
    /// There is a note of the file.
    noted: bool,
}

/// What the check of an upload says of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// It is what was sent, or no check was wanted.
    Good,
    /// A check was wanted and gave no answer.
    Unknown,
    /// It is not what was sent.
    Bad,
}
