//! The SSH transport: an interactive shell over `russh`.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch, Mutex, Semaphore};

use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentSessionBinding;
use russh::keys::ssh_key::certificate::CertType;
use russh::keys::{
    load_secret_key, Algorithm, Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey,
    PublicKeyOrCertificate,
};
use russh::{
    AgentAuthError, Channel, ChannelId, ChannelMsg, ChannelOpenFailure, ChannelWriteHalf,
    Disconnect, MethodKind, MethodSet, SshId,
};

use super::algorithms::{self, AlgorithmKind, NegotiationFailure, Sha1Login};
use super::anti_idle::AntiIdleTimer;
use super::connection::Lost;
use super::forward;
use super::hop_channel::{self, HopCut, HopStream};
use super::login_gate::{LoginPass, StoredLogin};
use super::login_methods::LoginMethod;
use super::modem;
use super::recording::{FirstBytes, Recording};
use super::shared_jumps::{
    FullHop, Heard, Identity, JumpAccess, Lease, LoggedIn, SharedJumpUse, Turn, Way,
};
use super::unclaimed::Unclaimed;
use super::x11;
use super::PASSPHRASE_ATTEMPTS;
use super::{
    agent, passphrase, security_key, AgentError, AntiIdle, CloseReason, Command, ConnectStage,
    HostKeyAsker, HostKeyDecision, HostKeyQuestion, JumpHost, Keepalive, KeyOwner, Link,
    LoginPrompt, LoginQuestion, NegotiatedAlgorithms, OpenError, PassphraseAsk, Prompter,
    QuestionId, SessionEvent, SessionState, SshAgent, SshAuth, SshTarget, TerminalSize,
    TerminalType,
};
use crate::known_hosts::{HostKey, HostKeyStatus, KnownHosts, KnownHostsError};
use crate::policy::{self, LegacyCrypto};
use zeroize::Zeroize;

/// How many keepalives a jump host's connection lets go unanswered before
/// it counts as lost (the target's are [`SshTarget::keepalive_max`]). Few: a
/// jump host only passes on what others say, and runs no slow commands.
const KEEPALIVES_UNANSWERED: u32 = super::DEFAULT_KEEPALIVE_MAX;

/// The client side of the connection: checks the server's host key.
#[derive(Clone)]
pub(super) struct Client {
    /// The host and port as the target names them: what keys are known by.
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    /// Who opens the connection: let go of once a jump host is logged in
    /// to, as its connection may outlive the session that made it (#125).
    opener: SharedOpener,
    /// The host key the server showed, once it was accepted.
    shown: Arc<std::sync::Mutex<Option<PublicKeyOrCertificate>>>,
    /// Told when the connection ends (#125).
    heard: Heard,
    /// The algorithms the last key exchange agreed on.
    negotiated: Arc<std::sync::Mutex<Option<russh::Names>>>,
    /// What a file connection follows of its device's connection.
    followed: Option<Followed>,
    /// Why the connection ended, once it has: what a login cut short
    /// reports (#118).
    ended: EndedWhy,
    /// The agent the server may reach back to, when the session forwards
    /// one; without one, the server's agent channels are refused.
    forward_agent: Option<ForwardedAgent>,
    /// What else its server may open channels for.
    opens: ServerOpens,
    /// The certificate authorities trusted for this host (`@cert-authority`
    /// lines of the known hosts): host certificates are asked for only when
    /// there is one.
    authorities: Vec<PublicKey>,
    /// The keys revoked for this host (`@revoked` lines of the known
    /// hosts): refused outright, never asked about.
    revoked: Vec<PublicKey>,
}

/// What a server may open channels for, beside the forwarded agent. By
/// default (a jump host, a file connection) nothing: every such channel is
/// refused.
#[derive(Clone, Default)]
pub(super) struct ServerOpens {
    /// The remote port forwards (#126) of the terminal session, or of the
    /// connection without one, this is the device's connection of: the only
    /// `forwarded-tcpip` channels its server may open are for one of those
    /// it requested.
    pub(super) remote_forwards: Option<std::sync::Weak<forward::Forwards>>,
    /// The X11 forwarding (#687) of the terminal session this is the
    /// device's connection of.
    pub(super) x11: Option<Arc<x11::Access>>,
}

/// Who opens a connection: whom its host key is asked about, and who is
/// shown its login banner.
struct Opener {
    /// Asks the user, pausing the connect timeout meanwhile.
    asker: SharedAsker,
    /// Where its login banner goes; `None` drops it.
    banners: Option<HopBanners>,
}

type SharedOpener = Arc<std::sync::Mutex<Option<Opener>>>;

/// Whether `shown`, a host key a server at `host` on `port` showed, is one
/// `known_hosts` trusts now, without anybody being asked: what
/// [`Client::check_server_key`] accepts by itself. Looked at again before a
/// jump host's connection is used once more (#125).
pub(super) fn key_stands(
    known_hosts: &KnownHosts,
    host: &str,
    port: u16,
    shown: &PublicKeyOrCertificate,
) -> bool {
    let Ok(revoked) = known_hosts.revoked(host, port) else {
        return false;
    };
    if names_a_revoked_key(shown, &revoked) {
        return false;
    }
    let key = match shown {
        PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
        PublicKeyOrCertificate::Certificate(certificate) => {
            let Ok(authorities) = known_hosts.certificate_authorities(host, port) else {
                return false;
            };
            if host_certificate_problem(certificate, host, &authorities).is_none() {
                return true;
            }
            PublicKey::new(certificate.public_key().clone(), "")
        }
    };
    matches!(
        known_hosts.check(host, port, &key),
        Ok(HostKeyStatus::Trusted)
    )
}

/// Whether `presented`, or the authority that signed it, is among the keys
/// `revoked`.
fn names_a_revoked_key(presented: &PublicKeyOrCertificate, revoked: &[PublicKey]) -> bool {
    let is_revoked = |key: &russh::keys::ssh_key::public::KeyData| {
        revoked.iter().any(|revoked| revoked.key_data() == key)
    };
    match presented {
        PublicKeyOrCertificate::PublicKey { key, .. } => is_revoked(key.key_data()),
        PublicKeyOrCertificate::Certificate(certificate) => {
            is_revoked(certificate.public_key()) || is_revoked(certificate.signature_key())
        }
    }
}

/// Why a host certificate is not accepted for `host`, `None` if it is:
/// it must be a host certificate, signed by one of `authorities`, valid
/// now, and name `host` among its principals (an empty list names none).
fn host_certificate_problem(
    certificate: &Certificate,
    host: &str,
    authorities: &[PublicKey],
) -> Option<String> {
    if certificate.cert_type() != CertType::Host {
        return Some("it is not a host certificate".into());
    }
    let signer = certificate.signature_key();
    if !authorities.iter().any(|ca| ca.key_data() == signer) {
        return Some("no trusted certificate authority signed it".into());
    }
    let fingerprints: Vec<_> = authorities
        .iter()
        .map(|ca| ca.fingerprint(HashAlg::Sha256))
        .collect();
    // The signer is trusted, so what fails here is the time it is valid
    // for, or its signature.
    if certificate.validate(fingerprints.iter()).is_err() {
        return Some("it is not valid now: expired, not valid yet, or badly signed".into());
    }
    // OpenSSH refuses a host certificate with any critical option ("contains
    // unsupported critical options"); `validate` leaves them to us.
    if !certificate.critical_options().is_empty() {
        return Some("it carries critical options, which a host certificate must not".into());
    }
    if !certificate
        .valid_principals()
        .iter()
        .any(|principal| principal.eq_ignore_ascii_case(host))
    {
        return Some(format!("it is not for {host}"));
    }
    None
}

/// What a file connection follows of its device's connection, told by the
/// connection's handler.
#[derive(Clone)]
struct Followed {
    /// Told why the connection ended; dropped (with the handler) when it
    /// has.
    ended: watch::Sender<Option<Lost>>,
    /// The channels the device has ended in order: it sent an exit status,
    /// an EOF or a close on them.
    channels_ended: ChannelsEnded,
}

/// The channels of a connection that its device has ended in order,
/// shared by the connection's handler (which notes them) and its owner.
#[derive(Clone, Default)]
struct ChannelsEnded(Arc<std::sync::Mutex<HashSet<ChannelId>>>);

impl ChannelsEnded {
    fn note(&self, channel: ChannelId) {
        self.channels().insert(channel);
    }

    fn contains(&self, channel: ChannelId) -> bool {
        self.channels().contains(&channel)
    }

    fn channels(&self) -> std::sync::MutexGuard<'_, HashSet<ChannelId>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Client {
    /// The device ended `channel` in order (an exit status, an EOF or a
    /// close on it): noted for a file connection, which tells that apart
    /// from a connection that dropped (IOS-XE ends the connection right
    /// after the channel).
    fn channel_ended(&self, channel: ChannelId) {
        if let Some(followed) = &self.followed {
            followed.channels_ended.note(channel);
        }
    }
}

/// Where a terminal session's login banners go (#134): its opening's
/// events, as output, in order with its questions (see [`run`]). Shared by
/// the handlers of every hop of the session.
#[derive(Clone)]
pub(super) struct Banners {
    events: mpsc::UnboundedSender<SessionEvent>,
    /// Whether a jump host's banner was shown on this opening: the
    /// device's is then named too.
    jump_host_shown: Arc<AtomicBool>,
}

impl Banners {
    fn new(events: mpsc::UnboundedSender<SessionEvent>) -> Self {
        Self {
            events,
            jump_host_shown: Arc::default(),
        }
    }
}

/// The banners of one hop: the device's (`jump_host` `None`), or a jump
/// host's.
struct HopBanners {
    banners: Banners,
    jump_host: Option<String>,
    /// How many more bytes of banners this hop may show; `None` once it
    /// showed too many, and nothing more is shown.
    left: std::sync::Mutex<Option<usize>>,
}

/// How much text one hop may show as its login banners. Nothing slows it
/// down as it sends them, so there must be an end.
const MAX_BANNERS: usize = 256 * 1024;

impl HopBanners {
    fn new(banners: Banners, jump_host: Option<String>) -> Self {
        Self {
            banners,
            jump_host,
            left: std::sync::Mutex::new(Some(MAX_BANNERS)),
        }
    }

    /// Shows `banner` as the device sent it, its bare line ends made
    /// `\r\n` for the terminal and its last line ended, after a dim line
    /// saying whose it is when it is a jump host's (or the device's after
    /// one). The host key of the hop was accepted before it could be sent
    /// (the key exchange comes first), but it is still device output: its
    /// control sequences reach the terminal as they are. It never becomes
    /// a login question: those come only from the protocol. One that would
    /// go past [`MAX_BANNERS`] is left out, and all after it.
    fn show(&self, banner: &str) {
        if banner.is_empty() {
            return;
        }
        let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = *left else {
            return;
        };
        let mut shown = Vec::with_capacity(banner.len() + 64);
        let whose = match &self.jump_host {
            Some(name) => {
                self.banners.jump_host_shown.store(true, Ordering::Relaxed);
                // The name is a file's in the workspace, which must not
                // drive the terminal.
                let name = name.replace(char::is_control, " ");
                Some(format!("the jump host {name}"))
            }
            None if self.banners.jump_host_shown.load(Ordering::Relaxed) => {
                Some("the device".to_owned())
            }
            None => None,
        };
        if let Some(whose) = whose {
            shown.extend_from_slice(
                format!("\x1b[2m--- login banner of {whose} ---\x1b[0m\r\n").as_bytes(),
            );
        }
        shown.extend_from_slice(&terminal_line_ends(banner.as_bytes()));
        if !shown.ends_with(b"\n") {
            shown.extend_from_slice(b"\r\n");
        }
        *left = room.checked_sub(shown.len());
        if left.is_none() {
            shown = b"\x1b[0m\x1b[2m--- the rest of the login banner is too long and is left out \
                ---\x1b[0m\r\n"
                .to_vec();
        }
        let _ = self.banners.events.send(SessionEvent::Output(shown));
    }
}

/// `text` with every line feed not already after a carriage return
/// preceded by one.
fn terminal_line_ends(text: &[u8]) -> Vec<u8> {
    let mut ended = Vec::with_capacity(text.len() + text.len() / 16);
    let mut previous = None;
    for &byte in text {
        if byte == b'\n' && previous != Some(b'\r') {
            ended.push(b'\r');
        }
        ended.push(byte);
        previous = Some(byte);
    }
    ended
}

/// Asks about the host keys of every hop of a session, one at a time.
type SharedAsker = Arc<Mutex<HostKeyAsker>>;

/// The agent a session forwards, shared by the connection's handler and
/// whoever logs in over it.
#[derive(Clone)]
struct ForwardedAgent {
    /// The one its target names until an agent's key has logged in, then the
    /// agent that holds that key (#543).
    which: Arc<std::sync::Mutex<SshAgent>>,
    /// What tells the agent which server its requests come from; set before
    /// the login, so before the server can reach for the agent.
    binding: Arc<OnceLock<AgentSessionBinding>>,
    /// The places of its connections to the agent.
    places: Arc<Semaphore>,
}

impl ForwardedAgent {
    fn new(which: SshAgent) -> Self {
        Self {
            which: Arc::new(std::sync::Mutex::new(which)),
            binding: Arc::default(),
            places: Arc::new(Semaphore::new(AGENT_CONNECTIONS_MAX)),
        }
    }
}

/// How many connections to the agent a session's device holds at once, and
/// how many all sessions' together: the device decides how many it opens.
const AGENT_CONNECTIONS_MAX: usize = 32;
static ALL_AGENT_CONNECTIONS: Semaphore = Semaphore::const_new(128);

/// Why the connection could not be set up.
#[derive(Debug)]
pub(super) enum ClientError {
    Ssh(russh::Error),
    /// The host key was refused, or could not be checked.
    Refused(OpenError),
}

impl From<russh::Error> for ClientError {
    fn from(error: russh::Error) -> Self {
        Self::Ssh(error)
    }
}

/// Refuses a channel that nobody here asked for.
async fn refuse(reply: client::ChannelOpenHandle) {
    reply
        .reject(ChannelOpenFailure::AdministrativelyProhibited)
        .await;
}

impl client::Handler for Client {
    type Error = ClientError;

    /// A program on the server uses the forwarded agent: the channel is
    /// joined to a fresh connection to the local agent, if the session
    /// forwards one and the policy (still) allows it.
    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let allowed = policy::in_force().agent_forwarding();
        let agent = self.forward_agent.as_ref();
        let binding = agent.and_then(|agent| agent.binding.get());
        let (Some(agent), Some(binding), Ok(allowed)) = (agent, binding, allowed) else {
            refuse(reply).await;
            return Ok(());
        };
        let places = (
            agent.places.clone().try_acquire_owned(),
            ALL_AGENT_CONNECTIONS.try_acquire(),
        );
        let (Ok(place), Ok(of_all)) = places else {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        };
        let which = agent
            .which
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Ok(local) = agent::connect_stream(&which, binding, allowed).await else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _places = (place, of_all);
            agent::join(channel.into_stream(), local).await;
        });
        Ok(())
    }

    /// The device took a connection for a remote forward: carried if this
    /// session requested a forward listening there (and the user approved
    /// it), refused otherwise, as a channel nobody asked for.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let forwarded = forward::Forwarded { channel, reply };
        let refused = match self
            .opens
            .remote_forwards
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            Some(forwards) => forwards.forwarded(forwarded, connected_address, connected_port),
            None => Some((forwarded, ChannelOpenFailure::AdministrativelyProhibited)),
        };
        if let Some((refused, reason)) = refused {
            refused.reply.reject(reason).await;
        }
        Ok(())
    }

    /// A program on the device wants the X server: carried if this session
    /// forwards X11 (#687), refused otherwise.
    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        match &self.opens.x11 {
            Some(x11) => x11.take(channel, reply).await,
            None => refuse(reply).await,
        }
        Ok(())
    }

    // The channels below are for a client to open, never for a server.
    // Without these, russh would take them, and what they send with them.

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse(reply).await;
        Ok(())
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<client::Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse(reply).await;
        Ok(())
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<client::Msg>,
        _socket_path: &str,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse(reply).await;
        Ok(())
    }

    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _channel: Channel<client::Msg>,
        _socket_path: &str,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse(reply).await;
        Ok(())
    }

    /// Shows the login banner, for a terminal session (#134).
    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let opener = self
            .opener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(banners) = opener.as_ref().and_then(|opener| opener.banners.as_ref()) {
            banners.show(banner);
        }
        Ok(())
    }

    /// Trusts a known key, or a host certificate a trusted authority signed
    /// for this host; asks the user about an unknown or changed key. A
    /// certificate that is not accepted falls back to the key inside it, as
    /// in OpenSSH, and the question says why.
    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Used only once the login has gone on, so once it was accepted.
        *self
            .shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(match presented {
            PublicKeyOrCertificate::PublicKey { key, hash_alg } => {
                PublicKeyOrCertificate::PublicKey {
                    key: key.clone(),
                    hash_alg: *hash_alg,
                }
            }
            PublicKeyOrCertificate::Certificate(certificate) => {
                PublicKeyOrCertificate::Certificate(certificate.clone())
            }
        });
        if names_a_revoked_key(presented, &self.revoked) {
            return Err(ClientError::Refused(OpenError::KnownHosts(format!(
                "the host key of {}:{} is revoked in the known hosts (@revoked); the connection was refused",
                self.host, self.port
            ))));
        }
        let (key, certificate) = match presented {
            PublicKeyOrCertificate::PublicKey { key, .. } => (key.clone(), None),
            PublicKeyOrCertificate::Certificate(certificate) => {
                match host_certificate_problem(certificate, &self.host, &self.authorities) {
                    None => return Ok(true),
                    Some(problem) => (
                        PublicKey::new(certificate.public_key().clone(), ""),
                        Some(problem.into_boxed_str()),
                    ),
                }
            }
        };
        let key = &key;
        let unusable =
            |error: KnownHostsError| ClientError::Refused(OpenError::KnownHosts(error.to_string()));
        let stored = match self
            .known_hosts
            .check(&self.host, self.port, key)
            .map_err(unusable)?
        {
            HostKeyStatus::Trusted => return Ok(true),
            HostKeyStatus::Unknown => Vec::new(),
            HostKeyStatus::Changed { stored } => stored,
        };
        let question = HostKeyQuestion {
            stored,
            certificate,
            cannot_remember: crate::known_hosts::not_rememberable(&self.host).map(Into::into),
            ..HostKeyQuestion::about(&self.host, self.port, HostKey::of(key))
        };
        let changed = question.changed();
        let asker = self
            .opener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|opener| opener.asker.clone());
        let decision = match asker {
            Some(asker) => asker.lock().await.ask(question).await,
            None => None,
        };
        match decision {
            Some(HostKeyDecision::TrustAndRemember) => {
                self.known_hosts
                    .remember(&self.host, self.port, key)
                    .map_err(unusable)?;
                Ok(true)
            }
            Some(HostKeyDecision::TrustOnce) => Ok(true),
            Some(HostKeyDecision::Cancel) | None => Err(ClientError::Refused(if changed {
                OpenError::HostKeyChanged
            } else {
                OpenError::HostKeyNotTrusted
            })),
        }
    }

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        *self
            .negotiated
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(names.clone());
        Ok(())
    }

    /// Notes why an established connection ended, then does as russh's
    /// default does.
    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let refused = matches!(
            &reason,
            client::DisconnectReason::ReceivedDisconnect(info) if refuses_the_login(info)
        );
        let (lost, result) = match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => (
                Lost::Closed {
                    message: info.message,
                },
                Ok(()),
            ),
            client::DisconnectReason::Error(error) => {
                let lost = match &error {
                    ClientError::Ssh(russh::Error::KeepaliveTimeout) => Lost::NotAnswering,
                    ClientError::Ssh(error) => Lost::Broken(error.to_string()),
                    ClientError::Refused(error) => Lost::Broken(error.to_string()),
                };
                (lost, Err(error))
            }
        };
        // For a login cut short: the socket closing under it is the device
        // hanging up.
        let hung_up = matches!(
            &result,
            Err(ClientError::Ssh(russh::Error::IO(error))) if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
            )
        );
        *self
            .ended
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Farewell {
            why: if hung_up {
                Lost::Closed {
                    message: String::new(),
                }
            } else {
                lost.clone()
            },
            refused,
        });
        if let Some(followed) = &self.followed {
            followed.ended.send_replace(Some(lost));
        }
        self.heard.ended();
        result
    }

    // The three ways a device ends a channel in order.

    async fn exit_status(
        &mut self,
        channel: ChannelId,
        _exit_status: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.channel_ended(channel);
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.channel_ended(channel);
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.channel_ended(channel);
        Ok(())
    }
}

/// An open shell: the connection, its channel, and anything the shell sent
/// before it was confirmed.
struct Shell {
    connection: Handle<Client>,
    /// The connections to the jump hosts, in connect order; the session's
    /// own, or its uses of shared ones (#125).
    jumps: Jumps,
    /// Closes the channel its connection goes over, if a shared connection
    /// to a jump host carries it (#125).
    cut: Option<HopCut>,
    channel: Channel<client::Msg>,
    early_output: Vec<u8>,
    /// What each connection agreed on, jump hosts first.
    algorithms: Vec<NegotiatedAlgorithms>,
    /// The proxy command that carries the first hop, if one does: ended
    /// with the session, whether or not it ends its output (#127).
    proxy_command: CommandGuard,
    /// The address the device's socket is connected to, when this
    /// computer connects straight to it (#352).
    address: Option<std::net::IpAddr>,
}

/// What ends the proxy command that carries a chain's first hop, if one
/// does, when dropped (#127).
type CommandGuard = Option<super::proxy_command::CommandGuard>;

/// Runs one SSH session over `link` until it ends.
pub(super) async fn run(
    target: SshTarget,
    known_hosts: KnownHosts,
    link: &mut Link,
) -> CloseReason {
    let requested_size = link.size;
    // The questions, and the login banners a terminal shows (#134), come
    // through one channel, so they reach the owner in the order the hops
    // sent them: a banner arrives before the answer to the login request
    // that a question follows.
    let (opening_tx, mut opening) = mpsc::unbounded_channel();
    let (mut prompter, asker, replies) = link.askers_into(&opening_tx);
    if link.login_banner {
        prompter.banners = Some(Banners::new(opening_tx));
    } else {
        drop(opening_tx);
    }
    let opened = {
        let opens = ServerOpens {
            remote_forwards: Some(Arc::downgrade(&link.forwards)),
            x11: link.x11.clone(),
        };
        let opening_shell = open_shell(
            &target,
            known_hosts,
            asker,
            requested_size,
            &mut prompter,
            opens,
        );
        tokio::pin!(opening_shell);
        loop {
            tokio::select! {
                biased;
                Some(event) = opening.recv() => link.opening(event),
                opened = &mut opening_shell => break opened,
                () = link.close_requested(&replies) => return CloseReason::ClosedLocally,
            }
        }
    };
    // Shown before the session connects, or before it says why it failed.
    while let Ok(event) = opening.try_recv() {
        link.opening(event);
    }
    let Shell {
        connection,
        jumps,
        cut,
        channel,
        early_output,
        algorithms,
        proxy_command: _proxy_command,
        address,
    } = match opened {
        Ok(shell) => shell,
        Err(error) => return failed_to_open(error),
    };
    link.reached(address);
    link.goes_through(jumps.shared(), jumps.used_again.clone());

    link.algorithms(algorithms);
    let opened = OpenedChannel {
        channel: Unclaimed::new(channel),
        early_output,
    };
    // The forwards (#21) listen while the shell runs, over its connection.
    // What the device takes to answer for a remote one holds nothing up
    // (#528).
    let connection = Arc::new(connection);
    let device = DeviceConnection {
        connection: connection.clone(),
        timeout: target.connect_timeout,
    };
    link.start_forwards(device.clone()).await;
    let x11 = link.x11.clone();
    let ended = pump(
        link,
        opened,
        requested_size,
        Some(&device),
        target.terminal_type,
        Asks {
            agent: target.agent_forwarding,
            x11: x11.as_deref(),
            timeout: target.connect_timeout,
        },
        target.anti_idle.as_ref(),
    )
    .await;
    link.end_forwards().await;
    match ended {
        Ended::Here => close(&connection, jumps).await,
        Ended::Exited(exit_status) => {
            close(&connection, jumps).await;
            CloseReason::RemoteExited { exit_status }
        }
        Ended::There(CloseReason::ConnectionLost) => {
            if cut.as_ref().is_some_and(HopCut::not_read) {
                return CloseReason::OutputNotRead;
            }
            jumps
                .why_ended()
                .await
                .unwrap_or(CloseReason::ConnectionLost)
        }
        Ended::There(reason) => reason,
    }
}

/// Why a session that failed with `error` ended: the user closing the
/// shared connection it was opened over is no failure (#125).
pub(super) fn failed_to_open(error: OpenError) -> CloseReason {
    match error {
        OpenError::JumpHostClosed { name } => CloseReason::JumpHostClosed { name },
        error => CloseReason::Failed(error),
    }
}

/// A terminal session's connection to the device, or one without a
/// terminal, for its forwards to open channels on.
#[derive(Clone)]
pub(super) struct DeviceConnection {
    connection: Arc<Handle<Client>>,
    /// The device's connect timeout: how long it may take to reach a
    /// destination.
    timeout: Duration,
}

impl DeviceConnection {
    /// A session channel. One opened once nobody waits for it, after the
    /// connect timeout or because this was dropped, is closed
    /// ([`Unclaimed`]).
    pub(super) async fn session(&self) -> Result<Unclaimed, russh::ChannelOpenFailure> {
        match self.open_session().await {
            Some(Ok(channel)) => Ok(channel),
            Some(Err(russh::Error::ChannelOpenFailure(reason))) => Err(reason),
            _ => Err(russh::ChannelOpenFailure::ConnectFailed),
        }
    }

    /// [`Self::session`]; `None` when the device did not answer in time.
    async fn open_session(&self) -> Option<Result<Unclaimed, russh::Error>> {
        let connection = self.connection.clone();
        let (answer, answered) = oneshot::channel();
        tokio::spawn(async move {
            let opened = connection.channel_open_session().await;
            let _ = answer.send(opened.map(Unclaimed::new));
        });
        tokio::time::timeout(self.timeout, answered)
            .await
            .ok()?
            .ok()
    }

    /// The device's connect timeout.
    pub(super) fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Asks the device to listen on `address` port `port` and send back
    /// what it takes there (`tcpip-forward`): the port it listens on (the
    /// one it picked, for 0), or why it does not.
    /// A device that answers once nobody waits for it, after the connect
    /// timeout or because this was dropped, is told to listen no more (the
    /// request runs on in its own task): it is never left listening for a
    /// forward nobody carries.
    pub(super) async fn tcpip_forward(
        &self,
        address: &str,
        port: u32,
    ) -> Result<u32, forward::NotGranted> {
        let connection = self.connection.clone();
        let address = address.to_owned();
        let (answer, mut answered) = oneshot::channel();
        tokio::spawn(async move {
            let given = connection.tcpip_forward(address.clone(), port).await;
            if let Err(Ok(given)) = answer.send(given) {
                let cancelled = if port == 0 { given } else { port };
                let _ = connection.cancel_tcpip_forward(address, cancelled).await;
            }
        });
        let answer = match tokio::time::timeout(self.timeout, &mut answered).await {
            Ok(answer) => answer.ok(),
            Err(_) => {
                // Closed first, so that an answer coming right now is either
                // taken here or cancelled there.
                answered.close();
                match answered.try_recv() {
                    Ok(answer) => Some(answer),
                    Err(_) => {
                        return Err(forward::NotGranted::Because(format!(
                            "no answer within {} s",
                            self.timeout.as_secs_f64()
                        )))
                    }
                }
            }
        };
        match answer {
            Some(Ok(port)) => Ok(port),
            Some(Err(russh::Error::RequestDenied)) => Err(forward::NotGranted::Because(
                "it does not allow it, or the port is taken there".into(),
            )),
            // russh has no other error for it than that the connection has
            // ended.
            Some(Err(_)) | None => Err(forward::NotGranted::ConnectionLost),
        }
    }

    /// Tells the device to listen no more on `address` port `port`; its
    /// answer is not waited for longer than the connect timeout.
    pub(super) async fn cancel_tcpip_forward(&self, address: &str, port: u32) {
        let _ = tokio::time::timeout(
            self.timeout,
            self.connection.cancel_tcpip_forward(address, port),
        )
        .await;
    }

    /// A channel to `host:port` as the device reaches them, for a program
    /// that connected from `from`. It is opened by a task of its own: a
    /// channel the device opens once nobody waits for it, after the connect
    /// timeout or because this was dropped, is closed ([`Unclaimed`]).
    pub(super) async fn direct_tcpip(
        &self,
        host: &str,
        port: u16,
        from: std::net::SocketAddr,
    ) -> Result<Unclaimed, forward::Refusal> {
        let connection = self.connection.clone();
        let destination = host.to_owned();
        let (answer, answered) = oneshot::channel();
        tokio::spawn(async move {
            let opened = connection
                .channel_open_direct_tcpip(
                    destination,
                    u32::from(port),
                    from.ip().to_string(),
                    u32::from(from.port()),
                )
                .await;
            let _ = answer.send(opened.map(Unclaimed::new));
        });
        // Without an answer, the task has gone with the app's runtime.
        let answered = async { answered.await.unwrap_or(Err(russh::Error::Disconnect)) };
        let refused = |reason: String, socks_reply| forward::Refusal {
            reason: format!("the device could not reach {host} port {port} ({reason})"),
            socks_reply,
        };
        match tokio::time::timeout(self.timeout, answered).await {
            Ok(Ok(channel)) => Ok(channel),
            Ok(Err(error)) => {
                let reply = match &error {
                    russh::Error::ChannelOpenFailure(
                        ChannelOpenFailure::AdministrativelyProhibited,
                    ) => forward::SOCKS_NOT_ALLOWED,
                    russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => {
                        forward::SOCKS_CONNECTION_REFUSED
                    }
                    _ => forward::SOCKS_GENERAL_FAILURE,
                };
                let reason = if self.connection.is_closed() {
                    "the connection to it was lost".into()
                } else {
                    forwarding_failure(&error)
                };
                Err(refused(reason, reply))
            }
            Err(_) => Err(refused(
                format!("no answer within {} s", self.timeout.as_secs_f64()),
                forward::SOCKS_HOST_UNREACHABLE,
            )),
        }
    }
}

/// Runs a second channel over `link`: asks the session it is on (through
/// `parent`, its commands) for another shell, then carries it until it
/// ends. Closing it closes only the channel. `asks`: what the channel asks
/// for beside the shell, if that connection forwards it (a duplicated
/// terminal does; a job's channel never does).
pub(super) async fn run_channel(
    parent: Option<mpsc::UnboundedSender<Command>>,
    asks: ShellAsks,
    link: &mut Link,
) -> CloseReason {
    let not_open = || {
        CloseReason::Failed(OpenError::Protocol(
            "the session it was to open on is not connected".into(),
        ))
    };
    let requested_size = link.size;
    let (reply, opened) = oneshot::channel();
    let asked = parent.is_some_and(|parent| {
        parent
            .send(Command::OpenChannel {
                size: requested_size,
                asks,
                reply,
            })
            .is_ok()
    });
    if !asked {
        return not_open();
    }
    let opened = tokio::select! {
        opened = opened => opened,
        () = link.closed_while_waiting() => return CloseReason::ClosedLocally,
    };
    let opened = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => return CloseReason::Failed(error),
        // The session ended before opening it.
        Err(_) => {
            return CloseReason::Failed(OpenError::Protocol(
                "the session it was to open on ended first".into(),
            ))
        }
    };
    match pump(
        link,
        opened,
        requested_size,
        None,
        TerminalType::default(),
        Asks::default(),
        None,
    )
    .await
    {
        Ended::Here => CloseReason::ClosedLocally,
        Ended::Exited(exit_status) => CloseReason::RemoteExited { exit_status },
        Ended::There(reason) => reason,
    }
}

/// A shell channel just started, and what it printed meanwhile. The tab it
/// is for may be closed by the time it starts.
pub(super) struct OpenedChannel {
    channel: Unclaimed,
    early_output: Vec<u8>,
}

/// How [`pump`] ended.
enum Ended {
    /// From this side: the owner closed the session, or went away. A
    /// second channel has been closed.
    Here,
    /// The device closed the channel, with this exit status if it gave one.
    Exited(Option<u32>),
    /// For this reason (the connection was lost, or the shell exited and
    /// the connection ended).
    There(CloseReason),
}

/// [`Ended::Here`], once a second channel (`second`) is closed.
async fn ended_here(outgoing: &ChannelWriteHalf<client::Msg>, second: bool) -> Ended {
    if second {
        let _ = outgoing.close().await;
    }
    Ended::Here
}

/// Carries the shell channel `opened` over `link` (connected from now on)
/// until it ends. `connection`, for the session's own channel, is what
/// second channels are opened on; without it, the channel is a second
/// channel, closed when this side ends it.
async fn pump(
    link: &mut Link,
    opened: OpenedChannel,
    requested_size: TerminalSize,
    connection: Option<&DeviceConnection>,
    terminal_type: TerminalType,
    forwards: Asks<'_>,
    anti_idle: Option<&AntiIdle>,
) -> Ended {
    let OpenedChannel {
        channel,
        early_output,
    } = opened;
    let (mut incoming, outgoing) = channel.take().split();
    let second = connection.is_none();

    link.state(SessionState::Connected);
    if link.size != requested_size && resize(&outgoing, link.size).await.is_err() {
        return Ended::There(CloseReason::ConnectionLost);
    }
    if !early_output.is_empty() && !link.output(early_output) {
        return ended_here(&outgoing, second).await;
    }

    // Input is sent one piece at a time while output keeps being read. A
    // piece larger than the remote window waits for the device to make room,
    // and the device may not make room until its own output (such as the echo
    // of that input) has been read.
    let mut unsent: VecDeque<super::Input> = VecDeque::new();
    let mut sending: Option<Sending<'_>> = None;
    // Second channels asked for, opened one at a time, each answering its
    // asker when done.
    let mut asked: VecDeque<(TerminalSize, ShellAsks, ChannelReply)> = VecDeque::new();
    let mut opening: Option<Opening<'_>> = None;
    let mut exit_status = None;
    let flow = link.flow();
    // Anti-idle (#111) is the session's own: a second channel has none.
    let mut idle = connection.and(AntiIdleTimer::new(anti_idle));
    // An anti-idle string waiting for its turn: it goes after what the user
    // wrote, and whether it may go is asked right before (#111).
    let mut idle_text: Option<Vec<u8>> = None;
    // File transfers (#135, #136). The channel is read whether or not the
    // transfer can take what comes: russh stops sending for a channel nobody
    // reads.
    let mut files = modem::Driver::default();
    let ended = loop {
        let written = unsent.is_empty() && sending.is_none();
        let step = files.step(written, modem::Line::Ready, link);
        if !step.to_device.is_empty() {
            unsent.push_back(super::Input::free(step.to_device));
        }
        if !step.to_terminal.is_empty() && !link.output(step.to_terminal) {
            break Ended::Here;
        }
        let files_due = files.due().map(tokio::time::Instant::from_std);
        if sending.is_none() {
            let next = unsent.pop_front().or_else(|| {
                idle_text
                    .take()
                    .and_then(|bytes| link.anti_idle_input(&bytes))
            });
            if let Some(input) = next {
                // Counted against the session's input until the device's
                // window took it (#98).
                let (bytes, held) = input.into_parts();
                let outgoing = &outgoing;
                sending = Some(Box::pin(async move {
                    let sent = outgoing.data_bytes(bytes).await;
                    drop(held);
                    sent
                }));
            }
        }
        if opening.is_none() {
            if let (Some(connection), Some((size, asks, reply))) = (connection, asked.pop_front()) {
                // Only a channel that asks for it, on a connection that
                // forwards it.
                let asks = Asks {
                    agent: asks.agent && forwards.agent,
                    x11: forwards.x11.filter(|_| asks.x11),
                    timeout: forwards.timeout,
                };
                opening = Some(Box::pin(async move {
                    let _ =
                        reply.send(start_second_shell(connection, size, terminal_type, asks).await);
                }));
            }
        }
        tokio::select! {
            sent = finish(&mut sending) => {
                if sent.is_err() {
                    break Ended::There(CloseReason::ConnectionLost);
                }
            }
            () = finish(&mut opening) => {}
            () = AntiIdleTimer::tick(&mut idle) => {
                let plan = &idle.as_ref().expect("a tick came from the timer").plan;
                match &plan.send {
                    // A keepalive request that asks for no answer: the
                    // device shows nothing.
                    None => {
                        if let Some(connection) = connection {
                            // `want_reply: false` still queues a pending
                            // global request in russh 0.65.4: no public
                            // call avoids it.
                            if connection.connection.send_keepalive(false).await.is_err() {
                                break Ended::There(CloseReason::ConnectionLost);
                            }
                        }
                    }
                    // Typed into the device: never into a group member,
                    // nor into a transfer.
                    Some(text) if !files.has_the_line() => {
                        idle_text = Some(text.bytes().to_vec());
                    }
                    Some(_) => {}
                }
            }
            // What was typed during a transfer goes before anything else.
            command = files.command(link) => match command {
                held @ (Command::Write(_) | Command::Break) if files.busy() => files.hold(held),
                Command::Write(input) => {
                    // The user is at work: the wait for anti-idle starts again.
                    AntiIdleTimer::reset(&mut idle);
                    idle_text = None;
                    unsent.push_back(input);
                }
                Command::Resize(size) => {
                    if resize(&outgoing, size).await.is_err() {
                        break Ended::There(CloseReason::ConnectionLost);
                    }
                }
                // A second channel carries no others (dropping the reply
                // says so).
                Command::OpenChannel {
                    size,
                    asks,
                    reply,
                } => {
                    if connection.is_some() {
                        asked.push_back((size, asks, reply));
                    }
                }
                // Logged in already: nothing asked for these.
                // The manager sends breaks to serial sessions only.
                Command::Answer(_)
                | Command::HostKey(_)
                | Command::AgentForwarding(_)
                | Command::X11Forwarding(_)
                | Command::RemoteForward(_)
                | Command::Break => {}
                about_files @ (Command::Transfer { .. }
                | Command::CancelTransfer
                | Command::AnswerTransfer { .. }
                | Command::RefuseZmodem) => {
                    if files.take(about_files, link) {
                        idle_text = None;
                    }
                }
                Command::Close => break Ended::Here,
            },
            // Output is read only while the consumer is less than a window
            // behind (flow control); commands are taken regardless.
            message = async {
                flow.room_to_read().await;
                incoming.wait().await
            } => match message {
                Some(ChannelMsg::Data { data }) => {
                    let data = files.received(data.to_vec());
                    if !data.is_empty() {
                        let offer = files.offer(&data);
                        if !link.output(data) {
                            break Ended::Here;
                        }
                        files.tell(offer, link);
                    }
                }
                // Never part of a transfer's stream.
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if !link.output(data.to_vec()) {
                        break Ended::Here;
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status: status }) => exit_status = Some(status),
                Some(ChannelMsg::Close) => break Ended::Exited(exit_status),
                Some(_) => {}
                // The channel ended without the remote closing it: the
                // connection is gone, unless the shell had already exited.
                None if exit_status.is_some() => {
                    break Ended::There(CloseReason::RemoteExited { exit_status })
                }
                None => break Ended::There(CloseReason::ConnectionLost),
            },
            () = until(files_due), if files_due.is_some() => files.tick(link),
        }
    };
    let step = files.end(
        &match &ended {
            Ended::Here => CloseReason::ClosedLocally,
            Ended::Exited(exit_status) => CloseReason::RemoteExited {
                exit_status: *exit_status,
            },
            Ended::There(reason) => reason.clone(),
        },
        link,
    );
    if !step.to_terminal.is_empty() {
        link.output(step.to_terminal);
    }
    if step.ended && matches!(ended, Ended::Here) {
        // Closed from this side: the device is told to stop, after the
        // block going out, as telnet and serial sessions do. Behind a
        // console server its line outlives the session. What was typed
        // meanwhile is not sent.
        let _ = tokio::time::timeout(CLOSE_FLUSH, async {
            if sending.is_some() {
                let _ = finish(&mut sending).await;
            }
            let _ = outgoing.data_bytes(step.to_device).await;
            // The device answers once it has read that far: a
            // connection dropped with its data unread is reset, and
            // the cancel lost with it.
            if let Some(connection) = connection {
                tokio::select! {
                    _ = connection.connection.send_ping() => {}
                    () = async { while incoming.wait().await.is_some() {} } => {}
                }
            }
        })
        .await;
    }
    drop(sending);
    match ended {
        Ended::Here => ended_here(&outgoing, second).await,
        ended => ended,
    }
}

/// How long a session closed from this side during a transfer waits for the
/// device to take the cancel.
const CLOSE_FLUSH: Duration = Duration::from_secs(2);

/// Resolves at `deadline`; never without one.
async fn until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// A piece of input on its way to the device.
type Sending<'a> = Pin<Box<dyn Future<Output = Result<(), russh::Error>> + Send + 'a>>;

/// A second channel being opened; answers its asker when done.
type Opening<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Where a second channel, once open, goes.
type ChannelReply = oneshot::Sender<Result<OpenedChannel, OpenError>>;

/// Resolves when the piece being sent (or the work being done), if any, is
/// done; never if there is none. Dropping this future does not abandon it.
async fn finish<T>(sending: &mut Option<Pin<Box<dyn Future<Output = T> + Send + '_>>>) -> T {
    match sending {
        Some(in_flight) => {
            let sent = in_flight.await;
            *sending = None;
            sent
        }
        None => std::future::pending().await,
    }
}

/// The secret to log in with, ready to use.
enum Login<'a> {
    Password(&'a str),
    /// A key file, with the OpenSSH certificate beside it if there is one.
    Key(
        Arc<PrivateKey>,
        Option<Box<Certificate>>,
        &'a std::path::Path,
    ),
    /// The agents' keys in the order to try, and the key a profile named
    /// that no agent holds.
    Agent(Vec<agent::Agent>, Option<String>),
    /// Ask the user, once connected.
    Ask,
    /// An encrypted key file that has no passphrase to open it: ask the
    /// user for one, once connected (#121).
    Passphrase(&'a std::path::Path, Option<&'a KeyOwner>),
}

/// Reads the private key, or reaches the agent, if the target logs in with
/// one, before anything goes over the network.
async fn login(auth: &SshAuth) -> Result<Login<'_>, OpenError> {
    match auth {
        SshAuth::Password(password) => Ok(Login::Password(password)),
        // Resolved by the caller; without its secret it is as a prompt.
        SshAuth::Prompt | SshAuth::Managed(_) => Ok(Login::Ask),
        SshAuth::Agent(which) => {
            let (agents, missing) = agent::open(which, None).await.map_err(OpenError::Agent)?;
            Ok(Login::Agent(agents, missing))
        }
        SshAuth::AgentKey(which, choice) => {
            let (agents, missing) = agent::open(which, Some(choice))
                .await
                .map_err(OpenError::Agent)?;
            Ok(Login::Agent(agents, missing))
        }
        SshAuth::PrivateKey {
            key_file,
            passphrase,
            owner,
        } => {
            let unusable = |reason: String| OpenError::PrivateKey {
                file: key_file.display().to_string(),
                reason,
            };
            let stored = passphrase.as_deref().filter(|p| !p.is_empty());
            // A passphrase given in this run of the app opens the key when
            // none is stored; if it no longer does, it is asked for again.
            let mut given = if stored.is_none() {
                passphrase::remembered(key_file)
            } else {
                None
            };
            let passphrase = stored.or(given.as_deref());
            let outcome = load_secret_key(key_file, passphrase);
            let result = match outcome {
                Ok(key) => {
                    let certificate = certificate_beside(key_file, &key).map(Box::new);
                    Ok(Login::Key(Arc::new(key), certificate, key_file))
                }
                Err(russh::keys::Error::KeyIsEncrypted) if passphrase.is_none() => {
                    Ok(Login::Passphrase(key_file, owner.as_deref()))
                }
                Err(russh::keys::Error::KeyIsEncrypted) => {
                    Err(unusable("it is encrypted and no passphrase is set".into()))
                }
                Err(russh::keys::Error::IO(error)) => Err(unusable(error.to_string())),
                Err(_) if stored.is_none() && passphrase.is_some() => {
                    // The remembered one is stale.
                    passphrase::forget(key_file);
                    Ok(Login::Passphrase(key_file, owner.as_deref()))
                }
                Err(error) if passphrase.is_some() => Err(unusable(format!(
                    "wrong passphrase, or not a private key ({error})"
                ))),
                Err(error) => Err(unusable(error.to_string())),
            };
            given.zeroize();
            result
        }
    }
}

/// Asks for the passphrase of the key file `key_file` until one opens it,
/// up to [`PASSPHRASE_ATTEMPTS`] times, and does with the right one what the
/// user chose (#121).
async fn ask_passphrase(
    key_file: &std::path::Path,
    owner: Option<&KeyOwner>,
    prompter: &mut Prompter,
) -> Result<(Arc<PrivateKey>, Option<Box<Certificate>>), OpenError> {
    let file = key_file.display().to_string();
    let unusable = |reason: String| OpenError::PrivateKey {
        file: file.clone(),
        reason,
    };
    let mut wrong = false;
    for attempt in 1..=PASSPHRASE_ATTEMPTS {
        let lead = if wrong { "Wrong passphrase. " } else { "" };
        // A lock of the vault while the card waits: nothing is remembered.
        let as_of = passphrase::generation();
        let mut answers = prompter
            .ask(LoginPrompt {
                id: QuestionId::default(),
                name: "Key passphrase".into(),
                instructions: format!(
                    "{lead}The private key {file} is encrypted. Try {attempt} of {PASSPHRASE_ATTEMPTS}; Cancel stops."
                ),
                questions: vec![
                    LoginQuestion {
                        text: "Passphrase: ".into(),
                        echo: false,
                    },
                    // What to do with it: not shown as a question.
                    LoginQuestion {
                        text: "Keep: ".into(),
                        echo: true,
                    },
                ],
                passphrase: Some(PassphraseAsk {
                    key_file: file.clone(),
                    profile: owner.map(|owner| owner.profile.clone()),
                    attempt,
                    attempts: PASSPHRASE_ATTEMPTS,
                    wrong,
                }),
                device: None,
                sent_to: None,
            })
            .await
            .ok_or_else(|| unusable("no passphrase was given".into()))?;
        let keep = passphrase::Keep::from_answer(&answers.pop().unwrap_or_default());
        let mut given = answers.pop().unwrap_or_default();
        let opened = load_secret_key(key_file, Some(given.as_str()));
        let result = match opened {
            Ok(key) => {
                if keep != passphrase::Keep::Once
                    && !passphrase::remember_as_of(key_file, &given, as_of)
                {
                    prompter.notice(
                        "the vault was locked, so the passphrase is not remembered: it opens the key for this login only",
                    );
                }
                if keep == passphrase::Keep::Profile {
                    // Not being able to save is no failure of the login:
                    // the user is told, and the key opens anyway.
                    match passphrase::save(key_file, owner, &given) {
                        Ok(()) => {}
                        Err(why) => prompter.notice(&format!(
                            "the passphrase could not be saved in the profile: {why}"
                        )),
                    }
                }
                let certificate = certificate_beside(key_file, &key).map(Box::new);
                Some((Arc::new(key), certificate))
            }
            Err(russh::keys::Error::IO(error)) => {
                given.zeroize();
                return Err(unusable(error.to_string()));
            }
            Err(_) => None,
        };
        given.zeroize();
        if let Some(opened) = result {
            return Ok(opened);
        }
        wrong = true;
    }
    Err(unusable(format!(
        "wrong passphrase {PASSPHRASE_ATTEMPTS} times"
    )))
}

/// The OpenSSH certificate of the key file `key_file`: the file beside it
/// named as `ssh-keygen -s` names it (`id_ed25519-cert.pub`), if it is
/// there, reads as a certificate and is for this key. Otherwise none, as
/// with OpenSSH: the key logs in on its own.
fn certificate_beside(key_file: &std::path::Path, key: &PrivateKey) -> Option<Certificate> {
    let mut name = key_file.as_os_str().to_owned();
    name.push("-cert.pub");
    let text = std::fs::read_to_string(std::path::PathBuf::from(name)).ok()?;
    let certificate = Certificate::from_openssh(text.trim()).ok()?;
    (certificate.public_key() == key.public_key().key_data()).then_some(certificate)
}

/// Logs in with `login`, then with keyboard-interactive if the server offers
/// it and asks for more (a one-time code after the password), takes no
/// password method (devices that ask for the password that way), refused
/// the password (an authentication server that answers only over
/// keyboard-interactive: a challenge, an expired password) or refused the
/// private key (as OpenSSH's client does). Each method is tried once. A
/// refused agent is reported as such instead: the user retries knowing why.
/// Keyboard-interactive questions go to the user through `prompter`,
/// except one lone hidden password question, which gets the target's
/// password; a round of keyboard-interactive that asked the user nothing
/// leaves the first refusal as the news. Once in, says whether the login's
/// password is good for another login ([`OwnPassword`]).
///
/// `proved` is told the key the server took, as the only step or one of
/// them (#125).
async fn authenticate(
    connection: &mut Handle<Client>,
    username: &str,
    login: Login<'_>,
    prompter: &mut Prompter,
    ended: &EndedWhy,
    proved: &mut Option<Identity>,
) -> Result<OwnPassword, OpenError> {
    // Learn which methods the server takes (some let anyone in).
    let offered = match connection
        .authenticate_none(username)
        .await
        .map_err(protocol)?
    {
        AuthResult::Success => return Ok(OwnPassword::Stands),
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };
    // Asked now, after the device's login banner (#134).
    let asked;
    let login = match login {
        Login::Ask => {
            asked = ask_login(username, prompter).await?;
            Login::Password(asked.1.as_str())
        }
        // A key cannot log in here: its passphrase is not asked for, and
        // the login goes on as a refused key's does (below).
        Login::Passphrase(..) if !offered.contains(&MethodKind::PublicKey) => login,
        Login::Passphrase(key_file, owner) => {
            let (key, certificate) = ask_passphrase(key_file, owner, prompter).await?;
            Login::Key(key, certificate, key_file)
        }
        login => login,
    };

    // A key or agent the server may accept as the first of two steps.
    let key_first = matches!(login, Login::Key(..) | Login::Agent(..));
    let mut password_for_prompt = None;
    let mut agent_error = None;
    // Whether a refusal leads on to keyboard-interactive.
    let mut ask_after_refusal = false;
    // Whether the password method was tried.
    let mut password_tried = false;
    // The device took the password at its own question the last time, not by
    // the password method (#488).
    let asks_itself = offered.contains(&MethodKind::KeyboardInteractive)
        && prompter.pass.as_ref().is_some_and(LoginPass::asks_itself);
    let result = match login {
        Login::Password(password) if offered.contains(&MethodKind::Password) && !asks_itself => {
            // Refused, keyboard-interactive may still take it (#123).
            password_for_prompt = Some(password);
            ask_after_refusal = true;
            password_tried = true;
            password_goes(connection, prompter).await?;
            connection
                .authenticate_password(username, password)
                .await
                .map_err(protocol)?
        }
        Login::Password(password) => {
            password_for_prompt = Some(password);
            ask_after_refusal = true;
            AuthResult::Failure {
                remaining_methods: offered,
                partial_success: false,
            }
        }
        // A login to ask for was asked for above; were it not,
        // keyboard-interactive would ask the user instead. A passphrase left
        // here means that the server takes no key: as after a key it
        // refused, keyboard-interactive may still log in.
        Login::Ask | Login::Passphrase(..) => {
            ask_after_refusal = true;
            AuthResult::Failure {
                remaining_methods: offered,
                partial_success: false,
            }
        }
        // The private half is in a security key, which signs (#124).
        Login::Key(key, certificate, key_file) if security_key::is_security_key(&key) => {
            ask_after_refusal = true;
            let (result, identity) =
                with_security_key(connection, username, key, certificate, key_file, prompter)
                    .await?;
            if !refused_outright(&result) {
                *proved = Some(identity);
            }
            result
        }
        Login::Key(key, certificate, _) => {
            ask_after_refusal = true;
            let mut result = None;
            // The certificate first: a server that trusts its authority
            // may not know the key itself. (russh signs with SHA-2 for one.)
            if let Some(certificate) = certificate {
                let identity = Identity::of_certificate(&certificate);
                let tried = connection
                    .authenticate_openssh_cert(username, key.clone(), *certificate)
                    .await
                    .map_err(protocol)?;
                if !refused_outright(&tried) {
                    *proved = Some(identity);
                    result = Some(tried);
                }
            }
            match result {
                Some(result) => result,
                None => {
                    let hash = rsa_hash(connection, key.algorithm()).await?;
                    let identity = Identity::of_key(key.public_key().clone()).signing_with(hash);
                    let tried = connection
                        .authenticate_publickey(username, PrivateKeyWithHashAlg::new(key, hash))
                        .await
                        .map_err(protocol)?;
                    if !refused_outright(&tried) {
                        *proved = Some(identity);
                    }
                    tried
                }
            }
        }
        Login::Agent(agents, missing) => {
            let (result, error) =
                with_agents(connection, username, agents, missing, proved).await?;
            agent_error = error;
            result
        }
    };
    let (remaining, partial_success) = match result {
        AuthResult::Success => {
            if password_tried {
                prompter.password_accepted(LoginMethod::Password);
            }
            return Ok(OwnPassword::Stands);
        }
        AuthResult::Failure {
            remaining_methods,
            partial_success,
        } => (remaining_methods, partial_success),
    };

    // russh answers a connection that ended as a refusal listing no
    // methods: a device that refuses lists those it takes (#118).
    if remaining.is_empty() && connection.is_closed() {
        return Err(ended_during_login(ended));
    }
    // Refused by the password method: the other one costs another failed
    // login, if the password is wrong (#488).
    let mut other_way = true;
    if password_tried {
        if partial_success {
            prompter.password_accepted(LoginMethod::Password);
        } else {
            if let Some(pass) = &mut prompter.pass {
                pass.refused();
            }
            other_way = prompter.may_try_the_other_way();
        }
    }
    if (partial_success || (ask_after_refusal && other_way))
        && remaining.contains(&MethodKind::KeyboardInteractive)
    {
        if password_tried && !partial_success {
            prompter.refused_password();
        }
        // An accepted password is not offered again: a password question
        // after it is a second factor's, for the user.
        let own = match password_for_prompt {
            Some(_) if partial_success => PasswordSoFar::Accepted,
            Some(password) => PasswordSoFar::NotSent(password),
            None => PasswordSoFar::None,
        };
        let interactive = keyboard_interactive(connection, username, own, prompter).await;
        let interactive = match interactive {
            // A device that allows few attempts hangs up on the second
            // method, or it is not tried as another host took over finding
            // out (#488): the refused password is still the news.
            Err(error)
                if password_tried
                    && !partial_success
                    && (connection.is_closed() || matches!(error, OpenError::NotTried(_))) =>
            {
                return Err(OpenError::AuthenticationFailed)
            }
            interactive => interactive?,
        };
        match interactive {
            // In all the same, by other answers: the password sent first was
            // refused, and would be again.
            Interactive::LoggedIn(_) if password_tried && !partial_success => {
                return Ok(OwnPassword::NotAgain)
            }
            Interactive::LoggedIn(password) => return Ok(password),
            Interactive::Refused { asked_user: true } => {
                return Err(OpenError::AuthenticationFailed)
            }
            // Refused without a question: the first refusal is the news.
            Interactive::Refused { asked_user: false } => {}
        }
        // No longer at its own question: the password method, once another
        // host has accepted the password (#488).
        if let Some(password) = password_for_prompt
            .filter(|_| asks_itself && remaining.contains(&MethodKind::Password))
            .filter(|_| prompter.may_try_the_other_way())
        {
            password_goes(connection, prompter).await?;
            let tried = connection
                .authenticate_password(username, password)
                .await
                .map_err(protocol)?;
            if !refused_outright(&tried) {
                prompter.password_accepted(LoginMethod::Password);
            }
            if tried.success() {
                return Ok(OwnPassword::Stands);
            }
        }
    }
    // The key was accepted and the server wants a password too
    // (`AuthenticationMethods publickey,password`): the user is asked.
    if key_first && partial_success && remaining.contains(&MethodKind::Password) {
        let password = ask_password(prompter).await?;
        return match connection
            .authenticate_password(username, &password)
            .await
            .map_err(protocol)?
        {
            AuthResult::Success => Ok(OwnPassword::Stands),
            AuthResult::Failure {
                remaining_methods,
                partial_success: true,
            } if remaining_methods.contains(&MethodKind::KeyboardInteractive) => {
                // A third step (a code, say).
                match keyboard_interactive(connection, username, PasswordSoFar::None, prompter)
                    .await?
                {
                    Interactive::LoggedIn(password) => Ok(password),
                    Interactive::Refused { .. } => Err(OpenError::AuthenticationFailed),
                }
            }
            AuthResult::Failure { .. } => Err(OpenError::AuthenticationFailed),
        };
    }
    Err(agent_error.map_or(OpenError::AuthenticationFailed, OpenError::Agent))
}

/// Waits until the login's stored password may go to the server (#488); it
/// goes right after this.
async fn password_goes(
    connection: &Handle<Client>,
    prompter: &mut Prompter,
) -> Result<(), OpenError> {
    // Many devices hang up on a login that says nothing for a minute.
    if prompter.password_turn(true).await? && connection.is_closed() {
        return Err(prompter.hung_up_waiting());
    }
    if let Some(pass) = &mut prompter.pass {
        pass.sending();
    }
    Ok(())
}

/// Asks the user for the password a server wants after a key.
async fn ask_password(prompter: &mut Prompter) -> Result<String, OpenError> {
    let mut answers = prompter
        .ask(LoginPrompt::asking(
            "",
            "",
            vec![LoginQuestion {
                text: "Password: ".into(),
                echo: false,
            }],
        ))
        .await
        .ok_or(OpenError::AuthenticationFailed)?;
    Ok(answers.pop().unwrap_or_default())
}

/// Whether the server refused outright (no partial success).
fn refused_outright(result: &AuthResult) -> bool {
    matches!(
        result,
        AuthResult::Failure {
            partial_success: false,
            ..
        }
    )
}

/// The hash an RSA key signs with: the best SHA-2 one the server accepts,
/// else SHA-1 (`ssh-rsa`), which the user is told about ([`Sha1Login`]).
/// Other key types have one algorithm.
async fn rsa_hash(
    connection: &Handle<Client>,
    algorithm: Algorithm,
) -> Result<Option<HashAlg>, OpenError> {
    if !algorithm.is_rsa() {
        return Ok(None);
    }
    Ok(connection
        .best_supported_rsa_hash()
        .await
        .map_err(protocol)?
        .flatten())
}

/// Logs in with a security key's file (#124): the certificate beside it
/// first, as for any key file, then the key alone. The security key is
/// asked to sign only what the server has said it takes. One that does not
/// sign ends the login: nothing else is tried, and nobody is asked for a
/// second touch. Also gives what the last of the two proves (#125).
async fn with_security_key(
    connection: &mut Handle<Client>,
    username: &str,
    key: Arc<PrivateKey>,
    certificate: Option<Box<Certificate>>,
    key_file: &std::path::Path,
    prompter: &mut Prompter,
) -> Result<(AuthResult, Identity), OpenError> {
    let public = key.public_key().clone();
    let mut signer = security_key::KeySigner::new(key, key_file, prompter)?;
    if let Some(certificate) = certificate {
        let identity = Identity::of_certificate(&certificate);
        let tried = connection
            .authenticate_certificate_with(username, *certificate, None, &mut signer)
            .await
            .map_err(|error| signer.error(error))?;
        if !refused_outright(&tried) {
            return Ok((tried, identity));
        }
    }
    let identity = Identity::of_key(public.clone());
    let tried = connection
        .authenticate_publickey_with(username, public, None, &mut signer)
        .await
        .map_err(|error| signer.error(error))?;
    Ok((tried, identity))
}

/// Tries each key of each agent in turn. Unless a key is accepted, also
/// gives the reason to report if nothing else works.
async fn with_agents(
    connection: &mut Handle<Client>,
    username: &str,
    agents: Vec<agent::Agent>,
    missing: Option<String>,
    proved: &mut Option<Identity>,
) -> Result<(AuthResult, Option<AgentError>), OpenError> {
    let mut last = AuthResult::Failure {
        remaining_methods: MethodSet::empty(),
        partial_success: false,
    };
    let mut signing_failed = None;
    let mut tried_keys = 0;
    // The server is asked once, for the first RSA key.
    let mut rsa = None;
    for mut agent in agents {
        for held in agent.keys {
            let identity = held.identity;
            let algorithm = identity.algorithm();
            let is_rsa = algorithm.clone().is_rsa();
            let hash = match rsa {
                Some(hash) if is_rsa => hash,
                _ => {
                    let hash = rsa_hash(connection, algorithm).await?;
                    if is_rsa {
                        rsa = Some(hash);
                    }
                    hash
                }
            };
            tried_keys += 1;
            let mut tries = match &identity {
                agent::Identity::Key(key) => Identity::of_key(key.clone()),
                agent::Identity::Certificate(certificate) => Identity::of_certificate(certificate),
            }
            .signing_with(hash);
            tries.agent = Some(agent.which.clone());
            let tried = match identity {
                agent::Identity::Key(key) => {
                    connection
                        .authenticate_publickey_with(username, key, hash, &mut agent.client)
                        .await
                }
                agent::Identity::Certificate(certificate) => {
                    connection
                        .authenticate_certificate_with(
                            username,
                            *certificate,
                            hash,
                            &mut agent.client,
                        )
                        .await
                }
            };
            match tried {
                Ok(AuthResult::Success) => {
                    *proved = Some(tries);
                    return Ok((AuthResult::Success, None));
                }
                // Accepted, but the server wants more (a code, say).
                Ok(
                    partial @ AuthResult::Failure {
                        partial_success: true,
                        ..
                    },
                ) => {
                    *proved = Some(tries);
                    return Ok((partial, None));
                }
                Ok(failure) => last = failure,
                Err(AgentAuthError::Send(_)) => {
                    return Err(OpenError::Protocol("the connection was lost".into()))
                }
                Err(AgentAuthError::Key(error)) => signing_failed = Some(error.to_string()),
            }
        }
    }
    let error = match (signing_failed, missing) {
        (Some(error), _) => AgentError::Failed(error),
        (None, Some(key)) => AgentError::KeyNotFound {
            key,
            tried: tried_keys,
        },
        (None, None) => AgentError::KeysRefused { tried: tried_keys },
    };
    Ok((last, Some(error)))
}

/// Whether the password a login was made with may be sent again for another
/// one: sending one the device refused costs a failed attempt each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnPassword {
    /// It was accepted (maybe as a first step), or never asked for.
    Stands,
    /// The device refused it and took other answers, or may have: sent over
    /// keyboard-interactive, it was followed by a question for a password,
    /// maybe that one again. Or it had a new one set.
    NotAgain,
}

/// What became of the login's own password when keyboard-interactive
/// starts, or goes on.
#[derive(Clone, Copy)]
enum PasswordSoFar<'a> {
    /// The login has none (a key, an agent).
    None,
    /// Not sent over keyboard-interactive: it answers the question for it.
    NotSent(&'a str),
    /// The password method accepted it, as a first step.
    Accepted,
    /// It answered a question; whether it was right, only what follows says.
    Sent,
}

impl PasswordSoFar<'_> {
    /// Whether the device's `text`, beside a question for the user, says
    /// that the password may not be sent again. One not sent was not
    /// refused, whatever the device calls what it asks for ("TACACS+
    /// password"); one accepted stands beside a second factor's ("Token
    /// password"), until a new one is set.
    fn is_doubted_by(self, text: &str) -> bool {
        match self {
            Self::None | Self::NotSent(_) => false,
            Self::Accepted => names_a_password(text) && speaks_of_a_new_one(text),
            Self::Sent => names_a_password(text),
        }
    }
}

/// What a question that follows the password says of it, for the hosts that
/// would be sent the same one (#488).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Doubt {
    /// It names a password, but a second factor's ("Token password").
    SecondFactor,
    /// It may ask for the same one again, in other words.
    Unclear,
    /// It asks the same again, or for a new one in its place.
    Refused,
}

impl Doubt {
    /// What a round of the device's says: what is `said` beside its
    /// `questions`, the question `asked` answered by the password.
    fn of(said: &[&str], questions: &[&str], asked: &str) -> Self {
        let texts = [said, questions].concat();
        let has = |text: &str, words: &[&str]| {
            let text = text.to_lowercase();
            words.iter().any(|word| text.contains(word))
        };
        // A title may speak of two factors beside any question.
        let second_factor = questions.iter().all(|text| has(text, SECOND_FACTOR_WORDS));
        if texts.iter().any(|text| {
            (!asked.is_empty() && text.trim() == asked.trim())
                || (names_a_password(text) && speaks_of_a_new_one(text))
        }) {
            Self::Refused
        } else if second_factor && !texts.iter().any(|text| has(text, FAILED_WORDS)) {
            Self::SecondFactor
        } else {
            Self::Unclear
        }
    }
}

/// Words of a question for a second factor, and of one that comes after a
/// wrong answer, in lower case.
const SECOND_FACTOR_WORDS: &[&str] = &[
    "token",
    "code",
    "factor",
    "second password",
    "securid",
    "authenticator",
];
const FAILED_WORDS: &[&str] = &[
    "incorrect",
    "invalid",
    "fail",
    "wrong",
    "again",
    "denied",
    "sorry",
    "bad ",
];

/// How keyboard-interactive authentication ended.
enum Interactive {
    LoggedIn(OwnPassword),
    /// Refused, after asking the user something or not.
    Refused {
        asked_user: bool,
    },
}

async fn keyboard_interactive(
    connection: &mut Handle<Client>,
    username: &str,
    mut password: PasswordSoFar<'_>,
    prompter: &mut Prompter,
) -> Result<Interactive, OpenError> {
    let mut asked_user = false;
    let mut own = OwnPassword::Stands;
    // The question the password answered, and what followed.
    let mut answered = String::new();
    let mut doubt = None;
    let mut reply = connection
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(protocol)?;
    loop {
        let to_send = match password {
            PasswordSoFar::NotSent(password) => Some(password),
            _ => None,
        };
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => {
                if matches!(password, PasswordSoFar::Sent) {
                    match doubt {
                        None | Some(Doubt::SecondFactor) => {
                            prompter.password_accepted(LoginMethod::KeyboardInteractive);
                        }
                        Some(Doubt::Unclear) => prompter.password_undecided(),
                        Some(Doubt::Refused) => {}
                    }
                }
                return Ok(Interactive::LoggedIn(own));
            }
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                if let (PasswordSoFar::Sent, Some(pass)) = (password, &mut prompter.pass) {
                    pass.refused();
                }
                return Ok(Interactive::Refused { asked_user });
            }
            // Servers may send a round without questions; it needs no one.
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } if prompts.is_empty() => {
                Vec::new()
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }
                if to_send.is_some() && asks_only_for_password(&prompts, username) =>
            {
                password_goes(connection, prompter).await?;
                password = PasswordSoFar::Sent;
                answered = prompts[0].prompt.clone();
                vec![to_send.unwrap_or_default().to_owned()]
            }
            // More than a card can show beside the line naming the host
            // (#345): no device needs that many in one round.
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }
                if prompts.len() > super::MAX_DEVICE_QUESTIONS =>
            {
                return Err(OpenError::Protocol(format!(
                    "the device asked {} questions in one login round; at most {} are shown",
                    prompts.len(),
                    super::MAX_DEVICE_QUESTIONS
                )));
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                asked_user = true;
                let said = [name.as_str(), instructions.as_str()];
                let questions: Vec<&str> = prompts
                    .iter()
                    .map(|prompt| prompt.prompt.as_str())
                    .collect();
                let mut texts = said.iter().chain(&questions);
                if texts.any(|text| password.is_doubted_by(text)) {
                    own = OwnPassword::NotAgain;
                    let what = Doubt::of(&said, &questions, &answered);
                    doubt = doubt.max(Some(what));
                    if let Some(pass) = prompter.pass.as_mut().filter(|_| what == Doubt::Refused) {
                        pass.refused();
                    }
                    prompter.refused_password();
                }
                let questions = prompts
                    .into_iter()
                    .map(|prompt| LoginQuestion {
                        text: prompt.prompt,
                        echo: prompt.echo,
                    })
                    .collect();
                prompter
                    .ask_for_device(LoginPrompt::asking(name, instructions, questions))
                    .await
                    .ok_or(OpenError::AuthenticationFailed)?
            }
        };
        reply = connection
            .authenticate_keyboard_interactive_respond(answers)
            .await
            .map_err(protocol)?;
    }
}

/// Whether a keyboard-interactive round is one hidden question for the
/// login's own password, which the stored password may answer.
fn asks_only_for_password(prompts: &[russh::client::Prompt], username: &str) -> bool {
    matches!(prompts, [prompt] if !prompt.echo && is_password_question(&prompt.prompt, username))
}

/// The bare word for a password in common languages, lower case.
const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passwort",
    "kennwort",
    "mot de passe",
    "contraseña",
    "senha",
    "wachtwoord",
    "пароль",
    "hasło",
    "lösenord",
    "adgangskode",
    "passord",
    "salasana",
    "parola",
    "heslo",
    "jelszó",
    "şifre",
    "パスワード",
    "密码",
    "密碼",
    "비밀번호",
];

/// Whether a device's `text` speaks of a password, a one-time one aside.
fn names_a_password(text: &str) -> bool {
    let text = text.to_lowercase();
    PASSWORD_WORDS.iter().any(|word| text.contains(word))
        && !["one-time", "one time", "otp"]
            .iter()
            .any(|once| text.contains(once))
}

/// Whether a device's `text` about a password speaks of a new one, or of
/// one that expired. In English, as authentication servers and PAM write it:
/// one set in other words is found out by the next login, which is refused.
fn speaks_of_a_new_one(text: &str) -> bool {
    let text = text.to_lowercase();
    ["new", "expire", "chang"]
        .iter()
        .any(|word| text.contains(word))
}

/// Whether `text` asks for `username`'s own password and nothing else. The
/// whole question must be one of a few shapes (the trailing colon, spaces
/// and case aside): the bare word, "enter (your) password",
/// "`<user>`'s password", "`<user>`@`<host>`'s password" or
/// "password for `<user>`" (or `<user>@<host>`), with the login's own user.
/// A question with anything more ("One-time password", "New password",
/// "Enable password", "Password for jump01") is not the stored password's
/// to answer: when in doubt, the user is asked.
fn is_password_question(text: &str, username: &str) -> bool {
    let text = text.trim();
    let text = text
        .strip_suffix(':')
        .or_else(|| text.strip_suffix('：'))
        .unwrap_or(text)
        .trim()
        .to_lowercase();
    let user = username.to_lowercase();
    let a_host = |host: &str| {
        !host.is_empty() && !host.contains(|c: char| c.is_whitespace() || c == '\'' || c == '@')
    };
    let is_user = |name: &str| {
        name == user
            || name
                .strip_prefix(user.as_str())
                .and_then(|rest| rest.strip_prefix('@'))
                .is_some_and(a_host)
    };
    if PASSWORD_WORDS.contains(&text.as_str()) {
        return true;
    }
    if let Some(rest) = text.strip_prefix("enter ") {
        return matches!(rest, "password" | "your password");
    }
    if let Some(name) = text.strip_suffix("'s password") {
        return !user.is_empty() && is_user(name);
    }
    if let Some(name) = text.strip_prefix("password for ") {
        return !user.is_empty() && is_user(name);
    }
    false
}

/// The agent `target` forwards, if it forwards one: the agent it logs in
/// with, else the system's.
fn forwarded_agent(target: &SshTarget) -> Option<SshAgent> {
    target.agent_forwarding.then(|| match &target.auth {
        SshAuth::Agent(which) | SshAuth::AgentKey(which, _) => which.clone(),
        _ => SshAgent::System,
    })
}

/// A hop connected and logged in.
struct Reached {
    /// Its connection, and what the pool of shared ones keeps of it.
    logged_in: LoggedIn,
    /// The address its socket is connected to when this computer connects
    /// straight to it (#352).
    address: Option<std::net::IpAddr>,
    /// What became of its password.
    password: OwnPassword,
}

/// A logged-in connection to a jump host, as one session holds it.
enum JumpLink {
    /// The session's alone, disconnected with it.
    Own(Box<OwnLink>),
    /// A use of a shared one (#125), given back by dropping it.
    Shared(Lease),
}

struct OwnLink {
    handle: Arc<Handle<Client>>,
    /// Dropped with it: ends what [`OwnLink::open`] still waits for.
    held: watch::Sender<()>,
    algorithms: NegotiatedAlgorithms,
    _guard: CommandGuard,
    /// Closes the channel it goes over, on a shared jump host's.
    _cut: Option<HopCut>,
}

impl OwnLink {
    /// A channel to `host:port` as the jump host reaches them. It is opened
    /// by a task of its own, which ends with the link: a channel the jump
    /// host confirms after its asker has gone is closed, as others may go
    /// over the connection too (a script's tunnels).
    async fn open(&self, host: &str, port: u16) -> Result<Channel<client::Msg>, russh::Error> {
        let handle = self.handle.clone();
        let mut held = self.held.subscribe();
        let host = host.to_owned();
        let (answer, answered) = oneshot::channel();
        tokio::spawn(async move {
            let opening = handle.channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0);
            let opened = tokio::select! {
                opened = opening => opened,
                // Nothing is ever sent: the link has gone, and with this
                // the connection.
                _ = held.changed() => return,
            };
            let _ = answer.send(opened.map(Unclaimed::new));
        });
        let opened = answered.await.unwrap_or(Err(russh::Error::Disconnect));
        opened.map(Unclaimed::take)
    }
}

impl JumpLink {
    fn handle(&self) -> &Handle<Client> {
        match self {
            Self::Own(own) => &own.handle,
            Self::Shared(lease) => lease.handle(),
        }
    }

    fn algorithms(&self) -> &NegotiatedAlgorithms {
        match self {
            Self::Own(own) => &own.algorithms,
            Self::Shared(lease) => lease.algorithms(),
        }
    }

    fn lease(&self) -> Option<&Lease> {
        match self {
            Self::Own(_) => None,
            Self::Shared(lease) => Some(lease),
        }
    }

    /// Whether the user closed the shared connection.
    fn closed_here(&self) -> bool {
        self.lease().is_some_and(Lease::closed_here)
    }

    /// Whether it carries nothing any more.
    fn has_ended(&self) -> bool {
        self.closed_here() || self.handle().is_closed()
    }
}

/// The connections to a session's jump hosts, in connect order.
#[derive(Default)]
struct Jumps {
    names: Vec<String>,
    links: Vec<JumpLink>,
    /// The shared ones that were logged in to before this session.
    used_again: Vec<SharedJumpUse>,
}

impl Jumps {
    /// The shared connections it goes over.
    fn shared(&self) -> Vec<SharedJumpUse> {
        self.links
            .iter()
            .filter_map(|link| link.lease().map(Lease::shown))
            .collect()
    }

    /// The first jump host whose connection has ended, if any.
    fn lost(&self) -> Option<&str> {
        self.names
            .iter()
            .zip(&self.links)
            .find(|(_, link)| link.has_ended())
            .map(|(name, _)| name.as_str())
    }

    /// The first jump host whose shared connection the user closed.
    fn closed_here(&self) -> Option<&str> {
        self.names
            .iter()
            .zip(&self.links)
            .find(|(_, link)| link.closed_here())
            .map(|(name, _)| name.as_str())
    }

    /// Why what went over them ended, if a jump host's connection did:
    /// closed by the user, or lost. The end of one shows a moment after
    /// that of what it carried, so this waits up to [`JUMP_LOST_WAIT`].
    async fn why_ended(&self) -> Option<CloseReason> {
        if self.links.is_empty() {
            return None;
        }
        let deadline = tokio::time::Instant::now() + JUMP_LOST_WAIT;
        loop {
            if let Some(name) = self.closed_here() {
                return Some(CloseReason::JumpHostClosed { name: name.into() });
            }
            if let Some(name) = self.lost() {
                return Some(CloseReason::JumpHostLost { name: name.into() });
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Disconnects the session's own, the nearest to the device first, and
    /// gives the shared ones back.
    async fn close(self) {
        for link in self.links.into_iter().rev() {
            if let JumpLink::Own(own) = &link {
                let handle = &own.handle;
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            }
        }
    }
}

/// How long the end of a connection through jump hosts waits for one of
/// theirs to show that it ended: russh ends a channel as its connection
/// goes, a moment before the connection counts as closed.
const JUMP_LOST_WAIT: Duration = Duration::from_millis(250);

/// One SSH server on the way to the device: a jump host or the target.
struct Hop<'a> {
    /// The jump host's name; `None` for the device.
    jump_host: Option<&'a str>,
    host: &'a str,
    port: u16,
    username: &'a str,
    auth: &'a SshAuth,
    /// The credential profile of a jump host's login (#488).
    profile: Option<&'a str>,
    /// What the workspace says; the policy has the last word (`log_in_with`).
    legacy_crypto: bool,
    connect_timeout: Duration,
    /// How often the open connection sends a keepalive, and how many may
    /// go unanswered.
    keepalive: Keepalive,
    keepalive_max: u32,
    /// For a file connection's device: what the connection is followed by.
    followed: Option<Followed>,
    /// The agent the device may use, when the session forwards one.
    forward_agent: Option<SshAgent>,
    /// What the device may open channels for.
    opens: ServerOpens,
    /// The proxy this computer's TCP connection to the hop goes through
    /// (#127): only ever the first hop's.
    proxy: Option<&'a super::Proxy>,
}

/// The jump host a hop is reached through.
#[derive(Clone, Copy)]
struct Via<'a> {
    name: &'a str,
    link: &'a JumpLink,
    /// Told when a shared connection opens no more channels.
    access: &'a JumpAccess,
}

/// A logged-in connection to the device.
struct Device {
    connection: Handle<Client>,
    jumps: Jumps,
    /// What each connection agreed on, jump hosts first.
    algorithms: Vec<NegotiatedAlgorithms>,
    /// The proxy command that carries the device, with no jump host.
    guard: CommandGuard,
    /// Closes the channel it goes over, on a shared jump host's.
    cut: Option<HopCut>,
    /// The device's address when this computer connects straight to it
    /// (#352).
    address: Option<std::net::IpAddr>,
    /// What became of the password the device was logged in to with.
    password: OwnPassword,
}

/// Connects to each jump host in turn, each through the one before, then
/// to the target through the last, and logs in there; `followed` is told
/// why the device's connection ends and which channels the device ends (a
/// file connection's). A jump host that opens no more channels on a shared
/// connection is logged in to anew (#125).
async fn connect_device(
    target: &SshTarget,
    known_hosts: KnownHosts,
    asker: HostKeyAsker,
    prompter: &mut Prompter,
    followed: Option<Followed>,
    opens: ServerOpens,
) -> Result<Device, OpenError> {
    let asker = Arc::new(Mutex::new(asker));
    loop {
        let connected = connect_device_once(
            target,
            &known_hosts,
            &asker,
            prompter,
            followed.clone(),
            opens.clone(),
        )
        .await;
        if connected.is_ok() || !(prompter.jumps.try_again() || prompter.connect_again()) {
            return connected;
        }
    }
}

/// [`connect_device`], once.
async fn connect_device_once(
    target: &SshTarget,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
    followed: Option<Followed>,
    opens: ServerOpens,
) -> Result<Device, OpenError> {
    // Not even its jump hosts are logged in to for a password that is not to
    // go (#488).
    if let (SshAuth::Password(password), Some(run)) = (&target.auth, prompter.jumps.logins()) {
        let held = run.holds(&StoredLogin {
            console: false,
            host: &target.host,
            port: target.port,
            username: &target.username,
            password,
            jump_host: None,
        });
        if let Some(why) = held.filter(|_| !target.username.is_empty()) {
            return Err(OpenError::NotTried(why));
        }
    }
    let jumps = connect_jumps(
        &target.jump_hosts,
        target.proxy.as_ref(),
        known_hosts,
        asker,
        prompter,
    )
    .await?;
    let hop = Hop {
        jump_host: None,
        host: &target.host,
        port: target.port,
        username: &target.username,
        auth: &target.auth,
        profile: None,
        legacy_crypto: target.legacy_crypto,
        connect_timeout: target.connect_timeout,
        keepalive: target.keepalive,
        keepalive_max: target.keepalive_max.max(1),
        // Only a terminal forwards the agent: a file connection (followed)
        // refuses any agent channel its server opens.
        forward_agent: followed
            .is_none()
            .then(|| forwarded_agent(target))
            .flatten(),
        followed,
        opens,
        // Through the proxy only when no jump host comes first.
        proxy: target
            .proxy
            .as_ref()
            .filter(|_| target.jump_hosts.is_empty()),
    };
    let access = prompter.jumps.clone();
    let through = last_via(&target.jump_hosts, &jumps.links, &access);
    let connected = connect(hop, through, known_hosts, asker, prompter).await;
    let Reached {
        logged_in,
        address,
        password,
    } = match connected {
        Ok(connected) => connected,
        Err(error) => return Err(blame_jump_hosts(&target.jump_hosts, &jumps.links, error).await),
    };
    if access.has_a_reader() {
        warn_of_sha1_logins([&logged_in.algorithms], prompter);
    }
    let mut algorithms: Vec<_> = jumps
        .links
        .iter()
        .map(|link| link.algorithms().clone())
        .collect();
    algorithms.push(logged_in.algorithms);
    Ok(Device {
        connection: logged_in.handle,
        jumps,
        algorithms,
        guard: logged_in.guard,
        cut: logged_in.cut,
        address,
        password,
    })
}

/// Tells the user which of `connections` a coming release refuses to log in
/// to, as an RSA key signed the login with SHA-1 (#497); each once.
fn warn_of_sha1_logins<'a>(
    connections: impl IntoIterator<Item = &'a NegotiatedAlgorithms>,
    prompter: &Prompter,
) {
    let mut warned = (prompter.warned.lock()).unwrap_or_else(PoisonError::into_inner);
    for warning in connections
        .into_iter()
        .filter_map(NegotiatedAlgorithms::sha1_login_warning)
    {
        if warned.insert(warning.clone()) {
            prompter.notice(&warning);
        }
    }
}

/// Why reaching the hop after `jumps` failed with `error`: a jump host's
/// failure if one is to blame, else `error`. The first jump host (in
/// connect order) whose connection has ended (#118); or, when the hop's
/// wait timed out, the first that does not answer a ping within its own
/// connect timeout (#133): a jump host that went silent makes the next
/// hop's wait end before its keepalives could tell.
async fn blame_jump_hosts(
    jump_hosts: &[JumpHost],
    jumps: &[JumpLink],
    error: OpenError,
) -> OpenError {
    // A hop whose login had begun may have had its credentials counted: a
    // jump host blamed for it is not tried again by itself either.
    let login = from_login_on(&error);
    if let Some(lost) = lost_jump_host(jump_hosts, jumps, login) {
        return lost;
    }
    if !matches!(error, OpenError::TimedOut { .. }) {
        return error;
    }
    for (jump, link) in jump_hosts.iter().zip(jumps) {
        // A ping to a hop crosses the ones before it, which answered.
        let answered = tokio::time::timeout(jump.connect_timeout, link.handle().send_ping()).await;
        if link.has_ended() {
            return lost_jump_host(jump_hosts, jumps, login).unwrap_or(error);
        }
        if answered.is_err() {
            return OpenError::JumpHost {
                name: jump.name.clone(),
                error: Box::new(ended(
                    login,
                    format!(
                        "it stopped answering while the session was being opened (no answer \
                         within {} s)",
                        jump.connect_timeout.as_secs_f64()
                    ),
                )),
            };
        }
    }
    error
}

/// Whether `error` came from the login stage on, when the hop's
/// credentials may have been sent: a connection that ended then, or a
/// wait that timed out at the login or after it.
fn from_login_on(error: &OpenError) -> bool {
    match error {
        OpenError::EndedDuringLogin(_) => true,
        OpenError::TimedOut { stage, .. } => !matches!(
            stage,
            ConnectStage::Tcp { .. } | ConnectStage::Identification | ConnectStage::KeyExchange
        ),
        _ => false,
    }
}

/// A connection that ended for `reason`: from the login stage on if
/// `login` (never tried again by itself), else before it.
fn ended(login: bool, reason: String) -> OpenError {
    if login {
        OpenError::EndedDuringLogin(reason)
    } else {
        OpenError::Connect(reason)
    }
}

/// When reaching the device failed because a jump host's connection ended
/// on the way (the device's runs through it): that jump host's failure,
/// the first in connect order whose connection has ended (#118); from the
/// login stage on if `login` ([`from_login_on`]).
fn lost_jump_host(jump_hosts: &[JumpHost], jumps: &[JumpLink], login: bool) -> Option<OpenError> {
    let (jump, link) = jump_hosts
        .iter()
        .zip(jumps)
        .find(|(_, link)| link.has_ended())?;
    if link.closed_here() {
        return Some(OpenError::JumpHostClosed {
            name: jump.name.clone(),
        });
    }
    Some(OpenError::JumpHost {
        name: jump.name.clone(),
        error: Box::new(ended(
            login,
            "its connection ended while the session logged in to the device".into(),
        )),
    })
}

/// [`connect_device`], then starts the shell there.
async fn open_shell(
    target: &SshTarget,
    known_hosts: KnownHosts,
    asker: HostKeyAsker,
    size: TerminalSize,
    prompter: &mut Prompter,
    opens: ServerOpens,
) -> Result<Shell, OpenError> {
    let x11 = opens.x11.clone();
    let Device {
        connection,
        jumps,
        algorithms,
        guard: proxy_command,
        cut,
        address,
        ..
    } = connect_device(target, known_hosts, asker, prompter, None, opens).await?;

    let progress = Progress::new(Step::At(ConnectStage::Channel));
    let started = within(
        target.connect_timeout,
        prompter.user_wait(),
        &progress,
        start_shell(
            &connection,
            size,
            target.terminal_type,
            Asks {
                agent: target.agent_forwarding,
                x11: x11.as_deref(),
                timeout: target.connect_timeout,
            },
            &progress,
        ),
    )
    .await;
    let (channel, early_output) = match started {
        Ok(started) => started,
        Err(error) => return Err(blame_jump_hosts(&target.jump_hosts, &jumps.links, error).await),
    };

    Ok(Shell {
        connection,
        jumps,
        cut,
        channel,
        early_output,
        algorithms,
        proxy_command,
        address,
    })
}

/// Connects to each jump host in turn, each through the one before; over
/// connections that are shared as far as there are any (#125), and sharing
/// those it makes. One that opens no channel to the next jump host is logged
/// in to anew.
async fn connect_jumps(
    jump_hosts: &[JumpHost],
    proxy: Option<&super::Proxy>,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
) -> Result<Jumps, OpenError> {
    loop {
        let connected = connect_jumps_once(jump_hosts, proxy, known_hosts, asker, prompter).await;
        if connected.is_ok() || !(prompter.jumps.try_again() || prompter.connect_again()) {
            return connected;
        }
    }
}

/// [`connect_jumps`], once.
async fn connect_jumps_once(
    jump_hosts: &[JumpHost],
    proxy: Option<&super::Proxy>,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
) -> Result<Jumps, OpenError> {
    let shared = |leases: Vec<Lease>| -> Vec<JumpLink> {
        leases.into_iter().map(JumpLink::Shared).collect()
    };
    let access = prompter.jumps.clone();
    let way = Way::of(jump_hosts, proxy, &access);
    let mut links = match &way {
        Some(way) => shared(way.ride(known_hosts).await?),
        None => Vec::new(),
    };
    // The shared connections this session logged in to.
    let mut made = Vec::new();
    while links.len() < jump_hosts.len() {
        let index = links.len();
        let jump = &jump_hosts[index];
        let mut leading = None;
        let sharing = way
            .as_ref()
            .filter(|way| way.shares(index) && links.iter().all(|link| link.lease().is_some()));
        if let Some(way) = sharing {
            let turn = way.turn(index, prompter).await?;
            // Someone else may have logged in, or what it goes over may
            // have ended, since this last looked.
            let now = way.ride(known_hosts).await?;
            let stands = links
                .iter()
                .all(|link| link.lease().is_some_and(Lease::goes_on));
            // It may have waited for long: what it goes over is then too old
            // to log in to the next jump host over it.
            let too_old = matches!(turn, Turn::Again)
                && !access.of_job()
                && links
                    .iter()
                    .any(|link| link.lease().is_some_and(Lease::is_past));
            if now.len() > index || !stands || too_old {
                links = shared(now);
                continue;
            }
            match turn {
                Turn::Again => continue,
                Turn::Login(lead) => leading = Some(*lead),
            }
        }
        let hop = Hop {
            jump_host: Some(&jump.name),
            host: &jump.host,
            port: jump.port,
            username: &jump.username,
            auth: &jump.auth,
            profile: jump
                .owner
                .as_ref()
                .and_then(|owner| owner.profile.as_deref()),
            legacy_crypto: jump.legacy_crypto,
            connect_timeout: jump.connect_timeout,
            keepalive: Keepalive::PerConnectTimeout,
            keepalive_max: KEEPALIVES_UNANSWERED,
            followed: None,
            forward_agent: None,
            opens: ServerOpens::default(),
            proxy: proxy.filter(|_| index == 0),
        };
        prompter.jump_host = Some(jump.name.clone());
        let through = last_via(jump_hosts, &links, &access);
        // Boxed: large, and most sessions have no jump host to carry it for.
        let connecting = Box::pin(connect(hop, through, known_hosts, asker, prompter));
        let connected = match &leading {
            Some(leading) => leading.unless_closed(connecting).await,
            None => connecting.await,
        };
        prompter.jump_host = None;
        let logged_in = match connected {
            Ok(connected) => connected.logged_in,
            Err(error) => {
                let own = OpenError::JumpHost {
                    name: jump.name.clone(),
                    error: Box::new(error.clone()),
                };
                let error = match error {
                    closed @ OpenError::JumpHostClosed { .. } => closed,
                    // Unless a jump host before it is to blame.
                    error => match blame_jump_hosts(jump_hosts, &links, error).await {
                        blamed
                        @ (OpenError::JumpHost { .. } | OpenError::JumpHostClosed { .. }) => blamed,
                        _ => own,
                    },
                };
                if let Some(leading) = leading {
                    leading.failed(&error);
                }
                return Err(error);
            }
        };
        let kept = match leading {
            Some(leading) => {
                let before = links.last().and_then(JumpLink::lease);
                leading
                    .logged_in(jump, logged_in, before, known_hosts, proxy)
                    .await
            }
            None => Err(logged_in),
        };
        links.push(match kept {
            Ok(lease) => {
                made.push(lease.connection());
                JumpLink::Shared(lease)
            }
            Err(own) => JumpLink::Own(Box::new(OwnLink {
                handle: Arc::new(own.handle),
                held: watch::Sender::new(()),
                algorithms: own.algorithms,
                _guard: own.guard,
                _cut: own.cut,
            })),
        });
    }
    let used_again: Vec<SharedJumpUse> = links
        .iter()
        .filter_map(JumpLink::lease)
        .filter(|lease| !made.contains(&lease.connection()))
        .map(Lease::shown)
        .collect();
    if access.has_a_reader() {
        for hop in &used_again {
            prompter.notice(&hop.told());
        }
        warn_of_sha1_logins(links.iter().map(JumpLink::algorithms), prompter);
    }
    Ok(Jumps {
        names: jump_hosts.iter().map(|jump| jump.name.clone()).collect(),
        links,
        used_again,
    })
}

/// Open connections to a chain of jump hosts, through the last of which
/// TCP connections are forwarded (the tunnels of [`crate::tunnel`]).
/// Dropping it disconnects its own and gives the shared ones back.
pub(crate) struct JumpConnections {
    jumps: Jumps,
    /// How it uses them (#125).
    access: JumpAccess,
}

/// Connects to the chain `jump_hosts` (at least one), the first through
/// `proxy` if there is one, asking `asker` and `prompter` what a terminal
/// session would ask the user.
pub(super) async fn open_jump_chain(
    jump_hosts: &[JumpHost],
    proxy: Option<&super::Proxy>,
    known_hosts: &KnownHosts,
    asker: &Arc<Mutex<HostKeyAsker>>,
    mut prompter: Prompter,
) -> Result<JumpConnections, OpenError> {
    let jumps = connect_jumps(jump_hosts, proxy, known_hosts, asker, &mut prompter).await?;
    Ok(JumpConnections {
        jumps,
        access: prompter.jumps,
    })
}

impl JumpConnections {
    /// The shared connections it goes over, and those of them that were
    /// logged in to before it was opened (#125).
    pub(super) fn shared(&self) -> (Vec<SharedJumpUse>, Vec<SharedJumpUse>) {
        (self.jumps.shared(), self.jumps.used_again.clone())
    }

    /// What each connection agreed on, in connect order.
    pub(crate) fn algorithms(&self) -> Vec<NegotiatedAlgorithms> {
        let links = self.jumps.links.iter();
        links.map(|link| link.algorithms().clone()).collect()
    }

    /// Why what went over them ended, if a jump host's connection did.
    pub(super) async fn why_ended(&self) -> Option<CloseReason> {
        self.jumps.why_ended().await
    }

    /// A byte stream to `host:port` as the last jump host reaches them, and
    /// whether it ended because its output was not read.
    pub(super) async fn stream(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<(super::tls::BoxedStream, watch::Receiver<bool>), OpenError> {
        let channel = self.forward(host, port, timeout).await?;
        let (not_read, was_not_read) = watch::channel(false);
        let lease = self.jumps.links.last().and_then(JumpLink::lease);
        Ok((
            match lease {
                Some(lease) => Box::new(HopStream::alone(channel, lease, not_read)),
                None => Box::new(channel.into_stream()),
            },
            was_not_read,
        ))
    }

    /// A channel to `host:port` as the last jump host reaches them,
    /// refused if it does not answer within `timeout`. Whoever takes it
    /// must empty it at once and close it: others may use the connection.
    pub(crate) async fn forward(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<Channel<client::Msg>, OpenError> {
        let (Some(link), Some(name)) = (self.jumps.links.last(), self.jumps.names.last()) else {
            return Err(OpenError::Connect("there is no jump host".into()));
        };
        let via = Via {
            name,
            link,
            access: &self.access,
        };
        match tokio::time::timeout(timeout, channel_through(&via, host, port)).await {
            Ok(opened) => opened,
            Err(_) => Err(OpenError::TimedOut {
                after: timeout,
                stage: ConnectStage::Tcp {
                    host: host.to_owned(),
                    port,
                    via: Some(name.clone()),
                },
            }),
        }
    }

    /// The first jump host whose connection has ended, if any.
    pub(crate) fn lost(&self) -> Option<&str> {
        self.jumps.lost()
    }

    /// The uses of the connections, all of them shared; or the chain, closed,
    /// and the first jump host whose connection is this one's alone.
    pub(super) async fn into_leases(self) -> Result<Vec<Lease>, String> {
        let alone = self
            .jumps
            .names
            .iter()
            .zip(&self.jumps.links)
            .find(|(_, link)| link.lease().is_none())
            .map(|(name, _)| name.clone());
        if let Some(name) = alone {
            self.jumps.close().await;
            return Err(name);
        }
        Ok(self
            .jumps
            .links
            .into_iter()
            .filter_map(|link| match link {
                JumpLink::Shared(lease) => Some(lease),
                JumpLink::Own(_) => None,
            })
            .collect())
    }

    /// The connection to the last jump host if it opens no more channels and
    /// others use it too: another login may help.
    pub(crate) fn is_full(&self) -> Option<FullHop> {
        self.jumps
            .links
            .last()
            .and_then(JumpLink::lease)
            .and_then(Lease::is_full)
    }

    /// Whether something new may be opened over them, long after they were:
    /// the shared ones are looked at as at any use. One that is this chain's
    /// alone is its own login, which stays good as long as it is open.
    pub(crate) async fn stand(
        &self,
        known_hosts: &KnownHosts,
        proxy: Option<&super::Proxy>,
    ) -> bool {
        for lease in self.jumps.links.iter().filter_map(JumpLink::lease) {
            if !lease.stands(known_hosts, proxy).await {
                return false;
            }
        }
        true
    }
}

/// Opens the shell channel with a pty, and waits for the server to confirm
/// the shell, keeping anything it prints in the meantime.
async fn start_shell(
    connection: &Handle<Client>,
    size: TerminalSize,
    terminal_type: TerminalType,
    asks: Asks<'_>,
    progress: &Progress,
) -> Result<(Channel<client::Msg>, Vec<u8>), OpenError> {
    let mut channel = connection
        .channel_open_session()
        .await
        .map_err(|error| match error {
            // Not a refusal: the connection ended (#118).
            _ if connection.is_closed() => OpenError::Protocol(CLOSED_BEFORE_SHELL.into()),
            error => protocol(error),
        })?;
    progress.set(Step::At(ConnectStage::Shell));
    let early_output = shell_on(&mut channel, size, terminal_type, asks)
        .await
        .map_err(|refusal| match refusal {
            ShellRefusal::Refused(reason) => OpenError::Protocol(reason),
            ShellRefusal::Failed(error) => error,
        })?;
    Ok((channel, early_output))
}

/// [`start_shell`] for a second channel on `connection`: a device that
/// will not open one, or will not start a shell on it, refused it
/// ([`OpenError::ChannelRefused`]), and so did one that does not answer
/// within the connect timeout.
async fn start_second_shell(
    connection: &DeviceConnection,
    size: TerminalSize,
    terminal_type: TerminalType,
    asks: Asks<'_>,
) -> Result<OpenedChannel, OpenError> {
    let no_answer = || OpenError::ChannelRefused {
        reason: format!(
            "it did not answer within {} s",
            connection.timeout.as_secs_f64()
        ),
    };
    let mut channel = match connection.open_session().await {
        Some(Ok(channel)) => channel,
        Some(Err(russh::Error::ChannelOpenFailure(reason))) => {
            return Err(OpenError::ChannelRefused {
                reason: format!("it answered {reason:?}"),
            })
        }
        Some(Err(error)) => return Err(protocol(error)),
        None => return Err(no_answer()),
    };
    let shell = shell_on(channel.channel(), size, terminal_type, asks);
    match tokio::time::timeout(connection.timeout, shell).await {
        Ok(Ok(early_output)) => Ok(OpenedChannel {
            channel,
            early_output,
        }),
        Ok(Err(ShellRefusal::Refused(reason))) => Err(OpenError::ChannelRefused { reason }),
        Ok(Err(ShellRefusal::Failed(error))) => Err(error),
        Err(_) => Err(no_answer()),
    }
}

/// What a device that hung up between the login and the shell reports.
const CLOSED_BEFORE_SHELL: &str = "the server closed the connection before starting a shell";

/// Why a shell did not start on a channel.
enum ShellRefusal {
    /// The server said no, or closed the channel instead.
    Refused(String),
    Failed(OpenError),
}

/// What a second channel asks for beside its shell, where its connection
/// forwards it.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ShellAsks {
    pub(super) agent: bool,
    pub(super) x11: bool,
}

/// What a shell's channel asks for beside the shell.
#[derive(Clone, Copy, Default)]
struct Asks<'a> {
    /// To forward the SSH agent.
    agent: bool,
    /// To forward X11, with this.
    x11: Option<&'a x11::Access>,
    /// How long the shell may take to start.
    timeout: Duration,
}

/// Asks for a pty and a shell on `channel` and waits for the server to
/// confirm the shell, keeping anything it prints in the meantime.
async fn shell_on(
    channel: &mut Channel<client::Msg>,
    size: TerminalSize,
    terminal_type: TerminalType,
    asks: Asks<'_>,
) -> Result<Vec<u8>, ShellRefusal> {
    let failed = |error| ShellRefusal::Failed(protocol(error));
    channel
        .request_pty(
            false,
            terminal_type.as_str(),
            size.cols,
            size.rows,
            0,
            0,
            &[],
        )
        .await
        .map_err(failed)?;
    if asks.agent {
        // No reply asked: a server that does not forward agents says
        // nothing, and the shell starts all the same (as with OpenSSH).
        channel.agent_forward(false).await.map_err(failed)?;
    }
    // Asked for with an answer, so that the user learns of a no. Devices
    // answer in order: about X11 first, then about the shell.
    let mut x11 = None;
    if let Some((access, (protocol, cookie, screen))) = asks.x11.and_then(|x| Some((x, x.ask()?))) {
        channel
            .request_x11(true, false, protocol, cookie, screen)
            .await
            .map_err(failed)?;
        x11 = Some(access);
    }
    channel.request_shell(true).await.map_err(failed)?;

    let mut early_output = Vec::new();
    // The answer about X11, until the one about the shell comes.
    let mut first = None;
    loop {
        let message = match first {
            None => channel.wait().await,
            // Still only the no to X11, as far as can be told: the shell may
            // take as long as any.
            Some((_, None)) => channel.wait().await,
            Some((yes, Some(by))) => match tokio::time::timeout_at(by, channel.wait()).await {
                Ok(message) => message,
                // One answer alone: the device passed over the X11 request,
                // and it is about the shell.
                Err(_) => {
                    if let Some(access) = x11.take() {
                        access.answered(x11::Answer::None);
                    }
                    Some(if yes {
                        ChannelMsg::Success
                    } else {
                        ChannelMsg::Failure
                    })
                }
            },
        };
        match message {
            Some(answer @ (ChannelMsg::Success | ChannelMsg::Failure))
                if x11.is_some() && first.is_none() =>
            {
                let yes = matches!(answer, ChannelMsg::Success);
                let wait = x11::SECOND_ANSWER_WITHIN.min(asks.timeout / 2);
                first = Some((yes, yes.then(|| tokio::time::Instant::now() + wait)));
            }
            Some(ChannelMsg::Success) => {
                if let (Some(access), Some((yes, _))) = (x11, first) {
                    access.answered(if yes {
                        x11::Answer::Yes
                    } else {
                        x11::Answer::No
                    });
                }
                return Ok(early_output);
            }
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                // Kept whole until the shell is confirmed, so bounded (#98).
                if early_output.len() + data.len() > super::MAX_OUTPUT_BEFORE_SHELL {
                    return Err(ShellRefusal::Failed(OpenError::Protocol(format!(
                        "the device printed more than {} MiB before confirming the shell",
                        super::MAX_OUTPUT_BEFORE_SHELL / (1024 * 1024)
                    ))));
                }
                early_output.extend_from_slice(&data);
            }
            Some(ChannelMsg::Failure) => {
                return Err(ShellRefusal::Refused(
                    "the server refused to start a shell".into(),
                ));
            }
            Some(ChannelMsg::Close) => {
                return Err(ShellRefusal::Refused(
                    "the server closed the channel instead of starting a shell".into(),
                ));
            }
            Some(_) => {}
            None => {
                return Err(ShellRefusal::Failed(OpenError::Protocol(
                    CLOSED_BEFORE_SHELL.into(),
                )));
            }
        }
    }
}

/// The last jump host connected so far, to reach the next hop through.
fn last_via<'a>(
    jump_hosts: &'a [JumpHost],
    links: &'a [JumpLink],
    access: &'a JumpAccess,
) -> Option<Via<'a>> {
    let last = links.len().checked_sub(1)?;
    Some(Via {
        name: &jump_hosts[last].name,
        link: &links[last],
        access,
    })
}

/// Connects to `hop` (directly, or through the jump host `via`), checks
/// its host key and logs in, within the hop's connect timeout. Also gives
/// the algorithms agreed on.
async fn connect(
    hop: Hop<'_>,
    via: Option<Via<'_>>,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
) -> Result<Reached, OpenError> {
    let user = prompter.user_wait();
    prompter.host = hop.host.to_owned();
    let progress = Progress::new(first_step(&hop, via.as_ref()));
    let reached = within(
        hop.connect_timeout,
        user,
        &progress,
        connect_and_log_in(hop, via, known_hosts, asker, prompter, &progress),
    )
    .await;
    // However it ended, the others learn what became of its password.
    prompter.pass = None;
    reached
}

/// What connecting to `hop` waits for first.
fn first_step(hop: &Hop<'_>, via: Option<&Via<'_>>) -> Step {
    Step::At(match (hop.proxy, via) {
        (Some(proxy), None) => ConnectStage::Proxy {
            proxy: proxy.to_string(),
            host: hop.host.to_owned(),
            port: hop.port,
        },
        _ => ConnectStage::Tcp {
            host: hop.host.to_owned(),
            port: hop.port,
            via: via.map(|via| via.name.to_owned()),
        },
    })
}

/// A channel to `host` on `port` through the jump host `via`.
async fn channel_through(
    via: &Via<'_>,
    host: &str,
    port: u16,
) -> Result<Channel<client::Msg>, OpenError> {
    let opened = match via.link {
        JumpLink::Own(own) => own.open(host, port).await,
        JumpLink::Shared(lease) => hop_channel::open(lease, host, port).await,
    };
    opened.map_err(|error| {
        let mut advice = "";
        if let (Some(lease), russh::Error::ChannelOpenFailure(why)) = (via.link.lease(), &error) {
            match why {
                ChannelOpenFailure::ResourceShortage => {
                    via.access.full(lease);
                    lease.full();
                }
                // Also what some answer at their limit. Another login is
                // not made for it: most say so of a forbidden address.
                ChannelOpenFailure::AdministrativelyProhibited => {
                    advice = "; if it limits the connections of one login, close the shared \
                              connections and try again";
                }
                _ => {}
            }
        }
        OpenError::Connect(format!(
            "the jump host {} could not reach it ({}{advice})",
            via.name,
            forwarding_failure(&error)
        ))
    })
}

/// [`channel_through`], as a byte stream; over a shared connection, with
/// what closes the channel whatever its user still waits for.
async fn open_through(
    via: &Via<'_>,
    host: &str,
    port: u16,
) -> Result<(super::tls::BoxedStream, Option<HopCut>), OpenError> {
    let channel = channel_through(via, host, port).await?;
    Ok(match via.link {
        JumpLink::Own(_) => (Box::new(channel.into_stream()), None),
        JumpLink::Shared(lease) => {
            let (stream, cut) = HopStream::new(channel, lease, watch::channel(false).0);
            (Box::new(stream), Some(cut))
        }
    })
}

/// Finds out that `hop` answers as an SSH server, over a connection of its
/// own that is ended again (#468): nobody is asked for a secret while the
/// device is down, still starting, or hangs up before its version line (all
/// its lines in use), and none waits half open for the person who is asked.
/// Only the version line every connection starts with is sent: no login,
/// and the host key is not looked at.
async fn reach(
    hop: &Hop<'_>,
    via: Option<&Via<'_>>,
    asker: &SharedAsker,
    progress: &Progress,
) -> Result<(), OpenError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut watch = None;
    // Ends a proxy command, or a shared jump host's channel, with this
    // connection.
    let mut _guard = None;
    let mut _cut = None;
    let stream: super::tls::BoxedStream = match via {
        None => {
            let carried = super::proxy::open(
                hop.proxy,
                hop.host,
                hop.port,
                Some(hop.username),
                hop.connect_timeout,
                Some(asker),
            )
            .await?;
            watch = carried.watch();
            _guard = carried.guard();
            carried.boxed()
        }
        Some(via) => {
            let (stream, cut) = open_through(via, hop.host, hop.port).await?;
            _cut = cut;
            stream
        }
    };
    let first_bytes = FirstBytes::new();
    progress.set(Step::Handshake(first_bytes.clone()));
    let mut stream = Recording::new(stream, first_bytes.clone());
    // Some servers wait for the client's line before they send theirs.
    let ours = match client::Config::default().client_id {
        SshId::Standard(id) => format!("{id}\r\n"),
        SshId::Raw(id) => id.into_owned(),
    };
    // A device that hung up says so when it is read from.
    let _ = stream.write_all(ours.as_bytes()).await;
    let _ = stream.flush().await;
    let mut buffer = [0; 1024];
    let ended = loop {
        if first_bytes.has_identification() {
            return Ok(());
        }
        match stream.read(&mut buffer).await {
            Ok(0) => break io::ErrorKind::UnexpectedEof.into(),
            Ok(_) => {}
            Err(error) => break error,
        }
    };
    drop(stream);
    let error = if first_bytes.is_empty() {
        OpenError::ClosedBeforeLogin
    } else {
        handshake_broke(&ended)
    };
    Err(blame_proxy_command(error, watch, hop.proxy).await)
}

/// `error`, or the failure of the proxy command that carried the
/// connection, with what it wrote to its standard error, when that is why
/// it ended (#127).
async fn blame_proxy_command(
    error: OpenError,
    watch: Option<super::proxy_command::CommandWatch>,
    proxy: Option<&super::Proxy>,
) -> OpenError {
    match (&error, watch, proxy) {
        (OpenError::ClosedBeforeLogin | OpenError::Connect(_), Some(watch), Some(proxy)) => {
            match watch.failure().await {
                Some(failure) => OpenError::Proxy {
                    proxy: proxy.to_string(),
                    failure,
                },
                None => error,
            }
        }
        _ => error,
    }
}

/// [`connect`] without the timeout; tells `progress` each step reached.
async fn connect_and_log_in(
    hop: Hop<'_>,
    via: Option<Via<'_>>,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
    progress: &Progress,
) -> Result<Reached, OpenError> {
    security_key::check(hop.auth, prompter.attended)?;
    let SshAuth::Managed(from) = hop.auth else {
        return log_in_with(hop.auth, hop, via, known_hosts, asker, prompter, progress).await;
    };
    // A secret kept in a secret manager is asked for first (#177); on an
    // automatic reconnect once the hop answers, unless nobody would be
    // asked (#468).
    if prompter.automatic && !from.secret.is_held() {
        reach(&hop, via.as_ref(), asker, progress).await?;
        progress.set(first_step(&hop, via.as_ref()));
    }
    let auth = match from.resolve(prompter).await {
        // Whether the device behind this jump host is up is not known yet.
        Err(OpenError::SecretManager(failure))
            if prompter.automatic
                && hop.jump_host.is_some()
                && failure.reason.nobody_answered() =>
        {
            return Err(OpenError::SecretManagerUnanswered(failure));
        }
        resolved => resolved?,
    };
    let trying = from.trying(&auth);
    prompter.trying = trying.as_ref().map(|trying| trying.0.clone());
    let reached = log_in_with(&auth, hop, via, known_hosts, asker, prompter, progress).await;
    prompter.trying = None;
    match (&reached, trying) {
        (Ok(reached), Some(trying)) if reached.password == OwnPassword::Stands => trying.accepted(),
        (Err(OpenError::PrivateKey { .. }), _) => from.does_not_open_its_key(&auth),
        _ => {}
    }
    reached
}

/// [`connect_and_log_in`] with `auth`, the hop's own or what its secret
/// manager gave for it.
async fn log_in_with(
    auth: &SshAuth,
    hop: Hop<'_>,
    via: Option<Via<'_>>,
    known_hosts: &KnownHosts,
    asker: &SharedAsker,
    prompter: &mut Prompter,
    progress: &Progress,
) -> Result<Reached, OpenError> {
    // A stored password goes only once its turn has come (#488): looked at
    // before connecting too, so that nothing is asked of a device that would
    // only wait, or not be logged in to at all.
    prompter.pass = match auth {
        SshAuth::Password(password) if !hop.username.is_empty() => {
            prompter.jumps.logins().map(|run| {
                run.pass(&StoredLogin {
                    console: false,
                    host: hop.host,
                    port: hop.port,
                    username: hop.username,
                    password,
                    jump_host: hop.jump_host.map(|name| (name, hop.profile)),
                })
            })
        }
        _ => None,
    };
    prompter.password_turn(false).await?;
    let login = login(auth).await?;
    // Asked here, where every connection to every SSH server passes.
    let legacy_crypto = policy::in_force().legacy_crypto(hop.legacy_crypto);
    let unreadable = |error: KnownHostsError| OpenError::KnownHosts(error.to_string());
    let authorities = known_hosts
        .certificate_authorities(hop.host, hop.port)
        .map_err(unreadable)?;
    let revoked = known_hosts
        .revoked(hop.host, hop.port)
        .map_err(unreadable)?;
    let mut preferred = algorithms::preferred(legacy_crypto);
    // The key types already trusted first. Only a preference: the check of
    // the key presented still decides, and reports a damaged entry.
    let stored = known_hosts.trusted(hop.host, hop.port).unwrap_or_default();
    algorithms::prefer_stored_key_types(&mut preferred, &stored);
    if !authorities.is_empty() {
        // Asked for only when an authority could vouch for the host: a
        // certificate nothing trusts would only fall back to its key.
        preferred.host_key_certificates = preferred.key.clone();
    }
    let negotiated = Arc::default();
    let ended = EndedWhy::default();
    let shown = Arc::default();
    let heard = Heard::default();
    let opener: SharedOpener = Arc::new(std::sync::Mutex::new(Some(Opener {
        asker: asker.clone(),
        banners: prompter
            .banners
            .clone()
            .map(|banners| HopBanners::new(banners, hop.jump_host.map(str::to_owned))),
    })));
    let forward_agent = hop.forward_agent.clone().map(ForwardedAgent::new);
    let client = Client {
        host: hop.host.to_owned(),
        port: hop.port,
        known_hosts: known_hosts.clone(),
        opener: opener.clone(),
        shown: Arc::clone(&shown),
        heard: heard.clone(),
        negotiated: Arc::clone(&negotiated),
        followed: hop.followed.clone(),
        ended: Arc::clone(&ended),
        forward_agent: forward_agent.clone(),
        opens: hop.opens.clone(),
        authorities,
        revoked,
    };
    // A proxy command's failure, said if the handshake then fails (#127).
    let mut watch = None;
    // And what ends it with the session: held from here, so that a
    // failure or a timeout below ends it too.
    let mut guard = None;
    // The same for the channel of a shared jump host's connection: a device
    // that goes silent would otherwise keep it open.
    let mut cut = None;
    // The proxy command that carries it, as it was approved.
    let mut command = None;
    // The address this computer's socket is connected to, when it goes
    // straight to the hop (#352).
    let mut address = None;
    // Connecting again without the group exchange (#130).
    let mut fixed_group = false;
    let connected = loop {
        // What the server sends first, for reporting a failed negotiation.
        let first_bytes = FirstBytes::new();
        let config = Arc::new(client::Config {
            preferred: preferred.clone(),
            // A link that goes silent is lost once the device has answered no
            // keepalive for about three keepalive intervals (by default, connect
            // timeouts); none at all when the setting is off (#111).
            keepalive_interval: hop.keepalive.interval(hop.connect_timeout),
            keepalive_max: hop.keepalive_max as usize,
            gex: algorithms::group_exchange(legacy_crypto),
            ..client::Config::default()
        });
        let client = client.clone();
        let connected = async {
            let connected = match via {
                None => {
                    let carried = super::proxy::open(
                        hop.proxy,
                        hop.host,
                        hop.port,
                        Some(hop.username),
                        hop.connect_timeout,
                        Some(asker),
                    )
                    .await?;
                    watch = carried.watch();
                    address = carried.device_address(hop.proxy);
                    guard = carried.guard();
                    command = carried.approved().cloned();
                    progress.set(Step::Handshake(first_bytes.clone()));
                    let stream =
                        Recording::new(carried.boxed(), first_bytes.clone()).telling(heard.clone());
                    client::connect_stream(config, stream, client).await
                }
                Some(via) => {
                    let (stream, its_cut) = open_through(&via, hop.host, hop.port).await?;
                    cut = its_cut;
                    progress.set(Step::Handshake(first_bytes.clone()));
                    let stream = Recording::new(stream, first_bytes.clone()).telling(heard.clone());
                    client::connect_stream(config, stream, client).await
                }
            };
            match connected {
                Ok(connection) => Ok(connection),
                Err(ClientError::Refused(error)) => Err(error),
                // Not a byte from the device: it hung up before its banner.
                Err(ClientError::Ssh(russh::Error::IO(_) | russh::Error::Disconnect))
                    if first_bytes.is_empty() =>
                {
                    Err(OpenError::ClosedBeforeLogin)
                }
                Err(ClientError::Ssh(russh::Error::IO(error))) => Err(handshake_broke(&error)),
                Err(ClientError::Ssh(russh::Error::NoCommonAlgo { kind, theirs, .. })) => Err(
                    negotiation_failure(kind, theirs, &first_bytes.take(), legacy_crypto),
                ),
                // A group exchange whose group was refused, or another fault;
                // without a group exchange there is no such group to read.
                Err(ClientError::Ssh(russh::Error::KexInit)) if !fixed_group => Err(
                    algorithms::refused_group(&first_bytes.take(), legacy_crypto).map_or_else(
                        || protocol(russh::Error::KexInit),
                        |failure| OpenError::Negotiation(failure.into()),
                    ),
                ),
                Err(ClientError::Ssh(russh::Error::WrongServerSig)) => {
                    Err(OpenError::HostKeySignature)
                }
                Err(ClientError::Ssh(error)) => Err(protocol(error)),
            }
        }
        .await;
        // Needed only for a failed negotiation: stop keeping what arrives.
        drop(first_bytes.take());
        match connected {
            // The device's group was too small, and it offers a fixed one the
            // session takes: once more, without the group exchange. The
            // host key was not looked at yet, and no login tried.
            Err(OpenError::Negotiation(failure))
                if !fixed_group && failure.reached_without_group_exchange() =>
            {
                fixed_group = true;
                algorithms::leave_out_group_exchange(&mut preferred);
                // What carried the first connection is told to end.
                guard = None;
                cut = None;
                progress.set(first_step(&hop, via.as_ref()));
            }
            connected => break connected,
        }
    };
    let mut connection = match connected {
        Ok(connection) => connection,
        Err(error) => return Err(blame_proxy_command(error, watch, hop.proxy).await),
    };
    if let (Some(forwarded), Some(binding)) = (&forward_agent, connection.agent_session_binding()) {
        let _ = forwarded.binding.set(binding.clone());
    }
    progress.set(Step::At(ConnectStage::Login));
    prompter.login_begins();
    let mut agreed = negotiated
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|names| NegotiatedAlgorithms::from_names(hop.jump_host.map(str::to_owned), names))
        .ok_or_else(|| OpenError::Protocol("the key exchange did not finish".into()))?;
    // With no username, it is asked for with the password, before the
    // device is asked for a login: the username cannot change after that.
    // With one, `authenticate` asks for the password once the device has
    // answered a first login request, which is when it sends its banner.
    let asked;
    let (username, login) = match login {
        Login::Ask if hop.username.is_empty() => {
            asked = ask_login(hop.username, prompter).await?;
            (asked.0.as_str(), Login::Password(&asked.1))
        }
        login => (hop.username, login),
    };
    let mut identity = None;
    let logged_in = authenticate(
        &mut connection,
        username,
        login,
        prompter,
        &ended,
        &mut identity,
    )
    .await;
    let ended_by_refusal = || {
        let ended = ended.lock();
        let ended = ended.unwrap_or_else(std::sync::PoisonError::into_inner);
        ended.as_ref().is_some_and(|ended| ended.refused)
    };
    if logged_in.is_err() && ended_by_refusal() {
        if let Some(pass) = &mut prompter.pass {
            pass.refused_if_sent();
        }
    }
    let password = logged_in.map_err(|error| match error {
        // A request that could not be sent or answered (#118).
        OpenError::Protocol(_) if connection.is_closed() => ended_during_login(&ended),
        error => error,
    })?;
    // Before anything is asked of the device that could use it.
    if let (Some(forwarded), Some(agent)) = (
        &forward_agent,
        identity.as_ref().and_then(|key| key.agent.clone()),
    ) {
        *forwarded
            .which
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = agent;
    }
    if identity.as_ref().is_some_and(|key| key.signed_with_sha1) {
        agreed.sha1_login = Some(Sha1Login::under(legacy_crypto));
    }
    if hop.jump_host.is_some() {
        *opener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    let shown = shown
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    Ok(Reached {
        logged_in: LoggedIn {
            handle: connection,
            algorithms: agreed,
            guard,
            cut,
            user: username.to_owned(),
            shown,
            command,
            identity,
            heard,
        },
        address,
        password,
    })
}

/// How a connection ended.
struct Farewell {
    why: Lost,
    /// The device ended it as it takes no more logins ([`refuses_the_login`]).
    refused: bool,
}

/// How a connection ended, once it has (told by its handler).
type EndedWhy = Arc<std::sync::Mutex<Option<Farewell>>>;

/// Whether the device ends the connection because the login was refused too
/// often, and not for a reason that says nothing of it (#658): by RFC 4253's
/// code for it, or in OpenSSH's words ("Too many authentication failures"),
/// which come with the code of a protocol error. Some servers say "password"
/// or "login" there.
fn refuses_the_login(info: &client::RemoteDisconnectInfo) -> bool {
    let said = info.message.to_lowercase();
    matches!(
        info.reason_code,
        russh::Disconnect::NoMoreAuthMethodsAvailable
    ) || said.contains("too many authentication")
        || said.contains("authentication fail")
        || (said.contains("too many")
            && said.contains("fail")
            && ["password", "login", "logon"]
                .iter()
                .any(|word| said.contains(word)))
}

/// What a connection that ended while the session logged in reports, by
/// why it ended (if russh said).
fn ended_during_login(ended: &EndedWhy) -> OpenError {
    let ended = ended
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|ended| ended.why.clone());
    OpenError::EndedDuringLogin(match ended {
        Some(Lost::Broken(reason)) => format!("the connection broke during the login ({reason})"),
        Some(Lost::NotAnswering) => "the device stopped answering during the login".into(),
        Some(Lost::Closed { message }) => format!(
            "the device closed the connection during the login{}",
            super::connection::parenthesised(&message)
        ),
        _ => "the device closed the connection during the login".into(),
    })
}

/// What a failed negotiation reports: `russh`'s failure for the first kind
/// of algorithm nothing was in common for (`theirs` being the device's list
/// of that kind), and the device's whole offer from what it sent first, if
/// that could be read.
fn negotiation_failure(
    kind: russh::AlgorithmKind,
    theirs: Vec<String>,
    first_bytes: &[u8],
    legacy_crypto: LegacyCrypto,
) -> OpenError {
    let theirs = algorithms::readable_names(theirs.iter().map(String::as_str));
    let kind = match kind {
        russh::AlgorithmKind::Kex => AlgorithmKind::KeyExchange,
        russh::AlgorithmKind::Key => AlgorithmKind::HostKey,
        russh::AlgorithmKind::Cipher => AlgorithmKind::Cipher,
        russh::AlgorithmKind::Mac => AlgorithmKind::Mac,
        // Every device takes `none`, which is always offered.
        russh::AlgorithmKind::Compression => {
            return OpenError::Protocol(format!(
                "no compression in common with the device (it offered {})",
                theirs.join(", ")
            ))
        }
    };
    let offered = algorithms::parse_offer(first_bytes).unwrap_or_else(|| {
        // Only the one list is known.
        let mut offered = algorithms::AlgorithmLists::default();
        match kind {
            AlgorithmKind::KeyExchange => offered.key_exchange = theirs,
            AlgorithmKind::HostKey => offered.host_key = theirs,
            AlgorithmKind::Cipher => offered.cipher = theirs,
            AlgorithmKind::Mac => offered.mac = theirs,
        }
        offered
    });
    OpenError::Negotiation(
        NegotiationFailure::new(
            kind,
            offered,
            algorithms::identification(first_bytes),
            legacy_crypto,
        )
        .into(),
    )
}

/// Asks the user for the password, and for the username if `username` is
/// empty: the username and password to log in with.
async fn ask_login(username: &str, prompter: &mut Prompter) -> Result<(String, String), OpenError> {
    let mut questions = Vec::new();
    if username.is_empty() {
        questions.push(LoginQuestion {
            text: "Username: ".into(),
            echo: true,
        });
    }
    questions.push(LoginQuestion {
        text: "Password: ".into(),
        echo: false,
    });
    let mut answers = prompter
        .ask(LoginPrompt::asking("", "", questions))
        .await
        .ok_or(OpenError::AuthenticationFailed)?;
    let password = answers.pop().unwrap_or_default();
    let username = answers
        .pop()
        .map_or_else(|| username.to_owned(), |given| given.trim().to_owned());
    Ok((username, password))
}

/// Why a jump host did not forward a connection, in words.
fn forwarding_failure(error: &russh::Error) -> String {
    match error {
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => {
            "the connection failed".into()
        }
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited) => {
            "it does not allow forwarding".into()
        }
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::Other { reason, .. }) => {
            reason.clone()
        }
        russh::Error::ChannelOpenFailure(failure) => format!("{failure:?}"),
        other => other.to_string(),
    }
}

/// What a broken connection during the SSH handshake reports.
fn handshake_broke(error: &io::Error) -> OpenError {
    match error.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted => {
            OpenError::Connect("the device closed the connection during the SSH handshake".into())
        }
        _ => OpenError::Connect(error.to_string()),
    }
}

/// Runs `work`, unless it waits on the network for `timeout` first: that
/// is [`OpenError::TimedOut`], at the stage `progress` had reached.
async fn within<T>(
    timeout: Duration,
    user: watch::Receiver<bool>,
    progress: &Progress,
    work: impl Future<Output = Result<T, OpenError>>,
) -> Result<T, OpenError> {
    tokio::select! {
        done = work => done,
        () = deadline(user, timeout) => Err(progress.timed_out(timeout)),
    }
}

/// How far the opening of one hop (or the start of a channel) has got:
/// what its timeout says did not answer (#140). Set by the work as it goes
/// and read once its wait has ended.
#[derive(Clone)]
struct Progress(Arc<std::sync::Mutex<Step>>);

/// A step of [`Progress`].
enum Step {
    At(ConnectStage),
    /// Connected; the SSH handshake under way. What the device has sent so
    /// far tells the identification line from the key exchange.
    Handshake(FirstBytes),
}

impl Progress {
    fn new(step: Step) -> Self {
        Self(Arc::new(std::sync::Mutex::new(step)))
    }

    fn set(&self, step: Step) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = step;
    }

    fn stage(&self) -> ConnectStage {
        match &*self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Step::At(stage) => stage.clone(),
            Step::Handshake(first_bytes) if first_bytes.has_identification() => {
                ConnectStage::KeyExchange
            }
            Step::Handshake(_) => ConnectStage::Identification,
        }
    }

    /// The failure of a wait of `after` that ended at this point.
    fn timed_out(&self, after: Duration) -> OpenError {
        OpenError::TimedOut {
            after,
            stage: self.stage(),
        }
    }
}

/// Resolves once `timeout` has passed without the user being waited for
/// (`user` true while they are asked something): the clock stops while
/// they are, and starts again from zero after they answer.
async fn deadline(mut user: watch::Receiver<bool>, timeout: Duration) {
    loop {
        // Gone means nobody can be asked any more: only the clock counts.
        if user.wait_for(|waiting| !*waiting).await.is_err() {
            return tokio::time::sleep(timeout).await;
        }
        tokio::select! {
            () = tokio::time::sleep(timeout) => return,
            changed = user.changed() => {
                if changed.is_err() {
                    return tokio::time::sleep(timeout).await;
                }
            }
        }
    }
}

fn protocol(error: russh::Error) -> OpenError {
    OpenError::Protocol(error.to_string())
}

async fn resize(
    channel: &ChannelWriteHalf<client::Msg>,
    size: TerminalSize,
) -> Result<(), russh::Error> {
    channel.window_change(size.cols, size.rows, 0, 0).await
}

/// Disconnects from this side: from the device, then from each jump host
/// that is not shared, the nearest first.
async fn close(connection: &Handle<Client>, jumps: Jumps) -> CloseReason {
    let _ = connection
        .disconnect(Disconnect::ByApplication, "", "en")
        .await;
    jumps.close().await;
    CloseReason::ClosedLocally
}

/// A connection to the device, through its jump hosts, that is logged in
/// and has opened no channel: a file connection's, or one for forwards
/// alone.
pub(super) struct Connected {
    /// The device's connection.
    connection: Arc<Handle<Client>>,
    jumps: Jumps,
    /// Closes the channel it goes over, on a shared jump host's.
    cut: Option<HopCut>,
    /// [`Self::closing`] was called.
    closed: bool,
    /// What each hop agreed on, jump hosts first.
    pub(super) algorithms: Vec<NegotiatedAlgorithms>,
    /// Why the device's connection ended, once it has.
    pub(super) ended: watch::Receiver<Option<Lost>>,
    /// The channels the device has ended in order.
    channels_ended: ChannelsEnded,
    /// The device's connect timeout: the wait for a channel.
    pub(super) connect_timeout: Duration,
    /// What became of the password it logged in with on the device.
    pub(super) own_password: OwnPassword,
    /// The proxy command that carries the first hop, if one does: ended
    /// with the connection (#127).
    _proxy_command: CommandGuard,
}

/// [`open_shell`] without the shell: [`connect_device`], watching why the
/// device's connection ends. The device may open channels for the remote
/// forwards of `remote_forwards`, if given.
pub(super) async fn open_connection(
    target: &SshTarget,
    known_hosts: KnownHosts,
    asker: HostKeyAsker,
    prompter: &mut Prompter,
    opens: ServerOpens,
) -> Result<Connected, OpenError> {
    let (ended_tx, ended) = watch::channel(None);
    let channels_ended = ChannelsEnded::default();
    let followed = Followed {
        ended: ended_tx,
        channels_ended: channels_ended.clone(),
    };
    let device =
        connect_device(target, known_hosts, asker, prompter, Some(followed), opens).await?;
    Ok(Connected {
        connection: Arc::new(device.connection),
        jumps: device.jumps,
        cut: device.cut,
        closed: false,
        algorithms: device.algorithms,
        ended,
        channels_ended,
        connect_timeout: target.connect_timeout,
        own_password: device.password,
        _proxy_command: device.guard,
    })
}

/// What a request that never reached the device reports.
const CONNECTION_LOST: &str = "the connection was lost";

/// Why a subsystem did not start on a new channel.
pub(crate) enum SubsystemRefusal {
    /// The device said no.
    Refused,
    /// The device closed the channel in order instead of answering.
    Closed,
    /// The channel ended without a word from the device: the device's
    /// doing only if the connection is still up.
    Ended,
    /// The connection failed, or the device did not answer.
    Failed(String),
}

impl Connected {
    /// A channel running the subsystem `name` (`sftp`), once the device has
    /// accepted it.
    pub(super) async fn subsystem(
        &self,
        name: &str,
    ) -> Result<Channel<client::Msg>, SubsystemRefusal> {
        let progress = Progress::new(Step::At(ConnectStage::Channel));
        let starting = async {
            let mut channel = self
                .connection
                .channel_open_session()
                .await
                .map_err(|error| match error {
                    russh::Error::ChannelOpenFailure(reason) => SubsystemRefusal::Failed(format!(
                        "the device refused to open a channel ({reason:?})"
                    )),
                    _ => SubsystemRefusal::Failed(CONNECTION_LOST.into()),
                })?;
            progress.set(Step::At(ConnectStage::Subsystem { name: name.into() }));
            channel
                .request_subsystem(true, name)
                .await
                .map_err(|_| SubsystemRefusal::Failed(CONNECTION_LOST.into()))?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(channel),
                    Some(ChannelMsg::Failure) => return Err(SubsystemRefusal::Refused),
                    Some(ChannelMsg::Close | ChannelMsg::Eof) => {
                        return Err(SubsystemRefusal::Closed)
                    }
                    Some(_) => {}
                    None => {
                        // Read in this order: once the connection is
                        // closed, what the device ended is final.
                        let closed = self.connection.is_closed();
                        return Err(if self.channel_ended_in_order(channel.id()) {
                            // An exit status and nothing more.
                            SubsystemRefusal::Closed
                        } else if closed {
                            SubsystemRefusal::Failed(CONNECTION_LOST.into())
                        } else {
                            SubsystemRefusal::Ended
                        });
                    }
                }
            }
        };
        match tokio::time::timeout(self.connect_timeout, starting).await {
            Ok(started) => started,
            Err(_) => Err(SubsystemRefusal::Failed(
                progress.timed_out(self.connect_timeout).to_string(),
            )),
        }
    }

    /// A channel running `command` (`scp -t flash:x`). Whether the device
    /// accepted it is left to what comes on the channel: some devices never
    /// answer the request, and a refusal arrives there as `Failure`.
    pub(super) async fn exec(&self, command: &str) -> Result<Channel<client::Msg>, String> {
        let starting = async {
            let channel =
                self.connection
                    .channel_open_session()
                    .await
                    .map_err(|error| match error {
                        russh::Error::ChannelOpenFailure(reason) => {
                            format!("the device refused to open a channel ({reason:?})")
                        }
                        _ => CONNECTION_LOST.into(),
                    })?;
            channel
                .exec(true, command)
                .await
                .map_err(|_| String::from(CONNECTION_LOST))?;
            Ok(channel)
        };
        match tokio::time::timeout(self.connect_timeout, starting).await {
            Ok(started) => started,
            // Sending the command waits for nothing: only the channel can
            // go unanswered.
            Err(_) => Err(OpenError::TimedOut {
                after: self.connect_timeout,
                stage: ConnectStage::Channel,
            }
            .to_string()),
        }
    }

    /// The device's connection, for forwards to open channels on.
    pub(super) fn device(&self) -> DeviceConnection {
        DeviceConnection {
            connection: self.connection.clone(),
            timeout: self.connect_timeout,
        }
    }

    /// The shared connections to jump hosts it goes over (#125).
    pub(super) fn shared(&self) -> Vec<SharedJumpUse> {
        self.jumps.shared()
    }

    /// Whether the device's connection is still up.
    pub(super) fn is_open(&self) -> bool {
        !self.closed && !self.connection.is_closed()
    }

    /// Whether the device has ended `channel` in order (an exit status, an
    /// EOF or a close on it). Once the connection has ended this is final:
    /// everything the device sent before was noted first.
    pub(super) fn channel_ended_in_order(&self, channel: ChannelId) -> bool {
        self.channels_ended.contains(channel)
    }

    /// Why the connection ended, if a jump host's connection did.
    pub(super) fn lost_jump_host(&self) -> Option<Lost> {
        if let Some(name) = self.jumps.closed_here() {
            return Some(Lost::JumpHostClosed { name: name.into() });
        }
        let name = self.jumps.lost()?.into();
        Some(Lost::JumpHost { name })
    }

    /// Closing the device's connection, then the jump hosts' that are not
    /// shared, the nearest first: `None` if they were already. None are
    /// left to close afterwards.
    pub(super) fn closing(&mut self) -> Option<impl Future<Output = ()> + Send + 'static> {
        if std::mem::replace(&mut self.closed, true) {
            return None;
        }
        let connection = self.connection.clone();
        let jumps = std::mem::take(&mut self.jumps);
        let cut = self.cut.take();
        Some(async move {
            close(&connection, jumps).await;
            drop(cut);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_devices_last_words_during_the_login_are_shown_as_plain_text() {
        let ended: EndedWhy = Arc::new(std::sync::Mutex::new(Some(Farewell {
            why: Lost::Closed {
                message: "bye\x1b[2J\x07".into(),
            },
            refused: false,
        })));
        let said = ended_during_login(&ended).to_string();
        assert!(said.contains("bye"), "{said:?}");
        assert!(!said.contains(char::is_control), "{said:?}");
    }

    #[test]
    fn only_the_end_of_a_connection_that_speaks_of_failed_logins_is_a_refusal() {
        use russh::Disconnect;
        for (reason_code, message, refuses) in [
            (
                Disconnect::ProtocolError,
                "Too many authentication failures",
                true,
            ),
            (
                Disconnect::ProtocolError,
                "Too many authentication failures for admin",
                true,
            ),
            (
                Disconnect::ProtocolError,
                "Too many password failures for admin",
                true,
            ),
            (
                Disconnect::ByApplication,
                "Too many failed login attempts",
                true,
            ),
            (Disconnect::NoMoreAuthMethodsAvailable, "", true),
            (Disconnect::ByApplication, "Too many login sessions", false),
            (Disconnect::TooManyConnections, "Too many users", false),
            (Disconnect::ByApplication, "session timed out", false),
        ] {
            let info = client::RemoteDisconnectInfo {
                reason_code,
                message: message.into(),
                lang_tag: String::new(),
            };
            assert_eq!(refuses_the_login(&info), refuses, "{message:?}");
        }
    }
}
