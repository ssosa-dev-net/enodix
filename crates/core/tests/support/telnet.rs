//! An in-process telnet server (RFC 854) with a scripted device behind it.
//!
//! It speaks real telnet on a loopback port: option negotiation (it asks
//! for the terminal type and the window size, and offers to echo and to
//! suppress go-ahead), subnegotiations, `IAC` escaping and the NVT
//! end-of-line conventions. Behind it is a device that logs in like a
//! router (`Username: `, `Password: `) and then runs a few commands:
//!
//! | line        | effect                                                   |
//! |-------------|----------------------------------------------------------|
//! | `size`      | prints the last window size the client sent (`80x24`)    |
//! | `term`      | prints the terminal type the client sent                 |
//! | `echo off`  | stops echoing (`WONT ECHO`), as a line-mode device       |
//! | `echo on`   | echoes again (`WILL ECHO`)                               |
//! | `breaks`    | prints how many `IAC BRK` it received                    |
//! | `latin1`    | prints `caf` and the byte `0xE9` (é in ISO 8859-1)       |
//! | `box`       | prints the CP437 bytes `0xC9 0xCD 0xBB` (╔═╗)            |
//! | `hex <x>`   | prints the bytes of `x` as received, in hex              |
//! | `binary`    | prints the bytes `A`, `0xFF`, `B` and a new line         |
//! | `flood`     | prints [`FLOOD_LINE`] without end until Ctrl+C           |
//! | `pause <ms>` | prints nothing for `<ms>` milliseconds, then the prompt |
//! | `terminal length 0` | prints nothing (paging off, for jobs, #134)      |
//! | `configure terminal` | once privileged, enters configuration mode, which `end` leaves (#513) |
//! | `install` | prints [`INSTALLING`], is busy for 4 s, then asks [`RELOAD_QUESTION`]; any line answers it (#513) |
//! | `write memory` | prints [`SAVED`] (#513)                               |
//! | `show running-config` | prints [`TELNET_CONFIG`] (for config backups, #134) |
//! | `rx`, `sx <n>`, `rb`, `sb <n>`, `rz`, `sz ...` | a file transfer program ([`super::transfer_programs`]) |
//! | `exit`      | closes the connection                                    |
//! | other       | prints [`UNKNOWN_COMMAND`] and the line as received      |
//!
//! As a console does, it can show a log message after its prompt, without
//! the prompt again ([`TestTelnetServer::log_after`], #513); every line it
//! takes in its shell, Enter alone too, is kept
//! ([`TestTelnetServer::lines`]).
//!
//! Ctrl+C prints [`INTERRUPTED`] and a new prompt, stopping a flood.
//! `DO TIMING-MARK` (the session's probe of a quiet link, #133) is answered
//! with `WILL TIMING-MARK` once everything before it has been taken, as
//! BSD telnetd and IOS do, and counted ([`TestTelnetServer::probes`]).
//! Output goes through a small bounded queue, so a client that stops
//! reading stops a flood once the TCP buffers fill, as on a real device.
//!
//! A transfer program's bytes go through the telnet layer as a strict
//! server's do (#136): unchanged in a direction the BINARY option (RFC 856)
//! is agreed for, else as an NVT's, seven bits wide, CR LF one Enter and
//! CR NUL a bare CR. What the server makes of the client's request for
//! BINARY is [`BinaryMode`].
//!
//! Login takes [`USERNAME`] and [`PASSWORD`]; anything else prints
//! [`LOGIN_INCORRECT`] and asks again. The password is never echoed. Each
//! attempt is kept ([`TestTelnetServer::logins`]), and the banner before
//! the first question can be given ([`TestTelnetServer::start_with_banner`]),
//! in pieces sent a moment apart, as a slow device writes it (#131).
//!
//! [`TestTelnetServer::start_tls`] serves the same device over TLS (#133),
//! with a certificate from [`super::tls`]; it counts the handshakes that
//! finished ([`TestTelnetServer::handshakes`]): a client that refused the
//! certificate never finishes one.

use enodix_core::session::{TelnetTarget, TerminalType, DEFAULT_CONNECT_TIMEOUT};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;

use super::modem::Seen;
use super::transfer_programs::{Program, Record, Relayed};
use super::zmodem::ZSeen;
use super::{CTRL_C, FLOOD_LINE, INTERRUPTED, PASSWORD, USERNAME};

pub const TELNET_PROMPT: &[u8] = b"test-telnet> ";
/// The prompt once `enable` was answered with [`ENABLE_SECRET`].
pub const TELNET_PRIVILEGED_PROMPT: &[u8] = b"test-telnet# ";
/// The prompt in configuration mode (#513).
pub const TELNET_CONFIG_PROMPT: &[u8] = b"test-telnet(config)# ";
/// What `write memory` prints (#513).
pub const SAVED: &str = "Building configuration...\r\n[OK]\r\n";
/// What `install` prints before it is busy (#513): its first line looks
/// like a prompt.
pub const INSTALLING: &str = "----->\r\nInstalling the image\r\n";
/// What `install` then asks (#513).
pub const RELOAD_QUESTION: &str = "Reload now? [Y/n] ";
/// The secret the device's `enable` asks for (#131).
pub const ENABLE_SECRET: &str = "staple battery";
/// What the device says to a wrong enable secret, before its prompt.
pub const ENABLE_DENIED: &[u8] = b"\r\n% Access denied\r\n";
pub const USERNAME_PROMPT: &[u8] = b"Username: ";
pub const PASSWORD_PROMPT: &[u8] = b"Password: ";
pub const BANNER: &[u8] = b"Test telnet device\r\n\r\n";
pub const LOGIN_INCORRECT: &[u8] = b"\r\n% Login invalid\r\n\r\n";
pub const UNKNOWN_COMMAND: &[u8] = b"% Unknown command: ";
/// What `show running-config` prints (#134), lines ending in CR LF.
pub const TELNET_CONFIG: &str =
    "hostname test-telnet\r\n!\r\ninterface Ethernet1\r\n description uplink\r\n!\r\nend\r\n";

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;
const TIMING_MARK: u8 = 6;
/// The telnet BREAK command (RFC 854).
const BRK: u8 = 243;
/// The telnet NOP command (RFC 854).
const NOP: u8 = 241;
const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

/// How the device echoes while the user logs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoMode {
    /// It offers to echo from the start (`WILL ECHO`) and echoes everything
    /// but the password, as most routers and Linux do.
    Remote,
    /// It leaves echoing to the client (no `WILL ECHO`) and offers to echo
    /// only while asking for the password, echoing nothing then, so the
    /// client stops its own echo: as old line-mode devices do.
    Line,
    /// Like [`Self::Remote`], but echoes the password and the enable secret
    /// too, as a badly behaved device does (#134).
    Careless,
}

/// What the server makes of `WILL BINARY` and `DO BINARY` (RFC 856).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BinaryMode {
    /// Agrees to both.
    #[default]
    Agrees,
    /// Refuses both.
    Refuses,
    /// Takes binary data, but refuses to send it.
    TakesOnly,
    /// Never answers.
    Silent,
    /// Agrees to both, and turns both off again by itself once it took
    /// this many bytes for a transfer program.
    WithdrawsAfter(usize),
}

/// The pause between the pieces of a banner given in pieces.
pub const BANNER_PAUSE: Duration = Duration::from_millis(60);

/// A login attempt: the username and password the device received.
pub type Login = (String, String);

/// What the device received for a password, a login's or `enable`'s.
pub type Secrets = Arc<Mutex<Vec<String>>>;

pub struct TestTelnetServer {
    port: u16,
    task: tokio::task::JoinHandle<()>,
    probes: Arc<AtomicUsize>,
    nops: Arc<AtomicUsize>,
    logins: Arc<Mutex<Vec<Login>>>,
    enables: Secrets,
    handshakes: Arc<AtomicUsize>,
    binary_mode: Arc<Mutex<BinaryMode>>,
    binary: Arc<Mutex<(bool, bool)>>,
    transfers: Arc<Record>,
    before_breaks: Arc<Mutex<Vec<String>>>,
    console: Arc<Console>,
}

impl TestTelnetServer {
    /// A server on a free loopback port that echoes from the start.
    pub async fn start() -> Self {
        Self::start_on(0, EchoMode::Remote).await
    }

    /// A server on a free loopback port whose device logs in as `mode` says.
    pub async fn start_with(mode: EchoMode) -> Self {
        Self::start_on(0, mode).await
    }

    /// A server whose device never asks for the window size or terminal
    /// type: it waits for the client to offer them (`WILL NAWS`, `WILL
    /// TTYPE`), as some devices do, and accepts the offers.
    pub async fn start_waiting_for_offers() -> Self {
        Self::start_listening(0, EchoMode::Remote, false).await
    }

    /// A server on the given loopback port (0 picks a free one).
    pub async fn start_on(port: u16, mode: EchoMode) -> Self {
        Self::start_listening(port, mode, true).await
    }

    /// A server whose device shows `banner` before its first question, in
    /// the pieces given, [`BANNER_PAUSE`] apart.
    pub async fn start_with_banner(mode: EchoMode, banner: &[&[u8]]) -> Self {
        let banner = banner.iter().map(|piece| piece.to_vec()).collect();
        Self::start_with_script(0, mode, true, banner).await
    }

    /// `asks`: the device asks for the window size and terminal type.
    async fn start_listening(port: u16, mode: EchoMode, asks: bool) -> Self {
        Self::start_with_script(port, mode, asks, vec![BANNER.to_vec()]).await
    }

    /// The device over TLS (#133) on a free loopback port, presenting what
    /// `tls` was made with ([`super::tls::Identity::acceptor`]).
    pub async fn start_tls(tls: TlsAcceptor) -> Self {
        Self::start_tls_on(0, tls).await
    }

    /// The same on the given loopback port (0 picks a free one).
    pub async fn start_tls_on(port: u16, tls: TlsAcceptor) -> Self {
        Self::start_serving(
            port,
            EchoMode::Remote,
            true,
            vec![BANNER.to_vec()],
            Some(tls),
        )
        .await
    }

    async fn start_with_script(
        port: u16,
        mode: EchoMode,
        asks: bool,
        banner: Vec<Vec<u8>>,
    ) -> Self {
        Self::start_serving(port, mode, asks, banner, None).await
    }

    async fn start_serving(
        port: u16,
        mode: EchoMode,
        asks: bool,
        banner: Vec<Vec<u8>>,
        tls: Option<TlsAcceptor>,
    ) -> Self {
        let listener = match super::take_closed_port(port) {
            Some(listener) => listener,
            None => TcpListener::bind(("127.0.0.1", port)).await.unwrap(),
        };
        let port = listener.local_addr().unwrap().port();
        let probes = Arc::<AtomicUsize>::default();
        let counted = probes.clone();
        let nops = Arc::<AtomicUsize>::default();
        let nopped = nops.clone();
        let logins = Arc::<Mutex<Vec<Login>>>::default();
        let tried = logins.clone();
        let enables = Secrets::default();
        let enabled = enables.clone();
        let banner = Arc::new(banner);
        let binary_mode = Arc::<Mutex<BinaryMode>>::default();
        let binary = Arc::<Mutex<(bool, bool)>>::default();
        let transfers = Arc::<Record>::default();
        let files = (binary_mode.clone(), binary.clone(), transfers.clone());
        let before_breaks = Arc::<Mutex<Vec<String>>>::default();
        let broken = before_breaks.clone();
        let console = Arc::<Console>::default();
        let logging = console.clone();
        let handshakes = Arc::<AtomicUsize>::default();
        let shaken = handshakes.clone();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                let counters = Counters {
                    probes: counted.clone(),
                    nops: nopped.clone(),
                    logins: tried.clone(),
                    enables: enabled.clone(),
                    binary_mode: files.0.clone(),
                    binary: files.1.clone(),
                    transfers: files.2.clone(),
                    before_breaks: broken.clone(),
                    console: logging.clone(),
                };
                let banner = banner.clone();
                match tls.clone() {
                    None => {
                        tokio::spawn(serve(socket, mode, asks, banner, counters));
                    }
                    Some(tls) => {
                        let shaken = shaken.clone();
                        tokio::spawn(async move {
                            // A client that refuses the certificate ends it.
                            if let Ok(stream) = tls.accept(socket).await {
                                shaken.fetch_add(1, Ordering::SeqCst);
                                serve(stream, mode, asks, banner, counters).await;
                            }
                        });
                    }
                }
            }
        });
        Self {
            port,
            task,
            probes,
            nops,
            logins,
            enables,
            handshakes,
            binary_mode,
            binary,
            transfers,
            before_breaks,
            console,
        }
    }

    /// From now on, [`LOG_DELAY`] after the prompt that follows `line` (the
    /// login: [`AFTER_LOGIN`]), the device shows `message` on a line of its
    /// own, and no prompt after it, as a console does without `logging
    /// synchronous`. As on IOS, no line end comes after the message either:
    /// a device that sends one has it in `message`.
    pub fn log_after(&self, line: &str, message: &str) {
        let mut logs = self.console.logs.lock().unwrap();
        logs.push((line.to_string(), message.to_string()));
    }

    /// The same, but `message` comes in one piece with the prompt.
    pub fn log_with(&self, line: &str, message: &str) {
        let mut logs = self.console.logs_at_once.lock().unwrap();
        logs.push((line.to_string(), message.to_string()));
    }

    /// Every line taken in the shell, on every connection, in order; Enter
    /// alone is an empty one.
    pub fn lines(&self) -> Vec<String> {
        self.console.lines.lock().unwrap().clone()
    }

    /// For each `IAC BRK`, on every connection, the last eight bytes of
    /// data the client sent before it: where in what it typed it stands.
    pub fn before_breaks(&self) -> Vec<String> {
        self.before_breaks.lock().unwrap().clone()
    }

    /// From now on, what the server makes of a request for BINARY.
    pub fn set_binary(&self, mode: BinaryMode) {
        *self.binary_mode.lock().unwrap() = mode;
    }

    /// Whether BINARY is on, on the last connection to change it: for what
    /// the client sends, and for what the server sends.
    pub fn binary(&self) -> (bool, bool) {
        *self.binary.lock().unwrap()
    }

    /// What each XMODEM or YMODEM program run in a shell saw, once it ended.
    pub fn modem_seen(&self) -> Vec<Seen> {
        self.transfers.modem()
    }

    /// What each ZMODEM program run in a shell saw, once it ended.
    pub fn zmodem_seen(&self) -> Vec<ZSeen> {
        self.transfers.zmodem()
    }

    /// How many TLS handshakes finished, over every connection (#133).
    pub fn handshakes(&self) -> usize {
        self.handshakes.load(Ordering::SeqCst)
    }

    /// Every login attempt, on every connection, in order.
    pub fn logins(&self) -> Vec<Login> {
        self.logins.lock().unwrap().clone()
    }

    /// Every answer to the `enable` command's password question, on every
    /// connection, in order.
    pub fn enables(&self) -> Vec<String> {
        self.enables.lock().unwrap().clone()
    }

    /// How many timing marks (`DO TIMING-MARK`) it has answered, on every
    /// connection.
    pub fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }

    /// How many `IAC NOP` it has received, on every connection.
    pub fn nops(&self) -> usize {
        self.nops.load(Ordering::SeqCst)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// A target for this server.
    pub fn target(&self) -> TelnetTarget {
        TelnetTarget {
            line: Default::default(),
            anti_idle: None,
            host: "127.0.0.1".into(),
            port: self.port,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            jump_hosts: Vec::new(),
            terminal_type: TerminalType::default(),
            tls: None,
            proxy: None,
        }
    }
}

impl Drop for TestTelnetServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Where the device's conversation has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Username,
    Password,
    Shell,
    /// `enable` asked for its secret.
    Enable,
}

/// The parser's position in the client's byte stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parse {
    Data,
    /// After a carriage return: a following LF or NUL belongs to it.
    Cr,
    Iac,
    Verb(u8),
    Sub,
    SubIac,
}

struct Device {
    output: mpsc::Sender<Vec<u8>>,
    parse: Parse,
    sub: Vec<u8>,
    stage: Stage,
    line: Vec<u8>,
    username: Vec<u8>,
    /// The device echoes what it receives (it said `WILL ECHO`).
    echoing: bool,
    cols: u16,
    rows: u16,
    terminal_type: String,
    /// How many `IAC BRK` came.
    breaks: usize,
    /// The data the client sent, and where in it each break came.
    heard: Vec<u8>,
    before_breaks: Arc<Mutex<Vec<String>>>,
    /// Set while a flood runs; dropping it stops the flood.
    flood: Option<tokio::sync::oneshot::Sender<()>>,
    mode: EchoMode,
    /// The device asked for the window size and terminal type itself;
    /// otherwise it accepts the client's offers.
    asks: bool,
    /// Timing marks answered.
    probes: Arc<AtomicUsize>,
    /// `IAC NOP` received.
    nops: Arc<AtomicUsize>,
    /// Login attempts.
    logins: Arc<Mutex<Vec<Login>>>,
    /// Answers to `enable`.
    enables: Secrets,
    /// `enable` was answered with [`ENABLE_SECRET`].
    privileged: bool,
    binary_mode: Arc<Mutex<BinaryMode>>,
    /// Whether the client's data is binary, and the server's.
    binary: Arc<Mutex<(bool, bool)>>,
    /// Held while data for the client is encoded and queued, so that BINARY
    /// never changes between the two; whether the server's data is binary.
    sends_binary: Arc<tokio::sync::Mutex<bool>>,
    transfers: Arc<Record>,
    /// The transfer program running.
    program: Option<Relayed>,
    /// What the client sent for it and is not handed on yet.
    for_program: Vec<u8>,
    /// How much it was given in all.
    given: usize,
    console: Arc<Console>,
    /// In configuration mode.
    configuring: bool,
    /// [`RELOAD_QUESTION`] waits for its answer.
    asked: bool,
}

/// How long after its prompt the device shows a log message (#513).
pub const LOG_DELAY: Duration = Duration::from_millis(30);
/// The login, for [`TestTelnetServer::log_after`].
pub const AFTER_LOGIN: &str = "(login)";

/// The log messages of a server's devices, and the lines they took.
#[derive(Default)]
struct Console {
    /// The line each message comes after, and the message.
    logs: Mutex<Vec<(String, String)>>,
    /// The same for those that come in one piece with the prompt.
    logs_at_once: Mutex<Vec<(String, String)>>,
    lines: Mutex<Vec<String>>,
}

/// What the server counts over its connections.
struct Counters {
    probes: Arc<AtomicUsize>,
    nops: Arc<AtomicUsize>,
    logins: Arc<Mutex<Vec<Login>>>,
    enables: Secrets,
    binary_mode: Arc<Mutex<BinaryMode>>,
    binary: Arc<Mutex<(bool, bool)>>,
    transfers: Arc<Record>,
    before_breaks: Arc<Mutex<Vec<String>>>,
    console: Arc<Console>,
}

async fn serve(
    socket: impl AsyncRead + AsyncWrite + Send + 'static,
    mode: EchoMode,
    asks: bool,
    banner: Arc<Vec<Vec<u8>>>,
    counters: Counters,
) {
    let Counters {
        probes,
        nops,
        logins,
        enables,
        binary_mode,
        binary,
        transfers,
        before_breaks,
        console,
    } = counters;
    // Agreed for each connection.
    *binary.lock().unwrap() = (false, false);
    let (mut reader, writer) = tokio::io::split(socket);
    // Bounded, so that a flood waits for the client like a real device.
    let (output, queued) = mpsc::channel(4);
    tokio::spawn(write_out(writer, queued));
    let mut device = Device {
        output,
        parse: Parse::Data,
        sub: Vec::new(),
        stage: Stage::Username,
        line: Vec::new(),
        username: Vec::new(),
        echoing: mode != EchoMode::Line,
        cols: 0,
        rows: 0,
        terminal_type: String::new(),
        breaks: 0,
        heard: Vec::new(),
        before_breaks,
        flood: None,
        mode,
        asks,
        probes,
        nops,
        logins,
        enables,
        privileged: false,
        binary_mode,
        binary,
        sends_binary: Arc::default(),
        transfers,
        program: None,
        for_program: Vec::new(),
        given: 0,
        console,
        configuring: false,
        asked: false,
    };
    let mut greeting = if asks {
        vec![IAC, DO, TTYPE, IAC, DO, NAWS]
    } else {
        Vec::new()
    };
    greeting.extend_from_slice(&[IAC, WILL, SGA]);
    if mode != EchoMode::Line {
        greeting.extend_from_slice(&[IAC, WILL, ECHO]);
    }
    // The first piece goes with the negotiation, the question with the
    // last piece.
    let mut pieces: Vec<Vec<u8>> = banner.iter().cloned().collect();
    if pieces.is_empty() {
        pieces.push(Vec::new());
    }
    pieces[0].splice(0..0, greeting);
    if let Some(last) = pieces.last_mut() {
        last.extend_from_slice(USERNAME_PROMPT);
    }
    for (at, piece) in pieces.into_iter().enumerate() {
        if at > 0 {
            tokio::time::sleep(BANNER_PAUSE).await;
        }
        if device.send(piece).await.is_err() {
            return;
        }
    }
    let mut buffer = vec![0; 4096];
    loop {
        let read = match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        for &byte in &buffer[..read] {
            match device.receive(byte).await {
                Ok(true) => {}
                // `exit`, or the client went away.
                Ok(false) | Err(()) => {
                    // What came for a program before that still reaches it.
                    let _ = device.hand_on().await;
                    return;
                }
            }
        }
        if device.hand_on().await.is_err() {
            return;
        }
    }
}

async fn write_out(mut writer: impl AsyncWrite + Unpin, mut queued: mpsc::Receiver<Vec<u8>>) {
    while let Some(bytes) = queued.recv().await {
        // Nothing to write is the end: the device cut the connection.
        if bytes.is_empty() {
            break;
        }
        if writer.write_all(&bytes).await.is_err() {
            return;
        }
    }
    let _ = writer.shutdown().await;
}

/// What a transfer program says, as a network virtual terminal's output:
/// seven bits wide, a CR not before a LF followed by a NUL.
fn as_nvt(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (at, &byte) in data.iter().enumerate() {
        out.push(byte & 0x7F);
        if byte & 0x7F == b'\r' && data.get(at + 1) != Some(&b'\n') {
            out.push(0);
        }
    }
    out
}

/// Doubles every `IAC` in data, as telnet requires.
fn escape(data: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(data.len());
    for &byte in data {
        escaped.push(byte);
        if byte == IAC {
            escaped.push(IAC);
        }
    }
    escaped
}

impl Device {
    async fn send(&self, bytes: Vec<u8>) -> Result<(), ()> {
        self.output.send(bytes).await.map_err(drop)
    }

    /// Takes one byte from the client; `false` once the connection should
    /// close.
    async fn receive(&mut self, byte: u8) -> Result<bool, ()> {
        if matches!(self.parse, Parse::Data | Parse::Cr) && byte != IAC {
            self.heard.push(byte);
        }
        match self.parse {
            Parse::Data => self.data(byte).await,
            Parse::Cr => {
                self.parse = Parse::Data;
                if byte == b'\n' || byte == 0 {
                    Ok(true)
                } else {
                    self.data(byte).await
                }
            }
            Parse::Iac => {
                self.parse = Parse::Data;
                match byte {
                    IAC if self.program.is_some() => {
                        self.program_byte(IAC);
                        return Ok(true);
                    }
                    IAC => return self.character(IAC).await,
                    BRK => {
                        self.breaks += 1;
                        let last = &self.heard[self.heard.len().saturating_sub(8)..];
                        self.before_breaks
                            .lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(last).into_owned());
                    }
                    NOP => {
                        self.nops.fetch_add(1, Ordering::SeqCst);
                    }
                    WILL | WONT | DO | DONT => self.parse = Parse::Verb(byte),
                    SB => {
                        self.sub.clear();
                        self.parse = Parse::Sub;
                    }
                    _ => {}
                }
                Ok(true)
            }
            Parse::Verb(verb) => {
                self.parse = Parse::Data;
                self.negotiate(verb, byte).await?;
                Ok(true)
            }
            Parse::Sub => {
                if byte == IAC {
                    self.parse = Parse::SubIac;
                } else {
                    self.sub.push(byte);
                }
                Ok(true)
            }
            Parse::SubIac => {
                if byte == IAC {
                    self.sub.push(IAC);
                    self.parse = Parse::Sub;
                } else {
                    self.parse = Parse::Data;
                    if byte == SE {
                        self.subnegotiation();
                    }
                }
                Ok(true)
            }
        }
    }

    /// A byte of data for the transfer program running.
    fn program_byte(&mut self, byte: u8) {
        let binary = self.binary.lock().unwrap().0;
        self.for_program
            .push(if binary { byte } else { byte & 0x7F });
    }

    /// Gives the transfer program what came for it.
    async fn hand_on(&mut self) -> Result<(), ()> {
        if self.for_program.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.for_program);
        let Some(program) = &self.program else {
            return Ok(());
        };
        program.write(&bytes);
        self.given += bytes.len();
        let mode = *self.binary_mode.lock().unwrap();
        if matches!(mode, BinaryMode::WithdrawsAfter(most) if self.given >= most)
            && self.binary() == (true, true)
        {
            self.set_client_binary(false);
            self.send(vec![IAC, DONT, BINARY]).await?;
            self.set_own_binary(false).await?;
        }
        Ok(())
    }

    fn binary(&self) -> (bool, bool) {
        *self.binary.lock().unwrap()
    }

    fn set_client_binary(&self, on: bool) {
        self.binary.lock().unwrap().0 = on;
    }

    /// Says `WILL` or `WONT BINARY`: what follows is so.
    async fn set_own_binary(&self, on: bool) -> Result<(), ()> {
        let mut sends = self.sends_binary.lock().await;
        *sends = on;
        self.binary.lock().unwrap().1 = on;
        self.send(vec![IAC, if on { WILL } else { WONT }, BINARY])
            .await
    }

    /// Runs `program`: what it says goes to the client, then the prompt (or
    /// the connection goes).
    fn start_program(&mut self, program: Program) {
        let cuts = program.cuts;
        let relayed = program.run(self.transfers.clone()).unwrap();
        let (mut said, done) = relayed.reader().unwrap();
        self.program = Some(relayed);
        self.given = 0;
        let output = self.output.clone();
        let sends_binary = self.sends_binary.clone();
        let prompt = self.prompt();
        tokio::spawn(async move {
            let mut buffer = vec![0; 8192];
            while let Ok(count) = said.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
                let binary = sends_binary.lock().await;
                let bytes = if *binary {
                    escape(&buffer[..count])
                } else {
                    as_nvt(&buffer[..count])
                };
                if output.send(bytes).await.is_err() {
                    break;
                }
            }
            done.store(true, Ordering::SeqCst);
            let _ = output
                .send(if cuts {
                    Vec::new()
                } else {
                    [b"\r\n", prompt].concat()
                })
                .await;
        });
    }

    async fn data(&mut self, byte: u8) -> Result<bool, ()> {
        if self.program.as_ref().is_some_and(Relayed::ended) {
            self.program = None;
        }
        match byte {
            IAC => {
                self.parse = Parse::Iac;
                Ok(true)
            }
            _ if self.program.is_some() => {
                if byte == b'\r' && !self.binary().0 {
                    self.parse = Parse::Cr;
                }
                self.program_byte(byte);
                Ok(true)
            }
            b'\r' => {
                self.parse = Parse::Cr;
                self.end_of_line().await
            }
            _ => self.character(byte).await,
        }
    }

    async fn negotiate(&mut self, verb: u8, option: u8) -> Result<(), ()> {
        match (verb, option) {
            (WILL, TTYPE) => {
                let mut ask = if self.asks {
                    Vec::new()
                } else {
                    vec![IAC, DO, TTYPE]
                };
                ask.extend_from_slice(&[IAC, SB, TTYPE, TTYPE_SEND, IAC, SE]);
                self.send(ask).await?;
            }
            (WILL, NAWS) if !self.asks => self.send(vec![IAC, DO, NAWS]).await?,
            // A timing mark: answered in order, after what came before.
            (DO, TIMING_MARK) => {
                self.send(vec![IAC, WILL, TIMING_MARK]).await?;
                self.probes.fetch_add(1, Ordering::SeqCst);
            }
            // The client refuses to let the device echo: it echoes itself.
            (DONT, ECHO) if self.echoing => {
                self.echoing = false;
                self.send(vec![IAC, WONT, ECHO]).await?;
            }
            (WILL | DO, BINARY) => {
                let mode = *self.binary_mode.lock().unwrap();
                match (verb, mode) {
                    (_, BinaryMode::Silent) => {}
                    (WILL, BinaryMode::Refuses) => self.send(vec![IAC, DONT, BINARY]).await?,
                    (WILL, _) => {
                        if !self.binary().0 {
                            self.set_client_binary(true);
                            self.send(vec![IAC, DO, BINARY]).await?;
                        }
                    }
                    (_, BinaryMode::Refuses | BinaryMode::TakesOnly) => {
                        self.send(vec![IAC, WONT, BINARY]).await?;
                    }
                    _ => {
                        if !self.binary().1 {
                            self.set_own_binary(true).await?;
                        }
                    }
                }
            }
            (WONT, BINARY) if self.binary().0 => {
                self.set_client_binary(false);
                self.send(vec![IAC, DONT, BINARY]).await?;
            }
            (DONT, BINARY) if self.binary().1 => self.set_own_binary(false).await?,
            // Acknowledgements, and options it does not care about.
            _ => {}
        }
        Ok(())
    }

    fn subnegotiation(&mut self) {
        match self.sub.as_slice() {
            [NAWS, cols_high, cols_low, rows_high, rows_low] => {
                self.cols = u16::from_be_bytes([*cols_high, *cols_low]);
                self.rows = u16::from_be_bytes([*rows_high, *rows_low]);
            }
            [TTYPE, TTYPE_IS, name @ ..] => {
                self.terminal_type = String::from_utf8_lossy(name).into_owned();
            }
            _ => {}
        }
    }

    async fn character(&mut self, byte: u8) -> Result<bool, ()> {
        if self.stage == Stage::Shell && byte == CTRL_C {
            self.line.clear();
            match self.flood.take() {
                // The flood prints the interrupt and prompt as it stops.
                Some(stop) => drop(stop),
                None => self.send([INTERRUPTED, TELNET_PROMPT].concat()).await?,
            }
            return Ok(true);
        }
        if self.flood.is_some() {
            // Input typed during a flood is ignored, like a busy device.
            return Ok(true);
        }
        self.line.push(byte);
        if self.echoing && (!self.secret() || self.mode == EchoMode::Careless) {
            self.send(escape(&[byte])).await?;
        }
        Ok(true)
    }

    async fn end_of_line(&mut self) -> Result<bool, ()> {
        if self.flood.is_some() {
            return Ok(true);
        }
        let line = std::mem::take(&mut self.line);
        if self.echoing && (!self.secret() || self.mode == EchoMode::Careless) {
            self.send(b"\r\n".to_vec()).await?;
        }
        match self.stage {
            Stage::Username => {
                self.username = line;
                self.stage = Stage::Password;
                let mut ask = Vec::new();
                if self.mode == EchoMode::Line {
                    // Takes the echo over so that the client stops its own.
                    ask.extend_from_slice(&[IAC, WILL, ECHO]);
                    self.echoing = true;
                }
                ask.extend_from_slice(PASSWORD_PROMPT);
                self.send(ask).await?;
            }
            Stage::Password => {
                let mut reply = Vec::new();
                if self.mode == EchoMode::Line {
                    reply.extend_from_slice(&[IAC, WONT, ECHO]);
                    self.echoing = false;
                }
                self.logins.lock().unwrap().push((
                    String::from_utf8_lossy(&self.username).into_owned(),
                    String::from_utf8_lossy(&line).into_owned(),
                ));
                let accepted = self.username == USERNAME.as_bytes() && line == PASSWORD.as_bytes();
                if accepted {
                    reply.extend_from_slice(b"\r\n");
                    reply.extend_from_slice(TELNET_PROMPT);
                    reply.extend_from_slice(&self.logged_at_once(AFTER_LOGIN));
                    self.stage = Stage::Shell;
                } else {
                    reply.extend_from_slice(LOGIN_INCORRECT);
                    reply.extend_from_slice(USERNAME_PROMPT);
                    self.stage = Stage::Username;
                }
                self.send(reply).await?;
                if accepted {
                    self.log(AFTER_LOGIN).await?;
                }
            }
            Stage::Enable => {
                let mut reply = Vec::new();
                if self.mode == EchoMode::Line {
                    reply.extend_from_slice(&[IAC, WONT, ECHO]);
                    self.echoing = false;
                }
                let secret = String::from_utf8_lossy(&line).into_owned();
                self.privileged = secret == ENABLE_SECRET;
                self.enables.lock().unwrap().push(secret);
                reply.extend_from_slice(if self.privileged {
                    b"\r\n"
                } else {
                    ENABLE_DENIED
                });
                reply.extend_from_slice(self.prompt());
                self.stage = Stage::Shell;
                self.send(reply).await?;
            }
            Stage::Shell if line == b"enable" && !self.privileged => {
                let mut ask = Vec::new();
                if self.mode == EchoMode::Line {
                    ask.extend_from_slice(&[IAC, WILL, ECHO]);
                    self.echoing = true;
                }
                ask.extend_from_slice(PASSWORD_PROMPT);
                self.stage = Stage::Enable;
                self.send(ask).await?;
            }
            Stage::Shell => return self.run(&line).await,
        }
        Ok(true)
    }

    /// Whether the device is reading a secret (not echoed).
    fn secret(&self) -> bool {
        matches!(self.stage, Stage::Password | Stage::Enable)
    }

    /// The prompt: privileged once `enable` was answered.
    fn prompt(&self) -> &'static [u8] {
        if self.configuring {
            TELNET_CONFIG_PROMPT
        } else if self.privileged {
            TELNET_PRIVILEGED_PROMPT
        } else {
            TELNET_PROMPT
        }
    }

    /// Shows the log messages that come after `line`.
    async fn log(&self, line: &str) -> Result<(), ()> {
        let logs: Vec<_> = self.console.logs.lock().unwrap().clone();
        for (_, message) in logs.iter().filter(|(after, _)| after == line) {
            tokio::time::sleep(LOG_DELAY).await;
            self.send(format!("\r\n{message}").into_bytes()).await?;
        }
        Ok(())
    }

    /// The log messages that come with the prompt after `line`.
    fn logged_at_once(&self, line: &str) -> Vec<u8> {
        let logs = self.console.logs_at_once.lock().unwrap();
        logs.iter()
            .filter(|(after, _)| after == line)
            .flat_map(|(_, message)| format!("\r\n{message}").into_bytes())
            .collect()
    }

    /// Runs a shell command; `false` closes the connection.
    async fn run(&mut self, line: &[u8]) -> Result<bool, ()> {
        let taken = String::from_utf8_lossy(line).into_owned();
        self.console.lines.lock().unwrap().push(taken.clone());
        if let Some(program) = Program::parse(&String::from_utf8_lossy(line)) {
            self.start_program(program);
            return Ok(true);
        }
        let mut reply = match line {
            _ if std::mem::take(&mut self.asked) => Vec::new(),
            b"install" => {
                self.send(INSTALLING.into()).await?;
                tokio::time::sleep(Duration::from_secs(4)).await;
                self.asked = true;
                self.send(RELOAD_QUESTION.into()).await?;
                return Ok(true);
            }
            b"size" => format!("{}x{}\r\n", self.cols, self.rows).into_bytes(),
            b"term" => format!("{}\r\n", self.terminal_type).into_bytes(),
            b"latin1" => b"caf\xe9\r\n".to_vec(),
            b"box" => b"\xc9\xcd\xbb\r\n".to_vec(),
            hex if hex.starts_with(b"hex ") => {
                let mut text: String = hex[4..].iter().map(|byte| format!("{byte:02x} ")).collect();
                text.push_str("\r\n");
                text.into_bytes()
            }
            b"breaks" => format!("{}\r\n", self.breaks).into_bytes(),
            b"echo off" => {
                self.echoing = false;
                vec![IAC, WONT, ECHO]
            }
            b"echo on" => {
                self.echoing = true;
                vec![IAC, WILL, ECHO]
            }
            b"binary" => escape(b"A\xffB\r\n"),
            b"flood" => {
                self.flood = Some(start_flood(self.output.clone()));
                return Ok(true);
            }
            pause if pause.starts_with(b"pause ") => {
                tokio::time::sleep(pause_of(&String::from_utf8_lossy(pause))).await;
                Vec::new()
            }
            b"terminal length 0" => Vec::new(),
            b"show running-config" => TELNET_CONFIG.as_bytes().to_vec(),
            b"configure terminal" if self.privileged => {
                self.configuring = true;
                Vec::new()
            }
            b"end" if self.configuring => {
                self.configuring = false;
                Vec::new()
            }
            b"write memory" => SAVED.as_bytes().to_vec(),
            b"exit" => return Ok(false),
            b"" => Vec::new(),
            other => escape(&[UNKNOWN_COMMAND, other, b"\r\n"].concat()),
        };
        reply.extend_from_slice(self.prompt());
        reply.extend_from_slice(&self.logged_at_once(&taken));
        self.send(reply).await?;
        self.log(&taken).await?;
        Ok(true)
    }
}

/// How long `pause <ms>` pauses.
pub fn pause_of(line: &str) -> Duration {
    let ms = line
        .trim()
        .strip_prefix("pause ")
        .and_then(|ms| ms.trim().parse().ok())
        .unwrap_or(0);
    Duration::from_millis(ms)
}

/// Sends [`FLOOD_LINE`] until the returned sender is dropped, then the
/// interrupt and a prompt.
fn start_flood(output: mpsc::Sender<Vec<u8>>) -> tokio::sync::oneshot::Sender<()> {
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let chunk = FLOOD_LINE.repeat(200);
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                sent = output.send(chunk.clone()) => if sent.is_err() { return },
            }
        }
        let _ = output.send([INTERRUPTED, TELNET_PROMPT].concat()).await;
    });
    stop
}
