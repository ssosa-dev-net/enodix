//! SCP on a file connection, for devices that have no SFTP, and the fall
//! back to it.
//!
//! No library speaks SCP; this is the least of it: one file per transfer,
//! no folders, a file's time only when asked (`scp -p`). Every byte the
//! device sends is read as untrusted: one time line before a header, lines
//! of at most [`SCP_LINE_MAX`] bytes, stderr kept to a few KiB, a time
//! added up checked (#347). `scp -t <path>` sends, `scp -f <path>`
//! fetches, over an exec channel: a `C<mode> <size> <name>` header, the data,
//! then a zero byte and its acknowledgement. Answers are read the way
//! devices give them (#96, point 5):
//!
//! - a zero byte is success; `\x01` or `\x02` and a line of text is the
//!   device's error;
//! - anything else is an error text too (cEOS answers plain `% ...` lines
//!   with no error byte);
//! - a channel that closes without an answer is explained by what came on
//!   stderr and its exit status (`sh: scp: not found`, exit 127);
//! - a fetch's header is not compared with the path asked for: IOS names
//!   the file without its folder (`ten.bin` for `bootflash:ten.bin`).
//!
//! Paths are the device's own (`flash:name`, `/var/tmp/name`). They go on a
//! command line, which the far end may hand to a shell (Linux, FRR, a
//! bastion, the shells of EOS and Junos, a Windows server's `cmd.exe` or
//! PowerShell) or to its own parser (IOS), and the app cannot tell which
//! (#91). [`scp_path`] decides how a path goes: bare when every character
//! is one of `A-Z a-z 0-9 . _ : / -`, so that it means the same to a shell
//! and to a device; in single quotes when it also holds characters of
//! [`SCP_QUOTED`], each shown literal inside them to every shell; refused
//! otherwise, naming the character. The check comes before any connection
//! for SCP is made, and wherever the path came from: typed, a platform's
//! file folder, a job's filled destination, a local file's name.

#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;

use std::borrow::Cow;
use std::future::Future;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

use super::sftp::STALL_TIMEOUTS;
use super::{
    ConnectError, FileConnection, FileError, Lost, NoSftp, Opening, RemoteEntry, Sftp, StartError,
};
use crate::known_hosts::KnownHosts;
use crate::platform::PlatformDefinition;
use crate::session::{SessionTarget, SshTarget};

/// The hint for IOS answering `Administratively disabled.`.
const IOS_SCP_OFF: &str = "SCP is turned off on the device: turn it on with ip scp server enable";

/// The hint for a Junos host that fell back to SCP.
const JUNOS_NO_SFTP: &str =
    "for a listing, turn on the SFTP server: set system services ssh sftp-server";

/// How long a finished transfer waits for the device to close its channel.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The size of each piece of an upload.
const SEND_SIZE: usize = 32 * 1024;

/// The longest line the device may send (a header, a time, an error), in
/// bytes: a longer one, or one with no line break, fails the transfer
/// instead of being held in memory without end (#347).
pub const SCP_LINE_MAX: usize = 8 * 1024;

/// How much of what the device writes on stderr is kept, for the reason a
/// channel closed; the rest is read and dropped (#347).
const STDERR_KEPT: usize = 4 * 1024;

/// How a device's files are reached ([`Files::protocol`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    /// SFTP, on one connection kept open: browse and transfer.
    Sftp,
    /// SCP, a connection per transfer: transfer only.
    Scp,
}

/// Why an SCP transfer failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScpError {
    /// The device refused, in its own words (`message`); the app's hint,
    /// when it knows one, is apart from them ([`ScpError::hint`]).
    #[error("the device refused: {message}")]
    Refused {
        message: String,
        hint: Option<&'static str>,
    },
    /// A fetch ended before the size its header announced.
    #[error("the device sent {received} of the {expected} bytes it announced")]
    Short { expected: u64, received: u64 },
    /// The send was cancelled and its channel closed. SCP cannot remove
    /// what the device kept.
    #[error("the transfer was cancelled; a partial file may remain on the device")]
    Cancelled,
    #[error("the connection was lost")]
    ConnectionLost,
    /// No byte moved within the stall limit (three connect timeouts).
    #[error("the device did not answer within {} s", .after.as_secs())]
    TimedOut { after: Duration },
    /// The channel could not be opened (the device refused it, or did not
    /// answer).
    #[error("{0}")]
    Connection(String),
    /// Connecting for the transfer failed.
    #[error("{0}")]
    Connect(ConnectError),
    /// The local file could not be read or written.
    #[error("{0}")]
    Local(String),
    /// The connection carries a channel already.
    #[error("the connection already carries a channel; close it first")]
    Busy,
    /// The path cannot go on SCP's command line ([`scp_path`]); nothing
    /// was sent and no connection made for it.
    #[error("{0}")]
    Path(RefusedPath),
    /// The device's answer broke the protocol (a line over
    /// [`SCP_LINE_MAX`], a second time line): what it sent. The channel is
    /// closed (#347).
    #[error("the device's SCP answer could not be read: {0}")]
    Unreadable(String),
}

/// The longest path SCP takes, in bytes (a POSIX `PATH_MAX`).
pub const SCP_PATH_MAX: usize = 4096;

/// The characters a path may hold over SCP beyond the bare ones, and only
/// inside single quotes. Each is literal inside single quotes to POSIX `sh`
/// (dash, bash, ksh, zsh), fish, PowerShell and csh, and none is an
/// operator, expansion or escape to `cmd.exe`, which does not read single
/// quotes at all: there a second command needs `& | < > ^ % "` or a line
/// break, all refused. Not among them: `'` (it would end the quotes; `'\''`
/// works for `sh` and lets PowerShell out), `\` (an escape inside single
/// quotes to fish), `!` (history inside single quotes to csh and tcsh, and
/// to an interactive bash or zsh), `" & | < > ^ %` (`cmd.exe`), `;` (it ends
/// a command on the command lines of some devices, which may not read
/// quotes).
pub const SCP_QUOTED: &str = " #$()*+,=?@[]`{}~";

/// Why a path cannot go on SCP's command line ([`scp_path`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnsafePath {
    #[error("SCP needs a path")]
    Empty,
    /// It starts with `-`, which `scp` on the device would read as one of
    /// its options, quoted or not.
    #[error(
        "SCP cannot take a path that starts with \"-\": scp would read it as an option (write ./ in front of it)"
    )]
    Option,
    #[error("SCP cannot take a path of {bytes} bytes: at most {SCP_PATH_MAX}")]
    TooLong { bytes: usize },
    /// The `position`th character (from 1) is `character`, which is neither
    /// bare nor in [`SCP_QUOTED`].
    #[error(
        "SCP cannot take this path: character {position} is {}, and over SCP a path holds only letters and digits (A-Z, a-z, 0-9), spaces and {SCP_SHOWN}, since a shell on the device could read anything else as part of a command",
        described(*.character)
    )]
    Character { character: char, position: usize },
}

/// The characters a path may hold besides letters, digits and spaces, as
/// the refusal lists them.
const SCP_SHOWN: &str = ". _ : / - # $ ( ) * + , = ? @ [ ] ` { } ~";

/// A refused path, and why SFTP, which takes any name, was not used when
/// the refusal comes after a fall back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedPath {
    pub why: UnsafePath,
    /// Why the device's files are reached over SCP; `None` when the caller
    /// asked for SCP itself.
    pub no_sftp: Option<NoSftp>,
}

impl std::fmt::Display for RefusedPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.why)?;
        match self.no_sftp {
            Some(no_sftp) => write!(
                f,
                ". SFTP would take this name, but the device does not offer SFTP: {no_sftp}"
            ),
            None => Ok(()),
        }
    }
}

/// `character` as the refusal names it: what it is, and its code point.
fn described(character: char) -> String {
    let what = match character {
        '\n' => "a line break".to_owned(),
        '\r' => "a carriage return".to_owned(),
        '\0' => "a NUL byte".to_owned(),
        '\t' => "a tab".to_owned(),
        c if c.is_control() => "a control character".to_owned(),
        c if c.is_ascii() => format!("\"{c}\""),
        c if c.is_alphanumeric() => format!("the letter \"{c}\", which is not ASCII"),
        _ => "a character that is not ASCII".to_owned(),
    };
    format!("{what} (U+{:04X})", character as u32)
}

/// Characters a path is sent with as it is: they mean the same to a POSIX
/// shell, `cmd.exe`, PowerShell and a device's own parser.
fn bare(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '/' | '-')
}

/// How `path` goes on SCP's command line: as it is when every character is
/// one of `A-Z a-z 0-9 . _ : / -` (`flash:image.bin`, `bootflash:/x`,
/// `/var/tmp/x`); in single quotes when it also holds characters of
/// [`SCP_QUOTED`] (a space, `#`, `$`...), which every shell then reads as
/// part of the one word, and a device that does not read quotes refuses
/// in its own words. Refused, never changed: an empty path, one over
/// [`SCP_PATH_MAX`] bytes, one starting with `-`, and one holding any other
/// character ([`UnsafePath::Character`], the first one): a control
/// character, `' \ ! ; " & | < > ^ %`, and any character outside ASCII (an
/// invisible one, a typographic quote, a full-width form Windows may map to
/// an ASCII quote, a letter with an accent).
///
/// SFTP takes paths as data, not as a command line: none of this applies
/// to it.
pub fn scp_path(path: &str) -> Result<Cow<'_, str>, UnsafePath> {
    if path.is_empty() {
        return Err(UnsafePath::Empty);
    }
    if path.len() > SCP_PATH_MAX {
        return Err(UnsafePath::TooLong { bytes: path.len() });
    }
    let refused = path
        .chars()
        .enumerate()
        .find(|&(_, c)| !bare(c) && !SCP_QUOTED.contains(c));
    if let Some((index, character)) = refused {
        return Err(UnsafePath::Character {
            character,
            position: index + 1,
        });
    }
    if path.starts_with('-') {
        return Err(UnsafePath::Option);
    }
    if path.chars().all(bare) {
        return Ok(Cow::Borrowed(path));
    }
    Ok(Cow::Owned(format!("'{path}'")))
}

/// `path` as SCP sends it, or its refusal, saying why SFTP was not used
/// (`no_sftp`) when there is a reason.
pub(crate) fn checked(path: &str, no_sftp: Option<NoSftp>) -> Result<Cow<'_, str>, ScpError> {
    scp_path(path).map_err(|why| ScpError::Path(RefusedPath { why, no_sftp }))
}

/// The command line that sends (`scp -t`) or fetches (`scp -f`) `path`.
fn scp_command(sending: bool, preserve: bool, path: &str) -> Result<String, ScpError> {
    let flag = match (sending, preserve) {
        (true, false) => "-t",
        (false, false) => "-f",
        (true, true) => "-p -t",
        (false, true) => "-p -f",
    };
    let path = checked(path, None)?;
    Ok(format!("scp {flag} {path}"))
}

impl ScpError {
    /// What the app knows to do about the refusal, apart from the device's
    /// words: only for IOS's `Administratively disabled.`.
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            Self::Refused { hint, .. } => *hint,
            _ => None,
        }
    }
}

/// The permissions a file is sent with when nothing says otherwise.
pub(crate) const USUAL_MODE: u32 = 0o644;

/// The most characters of a device's refusal that are shown.
const REFUSAL_SHOWN: usize = 4096;

/// The device's words, fit to be shown, with the hint the app has for them.
fn refused(message: String) -> ScpError {
    let message = crate::session::device_text(&message, REFUSAL_SHOWN, true);
    let hint = message
        .contains("Administratively disabled")
        .then_some(IOS_SCP_OFF);
    ScpError::Refused { message, hint }
}

/// What an SCP channel brings: the device's, or a script's (`scp/fuzzed.rs`).
trait Incoming {
    /// The next message; `None` once the channel is gone.
    fn next(&mut self) -> impl Future<Output = Option<ChannelMsg>> + Send;
}

impl Incoming for ChannelReadHalf {
    async fn next(&mut self) -> Option<ChannelMsg> {
        self.wait().await
    }
}

/// What comes back on an SCP channel, read as the protocol reads it.
struct Answers<R = ChannelReadHalf> {
    read: R,
    pending: Vec<u8>,
    stderr: Vec<u8>,
    exit: Option<u32>,
    /// Why the channel ended, once it has.
    ended: Option<ScpError>,
    connection: watch::Receiver<Option<Lost>>,
    timeout: Duration,
}

impl<R: Incoming> Answers<R> {
    /// Waits for more data on the channel. Once it has closed, the error
    /// says why: what was left unread, stderr and the exit status.
    async fn fill(&mut self) -> Result<(), ScpError> {
        if let Some(ended) = &self.ended {
            return Err(ended.clone());
        }
        loop {
            let message = tokio::time::timeout(self.timeout, self.read.next())
                .await
                .map_err(|_| ScpError::TimedOut {
                    after: self.timeout,
                })?;
            match message {
                Some(ChannelMsg::Data { data }) => {
                    self.pending.extend_from_slice(&data);
                    return Ok(());
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    let room = STDERR_KEPT.saturating_sub(self.stderr.len());
                    self.stderr.extend_from_slice(&data[..room.min(data.len())]);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => self.exit = Some(exit_status),
                Some(ChannelMsg::Failure) => {
                    return Err(self.end(refused("it would not run scp".into())));
                }
                Some(ChannelMsg::Close) | None => {
                    let reason = self.reason();
                    return Err(self.end(reason));
                }
                Some(_) => {}
            }
        }
    }

    fn end(&mut self, error: ScpError) -> ScpError {
        self.ended = Some(error.clone());
        error
    }

    /// Why the channel closed: the connection went, or the device's words.
    fn reason(&self) -> ScpError {
        let lost = self.connection.borrow().is_some() || self.connection.has_changed().is_err();
        if lost {
            return ScpError::ConnectionLost;
        }
        let words: Vec<String> = [&self.pending, &self.stderr]
            .into_iter()
            .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
            .filter(|text| !text.is_empty())
            .collect();
        let status = self
            .exit
            .map(|status| format!("exit status {status}"))
            .unwrap_or_default();
        let message = match (words.join("; "), status) {
            (words, status) if words.is_empty() && status.is_empty() => {
                "it closed the channel without answering".to_owned()
            }
            (words, status) if words.is_empty() => format!("it closed the channel ({status})"),
            (words, status) if status.is_empty() => words,
            (words, status) => format!("{words} ({status})"),
        };
        refused(message)
    }

    async fn byte(&mut self) -> Result<u8, ScpError> {
        while self.pending.is_empty() {
            self.fill().await?;
        }
        Ok(self.pending.remove(0))
    }

    /// The next line (without its end), or what was left when the channel
    /// closed. A line over [`SCP_LINE_MAX`] bytes, ended or not, is
    /// [`ScpError::Unreadable`]: nothing more is read.
    async fn line(&mut self) -> Result<String, ScpError> {
        loop {
            let end = self.pending.iter().position(|&b| b == b'\n');
            if end.unwrap_or(self.pending.len()) > SCP_LINE_MAX {
                self.pending.clear();
                return Err(self.end(ScpError::Unreadable(format!(
                    "a line longer than {SCP_LINE_MAX} bytes"
                ))));
            }
            if let Some(end) = end {
                let line: Vec<u8> = self.pending.drain(..=end).collect();
                return Ok(String::from_utf8_lossy(&line[..end]).trim().to_owned());
            }
            if let Err(ended) = self.fill().await {
                if self.pending.is_empty() {
                    return Err(ended);
                }
                let line = std::mem::take(&mut self.pending);
                return Ok(String::from_utf8_lossy(&line).trim().to_owned());
            }
        }
    }

    /// One acknowledgement: a zero byte, or the device's error.
    async fn ack(&mut self) -> Result<(), ScpError> {
        match self.byte().await? {
            0 => Ok(()),
            1 | 2 => Err(refused(self.line().await?)),
            other => {
                self.pending.insert(0, other);
                Err(refused(self.line().await?))
            }
        }
    }

    /// After a transfer that went through: gives the device a moment to
    /// close the channel, so the next transfer finds it gone. A device that
    /// keeps it open does not hold the transfer up; dropping the channel
    /// closes it from this side.
    async fn finish(&mut self) {
        let closing = async {
            while self.fill().await.is_ok() {
                self.pending.clear();
            }
        };
        let _ = tokio::time::timeout(CLOSE_WAIT, closing).await;
    }
}

/// The last part of `path`, for the header's name.
fn name_of(path: &str) -> &str {
    match path.trim_end_matches('/').rsplit(['/', ':']).next() {
        Some(name) if !name.is_empty() => name,
        _ => "file",
    }
}

impl FileConnection {
    /// An exec channel running `command`, its answers and its writer.
    async fn scp_channel(
        &self,
        command: &str,
    ) -> Result<(Answers, ChannelWriteHalf<russh::client::Msg>), ScpError> {
        if !self.is_open() {
            return Err(ScpError::ConnectionLost);
        }
        let channel = self.exec(command).await.map_err(|reason| {
            if self.is_open() {
                ScpError::Connection(reason)
            } else {
                ScpError::ConnectionLost
            }
        })?;
        let (read, write) = channel.split();
        let answers = Answers {
            read,
            pending: Vec::new(),
            stderr: Vec::new(),
            exit: None,
            ended: None,
            connection: self.ended(),
            timeout: self.connect_timeout() * STALL_TIMEOUTS,
        };
        Ok((answers, write))
    }

    /// Sends `size` bytes from `source` to the file `path` on the device
    /// over SCP (`scp -t`). When `cancelled` resolves first, the channel is
    /// closed and the send is [`ScpError::Cancelled`]: SCP cannot remove the
    /// partial file the device may keep. SCP cannot check the size the
    /// device wrote.
    ///
    /// Some devices (IOS-XE) close the whole connection once a transfer
    /// ends: [`Scp`] connects for each one.
    pub async fn scp_send(
        &self,
        path: &str,
        size: u64,
        source: impl AsyncRead + Unpin,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), ScpError> {
        self.scp_send_timed(path, size, source, cancelled, None, USUAL_MODE)
            .await
    }

    /// [`Self::scp_send`], and the file on the device gets the modification
    /// time `modified` (`scp -p`: a time line before the file's header).
    /// Whole seconds; a time before 1970 is not sent. `mode`: the permissions
    /// announced for it.
    pub async fn scp_send_timed(
        &self,
        path: &str,
        size: u64,
        mut source: impl AsyncRead + Unpin,
        cancelled: impl Future<Output = ()>,
        modified: Option<SystemTime>,
        mode: u32,
    ) -> Result<(), ScpError> {
        let seconds = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_secs());
        let command = scp_command(true, seconds.is_some(), path)?;
        let _channel = self.channel_permit().ok_or(ScpError::Busy)?;
        let (mut answers, write) = self.scp_channel(&command).await?;
        let timeout = answers.timeout;
        let write = &write;
        let send = |bytes: Vec<u8>| put(write, timeout, bytes);
        let sending = async {
            send_file(
                &mut answers,
                &send,
                name_of(path),
                size,
                (seconds, mode),
                &mut source,
            )
            .await?;
            let _ = write.eof().await;
            answers.finish().await;
            Ok(())
        };
        tokio::select! {
            biased;
            () = cancelled => {
                let _ = write.close().await;
                Err(ScpError::Cancelled)
            }
            sent = sending => sent,
        }
    }

    /// Fetches the file `path` from the device over SCP (`scp -f`) into
    /// `destination`, and gives its size. A fetch that ends before the
    /// size its header announced is [`ScpError::Short`].
    pub async fn scp_fetch(
        &self,
        path: &str,
        destination: impl AsyncWrite + Unpin,
    ) -> Result<u64, ScpError> {
        let (size, _) = self
            .scp_fetch_announcing(path, destination, false, |_| {})
            .await?;
        Ok(size)
    }

    /// [`Self::scp_fetch`], telling `announced` the size the header gives
    /// before the data comes. With `preserve` it asks for the file's time
    /// (`scp -p`) and gives it, as the device says it (whole seconds). One
    /// time line is taken before the header; a second one fails the fetch
    /// (#347).
    pub(crate) async fn scp_fetch_announcing(
        &self,
        path: &str,
        destination: impl AsyncWrite + Unpin,
        preserve: bool,
        announced: impl FnOnce(u64),
    ) -> Result<(u64, DeviceTime), ScpError> {
        let command = scp_command(false, preserve, path)?;
        let _channel = self.channel_permit().ok_or(ScpError::Busy)?;
        let (mut answers, write) = self.scp_channel(&command).await?;
        let timeout = answers.timeout;
        let send = |bytes: Vec<u8>| put(&write, timeout, bytes);
        let fetched =
            fetch_file(&mut answers, &send, path, destination, preserve, announced).await?;
        if send(vec![0]).await.is_ok() {
            let _ = write.eof().await;
        }
        answers.finish().await;
        Ok(fetched)
    }

    /// SFTP on the connection, or, when the device has no SFTP
    /// ([`StartError::NoSftp`]), SCP: the connection is then closed, since
    /// SCP connects for each transfer (IOS-XE closes the connection after
    /// one, and an idle connection holds one of its few lines). A host
    /// whose `platform` is Junos gets a hint for turning SFTP on.
    ///
    /// After a fall back, what SCP answers is the device's own: a device
    /// with SFTP but not for this account (cEOS at privilege 1) falls back
    /// too, and then refuses SCP in its own words.
    pub async fn start_files(
        self,
        platform: Option<&PlatformDefinition>,
    ) -> Result<Files, StartError> {
        match self.start_sftp().await {
            Ok(sftp) => Ok(Files::Sftp {
                connection: self,
                sftp,
            }),
            Err(StartError::NoSftp(no_sftp)) => {
                let junos = platform.is_some_and(|p| p.is_named("junos") || p.answers_to("junos"));
                let (target, known_hosts, jumps) = self.opened_with();
                let scp = Scp {
                    target: std::sync::Mutex::new(target.clone()),
                    forgotten: std::sync::atomic::AtomicBool::new(false),
                    forgets: tokio::sync::watch::channel(0).0,
                    known_hosts: known_hosts.clone(),
                    jumps: jumps.clone(),
                    no_sftp,
                    hint: junos.then_some(JUNOS_NO_SFTP),
                };
                self.close().await;
                Ok(Files::Scp(scp))
            }
            Err(error) => Err(error),
        }
    }
}

/// The file's time a fetch with `scp -p` got from the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeviceTime {
    /// No time line came.
    NotSent,
    /// The time the device gave.
    Given(SystemTime),
    /// A time line came that this computer cannot hold or read: why. The
    /// file is fetched all the same (#347).
    Unusable(String),
}

/// The modification time of an SCP time line (`T<mtime> <usec> <atime>
/// <usec>`, the `T` taken off): whole seconds since 1970. The device
/// writes it, so anything may come: a time this computer cannot hold, a
/// negative one, words. None of it is added up unchecked.
fn device_time(line: &str) -> DeviceTime {
    let Some(seconds) = line.split_whitespace().next() else {
        return DeviceTime::Unusable("the device's time line was empty".into());
    };
    let shown: String = seconds.chars().take(32).collect();
    match seconds.parse::<u64>() {
        Ok(since) => match UNIX_EPOCH.checked_add(Duration::from_secs(since)) {
            Some(time) => DeviceTime::Given(time),
            None => DeviceTime::Unusable(format!(
                "the device gave a time this computer cannot hold ({shown} s after 1970)"
            )),
        },
        Err(_) => DeviceTime::Unusable(format!(
            "the device's time line could not be read ({shown:?} is not a number of seconds after 1970)"
        )),
    }
}

/// The device's side of a send: its answers to the header of `size` bytes
/// named `name` with the permissions `mode` (after a time line, if `seconds`
/// are given), the data from `source` and its end, each sent with `send`.
async fn send_file<R, S, F>(
    answers: &mut Answers<R>,
    send: &S,
    name: &str,
    size: u64,
    (seconds, mode): (Option<u64>, u32),
    source: &mut (impl AsyncRead + Unpin),
) -> Result<(), ScpError>
where
    R: Incoming,
    S: Fn(Vec<u8>) -> F,
    F: Future<Output = Result<(), ()>>,
{
    answers.ack().await?;
    if let Some(seconds) = seconds {
        let times = format!("T{seconds} 0 {seconds} 0\n").into_bytes();
        if send(times).await.is_err() {
            return Err(why_not_written(answers).await);
        }
        answers.ack().await?;
    }
    let header = format!("C{mode:04o} {size} {name}\n").into_bytes();
    if send(header).await.is_err() {
        return Err(why_not_written(answers).await);
    }
    answers.ack().await?;
    let mut buffer = vec![0; SEND_SIZE];
    let mut sent = 0u64;
    while sent < size {
        let want = buffer
            .len()
            .min(usize::try_from(size - sent).unwrap_or(usize::MAX));
        let n = source
            .read(&mut buffer[..want])
            .await
            .map_err(|error| ScpError::Local(error.to_string()))?;
        if n == 0 {
            return Err(ScpError::Local(format!(
                "the local file ended after {sent} of its {size} bytes"
            )));
        }
        if send(buffer[..n].to_vec()).await.is_err() {
            return Err(why_not_written(answers).await);
        }
        sent += n as u64;
    }
    if send(vec![0]).await.is_err() {
        return Err(why_not_written(answers).await);
    }
    answers.ack().await?;
    Ok(())
}

/// The device's side of a fetch: the time line, if it sends one, the
/// header, whose size `announced` is told, and the data, into
/// `destination`; answered with `send`. Gives the size and, with
/// `preserve`, the time.
async fn fetch_file<R, S, F>(
    answers: &mut Answers<R>,
    send: &S,
    path: &str,
    mut destination: impl AsyncWrite + Unpin,
    preserve: bool,
    announced: impl FnOnce(u64),
) -> Result<(u64, DeviceTime), ScpError>
where
    R: Incoming,
    S: Fn(Vec<u8>) -> F,
    F: Future<Output = Result<(), ()>>,
{
    if send(vec![0]).await.is_err() {
        return Err(why_not_written(answers).await);
    }
    let mut modified = DeviceTime::NotSent;
    let mut times = 0;
    let size = loop {
        match answers.byte().await? {
            b'C' => {
                let header = answers.line().await?;
                // "0644 <size> <name>"; the name is not checked.
                match header.split_whitespace().nth(1).map(str::parse::<u64>) {
                    Some(Ok(size)) => break size,
                    _ => return Err(refused(format!("C{header}"))),
                }
            }
            // Times: kept when asked for, otherwise taken and passed.
            b'T' => {
                let line = answers.line().await?;
                times += 1;
                if times > 1 {
                    return Err(answers.end(ScpError::Unreadable(
                        "it sent a second time line (T) before the file's header".into(),
                    )));
                }
                if preserve {
                    modified = device_time(&line);
                }
                if send(vec![0]).await.is_err() {
                    return Err(why_not_written(answers).await);
                }
            }
            b'D' => {
                return Err(refused(format!(
                    "{path} is a folder, and SCP here fetches one file"
                )))
            }
            1 | 2 => return Err(refused(answers.line().await?)),
            other => {
                answers.pending.insert(0, other);
                return Err(refused(answers.line().await?));
            }
        }
    };
    if send(vec![0]).await.is_err() {
        return Err(why_not_written(answers).await);
    }
    announced(size);
    let mut received = 0u64;
    while received < size {
        if answers.pending.is_empty() {
            match answers.fill().await {
                Ok(()) => {}
                Err(ScpError::Refused { .. }) => {
                    return Err(ScpError::Short {
                        expected: size,
                        received,
                    })
                }
                Err(error) => return Err(error),
            }
        }
        let take = answers
            .pending
            .len()
            .min(usize::try_from(size - received).unwrap_or(usize::MAX));
        destination
            .write_all(&answers.pending[..take])
            .await
            .map_err(|error| ScpError::Local(error.to_string()))?;
        answers.pending.drain(..take);
        received += take as u64;
    }
    destination
        .flush()
        .await
        .map_err(|error| ScpError::Local(error.to_string()))?;
    answers.ack().await?;
    Ok((size, modified))
}

/// Writes `bytes` on the channel, within the stall limit: `Err` when the
/// channel is gone or the device took nothing for that long.
async fn put(
    write: &ChannelWriteHalf<russh::client::Msg>,
    timeout: Duration,
    bytes: Vec<u8>,
) -> Result<(), ()> {
    match tokio::time::timeout(timeout, write.data_bytes(bytes)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}

/// Why a write on the channel failed: the device's answer, if it gave one
/// before closing, or how it closed.
async fn why_not_written<R: Incoming>(answers: &mut Answers<R>) -> ScpError {
    match answers.ack().await {
        Err(error) => error,
        Ok(()) => ScpError::ConnectionLost,
    }
}

/// A device reached over SCP because it has no SFTP: a connection per
/// transfer, nothing held between them. It can send and fetch one file at
/// a time and nothing else.
pub struct Scp {
    /// The login each transfer's connection logs in with; wiped and
    /// dropped by [`Scp::forget_login`] (#96).
    target: std::sync::Mutex<SshTarget>,
    /// The login was dropped when the vault was locked: no transfer
    /// connects with this any more.
    forgotten: std::sync::atomic::AtomicBool,
    /// 1 once [`Scp::forget_login`] ran: a transfer's connection waiting at
    /// a card with the login ends then (#355).
    forgets: tokio::sync::watch::Sender<u64>,
    known_hosts: KnownHosts,
    /// How each uses its jump hosts' connections (#125): a job's go on over
    /// those the job holds.
    jumps: crate::session::JumpUse,
    no_sftp: NoSftp,
    hint: Option<&'static str>,
}

impl Drop for Scp {
    /// The login is overwritten in memory, not only let go (#96).
    fn drop(&mut self) {
        self.target
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .wipe();
    }
}

impl Scp {
    /// Why SFTP was not used.
    pub fn no_sftp(&self) -> NoSftp {
        self.no_sftp
    }

    /// The app's hint for getting a listing (Junos: turn on its SFTP
    /// server), apart from anything the device says.
    pub fn hint(&self) -> Option<&'static str> {
        self.hint
    }

    fn target(&self) -> SshTarget {
        self.target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The device its transfers connect to.
    pub(crate) fn device(&self) -> super::Device {
        let target = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        super::Device::of(&target, &self.known_hosts)
    }

    /// Wipes and drops the login its transfers connect with (#96: the
    /// vault was locked): from now on they are refused with
    /// [`ConnectError::VaultLocked`], and the tab logs in again.
    pub fn forget_login(&self) {
        self.forgotten
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.forgets.send_replace(1);
        let mut target = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        target.wipe();
        let mut forgotten = SessionTarget::Ssh(target.clone());
        forgotten.forget_secrets();
        if let SessionTarget::Ssh(forgotten) = forgotten {
            *target = forgotten;
        }
    }

    /// Wipes and drops the device's password alone (#453: the device
    /// refused it, and let the tab in by other answers): each transfer's
    /// login asks for it from now on, instead of sending it again.
    pub(crate) fn ask_password(&self) {
        self.target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .auth
            .forget_secret();
    }

    /// Whether its login was dropped ([`Self::forget_login`]).
    pub fn login_forgotten(&self) -> bool {
        self.forgotten.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Opens a connection for one transfer, attended: a typed login is
    /// asked again each time.
    pub fn connect(&self) -> Opening {
        let target = self.target();
        // A card with this login behind it ends when it is dropped (#355).
        let gate = (!self.login_forgotten() && target.holds_stored_login())
            .then(|| crate::session::LockGate::new(self.forgets.subscribe(), 0));
        FileConnection::open_gated(target, self.known_hosts.clone(), Vec::new(), gate)
    }

    /// Opens a connection for one transfer with nobody to ask; refused once
    /// its login was dropped ([`Self::forget_login`]).
    pub async fn connect_unattended(&self) -> Result<FileConnection, ConnectError> {
        if self.login_forgotten() {
            return Err(ConnectError::VaultLocked);
        }
        FileConnection::open_unattended_using(
            self.target(),
            self.known_hosts.clone(),
            self.jumps.clone().with_nobody_there(),
            |_| (),
        )
        .await
    }

    /// [`FileConnection::scp_send`] on a connection of its own, opened
    /// unattended and closed afterwards. A path [`scp_path`] refuses is
    /// refused before connecting.
    pub async fn send(
        &self,
        path: &str,
        size: u64,
        source: impl AsyncRead + Unpin,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), ScpError> {
        checked(path, Some(self.no_sftp))?;
        let connection = self.connect_unattended().await.map_err(ScpError::Connect)?;
        let sent = connection.scp_send(path, size, source, cancelled).await;
        connection.close().await;
        sent
    }

    /// [`FileConnection::scp_fetch`] on a connection of its own, opened
    /// unattended and closed afterwards. A path [`scp_path`] refuses is
    /// refused before connecting.
    pub async fn fetch(
        &self,
        path: &str,
        destination: impl AsyncWrite + Unpin,
    ) -> Result<u64, ScpError> {
        checked(path, Some(self.no_sftp))?;
        let connection = self.connect_unattended().await.map_err(ScpError::Connect)?;
        let fetched = connection.scp_fetch(path, destination).await;
        connection.close().await;
        fetched
    }
}

impl std::fmt::Debug for Scp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scp")
            .field("host", &self.target().host)
            .field("no_sftp", &self.no_sftp)
            .finish_non_exhaustive()
    }
}

/// A device's files, over the protocol it offers
/// ([`FileConnection::start_files`]).
pub enum Files {
    /// SFTP on the connection, which stays open.
    Sftp {
        connection: FileConnection,
        sftp: Sftp,
    },
    /// No SFTP: SCP, transfer only.
    Scp(Scp),
}

impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sftp { connection, .. } => f.debug_tuple("Sftp").field(connection).finish(),
            Self::Scp(scp) => f.debug_tuple("Scp").field(scp).finish(),
        }
    }
}

/// What SCP cannot do.
fn transfer_only(action: impl Into<String>) -> FileError {
    FileError::TransferOnly {
        action: action.into(),
    }
}

impl Files {
    pub fn protocol(&self) -> Protocol {
        match self {
            Self::Sftp { .. } => Protocol::Sftp,
            Self::Scp(_) => Protocol::Scp,
        }
    }

    /// [`Sftp::list`]; refused over SCP.
    pub async fn list(&self, folder: &str) -> Result<Vec<RemoteEntry>, FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.list(folder).await,
            Self::Scp(_) => Err(transfer_only("list a folder")),
        }
    }

    /// [`Sftp::stat`]; refused over SCP (it cannot tell whether a file is
    /// there, nor its size).
    pub async fn stat(&self, path: &str) -> Result<RemoteEntry, FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.stat(path).await,
            Self::Scp(_) => Err(transfer_only("read the details of a file")),
        }
    }

    /// [`Sftp::rename`]; refused over SCP.
    pub async fn rename(&self, from: &str, to: &str) -> Result<(), FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.rename(from, to).await,
            Self::Scp(_) => Err(transfer_only("rename a file")),
        }
    }

    /// [`Sftp::delete_file`]; refused over SCP (a partial upload cannot be
    /// removed either).
    pub async fn delete_file(&self, path: &str) -> Result<(), FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.delete_file(path).await,
            Self::Scp(_) => Err(transfer_only("delete a file")),
        }
    }

    /// [`Sftp::delete_folder`]; refused over SCP.
    pub async fn delete_folder(&self, path: &str) -> Result<(), FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.delete_folder(path).await,
            Self::Scp(_) => Err(transfer_only("delete a folder")),
        }
    }

    /// [`Sftp::make_folder`]; refused over SCP.
    pub async fn make_folder(&self, path: &str) -> Result<(), FileError> {
        match self {
            Self::Sftp { sftp, .. } => sftp.make_folder(path).await,
            Self::Scp(_) => Err(transfer_only("make a folder")),
        }
    }
}
