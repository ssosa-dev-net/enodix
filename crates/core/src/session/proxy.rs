//! Reaching the first hop through a SOCKS5 or HTTP CONNECT proxy (#127).
//!
//! A host's `proxy` setting (`socks5://host:port` or `http://host:port`)
//! carries the TCP connection this computer makes: to the device itself,
//! or to the first jump host. The device's name is resolved by the proxy,
//! never here: SOCKS5 is sent the name (or the address as written), HTTP
//! CONNECT `host:port`. Only the proxy's own name is resolved here.
//!
//! A proxy login comes from a named secret of the workspace
//! (`proxy_login`), never from the workspace's files. Both protocols send
//! it to the proxy as it is: SOCKS5's username and password (RFC 1929) and
//! HTTP's Basic login cross the network to the proxy unencrypted. The
//! session itself is not exposed by that (SSH encrypts it end to end), but
//! the proxy login can be read by anyone on the way to the proxy
//! (`docs/trust.md`). It goes only to the proxy: the device never sees it.
//! It goes only when the proxy asks for it (#344): SOCKS5 sends it when the
//! proxy chooses the username and password method; HTTP first asks without
//! it and sends a Basic login, on a new connection, only after a `407`
//! offering Basic. Only a secret the user marked as a proxy login is ever
//! one ([`crate::credentials::Secrets::mark_proxy_login`]).
//!
//! A host's `proxy_command` setting (#127, part 2) has a local program
//! carry the first hop instead ([`super::proxy_command`]); [`open`] makes
//! the first hop's connection whichever way it goes.

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::proxy_command::{CommandStream, CommandWatch, ProxyCommand, ProxyCommandSpec};
use super::{tcp, ConnectStage, OpenError};
use crate::policy::Forbidden;

#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;

/// The kinds of proxy a host can be reached through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProxyKind {
    /// SOCKS version 5 (RFC 1928), with an optional username and password
    /// (RFC 1929).
    Socks5,
    /// An HTTP proxy's `CONNECT` method, with an optional Basic login.
    HttpConnect,
}

impl ProxyKind {
    /// The URL scheme it is written with.
    pub fn scheme(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::HttpConnect => "http",
        }
    }
}

/// Where a proxy listens: what a `proxy` setting names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxyAddress {
    pub kind: ProxyKind,
    /// A name or an address (an IPv6 one without its brackets).
    pub host: String,
    pub port: u16,
}

/// What a `proxy` setting says: through a proxy, or explicitly not
/// (`off`, overriding one a folder sets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxySetting {
    Off,
    Through(ProxyAddress),
}

/// What a `proxy` setting must be, after its name.
pub const PROXY_RULE: &str =
    "must be socks5://host:port, http://host:port or off (a login goes in proxy_login)";

impl ProxySetting {
    /// Reads a `proxy` setting as written: `socks5://host:port`,
    /// `http://host:port` (an IPv6 address in brackets) or `off`. A login
    /// written in it (`user:password@`) is refused: it belongs in a named
    /// secret, never in the workspace.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("off") {
            return Ok(Self::Off);
        }
        let Some((scheme, rest)) = text.split_once("://") else {
            return Err(format!("`{text}` {PROXY_RULE}"));
        };
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "socks5" => ProxyKind::Socks5,
            "http" => ProxyKind::HttpConnect,
            "https" => return Err(
                "an https:// proxy (TLS to the proxy) is not supported: use socks5:// or http://"
                    .into(),
            ),
            _ => {
                return Err(format!(
                    "the proxy's kind `{scheme}` is not known: it {PROXY_RULE}"
                ))
            }
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.contains('@') {
            return Err(
                "a proxy's login is never written in the workspace: name a secret in proxy_login"
                    .into(),
            );
        }
        if rest.contains(['/', '?', '#']) || rest.chars().any(char::is_whitespace) {
            return Err(format!("`{text}` {PROXY_RULE}"));
        }
        let (host, port) = if let Some(bracketed) = rest.strip_prefix('[') {
            let Some((address, port)) = bracketed.split_once("]:") else {
                return Err(format!("`{text}` has no port: it {PROXY_RULE}"));
            };
            if address.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(format!("`{address}` is not an IPv6 address"));
            }
            (address, port)
        } else {
            let Some((host, port)) = rest.rsplit_once(':') else {
                return Err(format!("`{text}` has no port: it {PROXY_RULE}"));
            };
            if host.contains(':') {
                return Err(format!(
                    "`{text}`: an IPv6 address is written in brackets, [::1]:1080"
                ));
            }
            (host, port)
        };
        if host.is_empty() {
            return Err(format!("`{text}` names no host: it {PROXY_RULE}"));
        }
        if !super::forward::plain_host(host) {
            let other: Vec<String> = host
                .chars()
                .filter(|c| !super::forward::plain_host(c.encode_utf8(&mut [0; 4])))
                .map(|c| format!("U+{:04X}", u32::from(c)))
                .take(5)
                .collect();
            return Err(format!(
                "the proxy's host is written with letters, digits, `.`, `-` and `_` only, so that it reads as what it is, and this one holds {}: write an international name in its xn-- form",
                other.join(", ")
            ));
        }
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| format!("the proxy's port `{port}` must be a number from 1 to 65535"))?;
        Ok(Self::Through(ProxyAddress {
            kind,
            host: host.to_owned(),
            port,
        }))
    }
}

impl fmt::Display for ProxyAddress {
    /// As written in the setting: never with a login.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = self.kind.scheme();
        if self.host.contains(':') {
            write!(f, "{scheme}://[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// The login a proxy is sent, read from a named secret whose value is
/// `username:password`. `Debug` leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyLogin {
    /// The named secret it was read from, for what failures say.
    pub secret: String,
    pub username: String,
    /// `None` once dropped from memory (#96: the vault was locked). Every
    /// copy is overwritten when dropped.
    password: Option<zeroize::Zeroizing<String>>,
}

impl ProxyLogin {
    /// The login a secret called `secret` holds as `value`
    /// (`username:password`, split at the first colon).
    pub fn from_secret(secret: &str, value: &str) -> Result<Self, String> {
        let Some((username, password)) = value.split_once(':') else {
            return Err(format!(
                "the secret {secret} must hold the proxy's login as username:password"
            ));
        };
        if username.is_empty() {
            return Err(format!(
                "the secret {secret} holds no username before its colon (username:password)"
            ));
        }
        Ok(Self {
            secret: secret.to_owned(),
            username: username.to_owned(),
            password: Some(zeroize::Zeroizing::new(password.to_owned())),
        })
    }

    /// Whether the password is still held (not dropped).
    pub fn holds_password(&self) -> bool {
        self.password.is_some()
    }

    /// The password, unless it was dropped.
    pub(crate) fn password(&self) -> Option<&str> {
        self.password.as_ref().map(|password| password.as_str())
    }

    /// The password overwritten in memory, where it is.
    pub(crate) fn wipe(&mut self) {
        if let Some(password) = &mut self.password {
            zeroize::Zeroize::zeroize(&mut **password);
        }
    }

    /// The password wiped and dropped (#96).
    pub(crate) fn forget(&mut self) {
        self.wipe();
        self.password = None;
    }
}

impl fmt::Debug for ProxyLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyLogin")
            .field("secret", &self.secret)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// What a session's first hop goes through: a SOCKS5 or HTTP proxy, with
/// its login if it has one, or a proxy command (#127, part 2). `Debug` and
/// `Display` leave the password out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proxy {
    Server {
        address: ProxyAddress,
        login: Option<ProxyLogin>,
    },
    /// A local program carrying the connection ([`super::proxy_command`]).
    Command(ProxyCommand),
}

impl Proxy {
    /// A proxy that is sent no login.
    pub fn new(address: ProxyAddress) -> Self {
        Self::Server {
            address,
            login: None,
        }
    }

    /// The proxy command `spec`, approved nowhere yet.
    pub fn command(spec: ProxyCommandSpec) -> Self {
        Self::Command(ProxyCommand::new(spec))
    }

    /// Where a SOCKS5 or HTTP proxy listens; `None` for a command.
    pub fn address(&self) -> Option<&ProxyAddress> {
        match self {
            Self::Server { address, .. } => Some(address),
            Self::Command(_) => None,
        }
    }

    /// The login a SOCKS5 or HTTP proxy is sent, if any.
    pub fn login(&self) -> Option<&ProxyLogin> {
        match self {
            Self::Server { login, .. } => login.as_ref(),
            Self::Command(_) => None,
        }
    }

    pub(crate) fn login_mut(&mut self) -> Option<&mut ProxyLogin> {
        match self {
            Self::Server { login, .. } => login.as_mut(),
            Self::Command(_) => None,
        }
    }

    /// The proxy command, if it is one.
    pub fn as_command(&self) -> Option<&ProxyCommand> {
        match self {
            Self::Command(command) => Some(command),
            Self::Server { .. } => None,
        }
    }

    pub(crate) fn command_mut(&mut self) -> Option<&mut ProxyCommand> {
        match self {
            Self::Command(command) => Some(command),
            Self::Server { .. } => None,
        }
    }
}

impl fmt::Display for Proxy {
    /// The proxy as its setting writes it; a command as `command` and the
    /// command.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server { address, .. } => address.fmt(f),
            Self::Command(command) => write!(f, "command {}", command.spec),
        }
    }
}

/// What a `proxy` or `proxy_command` setting has the first hop go
/// through, without a login: what the workspace says, before
/// [`crate::credentials::Profiles`] adds the login or the approvals.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProxyRoute {
    Server(ProxyAddress),
    Command(ProxyCommandSpec),
}

impl ProxyRoute {
    /// The proxy it names, with no login, a command approved nowhere yet.
    pub fn proxy(&self) -> Proxy {
        match self {
            Self::Server(address) => Proxy::new(address.clone()),
            Self::Command(spec) => Proxy::command(spec.clone()),
        }
    }
}

impl fmt::Display for ProxyRoute {
    /// As [`Proxy`]'s: what the header, the details and the #93 check say.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(address) => address.fmt(f),
            Self::Command(spec) => write!(f, "command {spec}"),
        }
    }
}

/// The first hop's connection, as [`open`] made it.
pub(crate) enum Carried {
    /// A TCP connection: to the hop, or to a proxy that carries it on.
    Tcp(TcpStream),
    /// A proxy command's standard input and output.
    Command(CommandStream),
}

impl Carried {
    /// What says, if the connection then fails, whether a proxy command's
    /// own failure explains it.
    pub(super) fn watch(&self) -> Option<CommandWatch> {
        match self {
            Self::Command(stream) => Some(stream.watch()),
            Self::Tcp(_) => None,
        }
    }

    /// What ends a proxy command with the session it carries, held by
    /// that session: none for a socket.
    pub(super) fn guard(&self) -> Option<super::proxy_command::CommandGuard> {
        match self {
            Self::Command(stream) => Some(stream.guard()),
            Self::Tcp(_) => None,
        }
    }

    /// Shutting it down ends this side's sending half alone, also through a
    /// proxy command ([`CommandStream::outlives_its_input`]).
    pub(crate) fn ends_by_halves(&mut self) {
        match self {
            Self::Command(stream) => stream.outlives_its_input(),
            Self::Tcp(_) => {}
        }
    }

    /// What says, once a proxy command's output has ended, whether the
    /// command failed: none for a socket.
    pub(crate) fn ending(&self) -> Option<super::proxy_command::CommandEnding> {
        match self {
            Self::Command(stream) => Some(stream.ending()),
            Self::Tcp(_) => None,
        }
    }

    /// The proxy command that carries it, as it was approved.
    pub(super) fn approved(&self) -> Option<&super::ProxyCommandKey> {
        match self {
            Self::Command(stream) => stream.approved(),
            Self::Tcp(_) => None,
        }
    }

    /// The address the device is reached at, when [`open`] connected
    /// straight to it (no `proxy`): its socket's peer, never a name
    /// looked up again (#352). `None` through a proxy or a proxy command,
    /// whose address is not the device's.
    pub(super) fn device_address(&self, proxy: Option<&Proxy>) -> Option<std::net::IpAddr> {
        match (self, proxy) {
            (Self::Tcp(socket), None) => socket.peer_addr().ok().map(|peer| peer.ip()),
            _ => None,
        }
    }

    pub(super) fn boxed(self) -> super::tls::BoxedStream {
        match self {
            Self::Tcp(socket) => Box::new(socket),
            Self::Command(stream) => Box::new(stream),
        }
    }
}

impl tokio::io::AsyncRead for Carried {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(socket) => std::pin::Pin::new(socket).poll_read(cx, buf),
            Self::Command(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for Carried {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(socket) => std::pin::Pin::new(socket).poll_write(cx, buf),
            Self::Command(stream) => std::pin::Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(socket) => std::pin::Pin::new(socket).poll_flush(cx),
            Self::Command(stream) => std::pin::Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(socket) => std::pin::Pin::new(socket).poll_shutdown(cx),
            Self::Command(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
        }
    }
}

/// [`open`] with nobody to ask (a script's tunnel, #127): a proxy command
/// runs only if approved on this computer; `%r` is not known.
pub(crate) async fn open_unattended(
    proxy: &Proxy,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<Carried, OpenError> {
    open(Some(proxy), host, port, None, timeout, None).await
}

/// The first hop's connection to `host` on `port` (`user` logs in there,
/// `%r`): directly, through the SOCKS5 or HTTP proxy, or through the proxy
/// command, once approved (asked through `asker`, if anyone can be).
pub(super) async fn open(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    user: Option<&str>,
    timeout: Duration,
    asker: Option<&std::sync::Arc<tokio::sync::Mutex<super::HostKeyAsker>>>,
) -> Result<Carried, OpenError> {
    match proxy {
        None => Ok(Carried::Tcp(tcp::connect(host, port, timeout).await?)),
        Some(Proxy::Server { address, login }) => Ok(Carried::Tcp(
            connect(address, login.as_ref(), host, port, timeout).await?,
        )),
        Some(Proxy::Command(command)) => Ok(Carried::Command(
            super::proxy_command::open(command, host, port, user, asker).await?,
        )),
    }
}

/// How a proxy failed to carry a connection: what [`OpenError::Proxy`]
/// says after naming the proxy.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProxyFailure {
    #[error("could not be found: its name did not resolve")]
    NameNotResolved,
    #[error("cannot be reached ({0})")]
    Unreachable(String),
    #[error("refused the connection: nothing accepts connections on its port")]
    Refused,
    #[error("refused the login from the secret {secret}")]
    LoginRefused { secret: String },
    #[error("asks for a login, and none is set: name a secret in proxy_login")]
    LoginNeeded,
    #[error(
        "was not sent its login: the secret {secret} was dropped from memory when the vault was locked; open the host again"
    )]
    LoginDropped { secret: String },
    #[error("cannot be sent the login from the secret {secret}: {reason}")]
    LoginUnusable { secret: String, reason: String },
    /// The proxy answered that it could not (or would not) reach the
    /// device.
    #[error("could not reach {host} port {port}: {reason}")]
    TargetFailed {
        host: String,
        port: u16,
        reason: String,
    },
    /// The proxy answered something its protocol does not allow: it may
    /// be another kind of proxy, or no proxy at all.
    #[error("did not answer as a {kind} proxy ({reason})")]
    BadReply { kind: &'static str, reason: String },
    #[error("closed the connection ({0})")]
    Closed(String),
    /// A proxy command (#127) that is not approved on this computer, and
    /// nobody could be asked (a script's tunnel, a headless job), or the
    /// question went unanswered. Nothing was run.
    #[error(
        "is not approved on this computer, so it was not run: open the host in the app once and choose Always run"
    )]
    CommandNotApproved,
    /// The user chose not to run the proxy command, for this tab.
    #[error("was not run: you chose not to run it for this tab; open the host again to be asked")]
    CommandDenied,
    /// The policy (#176) allows no proxy command. Nothing was run, and
    /// nobody was asked.
    #[error("was not run: {0}")]
    NotAllowed(Forbidden),
    /// The proxy command could not be started (the program not found, its
    /// approval not kept), and why.
    #[error("could not be started: {0}")]
    CommandNotStarted(String),
    /// The proxy command was refused before running: what would replace
    /// `%h`, `%p` or `%r` could be read as something else.
    #[error("was not run: {0}")]
    CommandRefused(String),
    /// The proxy command ended before the connection was made: how, and
    /// what it wrote to its standard error (at most
    /// [`super::proxy_command::MAX_STDERR`] bytes, lines joined by ` / `).
    #[error("ended ({status}) before the connection was made{}", stderr_said(.stderr))]
    CommandFailed { status: String, stderr: String },
}

fn stderr_said(stderr: &str) -> String {
    if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    }
}

impl ProxyFailure {
    /// Whether trying again by itself may help: the proxy or the device
    /// was not reached. Never a refused or missing login, nor a proxy
    /// command not run.
    pub(super) fn allows_auto_reconnect(&self) -> bool {
        matches!(
            self,
            Self::NameNotResolved
                | Self::Unreachable(_)
                | Self::Refused
                | Self::TargetFailed { .. }
                | Self::Closed(_)
                | Self::CommandFailed { .. }
        )
    }
}

/// The longest HTTP response head a proxy may send before the tunnel.
const MAX_RESPONSE_HEAD: usize = 16 * 1024;

/// The TCP connection to `host` on `port` through the proxy at `address`
/// (sent `login`, if any): connected to the proxy, then the proxy asked to
/// connect onwards, all within `timeout` (the hop's connect timeout).
async fn connect(
    address: &ProxyAddress,
    login: Option<&ProxyLogin>,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream, OpenError> {
    let started = std::time::Instant::now();
    let failed = |failure| OpenError::Proxy {
        proxy: address.to_string(),
        failure,
    };
    let timed_out = || OpenError::TimedOut {
        after: Duration::from_secs(started.elapsed().as_secs_f64().round() as u64),
        stage: ConnectStage::Proxy {
            proxy: address.to_string(),
            host: host.to_owned(),
            port,
        },
    };
    // Checked before anything is sent.
    if let Some(login) = login {
        if !login.holds_password() {
            return Err(failed(ProxyFailure::LoginDropped {
                secret: login.secret.clone(),
            }));
        }
    }
    let reach = |host: String| async move {
        tcp::connect(&host, address.port, timeout)
            .await
            .map_err(|error| match error {
                OpenError::NameNotResolved { .. } => failed(ProxyFailure::NameNotResolved),
                OpenError::ConnectionRefused { .. } => failed(ProxyFailure::Refused),
                OpenError::Unreachable { reason, .. } => failed(ProxyFailure::Unreachable(reason)),
                OpenError::TimedOut { .. } => timed_out(),
                OpenError::Connect(reason) => failed(ProxyFailure::Unreachable(reason)),
                other => other,
            })
    };
    let work = async {
        let mut socket = reach(address.host.clone()).await?;
        match address.kind {
            ProxyKind::Socks5 => socks5(&mut socket, login, host, port)
                .await
                .map_err(failed)?,
            // The login goes to an HTTP proxy only once it asked for a
            // Basic one (#344), on a connection of its own: never before.
            ProxyKind::HttpConnect => {
                match http_connect(&mut socket, None, host, port)
                    .await
                    .map_err(failed)?
                {
                    HttpAnswer::Connected => {}
                    HttpAnswer::LoginAsked { basic } => {
                        let Some(login) = login else {
                            return Err(failed(ProxyFailure::LoginNeeded));
                        };
                        if !basic {
                            return Err(failed(ProxyFailure::LoginUnusable {
                            secret: login.secret.clone(),
                            reason: "the proxy does not ask for an HTTP Basic login, the only kind sent".into(),
                        }));
                        }
                        // The address the first connection reached: the
                        // proxy's name is not looked up again (another
                        // answer could be another machine).
                        let reached = socket
                            .peer_addr()
                            .map_err(|error| failed(ProxyFailure::Closed(error.to_string())))?;
                        drop(socket);
                        socket = reach(reached.ip().to_string()).await?;
                        match http_connect(&mut socket, Some(login), host, port)
                            .await
                            .map_err(failed)?
                        {
                            HttpAnswer::Connected => {}
                            HttpAnswer::LoginAsked { .. } => {
                                return Err(failed(ProxyFailure::LoginRefused {
                                    secret: login.secret.clone(),
                                }))
                            }
                        }
                    }
                }
            }
        }
        Ok(socket)
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(done) => done,
        Err(_) => Err(timed_out()),
    }
}

/// What a read or write to the proxy failing means.
fn broken(error: &std::io::Error) -> ProxyFailure {
    match error.kind() {
        std::io::ErrorKind::UnexpectedEof => {
            ProxyFailure::Closed("before it answered in full".into())
        }
        _ => ProxyFailure::Closed(error.to_string()),
    }
}

/// The SOCKS5 handshake (RFC 1928, 1929) asking for `host:port`.
async fn socks5(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
    login: Option<&ProxyLogin>,
    host: &str,
    port: u16,
) -> Result<(), ProxyFailure> {
    const VERSION: u8 = 5;
    const NO_LOGIN: u8 = 0;
    const USERNAME_PASSWORD: u8 = 2;
    const NONE_ACCEPTABLE: u8 = 0xFF;
    let bad = |reason: String| ProxyFailure::BadReply {
        kind: "SOCKS5",
        reason,
    };
    let offered: &[u8] = if login.is_some() {
        &[VERSION, 2, NO_LOGIN, USERNAME_PASSWORD]
    } else {
        &[VERSION, 1, NO_LOGIN]
    };
    socket.write_all(offered).await.map_err(|e| broken(&e))?;
    let mut chosen = [0u8; 2];
    socket
        .read_exact(&mut chosen)
        .await
        .map_err(|e| broken(&e))?;
    if chosen[0] != VERSION {
        return Err(bad(format!("it answered version {} of SOCKS", chosen[0])));
    }
    match (chosen[1], login) {
        (NO_LOGIN, _) => {}
        (USERNAME_PASSWORD, Some(login)) => {
            let refused = |reason: &str| ProxyFailure::LoginUnusable {
                secret: login.secret.clone(),
                reason: reason.into(),
            };
            let password = login
                .password
                .as_ref()
                .map_or("", |password| password.as_str());
            let username = u8::try_from(login.username.len())
                .map_err(|_| refused("SOCKS5 takes a username of at most 255 bytes"))?;
            let length = u8::try_from(password.len())
                .map_err(|_| refused("SOCKS5 takes a password of at most 255 bytes"))?;
            let mut request = Vec::with_capacity(3 + login.username.len() + password.len());
            request.push(1);
            request.push(username);
            request.extend_from_slice(login.username.as_bytes());
            request.push(length);
            request.extend_from_slice(password.as_bytes());
            let sent = socket.write_all(&request).await;
            zeroize::Zeroize::zeroize(&mut request);
            sent.map_err(|e| broken(&e))?;
            let mut status = [0u8; 2];
            socket
                .read_exact(&mut status)
                .await
                .map_err(|e| broken(&e))?;
            // RFC 1929: the reply's version is that of the login, 1.
            if status[0] != 1 {
                return Err(bad(format!(
                    "it answered the login with version {} (not 1)",
                    status[0]
                )));
            }
            if status[1] != 0 {
                return Err(ProxyFailure::LoginRefused {
                    secret: login.secret.clone(),
                });
            }
        }
        (USERNAME_PASSWORD | NONE_ACCEPTABLE, None) => return Err(ProxyFailure::LoginNeeded),
        (NONE_ACCEPTABLE, Some(_)) => {
            return Err(bad(
                "it accepts neither no login nor a username and password".into(),
            ))
        }
        (other, _) => {
            return Err(bad(format!(
                "it chose a login method not offered ({other})"
            )))
        }
    }
    // The request: CONNECT, the address as written (a name is resolved
    // by the proxy).
    let mut request = vec![VERSION, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => {
            request.push(1);
            request.extend_from_slice(&address.octets());
        }
        Ok(IpAddr::V6(address)) => {
            request.push(4);
            request.extend_from_slice(&address.octets());
        }
        Err(_) => {
            let length = u8::try_from(host.len()).map_err(|_| ProxyFailure::TargetFailed {
                host: host.to_owned(),
                port,
                reason: "SOCKS5 takes a name of at most 255 bytes".into(),
            })?;
            request.push(3);
            request.push(length);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    socket.write_all(&request).await.map_err(|e| broken(&e))?;
    let mut reply = [0u8; 4];
    socket
        .read_exact(&mut reply)
        .await
        .map_err(|e| broken(&e))?;
    if reply[0] != VERSION {
        return Err(bad(format!("it answered version {} of SOCKS", reply[0])));
    }
    if reply[1] != 0 {
        return Err(ProxyFailure::TargetFailed {
            host: host.to_owned(),
            port,
            reason: socks5_reply(reply[1]),
        });
    }
    // The address it connected from, read to the end and not used.
    let rest = match reply[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut length = [0u8; 1];
            socket
                .read_exact(&mut length)
                .await
                .map_err(|e| broken(&e))?;
            usize::from(length[0]) + 2
        }
        other => {
            return Err(bad(format!(
                "it answered an address of unknown type {other}"
            )))
        }
    };
    let mut bound = vec![0u8; rest];
    socket
        .read_exact(&mut bound)
        .await
        .map_err(|e| broken(&e))?;
    Ok(())
}

/// What a SOCKS5 reply code says.
fn socks5_reply(code: u8) -> String {
    match code {
        1 => "the proxy failed (SOCKS5 general failure)".into(),
        2 => "the proxy's rules do not allow it".into(),
        3 => "the network is unreachable from the proxy".into(),
        4 => "the host is unreachable from the proxy".into(),
        5 => "the connection was refused".into(),
        6 => "the time to live expired".into(),
        7 => "the proxy does not take CONNECT requests".into(),
        8 => "the proxy does not take this kind of address".into(),
        other => format!("SOCKS5 reply code {other}"),
    }
}

/// How an HTTP proxy answered a `CONNECT` request.
enum HttpAnswer {
    /// The tunnel is open.
    Connected,
    /// It answered 407: it wants a login, of the HTTP Basic kind if
    /// `basic` (its `Proxy-Authenticate` offers it).
    LoginAsked { basic: bool },
}

/// The HTTP `CONNECT` request for `host:port` (with `login`, if given) and
/// its answer, up to the end of the response head (read a byte at a time,
/// so that nothing the device sends after it is taken).
async fn http_connect(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
    login: Option<&ProxyLogin>,
    host: &str,
    port: u16,
) -> Result<HttpAnswer, ProxyFailure> {
    let bad = |reason: String| ProxyFailure::BadReply {
        kind: "HTTP",
        reason,
    };
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    if authority
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ProxyFailure::TargetFailed {
            host: host.to_owned(),
            port,
            reason: "the address cannot be sent in an HTTP request".into(),
        });
    }
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(login) = login {
        let password = login
            .password
            .as_ref()
            .map_or("", |password| password.as_str());
        if login.username.contains(':') || login.username.chars().any(char::is_control) {
            return Err(ProxyFailure::LoginUnusable {
                secret: login.secret.clone(),
                reason: "an HTTP proxy's username cannot hold a colon or a control character"
                    .into(),
            });
        }
        let mut pair = format!("{}:{password}", login.username);
        let mut encoded = <base64ct::Base64 as base64ct::Encoding>::encode_string(pair.as_bytes());
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(&encoded);
        request.push_str("\r\n");
        zeroize::Zeroize::zeroize(&mut pair);
        zeroize::Zeroize::zeroize(&mut encoded);
    }
    request.push_str("\r\n");
    let sent = socket.write_all(request.as_bytes()).await;
    zeroize::Zeroize::zeroize(&mut request);
    sent.map_err(|e| broken(&e))?;
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && !head.ends_with(b"\n\n") {
        if head.len() >= MAX_RESPONSE_HEAD {
            return Err(bad(format!(
                "its answer went on for more than {} KiB",
                MAX_RESPONSE_HEAD / 1024
            )));
        }
        match socket.read(&mut byte).await {
            Ok(0) if head.is_empty() => {
                return Err(ProxyFailure::Closed("without answering".into()))
            }
            Ok(0) => return Err(ProxyFailure::Closed("before it answered in full".into())),
            Ok(_) => head.push(byte[0]),
            Err(error) => return Err(broken(&error)),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let status_line = head.lines().next().unwrap_or_default().trim();
    let mut words = status_line.splitn(3, ' ');
    let (Some(version), Some(code)) = (words.next(), words.next()) else {
        return Err(bad(format!("its answer began `{}`", shown(status_line))));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(bad(format!("its answer began `{}`", shown(status_line))));
    }
    let Ok(code) = code.parse::<u16>() else {
        return Err(bad(format!("its answer began `{}`", shown(status_line))));
    };
    let reason = shown(words.next().unwrap_or_default().trim());
    match code {
        200..=299 => Ok(HttpAnswer::Connected),
        407 => Ok(HttpAnswer::LoginAsked {
            basic: offers_basic(&head),
        }),
        _ => Err(ProxyFailure::TargetFailed {
            host: host.to_owned(),
            port,
            reason: format!("it answered {code} {reason}").trim_end().to_owned(),
        }),
    }
}

/// Whether an HTTP response head's `Proxy-Authenticate` headers offer the
/// Basic scheme (RFC 9110, 11.6.1): challenges and their parameters are
/// separated by commas, a challenge starts with its scheme's name (a word
/// with no `=`), and a quoted string (`realm="a, Basic b"`) is a value,
/// never the start of a challenge, whatever it holds.
fn offers_basic(head: &str) -> bool {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case("proxy-authenticate"))
        .flat_map(|(_, value)| elements(value))
        .any(|element| {
            let scheme = element.trim().split([' ', '\t']).next().unwrap_or_default();
            // A parameter (`realm=x`) of the challenge before is no scheme.
            !scheme.contains('=') && scheme.eq_ignore_ascii_case("basic")
        })
}

/// A header value's comma-separated elements, with a comma inside a quoted
/// string (where `\` escapes the next character) kept in its element.
fn elements(value: &str) -> Vec<String> {
    let mut elements = Vec::new();
    let mut element = String::new();
    let mut quoted = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                element.push(c);
                if let Some(next) = chars.next() {
                    element.push(next);
                }
                continue;
            }
            ',' if !quoted => {
                elements.push(std::mem::take(&mut element));
                continue;
            }
            _ => {}
        }
        element.push(c);
    }
    elements.push(element);
    elements
}

/// Text from the proxy as shown in a failure: printable, and not long.
fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}
