//! Port forwarding over a terminal session's SSH connection (#21): local
//! forwards (`ssh -L`), dynamic ones, a SOCKS5 proxy (`ssh -D`), and remote
//! ones (`ssh -R`, #126).
//!
//! A host's forwards are set in the workspace ([`PortForward::parse`] reads
//! them) and given to its session in [`super::OpenOptions::forwards`]. Each
//! time the session connects, every forward listens on its address (the
//! loopback one unless the forward names another); every connection
//! accepted there is carried, through a `direct-tcpip` channel of the
//! session's own connection to the device (so through its jump hosts,
//! with nothing logged in again), to the forward's destination as the
//! device reaches it. A dynamic forward asks the program connecting
//! (a browser, `curl --socks5-hostname`) where to, as SOCKS5 does.
//!
//! A remote forward works the other way: the device is asked
//! (`tcpip-forward`) to listen on its side, and each connection it takes
//! there comes back as a `forwarded-tcpip` channel, carried to a service
//! this computer reaches (itself, by default). Only channels for a forward
//! this session requested are accepted; any other is refused. A forward
//! from a workspace, of any kind, listens or is requested only once the
//! user approved it on this computer (`remote_approval.rs`; local and
//! dynamic ones since #98).
//!
//! The same forwards open without a terminal too, on a connection of their
//! own ([`super::ForwardConnections`], #126), asked about the same way.
//!
//! The forwards end with the connection; [`super::SessionManager::stop_forward`]
//! ends one before. Every change is reported as
//! [`super::SessionEvent::Forwards`], and [`super::SessionManager::forwards`]
//! lists them.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet};

use super::ssh::DeviceConnection;
use super::unread::{Unread, UnreadLimits};
use crate::policy::{self, PortForwards};
use crate::tunnel::pump;

/// A port forward, as a host's settings define it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForward {
    /// Its name in the workspace (unique per host).
    pub name: String,
    /// The address it listens on: `127.0.0.1` unless it says otherwise.
    pub bind: IpAddr,
    /// The port it listens on; 0 takes any free one.
    pub port: u16,
    pub kind: ForwardKind,
}

/// Where a forward's connections go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardKind {
    /// To `host` and `port` as the device reaches them (`ssh -L`).
    Local { host: String, port: u16 },
    /// Wherever the program connecting asks, over SOCKS5 (`ssh -D`).
    Dynamic,
    /// The device listens (on the forward's address and port, on its side)
    /// and each connection it takes goes to `host` and `port` as this
    /// computer reaches them (`ssh -R`).
    Remote { host: String, port: u16 },
}

impl PortForward {
    /// Reads a forward as written in a settings file, as OpenSSH's options
    /// are: `L [bind:]port:host:hostport`, `D [bind:]port` or
    /// `R [bind:]port:[host:]hostport` (`-L`, `-D` and `-R` too, in either
    /// case). An IPv6 address is written in brackets; `*` binds every
    /// address, `localhost` the loopback one. For `R` the address and port
    /// are the device's, and the host left out is this computer
    /// (`127.0.0.1`). The error says what is wrong, for the workspace's
    /// problems.
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (kind, rest) = text
            .split_once(char::is_whitespace)
            .map(|(kind, rest)| (kind, rest.trim()))
            .unwrap_or((text, ""));
        let kind = kind.trim_start_matches('-').to_ascii_uppercase();
        let parts = split_colons(rest)?;
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let (bind, port, kind) = match (kind.as_str(), parts.as_slice()) {
            ("L", [port, host, to]) => (None, *port, local(host, to)?),
            ("L", [bind, port, host, to]) => (Some(*bind), *port, local(host, to)?),
            ("L", _) => {
                return Err(format!(
                    "`{text}` is not a local forward: write `L [address:]port:host:port`"
                ))
            }
            ("D", [port]) => (None, *port, ForwardKind::Dynamic),
            ("D", [bind, port]) => (Some(*bind), *port, ForwardKind::Dynamic),
            ("D", _) => {
                return Err(format!(
                    "`{text}` is not a dynamic forward: write `D [address:]port`"
                ))
            }
            ("R", [port, to]) => (None, *port, remote(LOOPBACK_TARGET, to)?),
            // `port:host:hostport`, or `address:port:hostport` when the
            // first is not a port.
            ("R", [port, host, to]) if port.parse::<u16>().is_ok() => {
                (None, *port, remote(host, to)?)
            }
            ("R", [bind, port, to]) => (Some(*bind), *port, remote(LOOPBACK_TARGET, to)?),
            ("R", [bind, port, host, to]) => (Some(*bind), *port, remote(host, to)?),
            ("R", _) => {
                return Err(format!(
                    "`{text}` is not a remote forward: write `R [address:]port:[host:]port`"
                ))
            }
            _ => {
                return Err(format!(
                    "`{text}` is not a forward: write `L [address:]port:host:port`, \
                     `D [address:]port` or `R [address:]port:[host:]port`"
                ))
            }
        };
        let bind = match bind {
            None | Some("") => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some("*") => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            Some(name) if name.eq_ignore_ascii_case("localhost") => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some(address) => address
                .parse()
                .map_err(|_| format!("`{address}` is not an address to listen on"))?,
        };
        let port = port
            .parse()
            .map_err(|_| format!("`{port}` is not a port to listen on (0 to 65535)"))?;
        Ok(Self {
            name: name.to_owned(),
            bind,
            port,
            kind,
        })
    }

    /// The forward as written, in the short form: the address is left out
    /// when it is the loopback one.
    pub fn spec(&self) -> String {
        let listen = match self.bind {
            IpAddr::V4(Ipv4Addr::LOCALHOST) => self.port.to_string(),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED) => format!("*:{}", self.port),
            IpAddr::V6(address) => format!("[{address}]:{}", self.port),
            address => format!("{address}:{}", self.port),
        };
        match &self.kind {
            ForwardKind::Local { host, port } => format!("L {listen}:{}:{port}", bracketed(host)),
            ForwardKind::Dynamic => format!("D {listen}"),
            ForwardKind::Remote { host, port } => {
                format!("R {listen}:{}:{port}", bracketed(host))
            }
        }
    }

    /// Whether it is a remote forward (the device listens).
    pub fn is_remote(&self) -> bool {
        matches!(self.kind, ForwardKind::Remote { .. })
    }

    /// Where it listens, in words for the user: the address (`*` for every
    /// one), without the port.
    pub fn listen_text(&self) -> String {
        match self.bind {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED) => "*".into(),
            address => address.to_string(),
        }
    }

    /// For a remote forward: the addresses its service is reached at,
    /// looked up once (within `timeout`) and then used for every
    /// connection, tried in the order the system gave them, so that a name
    /// cannot point somewhere else later than what the user approved; or
    /// why not, in words.
    pub(super) async fn resolve_target(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Vec<SocketAddr>, String> {
        let ForwardKind::Remote { host, port } = &self.kind else {
            return Err("not a remote forward".into());
        };
        let failed = |reason: String| format!("cannot look up {host}: {reason}");
        match tokio::time::timeout(timeout, tokio::net::lookup_host((host.as_str(), *port))).await {
            Ok(Ok(addresses)) => {
                let mut found: Vec<SocketAddr> = Vec::new();
                for address in addresses {
                    if !found.contains(&address) {
                        found.push(address);
                    }
                }
                if found.is_empty() {
                    Err(failed("it has no address".into()))
                } else {
                    Ok(found)
                }
            }
            Ok(Err(error)) => Err(failed(error.to_string())),
            Err(_) => Err(failed(format!(
                "no answer within {} s",
                timeout.as_secs_f64()
            ))),
        }
    }

    /// For a remote forward: the address the device is asked to listen on,
    /// as OpenSSH asks it: `localhost` for the loopback one, nothing for
    /// every address.
    pub(super) fn remote_bind_address(&self) -> String {
        match self.bind {
            IpAddr::V4(Ipv4Addr::LOCALHOST) => "localhost".into(),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED) => String::new(),
            address => address.to_string(),
        }
    }

    /// For a remote forward: whether `address`, as a device names the
    /// address a connection came in on, is the one this forward listens
    /// on.
    fn names_bind(&self, address: &str) -> bool {
        if address == self.remote_bind_address() {
            return true;
        }
        let address = address.trim_start_matches('[').trim_end_matches(']');
        match address.parse::<IpAddr>() {
            Ok(ip) => {
                ip == self.bind
                    || (ip.is_loopback() && self.bind.is_loopback())
                    || (ip.is_unspecified() && self.bind.is_unspecified())
            }
            Err(_) => address.eq_ignore_ascii_case("localhost") && self.bind.is_loopback(),
        }
    }
}

/// The service a remote forward reaches when its host is left out: this
/// computer.
const LOOPBACK_TARGET: &str = "127.0.0.1";

/// Whether `address` is this computer: a loopback address, the
/// unspecified one (which reaches it too), or one of its own addresses
/// (one a socket can be bound to here).
pub fn is_this_computer(address: IpAddr) -> bool {
    // `::ffff:127.0.0.1` is the loopback address too.
    let address = address.to_canonical();
    address.is_loopback()
        || address.is_unspecified()
        || std::net::UdpSocket::bind(SocketAddr::new(address, 0)).is_ok()
}

/// Whether `host` is written with only the characters of a host name or
/// an IP address: letters, digits, `.`, `-`, `_` and `:` (IPv6), all
/// ASCII, so that no look-alike or invisible character hides in it.
pub(super) fn plain_host(host: &str) -> bool {
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

impl fmt::Display for PortForward {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.spec())
    }
}

/// `host:port`, an IPv6 address in brackets.
pub(super) fn address_and_port(host: &str, port: u16) -> String {
    format!("{}:{port}", bracketed(host))
}

fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn local(host: &str, port: &str) -> Result<ForwardKind, String> {
    let (host, port) = target(host, port, "a local forward needs the host to reach")?;
    Ok(ForwardKind::Local { host, port })
}

fn remote(host: &str, port: &str) -> Result<ForwardKind, String> {
    let none = "a remote forward needs the host to reach, or none for this computer";
    let (host, port) = target(host, port, none)?;
    Ok(ForwardKind::Remote { host, port })
}

/// The host and port to reach, as written; `none` says that no host is.
fn target(host: &str, port: &str, none: &str) -> Result<(String, u16), String> {
    if host.is_empty() {
        return Err(none.into());
    }
    if !plain_host(host) {
        return Err(format!(
            "`{}` is not a host name or address: use letters, digits, `.`, `-` and `_`",
            host.escape_default()
        ));
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| format!("`{port}` is not a port to reach (1 to 65535)"))?;
    Ok((host.to_owned(), port))
}

/// `text` split at the colons outside brackets, the brackets taken off.
fn split_colons(text: &str) -> Result<Vec<String>, String> {
    let mut parts = vec![String::new()];
    let mut bracket = false;
    for c in text.chars() {
        match c {
            '[' if !bracket => bracket = true,
            ']' if bracket => bracket = false,
            ':' if !bracket => parts.push(String::new()),
            c if c.is_whitespace() => return Err(format!("`{text}` has a space in it")),
            c => parts.last_mut().expect("never empty").push(c),
        }
    }
    if bracket {
        return Err(format!("`{text}` has a `[` without its `]`"));
    }
    Ok(parts)
}

/// A forward of an open session, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardStatus {
    pub name: String,
    /// [`PortForward::spec`].
    pub spec: String,
    #[serde(flatten)]
    pub state: ForwardState,
    /// Why the last connection through it could not be carried (the device
    /// does not allow forwarding, the destination refused, ...), if one
    /// could not.
    pub last_failure: Option<String>,
    /// For a remote forward that listens: how many connections it carries
    /// now, at most [`REMOTE_CONNECTIONS_MAX`] (#349). For the other kinds
    /// too on a connection without a terminal
    /// ([`super::ForwardConnections`]), whose tab shows them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<usize>,
    /// Whether it is the user's own forward, kept on this computer rather
    /// than in the workspace (#126, [`super::OwnForwards`]).
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ForwardState {
    /// Programs connect to `address` at `port` (the one taken, for port 0).
    Listening { address: String, port: u16 },
    /// A remote forward the device was asked for and has not answered yet
    /// (#528). It listens, or fails, at the latest a connect timeout after
    /// it was asked for.
    Waiting,
    /// It could not listen (the port is taken, say), and why.
    Failed { reason: String },
    /// The user stopped it; on a connection without a terminal, also one
    /// the user chose not to open, or that is not open yet.
    Stopped,
}

impl ForwardStatus {
    /// Whether programs can connect to it now.
    pub fn is_listening(&self) -> bool {
        matches!(self.state, ForwardState::Listening { .. })
    }

    /// Whether it listens, or the device was asked to and has yet to answer:
    /// there is nothing to open.
    pub(super) fn is_opened(&self) -> bool {
        self.is_listening() || self.state == ForwardState::Waiting
    }
}

/// One forward and the task serving it.
struct Slot {
    forward: PortForward,
    status: ForwardStatus,
    task: Option<JoinHandle<()>>,
}

/// Where a connection's forwards are reported, all of them on each change.
pub(super) type Report = Box<dyn Fn(Vec<ForwardStatus>) + Send>;

/// The forwards of one connection of a session, shared by its transport
/// (which starts and ends them) and its manager (which lists and stops
/// them).
#[derive(Default)]
pub(super) struct Forwards {
    inner: Mutex<Inner>,
    /// Whether local and dynamic forwards count their connections too, and
    /// each forward is reported as it opens (a tab follows them, #126),
    /// not all of them once the last one has.
    counting: bool,
    /// What waits unread over all the connections its forwards carry
    /// ([`UnreadLimits::total`]).
    unread: Arc<AtomicUsize>,
}

/// What starting a connection's forwards needs besides the connection.
#[derive(Default)]
pub(super) struct Opening<'a> {
    /// Every forward, in the order listed.
    pub(super) forwards: &'a [PortForward],
    /// The names of those that are the user's own (#126).
    pub(super) own: &'a [String],
    /// The names of those listed as stopped, not opened (the user said so).
    pub(super) closed: &'a [String],
    /// Where each approved remote forward's connections go, by name, as
    /// looked up and approved before connecting, or why it could not be.
    pub(super) targets: &'a [(String, Target)],
}

/// Where a remote forward's connections go, or why that is not known.
pub(super) type Target = Result<Vec<SocketAddr>, String>;

#[derive(Default)]
struct Inner {
    slots: Vec<Slot>,
    /// Where changes are reported, from [`Forwards::list`] on.
    report: Option<Report>,
    /// They are being started, and neither listed nor reported until all
    /// were (never set if [`Forwards::counting`]).
    quiet: bool,
    /// The remote forwards requested of the device and not stopped: the
    /// only ones whose `forwarded-tcpip` channels are accepted.
    requested: Vec<Requested>,
    /// The connection they were requested on, to cancel one that stops.
    device: Option<DeviceConnection>,
}

impl Inner {
    /// The slot of the forward `name`.
    fn slot(&mut self, name: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.status.name == name)
    }
}

/// A remote forward the device was asked for.
struct Requested {
    forward: PortForward,
    /// The port the device listens on: the one asked for, or the one it
    /// picked for port 0. 0 until it said which, and until it is asked:
    /// no channel counts as this forward's before.
    port: u32,
    /// Where its channels go to be carried, each with its place among the
    /// [`REMOTE_CONNECTIONS_MAX`] it may carry at once.
    channels: mpsc::UnboundedSender<(Forwarded, OwnedSemaphorePermit)>,
    /// Its places for connections (#349).
    places: Arc<Semaphore>,
    /// Closed once the device has answered, or its time is over.
    answered: watch::Receiver<()>,
}

/// The most connections one remote forward carries at once (#349): each is
/// a task, a socket to its service and the device's bytes that wait for it
/// ([`remote_unread`]), and the device decides how many it opens. Further
/// channels are refused until one ends.
pub const REMOTE_CONNECTIONS_MAX: usize = 16;

/// How much of a remote forward's connection may wait unread: less than of
/// the others before one that is not read ends, as the device decides how
/// many there are and what they carry.
pub(super) fn remote_unread() -> UnreadLimits {
    UnreadLimits {
        limit: 8 * 1024 * 1024,
        ..UnreadLimits::default()
    }
}

/// A `forwarded-tcpip` channel the device opened, not yet answered.
pub(super) struct Forwarded {
    pub(super) channel: russh::Channel<russh::client::Msg>,
    pub(super) reply: russh::client::ChannelOpenHandle,
}

impl Forwards {
    /// Forwards of every kind counting the connections they carry, and
    /// each reported as it opens.
    pub(super) fn counting() -> Self {
        Self {
            inner: Mutex::default(),
            counting: true,
            unread: Arc::default(),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every forward, in the order they were given; none until all were
    /// started (from [`Self::list`] on, if [`Self::counting`]).
    pub(super) fn status(&self) -> Vec<ForwardStatus> {
        let inner = self.inner();
        if inner.report.is_none() || inner.quiet {
            return Vec::new();
        }
        inner.slots.iter().map(|s| s.status.clone()).collect()
    }

    /// Reports the forwards as they are now.
    fn report(inner: &Inner) {
        if let Some(report) = inner.report.as_ref().filter(|_| !inner.quiet) {
            report(inner.slots.iter().map(|s| s.status.clone()).collect());
        }
    }

    /// Takes the forwards of `opening`, none open yet, whose connections
    /// `device` will carry and whose changes go to `report`. Then
    /// [`Self::start`] opens them.
    pub(super) fn list(&self, opening: &Opening<'_>, device: DeviceConnection, report: Report) {
        let mut inner = self.inner();
        inner.device = Some(device);
        inner.report = Some(report);
        inner.quiet = !self.counting;
        inner.slots = opening
            .forwards
            .iter()
            .map(|forward| Slot {
                status: ForwardStatus {
                    name: forward.name.clone(),
                    spec: forward.spec(),
                    state: ForwardState::Stopped,
                    last_failure: None,
                    connections: None,
                    own: opening.own.contains(&forward.name),
                },
                forward: forward.clone(),
                task: None,
            })
            .collect();
    }

    /// Opens the forwards of `opening` (all but its `closed` ones), once
    /// [`Self::list`]ed; reports them all once, then on every change. If
    /// [`Self::counting`], each is reported as it opens. A remote one is
    /// requested only with its target's address; one whose lookup failed is
    /// reported failed.
    ///
    /// The local and dynamic ones come first and listen once this returns.
    /// The remote ones are only asked for by then, all at the same time (but
    /// see [`Self::request`]): each is [`ForwardState::Waiting`] until the
    /// device answers, which may take it a connect timeout and holds up
    /// nothing else (#528).
    ///
    /// Dropped halfway, what listens already is still this one's to end
    /// ([`Self::end`]).
    pub(super) async fn start(self: &Arc<Self>, opening: Opening<'_>) {
        let (remote, here): (Vec<_>, Vec<_>) = opening
            .forwards
            .iter()
            .filter(|forward| !opening.closed.contains(&forward.name))
            .partition(|forward| forward.is_remote());
        for forward in here.into_iter().chain(remote) {
            let target = opening
                .targets
                .iter()
                .find(|(name, _)| *name == forward.name)
                .map(|(_, target)| target.clone());
            self.open(&forward.name, target).await;
        }
        let mut inner = self.inner();
        if std::mem::take(&mut inner.quiet) {
            Self::report(&inner);
        }
    }

    /// Opens the forward `name`, unless it is open: a remote one with its
    /// `target`, looked up and approved just before, and none that was found
    /// just before not to open, as nobody was asked about that one. Its state
    /// says how it went, or that the device has yet to answer.
    pub(super) async fn open(self: &Arc<Self>, name: &str, target: Option<Target>) {
        let (forward, device) = {
            let inner = self.inner();
            let slot = inner.slots.iter().find(|s| s.status.name == name);
            match (slot, &inner.device) {
                (Some(slot), Some(device)) if slot.task.is_none() && !slot.status.is_opened() => {
                    (slot.forward.clone(), device.clone())
                }
                _ => return,
            }
        };
        let opened = match policy::in_force().port_forwards() {
            Err(forbidden) => Err(forbidden.to_string()),
            Ok(allowed) => match target {
                Some(Err(reason)) => Err(reason),
                Some(Ok(target)) if forward.is_remote() => {
                    return self.request(allowed, forward, target, device)
                }
                None if forward.is_remote() => Err("its service was not looked up".into()),
                _ => self.listen(allowed, forward, device).await,
            },
        };
        let mut inner = self.inner();
        match inner.slot(name) {
            Some(slot) => {
                slot.status.last_failure = None;
                match opened {
                    Ok((state, task)) => {
                        slot.status.state = state;
                        slot.status.connections = self.counting.then_some(0);
                        slot.task = Some(task);
                    }
                    Err(reason) => {
                        slot.status.state = ForwardState::Failed { reason };
                        slot.status.connections = None;
                    }
                }
                Self::report(&inner);
            }
            // The connection ended meanwhile.
            None => {
                if let Ok((_, task)) = opened {
                    task.abort();
                }
            }
        }
    }

    /// Listens on this computer for the local or dynamic forward `forward`:
    /// where, and the task that carries its connections, or why it cannot.
    async fn listen(
        self: &Arc<Self>,
        _allowed: PortForwards,
        forward: PortForward,
        device: DeviceConnection,
    ) -> Result<(ForwardState, JoinHandle<()>), String> {
        let at = SocketAddr::new(forward.bind, forward.port);
        let listener = TcpListener::bind(at)
            .await
            .map_err(|error| format!("cannot listen on {at}: {}", listen_failure(&error)))?;
        let local = listener.local_addr().unwrap_or(at);
        let state = ForwardState::Listening {
            address: local.ip().to_string(),
            port: local.port(),
        };
        let task = tokio::spawn(serve(
            listener,
            forward,
            device,
            Arc::downgrade(self),
            self.unread.clone(),
            self.counting,
        ));
        Ok((state, task))
    }

    /// Asks the device to listen for the remote forward `forward`, without
    /// waiting for its answer: the forward's task does, then carries its
    /// connections. Its channels are accepted from before it answers (one
    /// may come right after). If one asked for before is for the same port,
    /// the device is asked only once it has answered for that one: of two,
    /// the first listed gets the port, however the tasks run.
    fn request(
        self: &Arc<Self>,
        _allowed: PortForwards,
        forward: PortForward,
        target: Vec<SocketAddr>,
        device: DeviceConnection,
    ) {
        let (channels, carried) = mpsc::unbounded_channel();
        let mut inner = self.inner();
        let Some(at) = inner
            .slots
            .iter()
            .position(|s| s.status.name == forward.name)
        else {
            // The connection ended meanwhile.
            return;
        };
        let before = inner
            .requested
            .iter()
            .rfind(|r| r.forward.port != 0 && r.forward.port == forward.port)
            .map(|r| r.answered.clone());
        let (answer, answered) = watch::channel(());
        inner.requested.push(Requested {
            forward: forward.clone(),
            port: if before.is_some() {
                0
            } else {
                u32::from(forward.port)
            },
            channels,
            places: Arc::new(Semaphore::new(REMOTE_CONNECTIONS_MAX)),
            answered,
        });
        // Started with the lock held: it says how it went after this has
        // said that it waits.
        let task = tokio::spawn(request_and_serve(
            forward,
            device,
            (before, answer),
            carried,
            target,
            Arc::downgrade(self),
            self.unread.clone(),
        ));
        let slot = &mut inner.slots[at];
        slot.status.state = ForwardState::Waiting;
        slot.status.connections = None;
        slot.status.last_failure = None;
        slot.task = Some(task);
        Self::report(&inner);
    }

    /// The device is asked, or listens, on `port` for the remote forward
    /// `name`: the channels it opens for that port are the forward's.
    fn asked_for(&self, name: &str, port: u32) {
        let mut inner = self.inner();
        if let Some(requested) = inner.requested.iter_mut().find(|r| r.forward.name == name) {
            requested.port = port;
        }
    }

    /// The device listens for the remote forward `forward`, on `port`.
    fn granted(&self, forward: &PortForward, port: u32) {
        self.asked_for(&forward.name, port);
        let mut inner = self.inner();
        if let Some(slot) = inner.slot(&forward.name) {
            slot.status.state = ForwardState::Listening {
                address: forward.bind.to_string(),
                port: u16::try_from(port).unwrap_or(forward.port),
            };
            slot.status.connections = Some(0);
            Self::report(&inner);
        }
    }

    /// The device does not listen for the remote forward `forward`, and
    /// why: a channel it opens for it all the same is refused.
    fn not_granted(&self, forward: &PortForward, reason: &str) {
        self.inner()
            .requested
            .retain(|r| r.forward.name != forward.name);
        self.broke(
            &forward.name,
            format!(
                "the device would not listen on {} port {}: {reason}",
                forward.listen_text(),
                forward.port
            ),
        );
    }

    /// A `forwarded-tcpip` channel the device opened for a connection it
    /// took on `address` port `port`: given to the remote forward listening
    /// there, if this session requested one, it carries fewer than
    /// [`REMOTE_CONNECTIONS_MAX`] and the policy still allows it; else handed
    /// back with the reason to refuse it.
    pub(super) fn forwarded(
        &self,
        forwarded: Forwarded,
        address: &str,
        port: u32,
    ) -> Option<(Forwarded, russh::ChannelOpenFailure)> {
        let mut inner = self.inner();
        let Some(requested) = inner
            .requested
            .iter()
            .find(|r| r.port != 0 && r.port == port && r.forward.names_bind(address))
        else {
            return Some((
                forwarded,
                russh::ChannelOpenFailure::AdministrativelyProhibited,
            ));
        };
        if let Err(forbidden) = policy::in_force().port_forwards() {
            let name = requested.forward.name.clone();
            Self::note_failure(&mut inner, &name, forbidden.to_string());
            return Some((
                forwarded,
                russh::ChannelOpenFailure::AdministrativelyProhibited,
            ));
        }
        let Ok(place) = requested.places.clone().try_acquire_owned() else {
            let name = requested.forward.name.clone();
            let reason = format!(
                "the device opened more than {REMOTE_CONNECTIONS_MAX} connections at once: \
                 the others were refused"
            );
            Self::note_failure(&mut inner, &name, reason);
            // As many as it may carry already (#349).
            return Some((forwarded, russh::ChannelOpenFailure::ResourceShortage));
        };
        requested
            .channels
            .send((forwarded, place))
            .err()
            .map(|refused| {
                (
                    refused.0 .0,
                    russh::ChannelOpenFailure::AdministrativelyProhibited,
                )
            })
    }

    /// The forward `name` carries `open` connections now.
    fn carrying(&self, name: &str, open: usize) {
        let mut inner = self.inner();
        if let Some(slot) = inner.slot(name) {
            if slot.status.is_listening() && slot.status.connections != Some(open) {
                slot.status.connections = Some(open);
                Self::report(&inner);
            }
        }
    }

    /// Stops the forward `name`: it listens no more, and the connections it
    /// carries end. `false` if it has no such forward listening.
    pub(super) async fn stop(&self, name: &str) -> bool {
        let task = {
            let mut inner = self.inner();
            let Some(slot) = inner.slot(name).filter(|slot| slot.status.is_listening()) else {
                return false;
            };
            let task = match slot.task.take() {
                Some(task) => task,
                // Being stopped already.
                None => return false,
            };
            // A remote one takes no more channels from now on.
            let remote = inner
                .requested
                .iter()
                .position(|r| r.forward.name == name)
                .map(|at| inner.requested.remove(at));
            let device = inner.device.clone();
            (task, remote.zip(device))
        };
        let (task, remote) = task;
        // Its listener is closed once the task is gone, not when it is
        // only told to go: wait for that before saying it has stopped.
        closed(task).await;
        if let Some((requested, device)) = remote {
            // The device listens no more; if it does not answer, its
            // channels are refused all the same.
            device
                .cancel_tcpip_forward(&requested.forward.remote_bind_address(), requested.port)
                .await;
        }
        let mut inner = self.inner();
        if let Some(slot) = inner.slot(name) {
            slot.status.state = ForwardState::Stopped;
            slot.status.connections = None;
        }
        Self::report(&inner);
        true
    }

    /// Ends every forward (the connection has ended): none are left, and
    /// none listens any more once this returns.
    pub(super) async fn end(&self) {
        let tasks: Vec<JoinHandle<()>> = {
            let mut inner = self.inner();
            inner.requested.clear();
            inner.device = None;
            if inner.slots.is_empty() {
                return;
            }
            inner
                .slots
                .iter_mut()
                .filter_map(|s| s.task.take())
                .collect()
        };
        for task in tasks {
            closed(task).await;
        }
        let mut inner = self.inner();
        inner.slots.clear();
        Self::report(&inner);
        inner.report = None;
    }

    /// The forward `name` does not listen, or no more, and why: its task
    /// ends.
    fn broke(&self, name: &str, reason: String) {
        let mut inner = self.inner();
        if let Some(slot) = inner.slot(name) {
            slot.task = None;
            slot.status.connections = None;
            slot.status.state = ForwardState::Failed { reason };
            Self::report(&inner);
        }
    }

    /// A connection through `name` could not be carried, and why.
    fn failed(&self, name: &str, reason: String) {
        Self::note_failure(&mut self.inner(), name, reason);
    }

    /// Notes why a connection through `name` failed; reported only when
    /// the reason changes, so a device failing thousands of connections
    /// the same way sends one change, not thousands.
    fn note_failure(inner: &mut Inner, name: &str, reason: String) {
        if let Some(slot) = inner.slot(name) {
            if slot.status.last_failure.as_deref() != Some(reason.as_str()) {
                slot.status.last_failure = Some(reason);
                Self::report(inner);
            }
        }
    }
}

impl Drop for Forwards {
    fn drop(&mut self) {
        for slot in &mut self.inner().slots {
            if let Some(task) = slot.task.take() {
                task.abort();
            }
        }
    }
}

/// Aborts a forward's task and waits until it is dropped with its listener:
/// a task told to abort keeps it until the runtime next polls it, and the
/// system meanwhile accepts connections on its port. The connections it
/// carried are told to end, which they do by themselves ([`pump`]).
async fn closed(task: JoinHandle<()>) {
    task.abort();
    let _ = task.await;
}

/// The words for a listener that could not be bound.
fn listen_failure(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::AddrInUse => "the port is already in use".into(),
        std::io::ErrorKind::AddrNotAvailable => "this computer has no such address".into(),
        std::io::ErrorKind::PermissionDenied => "the system does not allow it".into(),
        _ => error.to_string(),
    }
}

/// How long a SOCKS client has to say where it goes, once connected: one
/// that says nothing is closed then, rather than held as long as the
/// session (#21 review).
pub const SOCKS_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How many accepts in a row may fail (100 ms apart) before a forward
/// counts as broken: out of sockets for a moment is retried, a listener
/// that stays broken is reported.
const ACCEPT_FAILURES: u32 = 50;

/// The most connections one local or dynamic forward carries at once: far
/// more than a browser opens, and other users of this computer can connect
/// too. Further ones are closed until one ends.
const CONNECTIONS_MAX: usize = 512;

/// Whether `carried`, without the connections that ended, holds `most`.
pub(crate) fn is_full(carried: &mut JoinSet<()>, most: usize) -> bool {
    while carried.try_join_next().is_some() {}
    carried.len() >= most
}

/// Accepts connections to one forward until aborted; aborting it ends the
/// connections it carries too. How many it carries is reported if
/// `counting`.
async fn serve(
    listener: TcpListener,
    forward: PortForward,
    device: DeviceConnection,
    forwards: std::sync::Weak<Forwards>,
    unread: Arc<AtomicUsize>,
    counting: bool,
) {
    let forward = Arc::new(forward);
    let mut carried = JoinSet::new();
    let mut failures = 0;
    let mut count = CountDue::default();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, from)) => {
                    failures = 0;
                    if is_full(&mut carried, CONNECTIONS_MAX) {
                        if let Some(forwards) = forwards.upgrade() {
                            forwards.failed(
                                &forward.name,
                                format!("it carries {CONNECTIONS_MAX} connections already"),
                            );
                        }
                        continue;
                    }
                    let forward = forward.clone();
                    let device = device.clone();
                    let forwards = forwards.clone();
                    let unread = Unread::new(UnreadLimits::default(), unread.clone());
                    carried.spawn(async move {
                        if let Err(reason) = carry(socket, from, &forward, &device, unread).await {
                            if let Some(forwards) = forwards.upgrade() {
                                forwards.failed(&forward.name, reason);
                            }
                        }
                    });
                    count.changed(counting);
                }
                // Out of sockets, say: try again shortly, a while.
                Err(error) => {
                    failures += 1;
                    if failures >= ACCEPT_FAILURES {
                        if let Some(forwards) = forwards.upgrade() {
                            forwards.broke(
                                &forward.name,
                                format!("it stopped accepting connections: {error}"),
                            );
                        }
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
            Some(_) = carried.join_next(), if !carried.is_empty() => count.changed(counting),
            () = count.due(), if count.is_due() => {
                count = CountDue::default();
                if let Some(forwards) = forwards.upgrade() {
                    forwards.carrying(&forward.name, carried.len());
                }
            }
        }
    }
}

/// Carries one accepted connection to where its forward goes.
async fn carry(
    mut socket: TcpStream,
    from: SocketAddr,
    forward: &PortForward,
    device: &DeviceConnection,
    unread: Unread,
) -> Result<(), String> {
    // A forward that is open stays so, but carries no more (#176).
    if let Err(forbidden) = policy::in_force().port_forwards() {
        return Err(forbidden.to_string());
    }
    let channel = match &forward.kind {
        ForwardKind::Local { host, port } => device
            .direct_tcpip(host, *port, from)
            .await
            .map_err(|refusal| refusal.reason)?,
        // Never listened for here: the device listens for those.
        ForwardKind::Remote { .. } => return Ok(()),
        ForwardKind::Dynamic => {
            let asked =
                tokio::time::timeout(SOCKS_HANDSHAKE_TIMEOUT, socks_request(&mut socket)).await;
            let (host, port) = match asked {
                // Silent too long: closed.
                Err(_) => return Ok(()),
                Ok(Ok(asked)) => asked,
                // Not SOCKS5, or not a connection: nothing to report but
                // to the program.
                Ok(Err(Some(reply))) => {
                    let _ = socket.write_all(&socks_reply(reply)).await;
                    return Ok(());
                }
                Ok(Err(None)) => return Ok(()),
            };
            match device.direct_tcpip(&host, port, from).await {
                Ok(channel) => {
                    if socket
                        .write_all(&socks_reply(SOCKS_SUCCEEDED))
                        .await
                        .is_err()
                    {
                        // The program went away meanwhile.
                        return Ok(());
                    }
                    channel
                }
                Err(refusal) => {
                    let _ = socket.write_all(&socks_reply(refusal.socks_reply)).await;
                    return Err(refusal.reason);
                }
            }
        }
    };
    pump(socket, channel.take(), unread).await
}

/// Asks `device` to listen for the remote forward `forward`, says how that
/// went, and carries the connections it takes there ([`serve_remote`]). If
/// the connection to the device is lost first, says nothing: every forward
/// ends with it.
///
/// It asks once the forward `before` it for the same port, if there is one,
/// has its answer, and drops `answer` when it has its own.
async fn request_and_serve(
    forward: PortForward,
    device: DeviceConnection,
    (before, answer): (Option<watch::Receiver<()>>, watch::Sender<()>),
    channels: mpsc::UnboundedReceiver<(Forwarded, OwnedSemaphorePermit)>,
    target: Vec<SocketAddr>,
    forwards: std::sync::Weak<Forwards>,
    unread: Arc<AtomicUsize>,
) {
    if let Some(mut before) = before {
        // Nothing is ever sent: this ends when its sender is dropped.
        let _ = before.changed().await;
        match forwards.upgrade() {
            Some(forwards) => forwards.asked_for(&forward.name, u32::from(forward.port)),
            None => return,
        }
    }
    let given = device
        .tcpip_forward(&forward.remote_bind_address(), u32::from(forward.port))
        .await;
    {
        let Some(forwards) = forwards.upgrade() else {
            return;
        };
        match given {
            Ok(given) if forward.port == 0 => forwards.granted(&forward, given),
            Ok(_) => forwards.granted(&forward, u32::from(forward.port)),
            Err(NotGranted::ConnectionLost) => return,
            Err(NotGranted::Because(reason)) => return forwards.not_granted(&forward, &reason),
        }
    }
    // Only once it is noted what became of this one.
    drop(answer);
    let timeout = device.timeout();
    serve_remote(channels, forward.name, target, timeout, forwards, unread).await;
}

/// Carries the connections a remote forward's device takes, each to
/// `target` (the address approved, never looked up again), until aborted;
/// aborting it ends the connections it carries too.
async fn serve_remote(
    mut channels: mpsc::UnboundedReceiver<(Forwarded, OwnedSemaphorePermit)>,
    name: String,
    target: Vec<SocketAddr>,
    timeout: std::time::Duration,
    forwards: std::sync::Weak<Forwards>,
    unread: Arc<AtomicUsize>,
) {
    let mut carried = JoinSet::new();
    let mut count = CountDue::default();
    loop {
        tokio::select! {
            next = channels.recv() => {
                // Its place goes with the connection, freed when it ends.
                let Some((forwarded, place)) = next else { return };
                let (name, target, forwards) = (name.clone(), target.clone(), forwards.clone());
                let unread = Unread::new(remote_unread(), unread.clone());
                carried.spawn(async move {
                    let _place = place;
                    if let Err(reason) = carry_back(forwarded, &target, timeout, unread).await {
                        if let Some(forwards) = forwards.upgrade() {
                            forwards.failed(&name, reason);
                        }
                    }
                });
                count.changed(true);
            }
            Some(_) = carried.join_next(), if !carried.is_empty() => count.changed(true),
            () = count.due(), if count.is_due() => {
                count = CountDue::default();
                if let Some(forwards) = forwards.upgrade() {
                    forwards.carrying(&name, carried.len());
                }
            }
        }
    }
}

/// How often at most a forward's count of connections is reported.
const COUNT_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// When a forward's count of connections is next reported: at most every
/// [`COUNT_EVERY`], the latest then, so that connections opening and ending
/// fast send a few reports a second, not two per connection.
#[derive(Default)]
struct CountDue(Option<tokio::time::Instant>);

impl CountDue {
    /// The count changed (counted at all if `counting`).
    fn changed(&mut self, counting: bool) {
        if counting {
            self.0
                .get_or_insert_with(|| tokio::time::Instant::now() + COUNT_EVERY);
        }
    }

    fn is_due(&self) -> bool {
        self.0.is_some()
    }

    /// Returns when it is due (at once if nothing changed).
    fn due(&self) -> tokio::time::Sleep {
        tokio::time::sleep_until(self.0.unwrap_or_else(tokio::time::Instant::now))
    }
}

/// Connects to `target` for one connection the device took, then carries
/// it; the device's channel is refused if that fails.
async fn carry_back(
    forwarded: Forwarded,
    target: &[SocketAddr],
    timeout: std::time::Duration,
    unread: Unread,
) -> Result<(), String> {
    let Forwarded { channel, reply } = forwarded;
    let failed = |reason: String| {
        let addresses: Vec<String> = target.iter().map(ToString::to_string).collect();
        format!(
            "this computer could not reach {} ({reason})",
            addresses.join(", ")
        )
    };
    let socket = match tokio::time::timeout(timeout, TcpStream::connect(target)).await {
        Ok(Ok(socket)) => socket,
        Ok(Err(error)) => {
            reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Err(failed(connect_failure(&error)));
        }
        Err(_) => {
            reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Err(failed(format!(
                "no answer within {} s",
                timeout.as_secs_f64()
            )));
        }
    };
    reply.accept().await;
    pump(socket, channel, unread).await
}

/// The words for a connection to this computer's side that failed.
fn connect_failure(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused => "nothing listens there".into(),
        _ => error.to_string(),
    }
}

/// Why the device does not listen for a remote forward.
pub(super) enum NotGranted {
    /// The connection to it ended before it answered.
    ConnectionLost,
    /// It refused, or did not answer in time, in words.
    Because(String),
}

/// Why the device did not open a channel to a destination.
pub(super) struct Refusal {
    /// In words, naming the destination.
    pub reason: String,
    /// What a SOCKS5 client is answered.
    pub socks_reply: u8,
}

pub(super) const SOCKS_SUCCEEDED: u8 = 0x00;
pub(super) const SOCKS_GENERAL_FAILURE: u8 = 0x01;
pub(super) const SOCKS_NOT_ALLOWED: u8 = 0x02;
pub(super) const SOCKS_HOST_UNREACHABLE: u8 = 0x04;
pub(super) const SOCKS_CONNECTION_REFUSED: u8 = 0x05;
const SOCKS_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const SOCKS_ADDRESS_NOT_SUPPORTED: u8 = 0x08;

/// A SOCKS5 reply with `code` and an empty bound address.
fn socks_reply(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

/// Reads a SOCKS5 greeting (no authentication) and CONNECT request: where
/// the program wants to go. `Err(Some(code))`: answer `code` and close;
/// `Err(None)`: just close (not SOCKS5, or gone).
async fn socks_request(socket: &mut TcpStream) -> Result<(String, u16), Option<u8>> {
    let mut head = [0u8; 2];
    socket.read_exact(&mut head).await.map_err(|_| None)?;
    if head[0] != 5 {
        return Err(None);
    }
    let mut methods = vec![0u8; usize::from(head[1])];
    socket.read_exact(&mut methods).await.map_err(|_| None)?;
    if !methods.contains(&0) {
        // No acceptable method.
        let _ = socket.write_all(&[5, 0xff]).await;
        return Err(None);
    }
    socket.write_all(&[5, 0]).await.map_err(|_| None)?;
    let mut request = [0u8; 4];
    socket.read_exact(&mut request).await.map_err(|_| None)?;
    if request[0] != 5 {
        return Err(None);
    }
    let host = match request[3] {
        1 => {
            let mut address = [0u8; 4];
            socket.read_exact(&mut address).await.map_err(|_| None)?;
            Ipv4Addr::from(address).to_string()
        }
        3 => {
            let mut length = [0u8; 1];
            socket.read_exact(&mut length).await.map_err(|_| None)?;
            let mut name = vec![0u8; usize::from(length[0])];
            socket.read_exact(&mut name).await.map_err(|_| None)?;
            String::from_utf8(name).map_err(|_| Some(SOCKS_ADDRESS_NOT_SUPPORTED))?
        }
        4 => {
            let mut address = [0u8; 16];
            socket.read_exact(&mut address).await.map_err(|_| None)?;
            Ipv6Addr::from(address).to_string()
        }
        _ => return Err(Some(SOCKS_ADDRESS_NOT_SUPPORTED)),
    };
    let mut port = [0u8; 2];
    socket.read_exact(&mut port).await.map_err(|_| None)?;
    if request[1] != 1 {
        return Err(Some(SOCKS_COMMAND_NOT_SUPPORTED));
    }
    Ok((host, u16::from_be_bytes(port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> PortForward {
        PortForward::parse("f", text).unwrap()
    }

    #[tokio::test]
    async fn a_connection_that_ended_makes_room() {
        let mut carried = JoinSet::new();
        for _ in 0..2 {
            carried.spawn(std::future::pending::<()>());
        }
        assert!(!is_full(&mut carried, 3));
        assert!(is_full(&mut carried, 2));
        carried.abort_all();
        while is_full(&mut carried, 2) {
            tokio::task::yield_now().await;
        }
    }

    #[test]
    fn reads_local_and_dynamic_forwards() {
        let gui = parsed("L 8443:192.0.2.10:443");
        assert_eq!(gui.bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(gui.port, 8443);
        assert_eq!(
            gui.kind,
            ForwardKind::Local {
                host: "192.0.2.10".into(),
                port: 443
            }
        );
        assert_eq!(gui.spec(), "L 8443:192.0.2.10:443");
        let proxy = parsed("-d 1080");
        assert_eq!(proxy.kind, ForwardKind::Dynamic);
        assert_eq!(proxy.spec(), "D 1080");
        assert_eq!(parsed("D *:1080").spec(), "D *:1080");
        assert_eq!(parsed("D localhost:1080").spec(), "D 1080");
        let v6 = parsed("L [::1]:8080:[2001:db8::1]:80");
        assert_eq!(v6.bind, "::1".parse::<IpAddr>().unwrap());
        assert_eq!(v6.spec(), "L [::1]:8080:[2001:db8::1]:80");
    }

    #[test]
    fn reads_remote_forwards_with_this_computer_by_default() {
        let web = parsed("R 8080:80");
        assert_eq!(web.bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(web.port, 8080);
        assert_eq!(
            web.kind,
            ForwardKind::Remote {
                host: "127.0.0.1".into(),
                port: 80
            }
        );
        assert_eq!(web.spec(), "R 8080:127.0.0.1:80");
        assert!(web.is_remote());
        assert_eq!(web.remote_bind_address(), "localhost");
        assert!(web.names_bind("localhost") && web.names_bind("127.0.0.1"));
        assert!(!web.names_bind("192.0.2.1"));

        let other = parsed("-r *:9000:files.example:445");
        assert_eq!(other.spec(), "R *:9000:files.example:445");
        assert_eq!(other.remote_bind_address(), "");
        assert_eq!(other.listen_text(), "*");
        assert!(other.names_bind("") && other.names_bind("0.0.0.0"));
        assert!(!other.names_bind("127.0.0.1"));

        let v6 = parsed("R [::1]:8080:[::1]:80");
        assert_eq!(v6.spec(), "R [::1]:8080:[::1]:80");
        assert_eq!(parsed("R 0:localhost:22").spec(), "R 0:localhost:22");
        let everywhere = parsed("R *:9445:3000");
        assert_eq!(everywhere.spec(), "R *:9445:127.0.0.1:3000");
        assert_eq!(everywhere.port, 9445);
    }

    #[test]
    fn this_computer_is_its_loopback_and_own_addresses() {
        assert!(is_this_computer("127.0.0.1".parse().unwrap()));
        assert!(is_this_computer("127.0.0.2".parse().unwrap()));
        assert!(is_this_computer("::1".parse().unwrap()));
        assert!(is_this_computer("0.0.0.0".parse().unwrap()));
        assert!(is_this_computer("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!is_this_computer("::ffff:192.0.2.1".parse().unwrap()));
        // TEST-NET addresses are never this computer's.
        assert!(!is_this_computer("192.0.2.1".parse().unwrap()));
        // An address of this computer's own, if it has a route out.
        if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if socket.connect("192.0.2.1:9").is_ok() {
                if let Ok(own) = socket.local_addr() {
                    assert!(is_this_computer(own.ip()), "{own}");
                }
            }
        }
    }

    #[test]
    fn says_what_is_wrong() {
        for (text, says) in [
            ("8443:host:443", "is not a forward"),
            ("L 8443:host", "is not a local forward"),
            ("L 8443:host:0", "not a port to reach"),
            ("L 70000:host:22", "not a port to listen on"),
            ("D a:b:c", "is not a dynamic forward"),
            ("D nowhere:1080", "not an address to listen on"),
            ("L [::1:80:h:1", "without its `]`"),
            ("R 8080", "is not a remote forward"),
            ("R 8080:host:0", "not a port to reach"),
            ("R 8080:0", "not a port to reach"),
            ("R a:b:c:d:e", "is not a remote forward"),
            ("R nowhere:8080:h:80", "not an address to listen on"),
            ("R 8080:loc\u{200b}alhost:80", "not a host name or address"),
            ("R 8080:\u{ff4c}ocalhost:80", "not a host name or address"),
            ("R 8080:evil\u{202e}moc:80", "not a host name or address"),
        ] {
            let error = PortForward::parse("f", text).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
    }
}
