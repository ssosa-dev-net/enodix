//! One device's connection to the FTP server (#137): its commands, and the
//! files and listings they ask for. The whole conversation is one task,
//! its data connection (`data`) included, so nothing of it outlives it.
//!
//! What waits for the network also listens to the server's end and, during
//! a transfer, to the device (`ABOR`, or that it left), so a stop is said
//! to the device at once. What touches the folder runs to its end.

use std::collections::VecDeque;
use std::fs::File;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::Instant;

use super::super::door::{Place, LOGIN_REJECTION_TIME, MAX_LOGIN_ATTEMPTS, NO_LONGER_ANSWERED};
use super::super::names::{self, inside, read_up_to, real_path, Look, NameRefusal, Upload};
use super::super::quota::Share;
use super::super::{FREE_SPACE_MARGIN, MAX_LISTED};
use super::data::{active_port, parse_eprt, parse_port, Data, Ends, Refused};
use super::{FtpOperation, FtpOutcome, Shared, DATA_STALL, MAX_COMMAND_LINE};

#[cfg(any(test, fuzzing))]
pub(in crate::serve) mod fuzzed;

/// How long the device may take to take a reply.
const REPLY_WAIT: Duration = Duration::from_secs(10);

/// How long the last reply may take: the connection closes anyway.
const GOODBYE_WAIT: Duration = Duration::from_millis(500);

/// The bytes read from a file, or taken from the device, at a time.
const BLOCK: usize = 64 * 1024;

/// The commands kept that came during a transfer, answered after it.
const MAX_QUEUED: usize = 32;

/// Refusals of one connection logged; the last says that the rest are not.
const MAX_REFUSALS_LOGGED: u32 = 32;

/// `PORT` and `EPRT` commands naming another address, or a port not
/// connected to, logged of one connection: counted apart, so that other
/// refusals cannot hide them.
const MAX_BOUNCES_LOGGED: u32 = 8;

/// How long the end of an upload's data waits for an `ABOR` or for the end
/// of the device's connection, which come over another connection than the
/// data and may be behind it.
const GIVEN_UP_WAIT: Duration = Duration::from_millis(250);

/// Files and folders whose time is within this are listed with it, older
/// ones with their year, as `ls -l` does.
const RECENT: chrono::TimeDelta = chrono::TimeDelta::days(180);

/// What the device is told of an ASCII transfer.
const ASCII_NOTE: &str = "ASCII: carried unchanged, but your side may change line ends, which damages an image: use TYPE I";

/// Why a conversation ends.
enum Halt {
    /// The device left, or does not take what is sent.
    Gone,
    /// It said QUIT, or was told already.
    Done,
    /// The server ends.
    Closing(&'static str),
    /// It has not logged in in time.
    NoLogin,
    /// It said nothing for too long.
    Idle,
    /// The server no longer answers its address: its session closed.
    NotAnswered,
    /// A command line past [`MAX_COMMAND_LINE`].
    TooLong,
    /// More than [`MAX_QUEUED`] commands during a transfer.
    TooMany,
}

/// Why a transfer ended before its time.
enum Broken {
    /// The device asked for it (`ABOR`).
    Aborted,
    /// It failed: the reply's code, and why.
    Failed(u16, String),
    /// The whole conversation ends.
    Halt(Halt),
}

type Step<T = ()> = Result<T, Halt>;

/// The commands the device sends, a line each.
struct Lines<R> {
    read: R,
    buffer: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    /// The next line, without its end. Safe to cancel.
    async fn next(&mut self) -> Step<Vec<u8>> {
        loop {
            let end = self.buffer.iter().position(|byte| *byte == b'\n');
            if end.unwrap_or(self.buffer.len()) > MAX_COMMAND_LINE {
                return Err(Halt::TooLong);
            }
            if let Some(end) = end {
                let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(without_telnet(&line));
            }
            let mut chunk = [0u8; 512];
            match self.read.read(&mut chunk).await {
                Ok(0) | Err(_) => return Err(Halt::Gone),
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
            }
        }
    }
}

/// `line` without the telnet signals some clients put before `ABOR` (IAC
/// IP, IAC DM). A byte 255 is in no UTF-8 text, so nothing else is lost.
fn without_telnet(line: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(line.len());
    let mut bytes = line.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != 0xff {
            plain.push(byte);
        } else {
            bytes.next_if(|signal| *signal >= 0xf0);
        }
    }
    plain
}

/// The server's end, once it comes; why. Safe to cancel.
async fn closing(closing: &mut watch::Receiver<Option<&'static str>>) -> Halt {
    let why = match closing.wait_for(Option::is_some).await {
        Ok(why) => *why,
        Err(_) => None,
    };
    Halt::Closing(why.unwrap_or("the server was stopped"))
}

/// What stops a transfer from outside it, once it comes: the server's end,
/// the device leaving or `ABOR`. Other commands wait in `queued`. Safe to
/// cancel.
async fn interrupted(
    lines: &mut Lines<impl AsyncRead + Unpin>,
    queued: &mut VecDeque<Vec<u8>>,
    ending: &mut watch::Receiver<Option<&'static str>>,
) -> Broken {
    loop {
        tokio::select! {
            halt = closing(ending) => return Broken::Halt(halt),
            line = lines.next() => match line {
                Ok(line) if line.trim_ascii().eq_ignore_ascii_case(b"ABOR") => {
                    return Broken::Aborted;
                }
                Ok(_) if queued.len() >= MAX_QUEUED => return Broken::Halt(Halt::TooMany),
                Ok(line) => queued.push_back(line),
                Err(halt) => return Broken::Halt(halt),
            }
        }
    }
}

/// Serves one connection until it ends or the server does.
pub(super) async fn connection(
    shared: Arc<Shared>,
    socket: TcpStream,
    peer: SocketAddr,
    place: Place,
) {
    let login_until = Instant::now() + shared.login_wait;
    let Ok(local) = socket.local_addr() else {
        return;
    };
    let _ = socket.set_nodelay(true);
    let (read, write) = socket.into_split();
    let ends = Ends::new(local, peer);
    let mut conversation =
        Conversation::new(shared, peer, ends, place.number, login_until, read, write);
    let Err(halt) = conversation.talk().await;
    conversation.end(halt).await;
}

struct Conversation<R, W> {
    shared: Arc<Shared>,
    peer: SocketAddr,
    ends: Ends,
    /// Its place's number at the door.
    number: u64,
    lines: Lines<R>,
    write: W,
    closing: watch::Receiver<Option<&'static str>>,
    /// Commands that came during a transfer.
    queued: VecDeque<Vec<u8>>,
    data: Data,
    /// The user name given, until a password is.
    user: Option<String>,
    logged_in: bool,
    login_until: Instant,
    attempts: usize,
    refusals_logged: u32,
    bounces_logged: u32,
    /// The type files are asked for in: ASCII until the device says `TYPE
    /// I`, as FTP has it. It changes nothing but what is said of it.
    ascii: bool,
    /// The folder the device is in, in the served folder's own terms.
    folder: String,
    /// `EPSV ALL` was given: no other way of a data connection is taken.
    extended_only: bool,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Conversation<R, W> {
    fn new(
        shared: Arc<Shared>,
        peer: SocketAddr,
        ends: Ends,
        number: u64,
        login_until: Instant,
        read: R,
        write: W,
    ) -> Self {
        Self {
            ends,
            closing: shared.closing.subscribe(),
            shared,
            peer,
            number,
            lines: Lines {
                read,
                buffer: Vec::new(),
            },
            write,
            queued: VecDeque::new(),
            data: Data::None,
            user: None,
            logged_in: false,
            login_until,
            attempts: 0,
            refusals_logged: 0,
            bounces_logged: 0,
            ascii: true,
            folder: "/".into(),
            extended_only: false,
        }
    }

    async fn talk(&mut self) -> Step<std::convert::Infallible> {
        // Neither the app nor its version named to a device.
        self.reply(220, "FTP server ready").await?;
        loop {
            let line = self.next_line().await?;
            self.command(line).await?;
        }
    }

    /// Says why the conversation ends, if the device still listens.
    async fn end(mut self, halt: Halt) {
        let text = match halt {
            Halt::Gone | Halt::Done => None,
            Halt::Closing(why) => Some(format!("421 {why}\r\n")),
            Halt::NoLogin => {
                self.shared.log.add(
                    self.peer,
                    FtpOperation::Login,
                    "",
                    FtpOutcome::Refused {
                        reason: format!(
                            "no login within {} seconds",
                            self.shared.login_wait.as_secs()
                        ),
                    },
                );
                Some("421 no login in time\r\n".to_string())
            }
            Halt::Idle => Some("421 no command for too long\r\n".to_string()),
            Halt::NotAnswered => {
                let reason = NO_LONGER_ANSWERED.into();
                let outcome = FtpOutcome::Refused { reason };
                self.shared
                    .log
                    .add(self.peer, FtpOperation::Other, "", outcome);
                Some("421 this address is no longer answered\r\n".to_string())
            }
            Halt::TooLong => Some("500 command line too long\r\n".to_string()),
            Halt::TooMany => Some("421 too many commands during a transfer\r\n".to_string()),
        };
        self.data = Data::None;
        let _ = tokio::time::timeout(GOODBYE_WAIT, async {
            if let Some(text) = text {
                self.write.write_all(text.as_bytes()).await?;
            }
            self.write.shutdown().await
        })
        .await;
    }

    /// `future`, unless the server ends first.
    async fn unless_closing<T>(&mut self, future: impl Future<Output = T>) -> Step<T> {
        tokio::select! {
            done = future => Ok(done),
            halt = closing(&mut self.closing) => Err(halt),
        }
    }

    async fn reply(&mut self, code: u16, text: &str) -> Step {
        self.reply_lines(format!("{code} {text}\r\n")).await
    }

    async fn reply_lines(&mut self, text: String) -> Step {
        let sent = tokio::select! {
            sent = tokio::time::timeout(REPLY_WAIT, self.write.write_all(text.as_bytes())) => sent,
            halt = closing(&mut self.closing) => return Err(halt),
        };
        match sent {
            Ok(Ok(())) => Ok(()),
            _ => Err(Halt::Gone),
        }
    }

    /// The device's next command, if its address is still answered.
    async fn next_line(&mut self) -> Step<Vec<u8>> {
        let line = self.wait_for_line().await?;
        if !self.shared.door.answers(self.ends.device.ip()) {
            return Err(Halt::NotAnswered);
        }
        Ok(line)
    }

    /// The next line. Meanwhile the device's passive port is kept, and its
    /// address looked at.
    async fn wait_for_line(&mut self) -> Step<Vec<u8>> {
        if let Some(line) = self.queued.pop_front() {
            return Ok(line);
        }
        let (until, late) = if self.logged_in {
            (Instant::now() + self.shared.idle_timeout, Halt::Idle)
        } else {
            (self.login_until, Halt::NoLogin)
        };
        tokio::select! {
            line = self.lines.next() => line,
            halt = closing(&mut self.closing) => Err(halt),
            _ = tokio::time::sleep_until(until) => Err(late),
            _ = self.shared.door.answers_no_longer(self.ends.device.ip()) => {
                Err(Halt::NotAnswered)
            }
            never = self.data.keep(&self.shared, &self.ends) => match never {},
        }
    }

    async fn command(&mut self, line: Vec<u8>) -> Step {
        let Ok(line) = String::from_utf8(line) else {
            return self.reply(501, "names are given in UTF-8").await;
        };
        let (verb, argument) = line.split_once(' ').unwrap_or((&line, ""));
        let verb = verb.to_ascii_uppercase();
        match verb.as_str() {
            "USER" => return self.user(argument).await,
            "PASS" => return self.password(argument).await,
            "QUIT" => {
                self.reply(221, "goodbye").await?;
                return Err(Halt::Done);
            }
            "NOOP" => return self.reply(200, "ok").await,
            "SYST" => return self.reply(215, "UNIX Type: L8").await,
            "FEAT" => {
                let features = "211-Features:\r\n EPRT\r\n EPSV\r\n SIZE\r\n UTF8\r\n211 End\r\n";
                return self.reply_lines(features.into()).await;
            }
            _ if !self.logged_in => return self.reply(530, "log in first").await,
            _ => {}
        }
        match verb.as_str() {
            "TYPE" => self.set_type(argument).await,
            "PASV" => self.passive().await,
            "EPSV" => self.extended_passive(argument).await,
            "PORT" => self.active("PORT", argument, parse_port(argument)).await,
            "EPRT" => self.active("EPRT", argument, parse_eprt(argument)).await,
            "PWD" => {
                let text = format!("\"{}\" is the folder", self.folder.replace('"', "\"\""));
                self.reply(257, &text).await
            }
            "CWD" => self.change_folder(argument).await,
            "SIZE" => self.size(argument).await,
            "RETR" => self.send_file(argument).await,
            "STOR" => self.take_file(argument).await,
            "LIST" => self.list(argument, false).await,
            "NLST" => self.list(argument, true).await,
            "ABOR" => {
                self.data = Data::None;
                self.reply(226, "nothing to abort").await
            }
            _ => {
                self.refused(
                    FtpOperation::Other,
                    &line,
                    "not served: files are only listed, fetched and sent".into(),
                );
                self.reply(502, "command not served").await
            }
        }
    }

    /// Logs a refusal, the first [`MAX_REFUSALS_LOGGED`] of the connection.
    fn refused(&mut self, operation: FtpOperation, what: &str, reason: String) {
        if let Some(reason) = up_to(&mut self.refusals_logged, MAX_REFUSALS_LOGGED, reason) {
            let outcome = FtpOutcome::Refused { reason };
            self.shared.log.add(self.peer, operation, what, outcome);
        }
    }

    /// Logs a data connection asked for elsewhere than to the device
    /// itself, the first [`MAX_BOUNCES_LOGGED`] of the connection.
    fn refused_elsewhere(&mut self, what: &str, reason: &str) {
        if let Some(reason) = up_to(&mut self.bounces_logged, MAX_BOUNCES_LOGGED, reason.into()) {
            let outcome = FtpOutcome::Refused { reason };
            self.shared
                .log
                .add(self.peer, FtpOperation::Other, what, outcome);
        }
    }

    async fn user(&mut self, name: &str) -> Step {
        if self.logged_in {
            return self.reply(503, "logged in already").await;
        }
        self.user = Some(name.to_string());
        // Said of any name: a wrong one is not told apart.
        self.reply(331, "password please").await
    }

    async fn password(&mut self, password: &str) -> Step {
        let Some(user) = self.user.take() else {
            return self.reply(503, "USER first").await;
        };
        let right = self.shared.login.matches(&user, password);
        let login = self
            .shared
            .door
            .login(self.number, self.ends.device.ip(), right);
        let outcome = match login {
            Ok(()) => {
                self.logged_in = true;
                Some(FtpOutcome::LoggedIn)
            }
            Err(told) => told.map(|reason| FtpOutcome::Refused { reason }),
        };
        if let Some(outcome) = outcome {
            self.shared
                .log
                .add(self.peer, FtpOperation::Login, &user, outcome);
        }
        if self.logged_in {
            return self.reply(230, "logged in").await;
        }
        self.attempts += 1;
        self.unless_closing(tokio::time::sleep(LOGIN_REJECTION_TIME))
            .await?;
        if self.attempts >= MAX_LOGIN_ATTEMPTS {
            self.reply(421, "wrong user name or password, too often")
                .await?;
            return Err(Halt::Done);
        }
        self.reply(530, "wrong user name or password").await
    }

    async fn set_type(&mut self, wanted: &str) -> Step {
        match wanted.trim().to_ascii_uppercase().as_str() {
            "I" => {
                self.ascii = false;
                self.reply(200, "binary").await
            }
            "A" | "A N" => {
                self.ascii = true;
                self.reply(200, ASCII_NOTE).await
            }
            _ => self.reply(504, "only TYPE I and TYPE A").await,
        }
    }

    /// Opens a passive port for the next transfer, closing the one before.
    /// `None`: refused, and the device told.
    async fn open_passive(&mut self) -> Step<Option<u16>> {
        self.data = Data::None;
        match Data::listen(&self.shared, &self.ends) {
            Ok((data, port)) => {
                self.data = data;
                Ok(Some(port))
            }
            Err(error) => {
                let reason = format!("no port could be opened for a data connection: {error}");
                self.refused(FtpOperation::Other, "PASV", reason);
                self.reply(425, "no port could be opened: try again")
                    .await?;
                Ok(None)
            }
        }
    }

    async fn passive(&mut self) -> Step {
        if self.extended_only {
            return self.reply(503, "EPSV ALL was given").await;
        }
        let std::net::IpAddr::V4(address) = self.ends.local.ip() else {
            return self.reply(425, "over IPv6 only EPSV works").await;
        };
        let Some(port) = self.open_passive().await? else {
            return Ok(());
        };
        let [a, b, c, d] = address.octets();
        let [high, low] = port.to_be_bytes();
        let text = format!("Entering Passive Mode ({a},{b},{c},{d},{high},{low})");
        self.reply(227, &text).await
    }

    async fn extended_passive(&mut self, protocol: &str) -> Step {
        let own = if self.ends.local.is_ipv4() { "1" } else { "2" };
        match protocol.trim() {
            all if all.eq_ignore_ascii_case("ALL") => {
                self.extended_only = true;
                return self.reply(200, "only EPSV from now on").await;
            }
            asked if !asked.is_empty() && asked != own => {
                let text = format!("network protocol not supported, use ({own})");
                return self.reply(522, &text).await;
            }
            _ => {}
        }
        let Some(port) = self.open_passive().await? else {
            return Ok(());
        };
        let text = format!("Entering Extended Passive Mode (|||{port}|)");
        self.reply(229, &text).await
    }

    /// `PORT` or `EPRT`: where the device waits for the next transfer.
    async fn active(
        &mut self,
        verb: &str,
        argument: &str,
        parsed: Result<(std::net::IpAddr, u16), Refused>,
    ) -> Step {
        if self.extended_only {
            return self.reply(503, "EPSV ALL was given").await;
        }
        self.data = Data::None;
        let given = match parsed {
            Ok((address, port)) => active_port(&self.ends, address, port).inspect_err(|refused| {
                // Not a mistake of the text: the FTP bounce attack, or a
                // device behind address translation.
                let what = format!("{verb} {argument}");
                self.refused_elsewhere(&what, refused.1);
            }),
            Err(refused) => Err(refused),
        };
        match given {
            Ok(port) => {
                self.data = Data::Active { port };
                self.reply(200, "ok").await
            }
            Err((code, text)) => self.reply(code, text).await,
        }
    }

    /// A path the device gave, from the folder it is in: in the served
    /// folder's own terms (`/` is the folder), and the name inside it
    /// (`None`: the folder itself).
    fn resolve(&self, path: &str) -> Result<(String, Option<String>), NameRefusal> {
        let real = if path.starts_with('/') {
            real_path(path)?
        } else {
            real_path(&format!("{}/{path}", self.folder))?
        };
        let name = inside(&real)?;
        Ok((real, name))
    }

    /// Logs why `path` was refused and tells the device.
    async fn refuse_name(
        &mut self,
        operation: FtpOperation,
        path: &str,
        refusal: NameRefusal,
    ) -> Step {
        let reason = refusal.reason();
        // A missing file only asked about is no news.
        if operation != FtpOperation::Other || refusal != NameRefusal::NotFound {
            self.refused(operation, path, reason.clone());
        }
        let code = match refusal {
            NameRefusal::NoSpace { .. } => 452,
            NameRefusal::Taken => 553,
            NameRefusal::Io(_) => 451,
            _ => 550,
        };
        self.reply(code, &reason).await
    }

    /// What `name` is, never following a link.
    async fn look(&self, name: Option<String>) -> Result<Look, NameRefusal> {
        let root = self.shared.root.clone();
        blocking("it could not be looked at", move || {
            names::look(&root, name.as_deref())
        })
        .await
    }

    async fn change_folder(&mut self, path: &str) -> Step {
        if path.is_empty() {
            return self.reply(501, "which folder?").await;
        }
        let found = match self.resolve(path) {
            Ok((real, name)) => self.look(name).await.map(|look| (real, look)),
            Err(refusal) => Err(refusal),
        };
        match found {
            Ok((real, look)) if look.folder => {
                self.folder = real;
                self.reply(250, "ok").await
            }
            Ok(_) => self.reply(550, "not a folder").await,
            Err(refusal) => self.refuse_name(FtpOperation::Other, path, refusal).await,
        }
    }

    async fn size(&mut self, path: &str) -> Step {
        let found = match self.resolve(path) {
            Ok((_, name)) => self.look(name).await,
            Err(refusal) => Err(refusal),
        };
        match found {
            Ok(look) if !look.folder => self.reply(213, &look.size.to_string()).await,
            Ok(_) => self.reply(550, "a folder, not a file").await,
            Err(refusal) => self.refuse_name(FtpOperation::Other, path, refusal).await,
        }
    }

    /// Opens the data connection the device prepared, once its command was
    /// found good and it was told `text`.
    async fn open_data(&mut self, text: &str) -> Result<TcpStream, Broken> {
        self.reply(150, text).await.map_err(Broken::Halt)?;
        tokio::select! {
            opened = self.data.open(&self.shared, &self.ends) => {
                opened.map_err(|reason| Broken::Failed(425, reason))
            }
            broken = interrupted(&mut self.lines, &mut self.queued, &mut self.closing) => {
                Err(broken)
            }
        }
    }

    /// Whether the device said how a data connection is made; if not, it
    /// is told.
    async fn data_prepared(&mut self) -> Step<bool> {
        if matches!(self.data, Data::None) {
            self.reply(425, "PASV, EPSV, PORT or EPRT first").await?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Sends `bytes`, given up if nothing goes for [`DATA_STALL`].
    async fn send(&mut self, data: &mut TcpStream, bytes: &[u8]) -> Result<(), Broken> {
        let sending = async {
            let mut left = bytes;
            while !left.is_empty() {
                match tokio::time::timeout(DATA_STALL, data.write(left)).await {
                    Ok(Ok(sent)) if sent > 0 => left = &left[sent..],
                    Ok(Err(error)) => {
                        return Err(Broken::Failed(
                            426,
                            format!("the data connection was lost: {error}"),
                        ))
                    }
                    Ok(Ok(_)) | Err(_) => {
                        return Err(Broken::Failed(426, "the device stopped taking data".into()))
                    }
                }
            }
            Ok(())
        };
        tokio::select! {
            sent = sending => sent,
            broken = interrupted(&mut self.lines, &mut self.queued, &mut self.closing) => {
                Err(broken)
            }
        }
    }

    /// Reads what the device sends next into `buffer`; 0: it is done, and
    /// did not give it up.
    async fn receive(&mut self, data: &mut TcpStream, buffer: &mut [u8]) -> Result<usize, Broken> {
        let received = tokio::select! {
            // First: when the device gave it up, the data's end is there too.
            biased;
            broken = interrupted(&mut self.lines, &mut self.queued, &mut self.closing) => {
                Err(broken)
            }
            received = tokio::time::timeout(DATA_STALL, data.read(buffer)) => match received {
                Ok(Ok(received)) => Ok(received),
                Ok(Err(error)) => Err(Broken::Failed(
                    426,
                    format!("the data connection was lost: {error}"),
                )),
                Err(_) => Err(Broken::Failed(426, "the device stopped sending".into())),
            },
        }?;
        if received == 0 {
            let given_up = interrupted(&mut self.lines, &mut self.queued, &mut self.closing);
            if let Ok(broken) = tokio::time::timeout(GIVEN_UP_WAIT, given_up).await {
                return Err(broken);
            }
        }
        Ok(received)
    }

    /// Tells the device a transfer did not complete; the log line `log`
    /// too, if it has one, after `bytes`.
    async fn broken(&mut self, log: Option<u64>, bytes: u64, broken: Broken) -> Step {
        let reason = match &broken {
            Broken::Aborted => "the device gave it up",
            Broken::Failed(_, reason) => reason,
            Broken::Halt(Halt::Closing(why)) => why,
            Broken::Halt(_) => "the connection ended before it was whole",
        };
        if let Some(log) = log {
            let reason = reason.to_string();
            self.shared
                .log
                .update(log, FtpOutcome::Failed { reason, bytes });
        }
        match broken {
            Broken::Aborted => {
                self.reply(426, "given up").await?;
                self.reply(226, "ABOR done").await
            }
            Broken::Failed(code, reason) => self.reply(code, &reason).await,
            Broken::Halt(halt) => Err(halt),
        }
    }

    async fn send_file(&mut self, path: &str) -> Step {
        const FETCH: FtpOperation = FtpOperation::Fetch;
        let (real, name) = match self.resolve(path) {
            Ok((real, Some(name))) => (real, name),
            Ok((_, None)) => return self.reply(550, "a folder, not a file").await,
            Err(refusal) => return self.refuse_name(FETCH, path, refusal).await,
        };
        let root = self.shared.root.clone();
        let opened = blocking("the file could not be opened", move || {
            names::open_for_reading(&root, &name)
        })
        .await;
        let (file, size) = match opened {
            Ok(opened) => opened,
            Err(refusal) => return self.refuse_name(FETCH, &real, refusal).await,
        };
        if !self.data_prepared().await? {
            return Ok(());
        }
        let ascii = self.ascii;
        let log = self.shared.log.add_transfer(self.peer, FETCH, &real, ascii);
        let mut sent = 0;
        match self.carry_out(file, size, log, &mut sent).await {
            Ok(()) => {
                self.shared
                    .log
                    .update(log, FtpOutcome::Sent { bytes: sent });
                self.reply(226, if ascii { ASCII_NOTE } else { "sent" })
                    .await
            }
            Err(broken) => self.broken(Some(log), sent, broken).await,
        }
    }

    /// Sends `file` whole, as it is on disk whatever the type.
    async fn carry_out(
        &mut self,
        mut file: File,
        size: u64,
        log: u64,
        sent: &mut u64,
    ) -> Result<(), Broken> {
        let mut data = self.open_data(&format!("sending {size} bytes")).await?;
        loop {
            let read = tokio::task::spawn_blocking(move || {
                let read = read_up_to(&mut file, BLOCK);
                (file, read)
            })
            .await;
            let block = match read {
                Ok((back, Ok(block))) => {
                    file = back;
                    block
                }
                Ok((_, Err(error))) => {
                    return Err(Broken::Failed(
                        451,
                        format!("the file could not be read: {error}"),
                    ))
                }
                Err(_) => {
                    return Err(Broken::Failed(451, "the file could not be read".into()));
                }
            };
            if block.is_empty() {
                break;
            }
            self.send(&mut data, &block).await?;
            *sent += block.len() as u64;
            self.shared
                .log
                .update(log, FtpOutcome::InProgress { bytes: *sent });
        }
        // The end of the file is the connection's.
        data.shutdown()
            .await
            .map_err(|error| Broken::Failed(426, format!("the data connection was lost: {error}")))
    }

    async fn take_file(&mut self, path: &str) -> Step {
        const UPLOAD: FtpOperation = FtpOperation::Upload;
        if !self.shared.allow_write {
            let reason = "this server takes no uploads";
            self.refused(UPLOAD, path, reason.into());
            return self.reply(550, reason).await;
        }
        let (real, name) = match self.resolve(path) {
            Ok((real, Some(name))) => (real, name),
            Ok((_, None)) => return self.reply(550, "a folder, not a file").await,
            Err(refusal) => return self.refuse_name(UPLOAD, path, refusal).await,
        };
        if !self.data_prepared().await? {
            return Ok(());
        }
        let Some(mut share) = self.shared.quota.take() else {
            let reason = format!(
                "the server took its {} uploads already",
                self.shared.quota.max_files
            );
            self.refused(UPLOAD, &real, reason.clone());
            return self.reply(452, &reason).await;
        };
        let root = self.shared.root.clone();
        let partials = self.shared.partials.clone();
        let needed = self
            .shared
            .max_upload
            .min(self.shared.quota.left())
            .saturating_add(FREE_SPACE_MARGIN);
        let begun = blocking("the file could not be created", move || {
            names::begin_upload(&root, &name, needed, &partials)
        })
        .await;
        let upload = match begun {
            Ok(upload) => upload,
            Err(refusal) => return self.refuse_name(UPLOAD, &real, refusal).await,
        };
        let ascii = self.ascii;
        let log = self
            .shared
            .log
            .add_transfer(self.peer, UPLOAD, &real, ascii);
        let mut received = 0;
        match self.carry_in(upload, &mut share, log, &mut received).await {
            Ok(saved_as) => {
                share.keep();
                let mut text = format!("saved as {saved_as}");
                if ascii {
                    text = format!("{text}. {ASCII_NOTE}");
                }
                self.shared.log.update(
                    log,
                    FtpOutcome::Received {
                        bytes: received,
                        saved_as,
                    },
                );
                self.reply(226, &text).await
            }
            Err(broken) => self.broken(Some(log), received, broken).await,
        }
    }

    /// Takes a file whole, as the device sends it whatever the type; the
    /// name it was saved as. An upload that fails is removed (by its
    /// drop).
    async fn carry_in(
        &mut self,
        mut upload: Upload,
        share: &mut Share,
        log: u64,
        received: &mut u64,
    ) -> Result<String, Broken> {
        let (most, total) = (self.shared.max_upload, self.shared.quota.max_bytes);
        let mut data = self.open_data("ready to take the file").await?;
        let mut buffer = vec![0u8; BLOCK];
        loop {
            let count = self.receive(&mut data, &mut buffer).await?;
            if count == 0 {
                break;
            }
            let length = count as u64;
            if *received + length > most {
                let reason = format!("too large: more than {most} bytes");
                return Err(Broken::Failed(552, reason));
            }
            if !share.grow(length) {
                let reason = format!("the server's total for uploads ({total} bytes) is reached");
                return Err(Broken::Failed(552, reason));
            }
            let written = tokio::task::spawn_blocking(move || {
                let written = upload.write(&buffer[..count]);
                (upload, buffer, written)
            })
            .await;
            match written {
                Ok((back, room, Ok(()))) => (upload, buffer) = (back, room),
                Ok((_, _, Err(error))) => {
                    let reason = format!("the file could not be written: {error}");
                    return Err(Broken::Failed(452, reason));
                }
                Err(_) => {
                    return Err(Broken::Failed(451, "the file could not be written".into()));
                }
            }
            *received += length;
            self.shared
                .log
                .update(log, FtpOutcome::InProgress { bytes: *received });
        }
        let root = self.shared.root.clone();
        blocking("the file could not be named", move || upload.finish(&root))
            .await
            .map_err(|refusal| Broken::Failed(451, refusal.reason()))
    }

    /// `LIST` (as `ls -l` shows it) or `NLST` (`names_only`: the files'
    /// names, as `RETR` takes them).
    async fn list(&mut self, argument: &str, names_only: bool) -> Step {
        const LIST: FtpOperation = FtpOperation::List;
        // `ls`'s options, which some clients send: they change nothing.
        let mut path = argument.trim_start();
        while path.starts_with('-') {
            path = path
                .split_once(' ')
                .map_or("", |(_, rest)| rest.trim_start());
        }
        let (real, name) = match self.resolve(path) {
            Ok(resolved) => resolved,
            Err(refusal) => return self.refuse_name(LIST, path, refusal).await,
        };
        let root = self.shared.root.clone();
        let listed = blocking("the folder could not be listed", move || {
            let look = names::look(&root, name.as_deref())?;
            if look.folder {
                let listing = names::list(&root, name.as_deref(), MAX_LISTED)?;
                return Ok((listing, true));
            }
            // A file: itself.
            let own = name.as_deref().unwrap_or_default();
            let own = own.rsplit('/').next().unwrap_or(own).to_string();
            let entries = vec![(own, look)];
            Ok((
                names::Listing {
                    entries,
                    cut: false,
                },
                false,
            ))
        })
        .await;
        let (listing, folder) = match listed {
            Ok(listed) => listed,
            Err(refusal) => return self.refuse_name(LIST, &real, refusal).await,
        };
        if !self.data_prepared().await? {
            return Ok(());
        }
        let now = Utc::now();
        let mut text = String::new();
        let mut entries = 0;
        for (name, look) in &listing.entries {
            if !names_only {
                text.push_str(&long_line(name, look, now));
            } else if look.folder {
                continue;
            } else if !folder {
                text.push_str(path);
            } else if path.is_empty() {
                text.push_str(name);
            } else {
                text.push_str(&format!("{}/{name}", path.trim_end_matches('/')));
            }
            text.push_str("\r\n");
            entries += 1;
        }
        let sent = match self.open_data("listing").await {
            Ok(mut data) => match self.send(&mut data, text.as_bytes()).await {
                Ok(()) => data.shutdown().await.map_err(|error| {
                    Broken::Failed(426, format!("the data connection was lost: {error}"))
                }),
                Err(broken) => Err(broken),
            },
            Err(broken) => Err(broken),
        };
        match sent {
            Ok(()) => {
                let cut = listing.cut;
                self.shared
                    .log
                    .add(self.peer, LIST, &real, FtpOutcome::Listed { entries, cut });
                self.reply(226, "listed").await
            }
            Err(broken) => {
                let log = self.shared.log.add_transfer(self.peer, LIST, &real, false);
                self.broken(Some(log), 0, broken).await
            }
        }
    }
}

/// `reason` as the log says it, for one more of what is logged `most`
/// times, `logged` so far; `None` past them. The last says so.
fn up_to(logged: &mut u32, most: u32, reason: String) -> Option<String> {
    if *logged >= most {
        return None;
    }
    *logged += 1;
    Some(if *logged == most {
        format!("{reason}; more of these from this connection are not logged")
    } else {
        reason
    })
}

/// Runs what touches the folder off the network's threads.
async fn blocking<T: Send + 'static>(
    failed: &'static str,
    work: impl FnOnce() -> Result<T, NameRefusal> + Send + 'static,
) -> Result<T, NameRefusal> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(NameRefusal::Io(failed.into())))
}

/// A line of `LIST`, as `ls -l` writes it (what clients read): kind,
/// modes, no owner, size, time (UTC) and name.
fn long_line(name: &str, look: &Look, now: DateTime<Utc>) -> String {
    let modes = if look.folder {
        "drwxr-xr-x"
    } else {
        "-rw-r--r--"
    };
    let modified = DateTime::<Utc>::from(look.modified.unwrap_or(SystemTime::UNIX_EPOCH));
    let age = now.signed_duration_since(modified);
    let format = if age < RECENT && age > -chrono::TimeDelta::days(1) {
        "%b %d %H:%M"
    } else {
        "%b %d  %Y"
    };
    format!(
        "{modes} 1 ftp ftp {:>12} {} {name}",
        look.size,
        modified.format(format)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_signals_before_abor_are_left_out() {
        assert_eq!(without_telnet(b"\xff\xf4\xff\xf2ABOR"), b"ABOR");
        // The last signal sent as urgent data, and taken out of the text.
        assert_eq!(without_telnet(b"\xff\xf4\xffABOR"), b"ABOR");
        assert_eq!(
            without_telnet("RETR é.cfg".as_bytes()),
            "RETR é.cfg".as_bytes()
        );
    }

    #[test]
    fn a_listing_reads_as_ls_writes_it() {
        let at = |text: &str| DateTime::parse_from_rfc3339(text).unwrap().to_utc();
        let now = at("2026-12-20T12:00:00Z");
        let look = |folder, size, modified: &str| Look {
            folder,
            size,
            modified: Some(at(modified).into()),
        };
        assert_eq!(
            long_line("ios.bin", &look(false, 1234, "2026-12-01T08:05:00Z"), now),
            "-rw-r--r-- 1 ftp ftp         1234 Dec 01 08:05 ios.bin"
        );
        assert_eq!(
            long_line("old", &look(true, 0, "2020-02-03T08:05:00Z"), now),
            "drwxr-xr-x 1 ftp ftp            0 Feb 03  2020 old"
        );
    }
}
