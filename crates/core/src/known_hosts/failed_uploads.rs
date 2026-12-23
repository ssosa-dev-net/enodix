//! The uploads that failed their check on the device (#522), per host and
//! port: files that are on a device under their own name but did not arrive
//! as they were sent. Until such a file is sent again or found to be right,
//! nothing may take it for a good copy: a synchronisation never copies it
//! back, and a file job never counts it as already there.
//!
//! They live beside the known host keys, as those are what this computer
//! knows of a device whichever workspace, window or job reaches it, in a
//! file of their own named [`FILE_NAME`]: one JSON object per line. The file
//! is read again each time and saved under a lock of its own
//! (`failed_uploads.lock`), as the trusted certificates are. A line that
//! cannot be read is ignored, and kept.

use serde::{Deserialize, Serialize};

use super::certificates::Store;
use super::{pattern, KnownHosts, KnownHostsError, Reader};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "failed_uploads";

/// How many are kept: the oldest go first.
const KEPT: usize = 1000;

/// One upload that failed its check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FailedUpload {
    /// The device, as the known hosts name it (`host` or `[host]:port`).
    host: String,
    /// Where the file is on the device.
    pub(crate) path: String,
    /// Its size there.
    pub(crate) size: u64,
    /// Its modification time there, in seconds since 1970, when the device
    /// says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) modified: Option<u64>,
}

fn entry(line: &str) -> Option<FailedUpload> {
    serde_json::from_str(line).ok()
}

impl KnownHosts {
    /// The uploads to `host` at `port` that failed their check.
    pub(crate) fn failed_uploads(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<FailedUpload>, KnownHostsError> {
        let host = pattern(host, port);
        let lines = self.failed().lines(Reader::Outside)?;
        Ok(lines
            .iter()
            .filter_map(|line| entry(line))
            .filter(|upload| upload.host == host)
            .collect())
    }

    /// Notes that the file at `path` on `host` at `port`, of `size` bytes
    /// and written at `modified`, did not arrive as it was sent.
    pub(crate) fn note_failed_upload(
        &self,
        host: &str,
        port: u16,
        path: &str,
        size: u64,
        modified: Option<u64>,
    ) -> Result<(), KnownHostsError> {
        let upload = FailedUpload {
            host: pattern(host, port),
            path: path.to_owned(),
            size,
            modified,
        };
        let line = serde_json::to_string(&upload).expect("a note is plain JSON");
        self.failed().change(|lines| {
            lines.retain(|line| !is_of(line, &upload.host, path));
            lines.push(line);
            let old = lines.len().saturating_sub(KEPT);
            lines.drain(..old);
        })
    }

    /// Forgets the note of the file at `path` on `host` at `port`, if there
    /// is one: it was sent again, or is the file it should be.
    pub(crate) fn forget_failed_upload(
        &self,
        host: &str,
        port: u16,
        path: &str,
    ) -> Result<(), KnownHostsError> {
        let host = pattern(host, port);
        self.failed()
            .change(|lines| lines.retain(|line| !is_of(line, &host, path)))
    }

    fn failed(&self) -> std::sync::MutexGuard<'_, Store> {
        self.failed_uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Whether `line` notes the file at `path` on `host`.
fn is_of(line: &str, host: &str, path: &str) -> bool {
    entry(line).is_some_and(|upload| upload.host == host && upload.path == path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_outlives_the_app_is_replaced_and_forgotten_and_keeps_other_lines() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join(FILE_NAME);
        std::fs::write(&file, "not a note\n").unwrap();
        let known = || KnownHosts::in_data_folder(folder.path());
        known()
            .note_failed_upload("R1", 2222, "/a.bin", 5, Some(10))
            .unwrap();
        known()
            .note_failed_upload("r1", 22, "/a.bin", 6, None)
            .unwrap();
        known()
            .note_failed_upload("r1", 2222, "/a.bin", 7, Some(11))
            .unwrap();
        let of = |port| known().failed_uploads("r1", port).unwrap();
        assert_eq!(of(2222).len(), 1, "the later note replaced the first");
        assert_eq!((of(2222)[0].size, of(2222)[0].modified), (7, Some(11)));
        assert_eq!((of(22)[0].size, of(22)[0].modified), (6, None));

        known().forget_failed_upload("r1", 2222, "/b.bin").unwrap();
        assert_eq!(of(2222).len(), 1, "another file's note is not touched");
        known().forget_failed_upload("r1", 2222, "/a.bin").unwrap();
        assert!(of(2222).is_empty());
        assert_eq!(of(22).len(), 1, "another port is another device");
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .contains("not a note"));
    }
}
