//! Checking an upload on the device (#166): after the bytes are sent (and,
//! over SFTP, the size is compared), the platform's checksum command is run
//! on the device and what it prints is compared with the local file's hash.
//!
//! An SFTP upload is checked under its temporary name, before it is renamed
//! into place (#522): a copy that did not arrive as it was sent never gets
//! the real name, and a file that was there stays. One written to its own
//! name (SCP, a device that cannot rename, an overwrite in place) is checked
//! there, and so is one whose temporary name the device's command could not
//! read; what failed there is noted (`super::failed_uploads`).
//!
//! The command comes from the platform definition (`checksum_command`, with
//! `{path}` where the file goes; `checksum_algorithm` says whether it
//! prints an MD5 or a SHA-256). The command line is read by the device's own
//! command line first (EOS's `bash sha256sum x` goes through its CLI, then
//! `bash -c`), so quoting cannot be trusted: only a path of bare, safe
//! characters ([`command_line`]) is put in, and any other is not checked,
//! with the reason said. The command runs on an exec channel, as SCP does:
//! over an SFTP link on the connection SFTP uses, over an SCP link on a
//! connection of its own (as each SCP transfer has).
//!
//! How a check ends ([`Verification`]):
//!
//! - verified: the device's checksum is the local file's;
//! - not verified, with the reason: the command could not run, the device
//!   answered with one of its error lines (the platform's `error_patterns`),
//!   or its output holds no checksum (or more than one) to read. The
//!   upload itself stands;
//! - failed: the device's checksum is another
//!   ([`TransferError::ChecksumDiffers`], both values in the words). The
//!   copy under a temporary name is removed; a file sent to its own name is
//!   left there.

use std::borrow::Cow;
use std::time::Duration;

use regex::Regex;
use russh::ChannelMsg;
use serde::Serialize;
use tokio::sync::watch;

use super::transfer::{cancelled, Done, Hashes, Link, LinkInner, Outcome, Partial, TransferError};
use super::ConnectFailure;
use crate::approvals::PlatformApproval;
use crate::platform::PlatformDefinition;
use crate::session::connection::FileConnection;

/// Where the file's path goes in a checksum command.
pub const PATH_PLACEHOLDER: &str = "{path}";

/// How long a checksum command may take when the platform names no
/// longest command: an image of a gigabyte takes minutes on some devices.
pub const DEFAULT_CHECK_LIMIT: Duration = Duration::from_secs(30 * 60);

/// How long the device may stay silent (before its first byte, and between
/// two bursts of output) when the platform names no quiet time.
pub const DEFAULT_QUIET: Duration = Duration::from_secs(300);

/// How much of a command's output is kept: a checksum is a line.
const OUTPUT_LIMIT: usize = 256 * 1024;

/// How long the device may take to close the channel once it has said it
/// has nothing more to send.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// A checksum a command can print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Md5,
    Sha256,
}

impl Algorithm {
    /// `md5`, `sha256` or `sha-256`, ignoring case and blanks around.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "md5" => Some(Self::Md5),
            "sha256" | "sha-256" => Some(Self::Sha256),
            _ => None,
        }
    }

    /// How many hexadecimal digits the checksum has.
    pub fn digits(self) -> usize {
        match self {
            Self::Md5 => 32,
            Self::Sha256 => 64,
        }
    }

    /// The local file's checksum of this kind.
    pub fn of(self, hashes: &Hashes) -> &str {
        match self {
            Self::Md5 => &hashes.md5,
            Self::Sha256 => &hashes.sha256,
        }
    }
}

impl std::fmt::Display for Algorithm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Md5 => "MD5",
            Self::Sha256 => "SHA-256",
        })
    }
}

impl Serialize for Algorithm {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A platform's checksum command, as an upload is checked with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksumCommand {
    /// The command, with [`PATH_PLACEHOLDER`] where the path goes.
    pub template: String,
    pub algorithm: Algorithm,
    /// The platform's pattern of lines in which the device reports an
    /// error.
    pub errors: Option<String>,
    /// How long it may take.
    pub limit: Duration,
    /// How long the device may say nothing.
    pub quiet: Duration,
    /// The approval it runs under, looked up again before each run: a
    /// Files tab keeps its check from one upload to the next (#211).
    /// `None`: nothing to look up.
    pub approval: Option<PlatformApproval>,
}

/// What is done to check an upload on the device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UploadCheck {
    /// Nothing: the host's `verify_uploads` is off, or the caller asked
    /// for none.
    #[default]
    Off,
    /// It cannot be checked: why.
    Unavailable(String),
    /// Run this command.
    Command(ChecksumCommand),
}

impl UploadCheck {
    /// The check for a host on `definition` (its platform's, if any):
    /// `on` is the host's `verify_uploads` setting.
    pub fn of(definition: Option<&PlatformDefinition>, on: bool) -> Self {
        if !on {
            return Self::Off;
        }
        let Some(definition) = definition else {
            return Self::Unavailable(
                "the host has no platform, so no checksum command is known for it".into(),
            );
        };
        let Some(template) = definition
            .checksum_command
            .as_deref()
            .filter(|command| !command.trim().is_empty())
        else {
            return Self::Unavailable(format!(
                "the platform {} has no checksum command",
                definition.name
            ));
        };
        let algorithm = definition
            .checksum_algorithm
            .as_deref()
            .and_then(Algorithm::parse)
            .unwrap_or(Algorithm::Md5);
        let limit = definition
            .command_timeout
            .as_deref()
            .and_then(|text| crate::platform::parse_seconds(text).ok())
            .map_or(DEFAULT_CHECK_LIMIT, Duration::from_secs);
        let quiet = definition
            .quiet_timeout
            .as_deref()
            .and_then(|text| crate::platform::parse_seconds(text).ok())
            .map_or(DEFAULT_QUIET, Duration::from_secs);
        Self::Command(ChecksumCommand {
            template: template.to_string(),
            algorithm,
            errors: definition
                .error_patterns
                .clone()
                .filter(|pattern| !pattern.trim().is_empty()),
            limit,
            quiet,
            approval: None,
        })
    }

    /// The same check, run only while `approval` is given.
    pub(crate) fn approved_by(mut self, approval: PlatformApproval) -> Self {
        if let Self::Command(command) = &mut self {
            command.approval = Some(approval);
        }
        self
    }

    /// The same check, unavailable for `reason` (a definition from the
    /// workspace that is not approved): nothing already off or
    /// unavailable changes.
    pub fn unavailable_for(self, reason: &str) -> Self {
        match self {
            Self::Command(_) => Self::Unavailable(reason.to_string()),
            other => other,
        }
    }
}

/// Characters a path may hold to go in a checksum command: letters, digits
/// and `/ . _ - : + @ ~ ,`. None of them means anything to a POSIX shell,
/// `cmd.exe`, PowerShell or a device's command line when it is a bare word.
fn safe_in_command(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(
            character,
            '/' | '.' | '_' | '-' | ':' | '+' | '@' | '~' | ','
        )
}

/// The command line that checks the file at `path`: the template with the
/// path, bare, in place of [`PATH_PLACEHOLDER`]. A path that is empty,
/// starts with `-` or holds a character outside [`safe_in_command`] (a
/// space, a quote, `; $ ( )`, a backquote...) is refused, with why: no
/// quoting is trusted to get through a device's command line.
pub fn command_line(template: &str, path: &str) -> Result<String, String> {
    if !safe_path(path) {
        return Err(format!(
            "the path {path:?} holds characters the device's command line cannot be trusted with, so the file is not checked"
        ));
    }
    Ok(template.replace(PATH_PLACEHOLDER, path))
}

/// Whether `path` can go bare into a device's command line
/// ([`command_line`]).
pub(super) fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && path.len() <= 1024
        && path.chars().all(safe_in_command)
}

/// What an upload's check said, once it went through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Verification {
    /// No check was asked for (a download, or `verify_uploads` off).
    Off,
    /// The device's checksum is the local file's.
    Verified { algorithm: Algorithm, hash: String },
    /// It could not be told: why. The file is on the device as it was
    /// sent.
    NotVerified { reason: String },
}

/// The two checksums of an upload that did not arrive as it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChecksumMismatch {
    pub algorithm: Algorithm,
    /// The local file's.
    pub sent: String,
    /// The device's.
    pub device: String,
}

/// The checksum in a command's output: the one run of exactly
/// `algorithm.digits()` hexadecimal digits that is not the path itself
/// (a file may be named for its own hash). IOS prints `verify /md5
/// (flash:x) = <hash>`, EOS's `sha256sum` `<hash>  <path>`, Junos
/// `SHA256 (<path>) = <hash>`, NX-OS just the hash; all read the same way.
/// Lower-cased. Why not, if there is none or there are two different ones.
pub fn parse_checksum(output: &str, algorithm: Algorithm, path: &str) -> Result<String, String> {
    // The path is left out as a whole word (`<hash>  <path>`, `(<path>)`),
    // not wherever its letters occur.
    let text: Cow<'_, str> = if path.is_empty() {
        Cow::Borrowed(output)
    } else {
        let punctuation = |c: char| matches!(c, '(' | ')' | '\'' | '"' | ',' | ';' | '=' | ':');
        Cow::Owned(
            output
                .split_whitespace()
                .filter(|word| *word != path && word.trim_matches(punctuation) != path)
                .collect::<Vec<_>>()
                .join(" "),
        )
    };
    let mut found: Vec<String> = Vec::new();
    for run in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if run.len() == algorithm.digits() && run.chars().all(|c| c.is_ascii_hexdigit()) {
            let run = run.to_ascii_lowercase();
            if !found.contains(&run) {
                found.push(run);
            }
        }
    }
    match found.len() {
        0 => Err(format!(
            "the device's answer holds no {algorithm} checksum ({} hexadecimal digits) to read",
            algorithm.digits()
        )),
        1 => Ok(found.remove(0)),
        _ => Err(format!(
            "the device's answer holds {} different runs of {} hexadecimal digits: it is not clear which is the {algorithm} checksum",
            found.len(),
            algorithm.digits()
        )),
    }
}

/// What a command printed, and how it ended.
#[derive(Debug)]
pub(crate) struct CommandOutput {
    pub text: String,
    /// It printed more than [`OUTPUT_LIMIT`], and `text` is only its start.
    pub cut: bool,
    pub exit_status: Option<u32>,
}

impl FileConnection {
    /// Runs `command` on an exec channel and collects what it prints
    /// (output and error output together), within `limit`. The channel is
    /// not the connection's one-channel permit's: SFTP holds that for as
    /// long as it lives, and the check runs beside it.
    pub(crate) async fn run_command(
        &self,
        command: &str,
        limit: Duration,
        quiet: Duration,
    ) -> Result<CommandOutput, String> {
        if !self.is_open() {
            return Err("the connection was lost".into());
        }
        let channel = self.exec(command).await?;
        let (mut read, _write) = channel.split();
        let lost = self.ended();
        let collecting = async {
            let mut bytes: Vec<u8> = Vec::new();
            let mut exit_status = None;
            let mut cut = false;
            let mut eof = false;
            loop {
                let message = if eof {
                    tokio::time::timeout(CLOSE_WAIT, read.wait())
                        .await
                        .unwrap_or_default()
                } else {
                    match tokio::time::timeout(quiet, read.wait()).await {
                        Ok(message) => message,
                        Err(_) => return Err("the device did not answer the command".to_string()),
                    }
                };
                match message {
                    Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                        let room = OUTPUT_LIMIT.saturating_sub(bytes.len());
                        cut |= data.len() > room;
                        bytes.extend_from_slice(&data[..data.len().min(room)]);
                    }
                    Some(ChannelMsg::ExitStatus {
                        exit_status: status,
                    }) => {
                        exit_status = Some(status);
                    }
                    Some(ChannelMsg::Failure) => {
                        return Err("the device would not run the command".to_string());
                    }
                    Some(ChannelMsg::Eof) => eof = true,
                    None | Some(ChannelMsg::Close) => break,
                    Some(_) => {}
                }
            }
            if bytes.is_empty() && exit_status.is_none() {
                let gone = lost.borrow().is_some() || lost.has_changed().is_err();
                if gone {
                    return Err("the connection was lost".to_string());
                }
            }
            Ok(CommandOutput {
                text: String::from_utf8_lossy(&bytes).into_owned(),
                cut,
                exit_status,
            })
        };
        match tokio::time::timeout(limit, collecting).await {
            Ok(done) => done,
            Err(_) => Err(format!(
                "the device did not finish the command within {} s",
                limit.as_secs()
            )),
        }
    }
}

/// Runs `command` on the device `link` reaches: on its SFTP connection, or
/// over SCP on a connection of its own. What it prints past
/// [`OUTPUT_LIMIT`] is left out.
pub(crate) async fn run_over(
    link: &Link,
    command: &str,
    limit: Duration,
    quiet: Duration,
) -> Result<CommandOutput, String> {
    match &link.inner {
        LinkInner::Sftp { commands, .. } => {
            let connection = commands
                .as_ref()
                .and_then(std::sync::Weak::upgrade)
                .ok_or_else(|| "there is no open connection to run the command on".to_string())?;
            connection.run_command(command, limit, quiet).await
        }
        LinkInner::Scp(connect) => {
            let connection = connect.connect().await.map_err(|failure| match failure {
                ConnectFailure::Failed(reason) => {
                    format!("could not connect to run the command: {reason}")
                }
                ConnectFailure::Declined(reason) => reason,
                ConnectFailure::Refused(reason) | ConnectFailure::NoLogin(reason) => {
                    format!("could not connect to run the command: {reason}")
                }
            })?;
            let run = connection.run_command(command, limit, quiet).await;
            connection.close().await;
            run
        }
    }
}

/// The first line of `text` the pattern `errors` matches, if it matches
/// any, fit to be shown.
pub(super) fn error_line(text: &str, errors: Option<&str>) -> Option<String> {
    let pattern = Regex::new(errors?).ok()?;
    text.lines()
        .map(str::trim)
        .find(|line| pattern.is_match(line))
        .map(|line| crate::session::device_text(line, 200, false))
}

/// What asking the device for a file's checksum gave.
pub(super) enum Checked {
    /// The file's own checksum, or why there is none to compare.
    Is(Verification),
    /// The command ran, and gave no checksum: why. Asked about another name
    /// of the file, it may.
    Unread(String),
    /// Another checksum ([`TransferError::ChecksumDiffers`]).
    Differs(TransferError),
    /// The transfer was cancelled first.
    Cancelled,
}

/// What the check of the file `remote` on the device says: an upload's, a
/// resumed download's (#359), or that of a file already there (#522). `Err`
/// is a check that failed: the device's checksum is not the file's.
pub(crate) async fn check(
    link: &Link,
    command: &ChecksumCommand,
    remote: &str,
    hashes: Option<&Hashes>,
    cancel: watch::Receiver<bool>,
) -> Result<Verification, TransferError> {
    match ask(link, command, remote, hashes, cancel).await {
        Checked::Is(verification) => Ok(verification),
        Checked::Unread(reason) => Ok(Verification::NotVerified { reason }),
        Checked::Differs(error) => Err(error),
        Checked::Cancelled => Ok(Verification::NotVerified {
            reason: "the transfer was cancelled while it was checked".into(),
        }),
    }
}

/// [`check`], telling the ways it can end apart.
pub(super) async fn ask(
    link: &Link,
    command: &ChecksumCommand,
    remote: &str,
    hashes: Option<&Hashes>,
    cancel: watch::Receiver<bool>,
) -> Checked {
    let not_verified = |reason: String| Checked::Is(Verification::NotVerified { reason });
    let Some(hashes) = hashes else {
        return not_verified("the local file's checksum is not known".into());
    };
    let line = match command_line(&command.template, remote) {
        Ok(line) => line,
        Err(reason) => return not_verified(reason),
    };
    // Taken back since the tab opened, or since the upload began (#211).
    if let Some(approval) = &command.approval {
        if !approval.still_given() {
            return not_verified(approval.check_refusal());
        }
    }
    let output = tokio::select! {
        output = run_over(link, &line, command.limit, command.quiet) => output,
        () = cancelled(cancel) => return Checked::Cancelled,
    };
    let output = match output {
        Ok(output) => output,
        Err(reason) => return not_verified(format!("the command could not be run: {reason}")),
    };
    if let Some(error) = error_line(&output.text, command.errors.as_deref()) {
        return Checked::Unread(format!("the device answered with an error: {error}"));
    }
    // A device's error is never a different checksum.
    if let Some(status) = output.exit_status.filter(|status| *status != 0) {
        return Checked::Unread(format!("the command ended with status {status}"));
    }
    let device = match parse_checksum(&output.text, command.algorithm, remote) {
        Ok(device) => device,
        Err(reason) => return Checked::Unread(reason),
    };
    let local = command.algorithm.of(hashes);
    if device.eq_ignore_ascii_case(local) {
        Checked::Is(Verification::Verified {
            algorithm: command.algorithm,
            hash: device,
        })
    } else {
        Checked::Differs(TransferError::ChecksumDiffers {
            algorithm: command.algorithm,
            sent: local.to_string(),
            device,
        })
    }
}

/// An upload that went through and is at its name, checked on the device
/// there as `how` says: the outcome with what the check found. A checksum
/// that differs fails it.
pub(super) async fn verify_upload(
    link: &Link,
    how: &UploadCheck,
    remote: &str,
    mut done: Done,
    cancel: watch::Receiver<bool>,
) -> Outcome {
    done.verification = match how {
        UploadCheck::Off => Verification::Off,
        UploadCheck::Unavailable(reason) => Verification::NotVerified {
            reason: reason.clone(),
        },
        UploadCheck::Command(command) => {
            match check(link, command, remote, done.hashes.as_ref(), cancel).await {
                Ok(verification) => verification,
                Err(error) => {
                    return Outcome::Failed {
                        error,
                        partial: Partial::SentWhole { unnoted: None },
                    }
                }
            }
        }
    };
    Outcome::Done(done)
}
