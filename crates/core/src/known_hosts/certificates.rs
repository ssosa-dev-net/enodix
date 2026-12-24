//! The TLS certificates the user has trusted, per host and port (#133):
//! what a telnet session over TLS accepts from a device whose certificate
//! no trusted authority signed (a self-signed one, or one of a private
//! authority nobody named), once the user said yes to it.
//!
//! They live beside the known host keys, in a file of their own named
//! [`FILE_NAME`] (OpenSSH reads the known-hosts file, and would not know
//! these lines), one line per host and port: the host as OpenSSH names it
//! (`[host]:port`, lower-case), a space, and the certificate's SHA-256
//! fingerprint (`SHA256:` and the hash's bytes in hexadecimal, colon
//! separated, as `openssl x509 -fingerprint -sha256` shows it). Lines
//! starting with `#`, and blank ones, are comments, kept as they are.
//!
//! The file is read again on every check, and saved as the known-hosts file
//! is, under an exclusive lock on a lock file of its own beside it
//! (`known_certificates.lock`), so two copies of the app trusting
//! certificates at once both keep theirs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{pattern, read, write_atomically, KnownHosts, KnownHostsError, Reader, SaveLock};

/// The trusted certificates file's name inside the data folder.
pub const FILE_NAME: &str = "known_certificates";

/// How the file names `host` at `port` (`[host]:port`, lower-case): the
/// start of the line to remove for a device given a new certificate.
pub fn entry_name(host: &str, port: u16) -> String {
    pattern(host.trim(), port)
}

/// A TLS certificate's SHA-256 fingerprint as the user sees it and the
/// file keeps it: `SHA256:` and 32 bytes in upper-case hexadecimal,
/// colon separated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CertificateFingerprint(String);

impl CertificateFingerprint {
    /// The fingerprint of the certificate `der` (its whole DER encoding).
    pub fn of(der: &[u8]) -> Self {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(der);
        let hex: Vec<String> = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        Self(format!("SHA256:{}", hex.join(":")))
    }

    /// The fingerprint written `text`, `None` if it is not one (any case
    /// is read).
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix("SHA256:")?;
        let bytes: Vec<&str> = hex.split(':').collect();
        let valid = bytes.len() == 32
            && bytes
                .iter()
                .all(|byte| byte.len() == 2 && byte.chars().all(|c| c.is_ascii_hexdigit()));
        valid.then(|| Self(format!("SHA256:{}", hex.to_ascii_uppercase())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CertificateFingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a file of lines beside the known hosts is kept: the trusted
/// certificates, and the uploads that failed their check
/// ([`super::failed_uploads`]).
pub(super) enum Store {
    File { file: PathBuf, lock_wait: Duration },
    Memory(Vec<String>),
}

impl Store {
    pub(super) fn in_folder(data_folder: &Path, name: &str, lock_wait: Duration) -> Self {
        Self::File {
            file: data_folder.join(name),
            lock_wait,
        }
    }

    pub(super) fn lines(&self, reader: Reader) -> Result<Vec<String>, KnownHostsError> {
        match self {
            Self::Memory(lines) => Ok(lines.clone()),
            Self::File { file, lock_wait } => {
                let text =
                    read(file, reader, *lock_wait).map_err(|error| self.read_error(error))?;
                Ok(text
                    .map(|text| {
                        text.strip_prefix('\u{feff}')
                            .unwrap_or(&text)
                            .lines()
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default())
            }
        }
    }

    /// Changes the lines as `edit` says and keeps them, under the save lock
    /// from reading them to putting the new ones in place.
    pub(super) fn change(
        &mut self,
        edit: impl FnOnce(&mut Vec<String>),
    ) -> Result<(), KnownHostsError> {
        let _saving = match self {
            Self::Memory(_) => None,
            Self::File { file, lock_wait } => Some(
                SaveLock::take(file, *lock_wait)
                    .map_err(|error| self.write_error(format!("cannot lock the file: {error}")))?,
            ),
        };
        let mut lines = self.lines(Reader::Saving)?;
        edit(&mut lines);
        match self {
            Self::Memory(stored) => {
                *stored = lines;
                Ok(())
            }
            Self::File { file, .. } => {
                let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
                write_atomically(file, &text).map_err(|error| self.write_error(error))
            }
        }
    }

    fn name(&self) -> String {
        match self {
            Self::File { file, .. } => file.display().to_string(),
            Self::Memory(_) => "memory".into(),
        }
    }

    fn read_error(&self, error: impl std::fmt::Display) -> KnownHostsError {
        KnownHostsError::Read {
            file: self.name(),
            reason: error.to_string(),
        }
    }

    fn write_error(&self, error: impl std::fmt::Display) -> KnownHostsError {
        KnownHostsError::Write {
            file: self.name(),
            reason: error.to_string(),
        }
    }
}

/// The host part and the fingerprint text of an entry line; `None` for a
/// comment or blank line.
fn entry(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (host, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Some((host, rest.trim()))
}

impl KnownHosts {
    /// The certificate trusted for `host` (compared ignoring case) at
    /// `port` by the user, if one is. A line for them whose fingerprint
    /// cannot be read is an error, never "none": that would hide a changed
    /// certificate.
    pub fn trusted_certificate(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Option<CertificateFingerprint>, KnownHostsError> {
        let store = self.certificates();
        let wanted = entry_name(host, port);
        let mut found = None;
        for line in store.lines(Reader::Outside)? {
            let Some((name, fingerprint)) = entry(&line) else {
                continue;
            };
            if name.eq_ignore_ascii_case(&wanted) {
                found = Some(CertificateFingerprint::parse(fingerprint).ok_or_else(|| {
                    store.read_error(format!(
                        "the certificate stored for {wanted} cannot be read"
                    ))
                })?);
            }
        }
        Ok(found)
    }

    /// Trusts the certificate `fingerprint` for `host` at `port` from now
    /// on, replacing any trusted for them. Refused for a host
    /// [`super::not_rememberable`] names.
    pub fn remember_certificate(
        &self,
        host: &str,
        port: u16,
        fingerprint: &CertificateFingerprint,
    ) -> Result<(), KnownHostsError> {
        let mut store = self.certificates();
        if let Some(reason) = super::not_rememberable(host) {
            return Err(store.write_error(reason));
        }
        let wanted = entry_name(host, port);
        store.change(|lines| {
            lines.retain(|line| {
                !entry(line).is_some_and(|(name, _)| name.eq_ignore_ascii_case(&wanted))
            });
            lines.push(format!("{wanted} {fingerprint}"));
        })
    }

    /// The file the trusted certificates are kept in; `None` for those
    /// kept in memory.
    pub fn certificates_file(&self) -> Option<PathBuf> {
        match &*self.certificates() {
            Store::File { file, .. } => Some(file.clone()),
            Store::Memory(_) => None,
        }
    }

    fn certificates(&self) -> std::sync::MutexGuard<'_, Store> {
        self.certificates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_are_read_in_any_case_and_shown_in_upper_case() {
        let fingerprint = CertificateFingerprint::of(b"certificate");
        assert!(fingerprint.as_str().starts_with("SHA256:"));
        assert_eq!(fingerprint.as_str().len(), "SHA256:".len() + 32 * 3 - 1);
        let lower = fingerprint
            .as_str()
            .to_ascii_lowercase()
            .replace("sha256:", "SHA256:");
        assert_eq!(CertificateFingerprint::parse(&lower), Some(fingerprint));
        assert_eq!(CertificateFingerprint::parse("SHA256:AB:CD"), None);
        assert_eq!(CertificateFingerprint::parse("AB:CD"), None);
    }
}
