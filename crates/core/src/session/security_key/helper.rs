//! Asks a security key through the `ssh-sk-helper` of the installed
//! OpenSSH (#124), as `ssh` and `ssh-agent` do: one process for each
//! signature, one message each way on its standard input and output
//! (`ssh-sk-helper.c`, `ssh-sk-client.c`). It talks to the key over USB
//! (libfido2) in a process of its own, with what the distribution ships.
//!
//! The protocol is OpenSSH's own, version 5 in every release since 8.2. A
//! helper that speaks another version ends without an answer, and the user
//! is told what it said.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use russh::keys::ssh_encoding::{Decode, Encode, Reader};
use russh::keys::ssh_key::Signature;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::{Authenticator, SecurityKeyFailure, SecurityKeyRequest, Signing};

/// Where distributions put the helper: Debian and Ubuntu, Fedora and Red
/// Hat, Arch and openSUSE, Alpine and others.
const FOLDERS: &[&str] = &[
    "/usr/lib/openssh",
    "/usr/libexec/openssh",
    "/usr/lib/ssh",
    "/usr/libexec",
];
const PROGRAM: &str = "ssh-sk-helper";
/// OpenSSH's variable naming another helper; only with a whole path here.
const PROGRAM_VARIABLE: &str = "SSH_SK_HELPER";

/// `SSH_SK_HELPER_VERSION`.
const VERSION: u8 = 5;
/// `SSH_SK_HELPER_ERROR` and `SSH_SK_HELPER_SIGN`.
const ERROR: u32 = 0;
const SIGN: u32 = 1;
/// `SYSLOG_LEVEL_ERROR`: what the helper writes to its standard error.
const LOG_LEVEL: u32 = 2;
/// The longest answer read, and the most of its standard error.
const LONGEST: usize = 64 * 1024;

/// The codes an error answer carries (`ssherr.h`).
mod code {
    pub(super) const INVALID_FORMAT: u32 = 4;
    /// The PIN is missing or wrong, or the security key ended the wait for
    /// its touch itself (`FIDO_ERR_OPERATION_DENIED`, in `sk-usbhid.c`).
    pub(super) const KEY_WRONG_PASSPHRASE: u32 = 43;
    pub(super) const FEATURE_UNSUPPORTED: u32 = 59;
    pub(super) const DEVICE_NOT_FOUND: u32 = 60;
}

/// OpenSSH's `ssh-sk-helper`.
#[derive(Debug, Clone)]
pub struct SshSkHelper {
    /// `None`: looked up each time, so that one installed while the app
    /// runs is found.
    program: Option<PathBuf>,
}

impl SshSkHelper {
    /// The one the system's OpenSSH brought.
    pub fn installed() -> Self {
        Self { program: None }
    }

    /// The helper `program`.
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Self {
            program: Some(program.into()),
        }
    }

    fn find(&self) -> Option<PathBuf> {
        if let Some(program) = &self.program {
            return Some(program.clone());
        }
        std::env::var_os(PROGRAM_VARIABLE)
            .map(PathBuf::from)
            .filter(|program| program.is_absolute())
            .into_iter()
            .chain(FOLDERS.iter().map(|folder| Path::new(folder).join(PROGRAM)))
            .find(|program| program.is_file())
    }
}

impl Authenticator for SshSkHelper {
    fn sign(&self, request: SecurityKeyRequest) -> Signing {
        let program = self.find();
        Box::pin(async move {
            let program = program.ok_or_else(|| {
                SecurityKeyFailure::Unavailable(
                    "OpenSSH's ssh-sk-helper was not found; install the OpenSSH client (8.2 or \
                     newer), or add the key to an SSH agent"
                        .into(),
                )
            })?;
            ask(&program, request).await
        })
    }
}

fn failed(what: &str) -> SecurityKeyFailure {
    SecurityKeyFailure::Failed(format!("OpenSSH's ssh-sk-helper {what}"))
}

/// The message asking for `request`'s signature, its length first.
fn message(request: &SecurityKeyRequest) -> Result<Zeroizing<Vec<u8>>, SecurityKeyFailure> {
    let write = || -> Result<Zeroizing<Vec<u8>>, russh::keys::ssh_key::Error> {
        let mut key = Zeroizing::new(Vec::new());
        request.key.key_data().encode(&mut *key)?;
        let mut body = Zeroizing::new(Vec::new());
        VERSION.encode(&mut *body)?;
        SIGN.encode(&mut *body)?;
        // Its log goes to its standard error.
        1u8.encode(&mut *body)?;
        LOG_LEVEL.encode(&mut *body)?;
        key.as_slice().encode(&mut *body)?;
        // The provider: OpenSSH's own support for USB keys.
        "internal".encode(&mut *body)?;
        request.data.encode(&mut *body)?;
        // The algorithm, only for keys with more than one; no compatibility
        // flags.
        "".encode(&mut *body)?;
        0u32.encode(&mut *body)?;
        let pin = request.pin.as_ref().map_or("", |pin| pin.as_str());
        pin.encode(&mut *body)?;
        let mut framed = Zeroizing::new(Vec::new());
        body.as_slice().encode(&mut *framed)?;
        Ok(framed)
    };
    write().map_err(|error| SecurityKeyFailure::Failed(error.to_string()))
}

/// What the helper answered.
enum Answer {
    Signature(Signature),
    Error(u32),
}

fn read_answer(answer: &[u8]) -> Option<Answer> {
    let mut reader = answer;
    let length = u32::decode(&mut reader).ok()? as usize;
    if length != reader.len() || u8::decode(&mut reader).ok()? != VERSION {
        return None;
    }
    match u32::decode(&mut reader).ok()? {
        ERROR => u32::decode(&mut reader).ok().map(Answer::Error),
        SIGN => {
            let blob = Vec::<u8>::decode(&mut reader).ok()?;
            if !reader.is_finished() {
                return None;
            }
            Signature::try_from(blob.as_slice())
                .ok()
                .map(Answer::Signature)
        }
        _ => None,
    }
}

async fn ask(program: &Path, request: SecurityKeyRequest) -> Result<Signature, SecurityKeyFailure> {
    let message = message(&request)?;
    let mut command = std::process::Command::new(program);
    // An AppImage's libraries are not for the system's programs.
    crate::python::leave_the_bundle(&mut command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::process::NO_WINDOW);
    }
    // Ended with the request: given up, out of time or answered.
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            failed(&format!(
                "could not be started ({}: {error})",
                program.display()
            ))
        })?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed("could not be asked"));
    };
    let mut answer = Vec::new();
    let mut said = Vec::new();
    let asked = async {
        // One that ended already says why in its answer or its log.
        let _ = stdin.write_all(&message).await;
        drop(stdin);
    };
    let answering = async {
        // A byte past the limit, to tell a longer one; then closed, so that
        // a helper that writes on ends.
        let _ = stdout
            .take(LONGEST as u64 + 1)
            .read_to_end(&mut answer)
            .await;
    };
    let logging = async {
        let _ = stderr.take(LONGEST as u64).read_to_end(&mut said).await;
    };
    let talking = async { tokio::join!(asked, answering, logging) };
    if tokio::time::timeout(request.limit, talking).await.is_err() {
        return Err(SecurityKeyFailure::TimedOut);
    }
    // Its last words, for an answer that does not say enough.
    let said = String::from_utf8_lossy(&said);
    let said = said
        .lines()
        .map(|line| crate::session::device_text(line, 200, false))
        .rfind(|line| !line.trim().is_empty())
        .map(|line| format!(" ({})", line.trim()))
        .unwrap_or_default();
    match read_answer(&answer) {
        Some(Answer::Signature(signature)) => Ok(signature),
        Some(Answer::Error(code::DEVICE_NOT_FOUND)) => Err(SecurityKeyFailure::NotFound),
        Some(Answer::Error(code::KEY_WRONG_PASSPHRASE)) => Err(if request.pin.is_some() {
            SecurityKeyFailure::PinRefused
        } else {
            SecurityKeyFailure::PinNeeded
        }),
        Some(Answer::Error(code::FEATURE_UNSUPPORTED)) => Err(SecurityKeyFailure::Unavailable(
            format!("OpenSSH's ssh-sk-helper does not support this security key{said}"),
        )),
        // The security key gave up waiting, or another fault of its own:
        // the helper has one code for both.
        Some(Answer::Error(code::INVALID_FORMAT)) => Err(SecurityKeyFailure::Failed(format!(
            "the security key gave no signature; it may not have been touched in time{said}"
        ))),
        Some(Answer::Error(code)) => Err(failed(&format!("answered error {code}{said}"))),
        None => Err(failed(&format!("gave no answer that can be read{said}"))),
    }
}
