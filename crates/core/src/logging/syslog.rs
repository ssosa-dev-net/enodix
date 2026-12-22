//! Session logs sent to a syslog server as they are written (#154): RFC 5424
//! messages over TLS (RFC 5425), TCP (octet counting, RFC 6587) or UDP
//! (RFC 5426).
//!
//! Each line of a log is a message, `<file>: <line>`, and so is each line of
//! the record ([`super::integrity`]) with its hash, so that the hash is
//! somewhere the log folder's writers cannot reach.
//!
//! What waits to be sent is held in memory up to [`WAITING_LIMIT`]; what
//! does not fit is counted, and a message says how much is missing. One
//! thread sends, and ends when there has been nothing to send for a while.
//! Syslog has no answer that says a message arrived: what was handed to a
//! connection that then breaks can be lost without anyone knowing, and a
//! batch sent again after a failure can arrive twice.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs, UdpSocket};
use std::str::FromStr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};

/// How much may wait to be sent, in bytes.
const WAITING_LIMIT: usize = 8 << 20;

/// How much is written to a connection at once, in messages.
const BATCH: usize = 256;

/// How long connecting, the TLS handshake or one write may take.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// The longest pause between two tries.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// How long a connection with nothing to send is kept.
const IDLE_LIMIT: Duration = Duration::from_secs(60);

/// The most text in one message: over UDP one that fits a datagram that is
/// not split on the way, else one every receiver has to take (RFC 5425).
const UDP_TEXT: usize = 1024;
const STREAM_TEXT: usize = 6000;

/// Facility local0, severity informational.
const PRIORITY: u8 = 16 * 8 + 6;

/// How messages get to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyslogTransport {
    Tls,
    Tcp,
    Udp,
}

/// A syslog server, written `tls://host:port`, `tcp://...` or `udp://...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyslogAddress {
    pub transport: SyslogTransport,
    pub host: String,
    pub port: u16,
}

impl SyslogAddress {
    /// What the user must know of the way the lines go, if it is not safe.
    pub fn warning(&self) -> Option<&'static str> {
        match self.transport {
            SyslogTransport::Tls => None,
            SyslogTransport::Tcp => Some(
                "TCP is not encrypted: anyone on the way can read and change what the devices show, secrets included",
            ),
            SyslogTransport::Udp => Some(
                "UDP is not encrypted, and lines can be lost with nobody told: anyone on the way can read and change what the devices show, secrets included",
            ),
        }
    }
}

impl FromStr for SyslogAddress {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || {
            format!(
                "{:?} is not a syslog server: write it as tls://host:6514, tcp://host:514 or udp://host:514",
                text.trim()
            )
        };
        let url = url::Url::parse(text.trim()).map_err(|_| wrong())?;
        let (transport, port) = match url.scheme() {
            "tls" => (SyslogTransport::Tls, 6514),
            "tcp" => (SyslogTransport::Tcp, 514),
            "udp" => (SyslogTransport::Udp, 514),
            _ => return Err(wrong()),
        };
        let host = url
            .host_str()
            .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
            .filter(|host| !host.is_empty())
            .ok_or_else(wrong)?;
        let bare = url.username().is_empty()
            && url.password().is_none()
            && matches!(url.path(), "" | "/")
            && url.query().is_none()
            && url.fragment().is_none();
        if !bare || url.port() == Some(0) {
            return Err(wrong());
        }
        Ok(Self {
            transport,
            host: host.to_owned(),
            port: url.port().unwrap_or(port),
        })
    }
}

impl fmt::Display for SyslogAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = match self.transport {
            SyslogTransport::Tls => "tls",
            SyslogTransport::Tcp => "tcp",
            SyslogTransport::Udp => "udp",
        };
        if self.host.contains(':') {
            write!(f, "{scheme}://[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// What a message is about: its MSGID.
#[derive(Debug, Clone, Copy)]
pub(super) enum About {
    /// A line of a log.
    Log,
    /// A line of the record.
    Record,
    /// Lines that are missing here.
    Lost,
}

/// Sends to one server at a time, the one last set.
#[derive(Default)]
pub(super) struct Sender {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    address: Option<SyslogAddress>,
    /// Changes with the address: what was taken from the queue before is
    /// not this one's.
    set: u64,
    queue: VecDeque<Vec<u8>>,
    bytes: usize,
    /// Lines that did not fit, not said to the server yet.
    lost: usize,
    /// And all of them since the server was set.
    lost_in_all: usize,
    running: bool,
    problem: Option<String>,
}

impl Sender {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set(&self, address: Option<SyslogAddress>) {
        let mut state = self.lock();
        if state.address == address {
            return;
        }
        *state = State {
            address,
            set: state.set + 1,
            running: state.running,
            ..State::default()
        };
        self.changed.notify_all();
    }

    pub(super) fn is_on(&self) -> bool {
        self.lock().address.is_some()
    }

    /// The server, what is wrong now, and how many lines were lost.
    pub(super) fn status(&self) -> Option<(SyslogAddress, Option<String>, usize)> {
        let state = self.lock();
        let address = state.address.clone()?;
        Some((address, state.problem.clone(), state.lost_in_all))
    }

    /// Queues `lines` (each with `before` in front), from the app `app`;
    /// never waits. `tell` is told once per outage why they do not arrive.
    pub(super) fn send<'a>(
        self: &Arc<Self>,
        about: About,
        app: &str,
        before: &str,
        lines: impl Iterator<Item = &'a str>,
        tell: impl Fn(&str, &str) + Send + 'static,
    ) {
        let now = chrono::Local::now();
        let mut state = self.lock();
        let Some(address) = state.address.clone() else {
            return;
        };
        let udp = address.transport == SyslogTransport::Udp;
        let most = if udp { UDP_TEXT } else { STREAM_TEXT };
        for line in lines {
            for part in parts(line, most) {
                let message = message(now, app, about, &format!("{before}{part}"), !udp);
                // Room for the message that says how many are missing, too.
                if state.bytes + message.len() + 512 > WAITING_LIMIT {
                    state.lost += 1;
                    state.lost_in_all += 1;
                    continue;
                }
                if state.lost > 0 {
                    let said = lost_message(now, app, state.lost, !udp);
                    state.lost = 0;
                    state.bytes += said.len();
                    state.queue.push_back(said);
                }
                state.bytes += message.len();
                state.queue.push_back(message);
            }
        }
        if state.running {
            self.changed.notify_all();
        } else if !state.queue.is_empty() {
            state.running = true;
            let sender = self.clone();
            let app = app.to_owned();
            let started = thread::Builder::new()
                .name("syslog".into())
                .spawn(move || sender.run(&app, tell));
            if let Err(error) = started {
                state.running = false;
                state.problem = Some(error.to_string());
            }
        }
    }

    /// Waits until everything is sent, at most until `deadline`.
    pub(super) fn wait(&self, deadline: Instant) -> bool {
        let mut state = self.lock();
        while !state.queue.is_empty() || state.lost > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self.pause(state, left);
        }
        true
    }

    fn pause<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    fn run(&self, app: &str, tell: impl Fn(&str, &str)) {
        let mut connection: Option<(u64, Connection)> = None;
        let mut pause = Duration::from_secs(1);
        let mut told = None;
        loop {
            let idle_since = Instant::now();
            let (address, set, batch) = {
                let mut state = self.lock();
                loop {
                    let idle = IDLE_LIMIT.saturating_sub(idle_since.elapsed());
                    let Some(address) = state.address.clone().filter(|_| !idle.is_zero()) else {
                        state.running = false;
                        self.changed.notify_all();
                        return;
                    };
                    if state.lost > 0 && state.queue.is_empty() {
                        // Nothing came after them that could say so.
                        let framed = address.transport != SyslogTransport::Udp;
                        let said = lost_message(chrono::Local::now(), app, state.lost, framed);
                        state.lost = 0;
                        state.bytes += said.len();
                        state.queue.push_back(said);
                    }
                    if !state.queue.is_empty() {
                        let batch: Vec<_> = state.queue.iter().take(BATCH).cloned().collect();
                        break (address, state.set, batch);
                    }
                    state = self.pause(state, idle);
                }
            };
            if connection.as_ref().is_some_and(|(of, _)| *of != set) {
                connection = None;
            }
            let sent = match &mut connection {
                Some((_, open)) => open.send(&batch),
                None => Connection::open(&address).and_then(|mut open| {
                    open.send(&batch)?;
                    connection = Some((set, open));
                    Ok(())
                }),
            };
            if sent.is_err() {
                // Before the lock: whatever closing it waits for, nobody
                // else does.
                connection = None;
            }
            let mut state = self.lock();
            if state.set != set {
                continue;
            }
            match sent {
                Ok(()) => {
                    for message in state.queue.drain(..batch.len()).collect::<Vec<_>>() {
                        state.bytes -= message.len();
                    }
                    state.problem = None;
                    told = None;
                    pause = Duration::from_secs(1);
                    self.changed.notify_all();
                }
                Err(error) => {
                    state.problem = Some(error.to_string());
                    if told != Some(set) {
                        told = Some(set);
                        tell(&address.to_string(), &error.to_string());
                    }
                    let until = Instant::now() + pause;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    while state.set == set {
                        let left = until.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        state = self.pause(state, left);
                    }
                }
            }
        }
    }
}

/// A message of RFC 5424, `framed` with its length for a stream.
fn message(
    at: chrono::DateTime<chrono::Local>,
    app: &str,
    about: About,
    text: &str,
    framed: bool,
) -> Vec<u8> {
    let id = match about {
        About::Log => "LOG",
        About::Record => "RECORD",
        About::Lost => "LOST",
    };
    let message = format!(
        "<{PRIORITY}>1 {} {} {} {} {id} - {text}",
        at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        header_name(&super::this_machine().computer, 255),
        header_name(app, 48),
        std::process::id(),
    );
    if framed {
        format!("{} {message}", message.len()).into_bytes()
    } else {
        message.into_bytes()
    }
}

fn lost_message(
    at: chrono::DateTime<chrono::Local>,
    app: &str,
    lost: usize,
    framed: bool,
) -> Vec<u8> {
    let text = format!("{lost} lines of session logs or their record were not sent: the server did not take them in time");
    message(at, app, About::Lost, &text, framed)
}

/// A name for a message's header: printable ASCII without spaces, at most
/// `most` characters, `-` for none.
fn header_name(name: &str, most: usize) -> String {
    let name: String = name
        .chars()
        .filter(char::is_ascii_graphic)
        .take(most)
        .collect();
    if name.is_empty() {
        "-".into()
    } else {
        name
    }
}

/// `line` in parts of at most `most` bytes, never inside a character; one
/// empty part for an empty line.
fn parts(line: &str, most: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = line;
    while rest.len() > most {
        let mut end = most;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (part, after) = rest.split_at(end);
        parts.push(part);
        rest = after;
    }
    parts.push(rest);
    parts
}

enum Connection {
    Udp(UdpSocket),
    Tcp(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Connection {
    fn open(address: &SyslogAddress) -> io::Result<Self> {
        let addresses: Vec<_> = (address.host.as_str(), address.port)
            .to_socket_addrs()?
            .collect();
        let mut failed = io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} has no address", address.host),
        );
        if address.transport == SyslogTransport::Udp {
            for to in addresses {
                let from = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
                match UdpSocket::bind(from).and_then(|socket| {
                    socket.connect(to)?;
                    Ok(socket)
                }) {
                    Ok(socket) => return Ok(Self::Udp(socket)),
                    Err(error) => failed = error,
                }
            }
            return Err(failed);
        }
        let mut connected = None;
        for to in addresses {
            match TcpStream::connect_timeout(&to, ANSWER_LIMIT) {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(error) => failed = error,
            }
        }
        let Some(mut stream) = connected else {
            return Err(failed);
        };
        stream.set_write_timeout(Some(ANSWER_LIMIT))?;
        stream.set_read_timeout(Some(ANSWER_LIMIT))?;
        stream.set_nodelay(true)?;
        if address.transport == SyslogTransport::Tcp {
            return Ok(Self::Tcp(stream));
        }
        let config = crate::session::system_tls_config().map_err(io::Error::other)?;
        let name = ServerName::try_from(address.host.clone()).map_err(io::Error::other)?;
        let mut tls = ClientConnection::new(config, name).map_err(io::Error::other)?;
        while tls.is_handshaking() {
            tls.complete_io(&mut stream)?;
        }
        Ok(Self::Tls(Box::new(StreamOwned::new(tls, stream))))
    }

    /// Sends `batch`; on an error the connection is cut, so that closing it
    /// does not wait for the server a second time.
    fn send(&mut self, batch: &[Vec<u8>]) -> io::Result<()> {
        let sent = self.write(batch);
        if sent.is_err() {
            let _ = match self {
                Self::Udp(_) => Ok(()),
                Self::Tcp(stream) => stream.shutdown(Shutdown::Both),
                Self::Tls(stream) => stream.sock.shutdown(Shutdown::Both),
            };
        }
        sent
    }

    fn write(&mut self, batch: &[Vec<u8>]) -> io::Result<()> {
        match self {
            Self::Udp(socket) => {
                for message in batch {
                    socket.send(message)?;
                }
                Ok(())
            }
            Self::Tcp(stream) => {
                still_open(stream, |stream| stream)?;
                stream.write_all(&batch.concat())
            }
            Self::Tls(stream) => {
                still_open(stream.as_mut(), |stream| &stream.sock)?;
                stream.write_all(&batch.concat())?;
                stream.flush()
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Self::Tls(stream) = self {
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
    }
}

/// Fails if the server closed the connection: a write to it would still
/// succeed, and be lost. A server sends nothing worth reading.
fn still_open<S: Read>(stream: &mut S, socket: impl Fn(&S) -> &TcpStream) -> io::Result<()> {
    socket(stream).set_nonblocking(true)?;
    let mut nothing = [0; 512];
    let read = loop {
        match stream.read(&mut nothing) {
            Ok(0) => break Err(io::ErrorKind::ConnectionReset.into()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    socket(stream).set_nonblocking(false)?;
    read
}
